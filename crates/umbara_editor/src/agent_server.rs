//! The editor's MCP server: AI agents (Claude Code and other MCP clients) connected to the
//! editor the user has open, seeing and changing it live. Off unless turned on in
//! Preferences > External Tools.
//!
//! It speaks MCP's Streamable HTTP transport, answering each call with JSON (no event
//! streams), at `http://127.0.0.1:<port>/mcp`: on this computer only, and only to a client
//! that sends the editor's token (`Authorization: Bearer <token>`), new each time the editor
//! starts. Requests from web pages are refused (their `Origin` isn't this computer, and the
//! `Host` they'd reach it by isn't either).
//!
//! The server's threads only read and answer HTTP: each tool call goes to the editor's thread
//! ([`AgentServer::take_calls`]), which runs it between frames, where it can touch the scene,
//! the game and the GPU, and answers it ([`Call::answer`]).

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

/// The port it listens on unless told otherwise.
pub const DEFAULT_PORT: u16 = 21120;

/// Where on the server MCP is.
pub const PATH: &str = "/mcp";

/// How long a call waits for the editor's thread to take it (a modal dialog, a long import, a
/// frozen editor): then the agent is told, and the call is never run.
const EDITOR_TIMEOUT: Duration = Duration::from_secs(120);

/// The largest request read (a batch of edits is a few kilobytes).
const MAX_BODY: usize = 8 << 20;
/// The longest line of a request's head (its first line, a header, a chunk's size).
const MAX_LINE: u64 = 64 << 10;

/// The MCP versions it speaks, the newest first.
const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// A call's client waits for the editor's thread to take it.
const WAITING: u8 = 0;
/// The editor's thread took it: it runs, and its client waits for its answer.
const TAKEN: u8 = 1;
/// Its client stopped waiting before the editor's thread took it: it's never run.
const GIVEN_UP: u8 = 2;

/// A tool call for the editor's thread to run.
pub struct Call {
    pub tool: String,
    /// Its arguments (an object).
    pub args: Value,
    reply: SyncSender<Reply>,
    /// [`WAITING`], [`TAKEN`] or [`GIVEN_UP`]: taken and given up on by one of the two
    /// threads only, whichever comes first.
    state: Arc<AtomicU8>,
}

impl Call {
    /// Takes it to run, unless its client has given up waiting for it.
    fn take(&self) -> bool {
        self.state
            .compare_exchange(WAITING, TAKEN, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    /// Sends the answer (to a client that may have gone: then it's dropped).
    pub fn answer(self, reply: Reply) {
        let _ = self.reply.send(reply);
    }

    /// An integer argument, `default` without it, kept within `range`.
    pub fn int(&self, name: &str, default: u64, range: std::ops::RangeInclusive<u64>) -> u64 {
        self.args
            .get(name)
            .and_then(Value::as_u64)
            .unwrap_or(default)
            .clamp(*range.start(), *range.end())
    }

    /// A string argument.
    pub fn str(&self, name: &str) -> Option<&str> {
        self.args.get(name).and_then(Value::as_str)
    }

    /// A call made here, not over HTTP (the tests'), and where its answer comes.
    pub fn new(tool: &str, args: Value) -> (Call, Receiver<Reply>) {
        let (reply, rx) = std::sync::mpsc::sync_channel(1);
        (
            Call {
                tool: tool.to_owned(),
                args,
                reply,
                state: Arc::new(AtomicU8::new(WAITING)),
            },
            rx,
        )
    }
}

/// A part of a tool's answer.
#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Text(String),
    /// A PNG image's bytes.
    Png(Vec<u8>),
}

/// A tool's answer: what it says, and whether it failed.
#[derive(Clone, Debug, PartialEq)]
pub struct Reply {
    pub content: Vec<Content>,
    pub is_error: bool,
}

impl Reply {
    pub fn text(text: impl Into<String>) -> Reply {
        Reply {
            content: vec![Content::Text(text.into())],
            is_error: false,
        }
    }

    pub fn error(text: impl Into<String>) -> Reply {
        Reply {
            content: vec![Content::Text(text.into())],
            is_error: true,
        }
    }

