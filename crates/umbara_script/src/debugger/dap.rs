//! The Debug Adapter Protocol over TCP: what Visual Studio Code speaks to a debugger. One
//! client at a time; the game's scripts are its one thread.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use super::{Breakpoint, Debugger, Event, Resume, StopReason};

/// The scripts' one thread, as the client knows it.
const THREAD: i64 = 1;

/// Listens for a client on `port` of this computer (0: any free port): the port it listens
/// on. Each client debugs until it disconnects; then the next.
pub fn serve(debugger: Debugger, port: u16) -> std::io::Result<u16> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    let port = listener.local_addr()?.port();
    std::thread::Builder::new()
        .name("luau-debugger".into())
        .spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else {
                    continue;
                };
                client(&debugger, stream);
            }
        })?;
    Ok(port)
}

struct Out {
    stream: Mutex<TcpStream>,
    seq: AtomicI64,
}

impl Out {
    fn send(&self, mut message: Value) {
        message["seq"] = json!(self.seq.fetch_add(1, Ordering::Relaxed));
        let body = message.to_string();
        let mut s = self.stream.lock().unwrap_or_else(|e| e.into_inner());
        let _ = write!(s, "Content-Length: {}\r\n\r\n{body}", body.len());
        let _ = s.flush();
    }

    fn event(&self, event: &str, body: Value) {
        self.send(json!({ "type": "event", "event": event, "body": body }));
    }

    fn respond(&self, request: &Value, result: Result<Value, String>) {
        let mut r = json!({
            "type": "response",
            "request_seq": request["seq"],
            "command": request["command"],
            "success": result.is_ok(),
        });
        match result {
            Ok(body) => r["body"] = body,
            Err(message) => r["message"] = json!(message),
        }
        self.send(r);
    }
}

/// A message's body, after its `Content-Length` header.
fn read_message(reader: &mut impl BufRead) -> Option<Value> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim();
        if line.is_empty() {
            break;
        }
        if let Some(n) = line.strip_prefix("Content-Length:") {
            length = n.trim().parse::<usize>().ok();
        }
    }
    let mut body = vec![0; length?];
    reader.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

fn client(debugger: &Debugger, stream: TcpStream) {
    let Ok(write) = stream.try_clone() else {
        return;
    };
    let out = Arc::new(Out {
        stream: Mutex::new(write),
        seq: AtomicI64::new(1),
    });
    let events = debugger.connect();
    let pump = out.clone();
    std::thread::spawn(move || {
        for e in events {
            match e {
                Event::Stopped { reason, text } => pump.event(
                    "stopped",
                    json!({
                        "reason": match reason {
                            StopReason::Breakpoint => "breakpoint",
                            StopReason::Step => "step",
                            StopReason::Pause => "pause",
                            StopReason::Error => "exception",
                        },
                        "description": if text.is_empty() { Value::Null } else { json!("Script error") },
                        "text": text,
                        "threadId": THREAD,
                        "allThreadsStopped": true,
                    }),
                ),
                Event::Continued => pump.event(
                    "continued",
                    json!({ "threadId": THREAD, "allThreadsContinued": true }),
                ),
                Event::Output(line) => pump.event(
                    "output",
                    json!({ "category": "console", "output": format!("{line}\n") }),
                ),
            }
        }
    });
    let mut reader = BufReader::new(stream);
    while let Some(request) = read_message(&mut reader) {
        if request["type"] != "request" {
            continue;
        }
        let command = request["command"].as_str().unwrap_or_default().to_owned();
        let args = &request["arguments"];
        let result = answer(debugger, &command, args);
        out.respond(&request, result);
        match command.as_str() {
            "initialize" => out.event("initialized", json!({})),
            "disconnect" => break,
            _ => {}
        }
    }
    debugger.detach();
}

