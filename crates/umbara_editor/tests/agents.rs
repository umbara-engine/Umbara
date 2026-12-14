//! AI agents connected to the editor (its MCP server, Preferences > External Tools > AI
//! Agents): each tool called as an MCP client calls it, over HTTP with the session's token,
//! while the editor draws its frames.

mod common;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use common::*;
use serde_json::{Value, json};

/// The server as a client reaches it: its port and token.
struct Client {
    port: u16,
    token: String,
}

/// Turns the server on (on a free port) and reaches it.
fn connect(h: &mut H) -> Client {
    assert!(h.state().agent_server().is_none(), "off unless turned on");
    h.state_mut().allow_agents(true, 0);
    frames(h, 2);
    let Some((url, token)) = h.state().agent_server() else {
        unreachable!("the server started")
    };
    let port = url
        .strip_prefix("http://127.0.0.1:")
        .and_then(|r| r.strip_suffix("/mcp"))
        .and_then(|p| p.parse().ok());
    let Some(port) = port else {
        unreachable!("{url}")
    };
    Client { port, token }
}

/// One HTTP request (the connection closed after it): the status and the body.
fn http(port: u16, method: &str, headers: &[(&str, String)], body: &str) -> (u16, String) {
    let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)) else {
        return (0, String::new());
    };
    let _ = s.set_read_timeout(Some(Duration::from_secs(150)));
    let mut req = format!(
        "{method} /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\n\
         Accept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (n, v) in headers {
        req.push_str(&format!("{n}: {v}\r\n"));
    }
    req.push_str("\r\n");
    req.push_str(body);
    if s.write_all(req.as_bytes()).is_err() {
        return (0, String::new());
    }
    let mut text = String::new();
    let _ = s.read_to_string(&mut text);
    let status = text
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    let body = text
        .split_once("\r\n\r\n")
        .map(|(_, b)| b.to_owned())
        .unwrap_or_default();
    (status, body)
}

impl Client {
    fn auth(&self) -> Vec<(&'static str, String)> {
        vec![("Authorization", format!("Bearer {}", self.token))]
    }

    /// A JSON-RPC request answered on the server's threads alone (no frame needed).
    fn rpc(&self, method: &str, params: Value) -> Value {
        let body = json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params});
        let (status, text) = http(self.port, "POST", &self.auth(), &body.to_string());
        assert_eq!(status, 200, "{text}");
        serde_json::from_str(&text).unwrap_or(Value::Null)
    }

    /// A tool called, the editor drawing frames until it answers: its result.
    fn call(&self, h: &mut H, tool: &str, args: Value) -> Value {
        let body = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {"name": tool, "arguments": args}
        })
        .to_string();
        let (port, auth) = (self.port, self.auth());
        let asking = std::thread::spawn(move || http(port, "POST", &auth, &body));
        for _ in 0..3000 {
            if asking.is_finished() {
                break;
            }
            frames(h, 1);
            std::thread::sleep(Duration::from_millis(1));
        }
        let Ok((status, text)) = asking.join() else {
            unreachable!("the request's thread")
        };
        assert_eq!(status, 200, "{text}");
        let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        assert_eq!(v["id"], 1, "{text}");
        v["result"].clone()
    }

    /// A tool's text, and whether it failed.
    fn text(&self, h: &mut H, tool: &str, args: Value) -> (String, bool) {
        let r = self.call(h, tool, args);
        let text: Vec<&str> = r["content"]
            .as_array()
            .map(|c| c.iter().filter_map(|p| p["text"].as_str()).collect())
            .unwrap_or_default();
        (text.join("\n"), r["isError"].as_bool().unwrap_or(true))
    }

    /// `editor_state`, read.
    fn state(&self, h: &mut H) -> Value {
        let (text, failed) = self.text(h, "editor_state", json!({"console_lines": 50}));
        assert!(!failed, "{text}");
        serde_json::from_str(&text).unwrap_or(Value::Null)
    }
}