    /// Its text parts, one after another.
    pub fn all_text(&self) -> String {
        self.content
            .iter()
            .filter_map(|c| match c {
                Content::Text(t) => Some(t.as_str()),
                Content::Png(_) => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn to_json(&self) -> Value {
        let content: Vec<Value> = self
            .content
            .iter()
            .map(|c| match c {
                Content::Text(t) => json!({"type": "text", "text": t}),
                Content::Png(bytes) => {
                    json!({"type": "image", "data": base64(bytes), "mimeType": "image/png"})
                }
            })
            .collect();
        json!({"content": content, "isError": self.is_error})
    }
}

/// What the threads share.
struct Shared {
    /// What clients send to be answered: another one taken while the server listens.
    token: Mutex<String>,
    port: u16,
    calls: Sender<Call>,
    /// Woken when a call comes: the editor draws a frame only when something happens.
    wake: Option<egui::Context>,
    stop: AtomicBool,
    /// How long a call waits for the editor's thread to take it ([`EDITOR_TIMEOUT`]).
    timeout: Duration,
}

impl Shared {
    fn token(&self) -> String {
        self.token.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// The server, listening while it's kept: dropped, it stops.
pub struct AgentServer {
    shared: Arc<Shared>,
    calls: Receiver<Call>,
}

impl AgentServer {
    /// Listens on `port` of this computer (0: a free one), for clients with `token`; `wake`
    /// is asked for a frame when a call comes.
    pub fn start(
        port: u16,
        token: &str,
        wake: Option<egui::Context>,
    ) -> Result<AgentServer, String> {
        let listener = TcpListener::bind(("127.0.0.1", port))
            .map_err(|e| format!("port {port} of 127.0.0.1: {e}"))?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let (tx, rx) = std::sync::mpsc::channel();
        let shared = Arc::new(Shared {
            token: Mutex::new(token.to_owned()),
            port,
            calls: tx,
            wake,
            stop: AtomicBool::new(false),
            timeout: EDITOR_TIMEOUT,
        });
        let serving = shared.clone();
        std::thread::Builder::new()
            .name("agent server".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    if serving.stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let Ok(stream) = stream else { continue };
                    let shared = serving.clone();
                    let _ = std::thread::Builder::new()
                        .name("agent connection".into())
                        .spawn(move || serve(stream, &shared));
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(AgentServer { shared, calls: rx })
    }

    pub fn port(&self) -> u16 {
        self.shared.port
    }

    pub fn token(&self) -> String {
        self.shared.token()
    }

    /// Answers clients with `token` from now on (not those with the one before), listening on
    /// as it was.
    pub fn set_token(&self, token: &str) {
        *self.shared.token.lock().unwrap_or_else(|e| e.into_inner()) = token.to_owned();
    }

    /// Where clients connect.
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}{PATH}", self.shared.port)
    }

    /// The command that connects Claude Code to it.
    pub fn claude_command(&self) -> String {
        format!(
            "claude mcp add --transport http umbara {} --header \"Authorization: Bearer {}\"",
            self.url(),
            self.token()
        )
    }

    /// The calls waiting for the editor's thread, taken to run (not those their clients
    /// gave up waiting for).
    pub fn take_calls(&self) -> Vec<Call> {
        take_calls(&self.calls)
    }
}

impl Drop for AgentServer {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        // The listening thread waits for a connection: one, to see it's stopped.
        let _ = TcpStream::connect_timeout(
            &([127, 0, 0, 1], self.shared.port).into(),
            Duration::from_millis(200),
        );
    }
}

/// The calls that came, taken to run: those whose clients gave up waiting are dropped, never
/// run (a client that retries one would otherwise see it done twice).
fn take_calls(calls: &Receiver<Call>) -> Vec<Call> {
    calls.try_iter().filter(Call::take).collect()
}

/// A token for a session: 128 random bits, as hex.
pub fn new_token() -> String {
    let mut bytes = [0u8; 16];
    if getrandom::getrandom(&mut bytes).is_err() {
        // No randomness from the system (never seen): the hasher's own random keys.
        use std::hash::{BuildHasher, Hasher};
        for chunk in bytes.chunks_mut(8) {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u128(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_nanos()),
            );
            chunk.copy_from_slice(&h.finish().to_le_bytes()[..chunk.len()]);
        }
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The tools, as `tools/list` describes them.
pub fn tools() -> Value {
    json!([
        {
            "name": "editor_state",
            "title": "Editor state",
            "description": "The Umbara editor as the user has it now: the project and the open scene (its file, whether it has unsaved changes), the selected entities (name, id, Parent/Child path), whether the game is playing or paused, the last undoable actions, and the console's last lines. What umbara-cli can't see: start here.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "console_lines": {"type": "integer", "minimum": 0, "maximum": 500, "default": 20, "description": "How many of the console's last lines."}
                }
            },
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "profiler",
            "title": "Slowest frames",
            "description": "Where the time of the slowest frames of the current Play session went (or of the last one, after Stop): each frame's CPU time and its named scopes (scripts, physics, animation, building and drawing the frame…, as `umbara-cli bench --profile` names them), the GPU's time for the Scene and Game views, and the last frames averaged. Frames are recorded while this server is on and the game runs.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "frames": {"type": "integer", "minimum": 1, "maximum": 20, "default": 5, "description": "How many of the slowest frames."}
                }
            },
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "play",
            "title": "Play, pause, step, stop",
            "description": "The play bar's buttons. play: starts the game in the Game view (or resumes it when paused). pause: pauses it. step: runs one frame (1/60 s) and pauses (starting the game paused when it isn't running). stop: back to the scene as it was before Play (what the game changed is lost). Answers with the state after, and what the console said.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["play", "pause", "step", "stop"]}
                },
                "required": ["action"]
            }
        },
        {
            "name": "eval_luau",
            "title": "Run Luau in the game",
            "description": "Runs Luau in the game while it plays (or is paused), with the scripting API as scripts have it (Scene, Input, vector…): answers with what it returns, as text, or its error, and what it printed. An expression is enough: `Scene.find(\"Player\").transform.position`. What it changes is the game's: Stop puts the scene back.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "code": {"type": "string", "description": "Luau: an expression, or statements (with `return` for a value)."}
                },
                "required": ["code"]
            }
        },
        {
            "name": "edit",
            "title": "Edit the open scene",
            "description": "Changes the scene open in the editor with lines as `umbara-cli batch` reads them (place, spawn, set, scene), without their project and scene: one a line, quoted as a shell would, `#` comments skipped. `spawn Lamp --at 0,2,0 --component 'Light((intensity: 3))'`, `set Lamp --remove Light`, `place Models/Tree.glb --at 4,0,1`, `set Crate --delete`. Assets by path (\"path:Materials/Red.umat\"), entities by name, Parent/Child path or id. All the lines are one action in the editor's history, named \"Agente: <label>\", which the user undoes with Ctrl+Z; if a line fails, nothing changes. The scene isn't saved: it shows unsaved changes, for the user to save. Not while the game plays.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "lines": {"type": "string", "description": "The batch lines."},
                    "label": {"type": "string", "description": "What the change is, for the history (\"Agente: <label>\"); made from the lines without one."}
                },
                "required": ["lines"]
            }
        },
        {
            "name": "screenshot",
            "title": "Screenshot",
            "description": "A PNG of the Scene view (from the editor's camera as the user has it, without its icons and handles) or of the Game view (the game's cameras and its interface, as they are now). As large as the view is on screen unless width and height are given.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "view": {"type": "string", "enum": ["scene", "game"], "description": "Which view: the Game view while the game plays, the Scene view otherwise, without one."},
                    "width": {"type": "integer", "minimum": 16, "maximum": 4096},
                    "height": {"type": "integer", "minimum": 16, "maximum": 4096}
                }
            },
            "annotations": {"readOnlyHint": true}
        }
    ])
}