fn answer(d: &Debugger, command: &str, args: &Value) -> Result<Value, String> {
    let int = |v: &Value| v.as_i64().unwrap_or(0);
    match command {
        "initialize" => Ok(json!({
            "supportsConfigurationDoneRequest": true,
            "supportsConditionalBreakpoints": true,
            "supportsLogPoints": true,
            "supportsEvaluateForHovers": true,
            "supportsSetVariable": true,
            "exceptionBreakpointFilters": [{
                "filter": "errors",
                "label": "Script errors",
                "description": "Stop where a script's error nothing catches is raised.",
                "default": true,
            }],
        })),
        "attach" | "launch" | "configurationDone" => Ok(json!({})),
        "setBreakpoints" => {
            let path = args["source"]["path"]
                .as_str()
                .or_else(|| args["source"]["name"].as_str())
                .unwrap_or_default();
            let wanted: Vec<Breakpoint> = args["breakpoints"]
                .as_array()
                .map(|list| {
                    list.iter()
                        .map(|b| Breakpoint {
                            line: int(&b["line"]).max(1) as u32,
                            condition: b["condition"].as_str().map(str::to_owned),
                            log: b["logMessage"].as_str().map(str::to_owned),
                        })
                        .collect()
                })
                .unwrap_or_default();
            let lines = d.set_breakpoints(path, wanted);
            Ok(json!({
                "breakpoints": lines
                    .iter()
                    .map(|l| json!({ "verified": true, "line": l }))
                    .collect::<Vec<_>>(),
            }))
        }
        "setExceptionBreakpoints" => {
            let on = args["filters"]
                .as_array()
                .is_some_and(|f| f.iter().any(|x| x == "errors"));
            d.set_break_on_errors(on);
            Ok(json!({}))
        }
        "threads" => Ok(json!({ "threads": [{ "id": THREAD, "name": "Scripts" }] })),
        "stackTrace" => {
            let frames = d.stack();
            Ok(json!({
                "stackFrames": frames
                    .iter()
                    .map(|f| {
                        let mut frame = json!({
                            "id": f.id,
                            "name": f.name,
                            "line": f.line,
                            "column": 1,
                        });
                        match &f.chunk {
                            Some(chunk) => {
                                frame["source"] = json!({
                                    "name": chunk.rsplit('/').next().unwrap_or(chunk),
                                    "path": d.script_path(chunk),
                                });
                            }
                            None => frame["presentationHint"] = json!("subtle"),
                        }
                        frame
                    })
                    .collect::<Vec<_>>(),
                "totalFrames": frames.len(),
            }))
        }
        "scopes" => {
            let scopes = d.scopes(int(&args["frameId"]).max(0) as usize);
            Ok(json!({
                "scopes": scopes
                    .iter()
                    .map(|s| json!({
                        "name": s.name,
                        "variablesReference": s.reference,
                        "expensive": false,
                    }))
                    .collect::<Vec<_>>(),
            }))
        }
        "variables" => {
            let vars = d.variables(int(&args["variablesReference"]).max(0) as u32);
            Ok(json!({
                "variables": vars
                    .iter()
                    .map(|v| json!({
                        "name": v.name,
                        "value": v.value,
                        "type": v.kind,
                        "variablesReference": v.reference,
                    }))
                    .collect::<Vec<_>>(),
            }))
        }
        "evaluate" => {
            let expr = args["expression"].as_str().unwrap_or_default();
            let frame = args["frameId"].as_i64().map(|f| f.max(0) as usize);
            d.evaluate(expr, frame).map(|v| {
                json!({
                    "result": v.value,
                    "type": v.kind,
                    "variablesReference": v.reference,
                })
            })
        }
        "setVariable" => {
            let r = int(&args["variablesReference"]).max(0) as u32;
            let name = args["name"].as_str().unwrap_or_default();
            let value = args["value"].as_str().unwrap_or_default();
            d.set_variable(r, name, value).map(|v| {
                json!({
                    "value": v.value,
                    "type": v.kind,
                    "variablesReference": v.reference,
                })
            })
        }
        "continue" => {
            d.resume(Resume::Continue);
            Ok(json!({ "allThreadsContinued": true }))
        }
        "next" => resume(d, Resume::StepOver),
        "stepIn" => resume(d, Resume::StepIn),
        "stepOut" => resume(d, Resume::StepOut),
        "pause" => {
            d.pause();
            Ok(json!({}))
        }
        "disconnect" | "terminate" => Ok(json!({})),
        other => Err(format!("{other} isn't supported")),
    }
}

fn resume(d: &Debugger, how: Resume) -> Result<Value, String> {
    if d.resume(how) {
        Ok(json!({}))
    } else {
        Err("the game isn't stopped".into())
    }
}