/// Off by default; on, only a client with the token is answered, and not one from a web page
/// or by another host name. It speaks MCP: initialize, the tools listed, notifications taken,
/// no event stream. Off again, it's gone.
#[test]
fn the_server_answers_mcp_clients_with_its_token() {
    let (mut h, dir) = editor("agents-server");
    let c = connect(&mut h);
    let init = json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2025-06-18", "capabilities": {},
                   "clientInfo": {"name": "test", "version": "1"}}
    })
    .to_string();
    let (status, _) = http(c.port, "POST", &[], &init);
    assert_eq!(status, 401, "no token");
    let wrong = [("Authorization", "Bearer nope".to_owned())];
    assert_eq!(http(c.port, "POST", &wrong, &init).0, 401, "a wrong token");
    let mut from_page = c.auth();
    from_page.push(("Origin", "https://example.com".to_owned()));
    assert_eq!(http(c.port, "POST", &from_page, &init).0, 403, "a web page");
    let (status, text) = http(c.port, "POST", &c.auth(), &init);
    assert_eq!(status, 200);
    let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    assert_eq!(v["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(v["result"]["serverInfo"]["name"], "umbara-editor");
    assert!(v["result"]["capabilities"]["tools"].is_object());
    let note = json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string();
    assert_eq!(http(c.port, "POST", &c.auth(), &note).0, 202);
    assert_eq!(http(c.port, "GET", &c.auth(), "").0, 405, "no event stream");
    let tools = c.rpc("tools/list", json!({}));
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .map(|t| t.iter().filter_map(|t| t["name"].as_str()).collect())
        .unwrap_or_default();
    assert_eq!(
        names,
        [
            "editor_state",
            "profiler",
            "play",
            "eval_luau",
            "edit",
            "screenshot"
        ]
    );
    let unknown = c.rpc(
        "tools/call",
        json!({"name": "format_disk", "arguments": {}}),
    );
    assert_eq!(unknown["error"]["code"], -32602);
    assert_eq!(c.rpc("ping", json!({}))["result"], json!({}));
    h.state_mut().allow_agents(false, 0);
    frames(&mut h, 2);
    assert!(h.state().agent_server().is_none());
    assert_eq!(
        http(c.port, "POST", &c.auth(), &init).0,
        0,
        "nothing listens"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// New Token (Preferences > External Tools > AI Agents): the server goes on at the port the
/// preferences name, answering the new token and no longer the one before.
#[test]
fn a_new_token_keeps_the_server_on_its_port() {
    let (mut h, dir) = editor("agents-token");
    // A port of its own, as the preferences name one (not a free one each time it starts).
    let free = std::net::TcpListener::bind(("127.0.0.1", 0)).and_then(|l| l.local_addr());
    let Ok(free) = free else {
        unreachable!("{:?}", free.err())
    };
    h.state_mut().allow_agents(true, free.port());
    frames(&mut h, 2);
    let Some((url, mut old)) = h.state().agent_server() else {
        unreachable!("the server started")
    };
    let ping = json!({"jsonrpc": "2.0", "id": 7, "method": "ping"}).to_string();
    let bearer = |t: &str| [("Authorization", format!("Bearer {t}"))];
    for _ in 0..10 {
        h.state_mut().new_agent_token();
        frames(&mut h, 2);
        let Some((again, token)) = h.state().agent_server() else {
            unreachable!("the server goes on")
        };
        assert_eq!(again, url, "at its port");
        assert_ne!(token, old);
        assert_eq!(http(free.port(), "POST", &bearer(&token), &ping).0, 200);
        assert_eq!(http(free.port(), "POST", &bearer(&old), &ping).0, 401);
        old = token;
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// `editor_state`: the project, the open scene and whether it's saved, the selection with its
/// ids and paths, the mode, the history and the console's last lines.
#[test]
fn agents_read_the_editors_state() {
    let (mut h, dir) = editor("agents-state");
    let c = connect(&mut h);
    assert!(h.state_mut().select("Cube"));
    h.state_mut().log_error("Something broke");
    frames(&mut h, 2);
    let s = c.state(&mut h);
    assert_eq!(s["project"]["name"], "Test");
    assert_eq!(s["mode"], "editing");
    assert_eq!(s["scene"]["unsaved_changes"], false);
    assert!(s["scene"]["entities"].as_u64().is_some_and(|n| n >= 2));
    assert_eq!(s["selection"][0]["name"], "Cube");
    assert_eq!(s["selection"][0]["path"], "Cube");
    assert!(s["selection"][0]["id"].as_u64().is_some());
    let console: Vec<&str> = s["console"]
        .as_array()
        .map(|c| c.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    assert!(console.contains(&"[error] Something broke"), "{console:?}");
    let _ = std::fs::remove_dir_all(dir);
}

/// `play`: Play, Pause, Step and Stop as the play bar's buttons; each answer says the state
/// after (a step moves the game on a 60th of a second).
#[test]
fn agents_play_pause_step_and_stop() {
    let (mut h, dir) = editor("agents-play");
    let c = connect(&mut h);
    let (said, failed) = c.text(&mut h, "play", json!({"action": "pause"}));
    assert!(failed, "nothing to pause: {said}");
    let (said, failed) = c.text(&mut h, "play", json!({"action": "play"}));
    assert!(
        !failed && said.starts_with("The editor is playing."),
        "{said}"
    );
    assert!(h.state().is_playing());
    let (said, _) = c.text(&mut h, "play", json!({"action": "pause"}));
    assert!(said.starts_with("The editor is paused."), "{said}");
    assert_eq!(c.state(&mut h)["mode"], "paused");
    let time = |said: &str| -> f64 {
        said.split("Game time ")
            .nth(1)
            .and_then(|r| r.split(' ').next())
            .and_then(|t| t.parse().ok())
            .unwrap_or(-1.0)
    };
    let (a, _) = c.text(&mut h, "play", json!({"action": "step"}));
    let (b, _) = c.text(&mut h, "play", json!({"action": "step"}));
    assert!(b.starts_with("The editor is paused."), "{b}");
    assert!(
        (time(&b) - time(&a) - 1.0 / 60.0).abs() < 1e-3,
        "a step is a frame: {a} / {b}"
    );
    let (said, _) = c.text(&mut h, "play", json!({"action": "stop"}));
    assert!(said.starts_with("The editor is editing."), "{said}");
    assert!(!h.state().is_playing());
    // Step from the editor: the game starts paused, one frame in.
    let (said, _) = c.text(&mut h, "play", json!({"action": "step"}));
    assert!(said.starts_with("The editor is paused."), "{said}");
    assert!(time(&said) > 0.0, "{said}");
    let _ = std::fs::remove_dir_all(dir);
}

/// `eval_luau`: run in the game as it plays, with the scripting API; what it returns and
/// prints comes back, a mistake is an error, and Stop puts back what it changed.
#[test]
fn agents_run_luau_in_the_game() {
    let (mut h, dir) = editor("agents-eval");
    let c = connect(&mut h);
    let (said, failed) = c.text(&mut h, "eval_luau", json!({"code": "1 + 1"}));
    assert!(failed && said.contains("isn't playing"), "{said}");
    c.text(&mut h, "play", json!({"action": "play"}));
    let (said, failed) = c.text(
        &mut h,
        "eval_luau",
        json!({"code": "Scene.find(\"Cube\").name"}),
    );
    assert!(!failed, "{said}");
    assert_eq!(said, "\"Cube\"");
    let code = "local cube = Scene.find(\"Cube\")\n\
                cube.transform.position = vector.create(0, 7, 0)\n\
                print(\"lifted\")\n\
                return cube.transform.position.y";
    let (said, failed) = c.text(&mut h, "eval_luau", json!({"code": code}));
    assert!(!failed, "{said}");
    assert!(
        said.starts_with('7') && said.contains("[info] lifted"),
        "{said}"
    );
    assert_eq!(position(&h, "Cube").y, 7.0);
    let (said, failed) = c.text(
        &mut h,
        "eval_luau",
        json!({"code": "error(\"no such thing\")"}),
    );
    assert!(failed && said.contains("no such thing"), "{said}");
    assert!(h.state().is_playing(), "the game goes on");
    c.text(&mut h, "play", json!({"action": "stop"}));
    assert!(position(&h, "Cube").y < 7.0, "Stop puts it back");
    let _ = std::fs::remove_dir_all(dir);
}

/// `profiler`: the Play session's slowest frames, each with its scopes as bench --profile
/// names them, and the last frames averaged; a new Play starts a new session.
#[test]
fn agents_read_the_slowest_frames_of_play() {
    let (mut h, dir) = editor("agents-profiler");
    let c = connect(&mut h);
    let (said, _) = c.text(&mut h, "profiler", json!({}));
    assert!(said.starts_with("No frames recorded yet"), "{said}");
    c.text(&mut h, "play", json!({"action": "play"}));
    frames(&mut h, 30);
    let (said, failed) = c.text(&mut h, "profiler", json!({"frames": 3}));
    assert!(!failed, "{said}");
    assert!(said.starts_with("Play session (playing):"), "{said}");
    assert!(said.contains("The 3 slowest:"), "{said}");
    assert_eq!(said.matches("  frame ").count(), 3, "{said}");
    assert!(said.contains("ms  Game"), "the game's scope: {said}");
    assert!(said.contains("averaged:\nCPU frame"), "{said}");
    let frames_in = |said: &str| -> usize {
        said.split(": ")
            .nth(1)
            .and_then(|r| r.split(' ').next())
            .and_then(|n| n.parse().ok())
            .unwrap_or(0)
    };
    assert!(frames_in(&said) >= 20, "{said}");
    c.text(&mut h, "play", json!({"action": "stop"}));
    let (after, _) = c.text(&mut h, "profiler", json!({}));
    assert!(
        after.starts_with("Play session (editing):"),
        "the last one kept: {after}"
    );
    c.text(&mut h, "play", json!({"action": "play"}));
    let (again, _) = c.text(&mut h, "profiler", json!({}));
    assert!(
        frames_in(&again) < frames_in(&said),
        "a new session: {again}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// `edit`: batch lines change the open scene as one action of the history, named
/// "Agente: …", which Ctrl+Z undoes; a line that fails changes nothing; not while playing.
#[test]
fn agents_edit_the_scene_undoably() {
    let (mut h, dir) = editor("agents-edit");
    let c = connect(&mut h);
    let before = position(&h, "Cube");
    let actions = h.state().history().undo_actions().count();
    let lines = "# a lamp over the cube\n\
                 spawn Lamp --at 0,3,0 --component 'Light((intensity: 2.5))'\n\
                 set Cube --at 4,0.5,0 --name 'Big Cube'";
    let (said, failed) = c.text(&mut h, "edit", json!({"lines": lines, "label": "Lamp"}));
    assert!(!failed, "{said}");
    assert!(
        said.contains("spawned Lamp") && said.contains("changed Big Cube"),
        "{said}"
    );
    assert_eq!(
        h.state().history().undo_actions().count(),
        actions + 1,
        "one action"
    );
    assert_eq!(last_label(&h).as_deref(), Some("Agente: Lamp"));
    assert!(h.state().is_dirty(), "unsaved, for the user to save");
    assert_eq!(position(&h, "Big Cube"), glam::Vec3::new(4.0, 0.5, 0.0));
    let s = c.state(&mut h);
    assert_eq!(s["undo"][0], "Agente: Lamp");
    // Ctrl+Z, as the user would.
    frames(&mut h, 2);
    ctrl(&mut h, egui::Key::Z);
    frames(&mut h, 2);
    assert!(h.state().scene().find("Lamp").is_none(), "the lamp undone");
    assert_eq!(position(&h, "Cube"), before, "the cube back");
    assert!(!h.state().is_dirty());
    // A failing line: nothing of the others stays, no action.
    let lines = "spawn Ghost\nset Nobody --at 1,1,1";
    let (said, failed) = c.text(&mut h, "edit", json!({"lines": lines}));
    assert!(
        failed && said.contains("line 2") && said.contains("nothing changed"),
        "{said}"
    );
    assert!(h.state().scene().find("Ghost").is_none());
    assert_eq!(h.state().history().undo_actions().count(), actions);
    // Without a label: named after its line.
    let (said, failed) = c.text(
        &mut h,
        "edit",
        json!({"lines": "set Cube --remove MeshRenderer"}),
    );
    assert!(!failed, "{said}");
    assert_eq!(last_label(&h).as_deref(), Some("Agente: set Cube"));
    // Not in Play.
    c.text(&mut h, "play", json!({"action": "play"}));
    let (said, failed) = c.text(&mut h, "edit", json!({"lines": "spawn Late"}));
    assert!(failed && said.contains("playing"), "{said}");
    let _ = std::fs::remove_dir_all(dir);
}

/// `screenshot`: the Scene view (as large as it shows) and the Game view (at the size asked)
/// as PNG images. Without a GPU, an error saying so.
#[test]
fn agents_take_screenshots_of_the_views() {
    let Some((mut h, dir)) = editor_with_gpu("agents-shot") else {
        let (mut h, dir) = editor("agents-shot");
        let c = connect(&mut h);
        let (said, failed) = c.text(&mut h, "screenshot", json!({"view": "scene"}));
        assert!(failed && said.contains("GPU"), "{said}");
        let _ = std::fs::remove_dir_all(dir);
        return;
    };
    let c = connect(&mut h);
    let png = |r: &Value| -> Vec<u8> {
        let data = r["content"][0]["data"].as_str().unwrap_or_default();
        decode_base64(data)
    };
    let r = c.call(&mut h, "screenshot", json!({"view": "scene"}));
    assert_eq!(r["isError"], false, "{r}");
    assert_eq!(r["content"][0]["mimeType"], "image/png");
    let bytes = png(&r);
    assert!(bytes.starts_with(b"\x89PNG"), "a PNG");
    let Some(rect) = h.state().scene_view_rect() else {
        unreachable!("the Scene view is shown")
    };
    let said = r["content"][1]["text"].as_str().unwrap_or_default();
    assert_eq!(
        said,
        format!(
            "The Scene view, {}x{}",
            rect.width().round(),
            rect.height().round()
        )
    );
    let r = c.call(
        &mut h,
        "screenshot",
        json!({"view": "game", "width": 320, "height": 180}),
    );
    assert_eq!(r["isError"], false, "{r}");
    assert_eq!(r["content"][1]["text"], "The Game view, 320x180");
    let img = image::load_from_memory(&png(&r));
    let Ok(img) = img else {
        unreachable!("{:?}", img.err())
    };
    assert_eq!((img.width(), img.height()), (320, 180));
    let _ = std::fs::remove_dir_all(dir);
}

fn decode_base64(s: &str) -> Vec<u8> {
    let val = |c: u8| -> u32 {
        match c {
            b'A'..=b'Z' => u32::from(c - b'A'),
            b'a'..=b'z' => u32::from(c - b'a') + 26,
            b'0'..=b'9' => u32::from(c - b'0') + 52,
            b'+' => 62,
            _ => 63,
        }
    };
    let mut out = Vec::new();
    for chunk in s.as_bytes().chunks(4) {
        let pad = chunk.iter().filter(|&&c| c == b'=').count();
        let n = chunk
            .iter()
            .map(|&c| if c == b'=' { 0 } else { val(c) })
            .fold(0u32, |acc, v| (acc << 6) | v);
        let bytes = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
        out.extend_from_slice(&bytes[..3 - pad]);
    }
    out
}