/// What the server tells a client when it connects.
const INSTRUCTIONS: &str = "The Umbara editor the user has open, live: what they select, \
    the game they play in it, its console and profiler. editor_state first. Changes made with \
    edit go into the editor's history (the user can undo them) and leave the scene unsaved; \
    while the editor is open, change the scene it has open here rather than with umbara-cli, \
    which would write over the user's unsaved changes.";

/// Serves one connection: request after request (HTTP/1.1 keeps it open) until it closes.
fn serve(stream: TcpStream, shared: &Shared) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(600)));
    let Ok(read_half) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(read_half);
    let mut out = stream;
    loop {
        if shared.stop.load(Ordering::Relaxed) {
            return;
        }
        let req = match read_request(&mut reader) {
            Ok(Some(r)) => r,
            Ok(None) => return,
            Err(e) => {
                let _ = respond(&mut out, 400, &[], Some(("text/plain", e.as_bytes())), true);
                return;
            }
        };
        let close = req
            .header("connection")
            .is_some_and(|c| c.eq_ignore_ascii_case("close"));
        let (status, headers, body) = answer(&req, shared);
        let body = body.as_ref().map(|(t, b)| (*t, b.as_slice()));
        if respond(&mut out, status, &headers, body, close).is_err() || close {
            return;
        }
    }
}

/// A response: its status, headers, and body (its type and bytes).
type Response = (
    u16,
    Vec<(&'static str, String)>,
    Option<(&'static str, Vec<u8>)>,
);

/// The answer to one request.
fn answer(req: &Request, shared: &Shared) -> Response {
    let text = |s: &str| Some(("text/plain", s.as_bytes().to_vec()));
    // Only as this computer: a web page's script reaching it by another name (DNS rebinding)
    // or from another site is refused.
    if !req
        .header("host")
        .is_some_and(|h| local_host(h, shared.port))
    {
        return (403, vec![], text("not this computer's address"));
    }
    if let Some(origin) = req.header("origin")
        && !local_origin(origin)
    {
        return (403, vec![], text("requests from web pages aren't answered"));
    }
    if req.path.split('?').next() != Some(PATH) {
        return (404, vec![], text("MCP is at /mcp"));
    }
    let authorized = req
        .header("authorization")
        .and_then(|a| a.strip_prefix("Bearer "))
        .is_some_and(|t| same(t.trim().as_bytes(), shared.token().as_bytes()));
    if !authorized {
        return (
            401,
            vec![("WWW-Authenticate", "Bearer realm=\"umbara\"".to_owned())],
            text("the editor's token is needed: Preferences > External Tools > AI Agents"),
        );
    }
    if req.method != "POST" {
        // No stream of the server's own messages: it has none to send.
        return (405, vec![("Allow", "POST".to_owned())], None);
    }
    let message: Value = match serde_json::from_slice(&req.body) {
        Ok(v) => v,
        Err(e) => {
            let err = rpc_error(Value::Null, -32700, &format!("Parse error: {e}"));
            return (400, vec![], Some(json_body(&err)));
        }
    };
    let answers: Vec<Value> = match &message {
        Value::Array(list) => list.iter().filter_map(|m| handle(m, shared)).collect(),
        one => handle(one, shared).into_iter().collect(),
    };
    match (&message, answers.len()) {
        // Notifications and responses only: taken.
        (_, 0) => (202, vec![], None),
        (Value::Array(_), _) => (200, vec![], Some(json_body(&Value::Array(answers)))),
        (_, _) => (200, vec![], answers.first().map(json_body)),
    }
}

fn json_body(v: &Value) -> (&'static str, Vec<u8>) {
    ("application/json", v.to_string().into_bytes())
}

/// A JSON-RPC message answered: `None` for a notification (or a response).
fn handle(msg: &Value, shared: &Shared) -> Option<Value> {
    let method = msg.get("method")?.as_str()?;
    let id = msg.get("id")?.clone();
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    let result = match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str);
            let version = asked
                .filter(|v| VERSIONS.contains(v))
                .unwrap_or(VERSIONS[0]);
            Ok(json!({
                "protocolVersion": version,
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {
                    "name": "umbara-editor",
                    "title": "Umbara editor",
                    "version": env!("CARGO_PKG_VERSION")
                },
                "instructions": INSTRUCTIONS
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools()})),
        "tools/call" => call_tool(&params, shared),
        _ => Err((-32601, format!("Method not found: {method}"))),
    };
    Some(match result {
        Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
        Err((code, text)) => rpc_error(id, code, &text),
    })
}

fn rpc_error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// A tool call, run on the editor's thread.
fn call_tool(params: &Value, shared: &Shared) -> Result<Value, (i32, String)> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or((-32602, "Invalid params: no tool name".to_owned()))?;
    let known = tools()
        .as_array()
        .is_some_and(|list| list.iter().any(|t| t["name"] == name));
    if !known {
        return Err((-32602, format!("Unknown tool: {name}")));
    }
    let args = match params.get("arguments") {
        Some(a @ Value::Object(_)) => a.clone(),
        _ => json!({}),
    };
    let (call, rx) = Call::new(name, args);
    let state = call.state.clone();
    if shared.calls.send(call).is_err() {
        return Ok(Reply::error("The editor isn't taking calls (it's closing?)").to_json());
    }
    if let Some(ctx) = &shared.wake {
        ctx.request_repaint();
    }
    let dropped = || Reply::error("The editor dropped the call (the server was turned off?)");
    let reply = match rx.recv_timeout(shared.timeout) {
        Ok(r) => r,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            let given_up = state
                .compare_exchange(WAITING, GIVEN_UP, Ordering::AcqRel, Ordering::Acquire)
                .is_ok();
            if given_up {
                Reply::error(
                    "The editor didn't take the call in two minutes (a dialog waiting for the \
                     user? frozen?): it won't be run",
                )
            } else {
                // Taken as the time ran out: it runs, its answer comes.
                rx.recv().unwrap_or_else(|_| dropped())
            }
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => dropped(),
    };
    Ok(reply.to_json())
}

/// Whether a `Host` header names this computer, at this port.
fn local_host(host: &str, port: u16) -> bool {
    let port = port.to_string();
    ["127.0.0.1", "localhost", "[::1]"]
        .iter()
        .any(|h| host.eq_ignore_ascii_case(&format!("{h}:{port}")))
}

/// Whether an `Origin` is this computer (a local tool's page).
fn local_origin(origin: &str) -> bool {
    let rest = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"));
    let Some(rest) = rest else {
        return false;
    };
    let host = rest.rsplit_once(':').map_or(rest, |(h, p)| {
        if p.chars().all(|c| c.is_ascii_digit()) {
            h
        } else {
            rest
        }
    });
    matches!(host, "127.0.0.1" | "localhost" | "[::1]")
}

/// Compared in the same time whatever they hold (a token isn't guessed a byte at a time).
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// An HTTP request.
struct Request {
    method: String,
    path: String,
    /// Names lowercase.
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

/// A line of a request's head, read no further than [`MAX_LINE`]: a longer one is an error,
/// not kept growing in memory.
fn read_line(reader: &mut impl BufRead, line: &mut String) -> std::io::Result<usize> {
    let n = std::io::Read::take(reader.by_ref(), MAX_LINE).read_line(line)?;
    if n as u64 >= MAX_LINE && !line.ends_with('\n') {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "a line too long",
        ));
    }
    Ok(n)
}

/// The next request on a connection; `None` when it's closed.
fn read_request(reader: &mut impl BufRead) -> Result<Option<Request>, String> {
    let mut line = String::new();
    // Blank lines between requests are allowed.
    loop {
        line.clear();
        match read_line(reader, &mut line) {
            Ok(0) | Err(_) => return Ok(None),
            Ok(_) if line.trim().is_empty() => {}
            Ok(_) => break,
        }
    }
    let mut parts = line.split_whitespace();
    let (Some(method), Some(path)) = (parts.next(), parts.next()) else {
        return Err("a request line of a method and a path".to_owned());
    };
    let (method, path) = (method.to_owned(), path.to_owned());
    let mut headers = Vec::new();
    loop {
        line.clear();
        if read_line(reader, &mut line).map_err(|e| e.to_string())? == 0 {
            return Ok(None);
        }
        let l = line.trim_end();
        if l.is_empty() {
            break;
        }
        if headers.len() > 100 {
            return Err("too many headers".to_owned());
        }
        if let Some((n, v)) = l.split_once(':') {
            headers.push((n.trim().to_ascii_lowercase(), v.trim().to_owned()));
        }
    }
    let mut req = Request {
        method,
        path,
        headers,
        body: Vec::new(),
    };
    if req
        .header("transfer-encoding")
        .is_some_and(|t| t.eq_ignore_ascii_case("chunked"))
    {
        req.body = read_chunked(reader)?;
    } else if let Some(n) = req.header("content-length") {
        let n: usize = n.parse().map_err(|_| "a bad Content-Length".to_owned())?;
        if n > MAX_BODY {
            return Err("the request is too large".to_owned());
        }
        let mut body = vec![0; n];
        reader.read_exact(&mut body).map_err(|e| e.to_string())?;
        req.body = body;
    }
    Ok(Some(req))
}

/// A body sent in chunks.
fn read_chunked(reader: &mut impl BufRead) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    let mut line = String::new();
    loop {
        line.clear();
        read_line(reader, &mut line).map_err(|e| e.to_string())?;
        let size = line.trim().split(';').next().unwrap_or("");
        let n = usize::from_str_radix(size, 16).map_err(|_| "a bad chunk".to_owned())?;
        // As a subtraction: a chunk size near the largest number would overflow a sum.
        if n > MAX_BODY.saturating_sub(body.len()) {
            return Err("the request is too large".to_owned());
        }
        if n == 0 {
            // The trailers, to the blank line.
            loop {
                line.clear();
                if read_line(reader, &mut line).map_err(|e| e.to_string())? == 0
                    || line.trim().is_empty()
                {
                    return Ok(body);
                }
            }
        }
        let start = body.len();
        body.resize(start + n, 0);
        reader
            .read_exact(&mut body[start..])
            .map_err(|e| e.to_string())?;
        line.clear();
        read_line(reader, &mut line).map_err(|e| e.to_string())?;
    }
}

fn respond(
    out: &mut TcpStream,
    status: u16,
    headers: &[(&str, String)],
    body: Option<(&str, &[u8])>,
    close: bool,
) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "Error",
    };
    let mut head = format!("HTTP/1.1 {status} {reason}\r\n");
    for (n, v) in headers {
        head.push_str(&format!("{n}: {v}\r\n"));
    }
    let bytes = body.map_or(&[][..], |(_, b)| b);
    if let Some((kind, _)) = body {
        head.push_str(&format!("Content-Type: {kind}\r\n"));
    }
    head.push_str(&format!("Content-Length: {}\r\n", bytes.len()));
    head.push_str("Cache-Control: no-store\r\n");
    if close {
        head.push_str("Connection: close\r\n");
    }
    head.push_str("\r\n");
    out.write_all(head.as_bytes())?;
    out.write_all(bytes)?;
    out.flush()
}

/// Bytes as base64 (an image in a tool's answer).
pub fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ABC[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_is_standard() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(&[0xff, 0xfe]), "//4=");
    }

    /// Only this computer's names, at the server's port; only its pages' origins.
    #[test]
    fn only_this_computer_is_answered() {
        assert!(local_host("127.0.0.1:21120", 21120));
        assert!(local_host("localhost:21120", 21120));
        assert!(!local_host("127.0.0.1:80", 21120));
        assert!(!local_host("evil.example:21120", 21120));
        assert!(local_origin("http://localhost:3000"));
        assert!(local_origin("http://127.0.0.1"));
        assert!(!local_origin("https://evil.example"));
        assert!(!local_origin("http://localhost.evil.example:80"));
        assert!(!local_origin("null"));
    }

    #[test]
    fn tokens_are_new_each_time() {
        let (a, b) = (new_token(), new_token());
        assert_eq!(a.len(), 32);
        assert_ne!(a, b);
        assert!(same(a.as_bytes(), a.as_bytes()));
        assert!(!same(a.as_bytes(), b.as_bytes()));
    }

    #[test]
    fn chunked_bodies_are_read() {
        let raw = b"POST /mcp HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n4\r\n{\"a\"\r\n3\r\n:1}\r\n0\r\n\r\n";
        let req = read_request(&mut &raw[..]);
        let Ok(Some(req)) = req else {
            unreachable!("{:?}", req.err())
        };
        assert_eq!(req.body, b"{\"a\":1}");
    }

    /// A chunk claiming nearly the largest size there is, or a line with no end: errors,
    /// not an overflow or a line kept growing.
    #[test]
    fn oversized_chunks_and_lines_are_refused() {
        let raw = b"POST /mcp HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n1\r\nx\r\nffffffffffffffff\r\n";
        assert!(read_request(&mut &raw[..]).is_err());
        let mut long = b"POST /mcp HTTP/1.1\r\nX-Long: ".to_vec();
        long.extend(std::iter::repeat_n(b'a', 1 << 20));
        assert!(read_request(&mut &long[..]).is_err());
    }

    /// A call the editor's thread didn't take in time is answered as such, and never run
    /// after: the editor finds nothing to take. One taken in time is answered by the editor,
    /// however long it takes to run.
    #[test]
    fn a_call_given_up_on_is_never_run() {
        let (tx, rx) = std::sync::mpsc::channel();
        let shared = Shared {
            token: Mutex::new(String::new()),
            port: 0,
            calls: tx,
            wake: None,
            stop: AtomicBool::new(false),
            timeout: Duration::from_millis(50),
        };
        let edit = json!({"name": "edit", "arguments": {"lines": "spawn Lamp"}});
        let said = call_tool(&edit, &shared);
        let Ok(said) = said else {
            unreachable!("{:?}", said.err())
        };
        assert_eq!(said["isError"], true, "{said}");
        assert!(take_calls(&rx).is_empty(), "not run late");
        // Taken at once, answered after the time a call waits to be taken.
        let editor = std::thread::spawn(move || {
            for _ in 0..1000 {
                if let Some(call) = take_calls(&rx).pop() {
                    std::thread::sleep(Duration::from_millis(200));
                    call.answer(Reply::text("spawned Lamp"));
                    return;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        let said = call_tool(&edit, &shared);
        let Ok(said) = said else {
            unreachable!("{:?}", said.err())
        };
        assert_eq!(said["content"][0]["text"], "spawned Lamp", "{said}");
        let _ = editor.join();
    }
}
