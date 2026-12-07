//! The debugger driven as a client drives it: from another thread, while the game's thread
//! runs the scripts (and waits in them, stopped).

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::{Value, json};
use umbara_scene::Scene;
use umbara_scene::components::{ScriptRef, ScriptSlot, Scripts};

use super::*;
use crate::{Input, Runtime, ScriptCode};

fn temp(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("umbara-debugger-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// A scene with one entity running `code` (its script `Probe.luau`), and its runtime run
/// with `d`.
fn probe(tag: &str, code: &str, d: &Debugger) -> (Scene, Runtime, PathBuf) {
    let dir = temp(tag);
    let _ = std::fs::write(dir.join("Probe.luau"), code);
    let mut scene = Scene::new("t");
    let e = scene.spawn("Box", None);
    scene.insert(
        e,
        Scripts {
            slots: vec![ScriptSlot::new(ScriptRef::new("Probe"))],
        },
    );
    let at = dir.clone();
    let source = move |guid: &str| ScriptCode::read(&at.join(format!("{guid}.luau")), &at);
    let rt = Runtime::new_debugged(&scene, &source, d);
    let Ok(rt) = rt else {
        unreachable!("{:?}", rt.err());
    };
    (scene, rt, dir)
}

fn frames(scene: &mut Scene, rt: &mut Runtime, n: usize) {
    for _ in 0..n {
        rt.update(scene, 1.0 / 60.0, &Input::default());
    }
}

/// The next stop (or none in a few seconds).
fn stopped(events: &Receiver<Event>) -> Option<(StopReason, String)> {
    loop {
        match events.recv_timeout(Duration::from_secs(5)).ok()? {
            Event::Stopped { reason, text } => return Some((reason, text)),
            _ => continue,
        }
    }
}

/// A client on its own thread; when it's done (or fails), it lets the game go.
fn client<T: Send + 'static>(
    d: &Debugger,
    f: impl FnOnce(&Debugger) -> T + Send + 'static,
) -> JoinHandle<T> {
    let d = d.clone();
    std::thread::spawn(move || {
        struct Gone(Debugger);
        impl Drop for Gone {
            fn drop(&mut self) {
                self.0.detach();
            }
        }
        let gone = Gone(d.clone());
        let out = f(&d);
        drop(gone);
        out
    })
}

fn joined<T>(h: JoinHandle<T>) -> T {
    let Ok(v) = h.join() else {
        unreachable!("the client failed")
    };
    v
}

fn var<'a>(vars: &'a [Variable], name: &str) -> Option<&'a Variable> {
    vars.iter().find(|v| v.name == name)
}

const COUNTER: &str = r#"local Probe = {}
local count = 0
function Probe:update(dt: number)
    local speed = 4
    count += 1
    local pos = vector.create(1, 2, 3)
    self.hits = count
end
return Probe
"#;

/// A breakpoint stops the script on its line, before it runs: its call stack, its locals and
/// upvalues, expressions in its reach, a local changed as the game goes on; the next frame
/// stops there again.
#[test]
fn a_breakpoint_stops_on_its_line_with_the_locals_in_reach() {
    let d = Debugger::new();
    let events = d.connect();
    let lines = d.set_breakpoints(
        "Probe.luau",
        vec![Breakpoint {
            line: 7,
            ..Default::default()
        }],
    );
    assert_eq!(lines, vec![7]);
    let (mut scene, mut rt, _) = probe("break", COUNTER, &d);
    let c = client(&d, move |d| {
        let mut seen = Vec::new();
        let Some((reason, _)) = stopped(&events) else {
            return seen;
        };
        seen.push(format!("{reason:?}"));
        let stack = d.stack();
        seen.push(format!(
            "{} {:?} {}",
            stack[0].name, stack[0].chunk, stack[0].line
        ));
        let scopes = d.scopes(0);
        seen.push(
            scopes
                .iter()
                .map(|s| s.name.clone())
                .collect::<Vec<_>>()
                .join(","),
        );
        let locals = d.variables(scopes[0].reference);
        for name in ["dt", "speed", "pos"] {
            if let Some(v) = var(&locals, name) {
                seen.push(format!("{name}={} {}", v.value, v.kind));
            }
        }
        let this = var(&locals, "self").map_or(0, |v| v.reference);
        seen.push(format!("self listed: {}", this > 0));
        if let Some(up) = scopes.get(1) {
            let ups = d.variables(up.reference);
            seen.push(format!("count={:?}", var(&ups, "count").map(|v| &v.value)));
        }
        seen.push(format!(
            "{:?}",
            d.evaluate("speed * 2 + count", None).map(|v| v.value)
        ));
        seen.push(format!("{:?}", d.evaluate("nope +", None).is_err()));
        // Changed: the script goes on with it.
        seen.push(format!(
            "{:?}",
            d.set_variable(scopes[0].reference, "speed", "10")
                .map(|v| v.value)
        ));
        seen.push(format!("{:?}", d.evaluate("speed", None).map(|v| v.value)));
        d.resume(Resume::Continue);
        // The next frame: the field set, the upvalue counted on.
        if stopped(&events).is_some() {
            seen.push(format!(
                "{:?}",
                d.evaluate("self.hits", None).map(|v| v.value)
            ));
            seen.push(format!("{:?}", d.evaluate("count", None).map(|v| v.value)));
            let locals = d.variables(d.scopes(0)[0].reference);
            let this = var(&locals, "self").map_or(0, |v| v.reference);
            let fields = d.variables(this);
            seen.push(format!("hits={:?}", var(&fields, "hits").map(|v| &v.value)));
        }
        d.set_breakpoints("Probe.luau", Vec::new());
        d.resume(Resume::Continue);
        seen
    });
    frames(&mut scene, &mut rt, 4);
    let seen = joined(c);
    assert_eq!(
        seen,
        [
            "Breakpoint",
            "update Some(\"Probe.luau\") 7",
            "Locals,Upvalues",
            "dt=0.01666666753590107 number",
            "speed=4 number",
            "pos=1, 2, 3 vector",
            "self listed: true",
            "count=Some(\"1\")",
            "Ok(\"9\")",
            "true",
            "Ok(\"10\")",
            "Ok(\"10\")",
            "Ok(\"1\")",
            "Ok(\"2\")",
            "hits=Some(\"1\")",
        ],
        "{seen:#?}"
    );
    assert!(
        rt.take_logs()
            .iter()
            .all(|l| l.level != crate::Level::Error)
    );
}

const STEPS: &str = r#"local Probe = {}
local function add(a: number, b: number): number
    local s = a + b
    return s
end
function Probe:update(dt: number)
    local x = 1
    local y = add(x, 2)
    local z = y * 2
    self.z = z
end
return Probe
"#;

/// Stepping from a breakpoint: into a function it calls, out of it, over it, line by line.
#[test]
fn steps_go_into_over_and_out_of_functions() {
    let d = Debugger::new();
    let events = d.connect();
    d.set_breakpoints(
        "Probe.luau",
        vec![Breakpoint {
            line: 8,
            ..Default::default()
        }],
    );
    let (mut scene, mut rt, _) = probe("steps", STEPS, &d);
    let c = client(&d, move |d| {
        let mut lines = Vec::new();
        let mut at = |events: &Receiver<Event>, d: &Debugger| {
            if let Some((reason, _)) = stopped(events) {
                let top = d.stack().first().map_or(0, |f| f.line);
                lines.push(format!("{reason:?} {top}"));
            }
        };
        at(&events, d);
        d.set_breakpoints("Probe.luau", Vec::new());
        d.resume(Resume::StepIn);
        at(&events, d);
        d.resume(Resume::StepOver);
        at(&events, d);
        d.resume(Resume::StepOut);
        at(&events, d);
        d.resume(Resume::StepOver);
        at(&events, d);
        d.resume(Resume::StepOver);
        at(&events, d);
        // From the next frame's call: over it, without going in.
        d.set_breakpoints(
            "Probe.luau",
            vec![Breakpoint {
                line: 8,
                ..Default::default()
            }],
        );
        d.resume(Resume::Continue);
        at(&events, d);
        d.set_breakpoints("Probe.luau", Vec::new());
        d.resume(Resume::StepOver);
        at(&events, d);
        d.resume(Resume::Continue);
        lines
    });
    frames(&mut scene, &mut rt, 4);
    let lines = joined(c);
    assert_eq!(
        lines,
        [
            "Breakpoint 8",
            "Step 3",
            "Step 4",
            // Out: past the line that called it (the call's result went straight to `y`).
            "Step 9",
            "Step 10",
            "Step 11",
            "Breakpoint 8",
            "Step 9",
        ],
        "{lines:#?}"
    );
}

/// A condition stops only when it's true; a logpoint writes its message without stopping.
#[test]
fn conditions_and_logpoints() {
    let d = Debugger::new();
    let events = d.connect();
    d.set_breakpoints(
        "Probe.luau",
        vec![
            Breakpoint {
                line: 5,
                log: Some("frame {count + 1} at {speed}".into()),
                ..Default::default()
            },
            Breakpoint {
                line: 7,
                condition: Some("count == 3".into()),
                ..Default::default()
            },
        ],
    );
    let (mut scene, mut rt, _) = probe("conditions", COUNTER, &d);
    let c = client(&d, move |d| {
        let mut seen = Vec::new();
        loop {
            match events.recv_timeout(Duration::from_secs(5)) {
                Ok(Event::Output(line)) => seen.push(line),
                Ok(Event::Stopped { .. }) => {
                    seen.push(format!(
                        "stopped {:?}",
                        d.evaluate("count", None).map(|v| v.value)
                    ));
                    d.set_breakpoints("Probe.luau", Vec::new());
                    d.resume(Resume::Continue);
                }
                Ok(Event::Continued) => {}
                Err(_) => break,
            }
            if seen.len() >= 4 {
                break;
            }
        }
        seen
    });
    frames(&mut scene, &mut rt, 5);
    let seen = joined(c);
    assert_eq!(
        seen,
        [
            "frame 1 at 4",
            "frame 2 at 4",
            "frame 3 at 4",
            "stopped Ok(\"3\")"
        ]
    );
}

/// A script's error nothing catches stops the game where it's raised (its message told);
/// one the script catches itself doesn't; nor any with the option off.
#[test]
fn an_uncaught_error_stops_where_it_was_raised() {
    let code = r#"local Probe = {}
function Probe:update(dt: number)
    local ok = pcall(function() error("caught") end)
    local broken = nil
    local n = broken.field
end
return Probe
"#;
    let d = Debugger::new();
    let events = d.connect();
    let (mut scene, mut rt, _) = probe("errors", code, &d);
    let c = client(&d, move |d| {
        let Some((reason, text)) = stopped(&events) else {
            return (String::new(), 0, String::new(), false);
        };
        let line = d
            .stack()
            .iter()
            .find(|f| f.chunk.is_some())
            .map_or(0, |f| f.line);
        let ok = d.evaluate("ok", None).map(|v| v.value).unwrap_or_default();
        d.set_break_on_errors(false);
        d.resume(Resume::Continue);
        // Off: the next frame's error doesn't stop.
        let again = stopped(&events).is_some();
        (
            format!("{reason:?} {}", text.contains("field")),
            line,
            ok,
            again,
        )
    });
    frames(&mut scene, &mut rt, 2);
    let (stop, line, ok, again) = joined(c);
    assert_eq!(stop, "Error true");
    assert_eq!(line, 5);
    assert_eq!(ok, "false");
    assert!(!again);
    // Reported as any error is, too.
    assert!(
        rt.take_logs()
            .iter()
            .any(|l| l.level == crate::Level::Error)
    );
}

/// Paused while running: it stops at the next line a script runs.
#[test]
fn a_pause_stops_at_the_next_line() {
    let d = Debugger::new();
    let events = d.connect();
    let (mut scene, mut rt, _) = probe("pause", COUNTER, &d);
    frames(&mut scene, &mut rt, 2);
    d.pause();
    let c = client(&d, move |d| {
        let stop = stopped(&events).map(|(r, _)| r);
        let line = d.stack().first().map_or(0, |f| f.line);
        let count = d.evaluate("count", None).map(|v| v.value);
        d.resume(Resume::Continue);
        (stop, line, count)
    });
    frames(&mut scene, &mut rt, 2);
    let (stop, line, count) = joined(c);
    assert_eq!(stop, Some(StopReason::Pause));
    assert_eq!(line, 4, "the update's first line");
    assert_eq!(count, Ok("2".into()));
}

/// A module the script requires, its function called twice a frame: a breakpoint in it
/// stops at each call (each instruction of its line has it: once per call); a logpoint on a
/// line of several instructions writes once each time it runs; a step out of the module goes
/// back to the script.
#[test]
fn a_required_module_stops_at_each_call() {
    struct Source(PathBuf);
    impl crate::ScriptSource for Source {
        fn script(&self, guid: &str) -> Result<ScriptCode, String> {
            ScriptCode::read(&self.0.join(format!("{guid}.luau")), &self.0)
        }
        fn modules(&self) -> Vec<ScriptCode> {
            ScriptCode::read(&self.0.join("Lib/Maths.luau"), &self.0)
                .into_iter()
                .collect()
        }
    }
    let dir = temp("module");
    let _ = std::fs::create_dir_all(dir.join("Lib"));
    let _ = std::fs::write(
        dir.join("Lib/Maths.luau"),
        "local Maths = {}
function Maths.twice(v: number): number
    local r = v * 2 + 0
    return r
end
return Maths
",
    );
    let _ = std::fs::write(
        dir.join("Probe.luau"),
        "local Maths = require(\"./Lib/Maths\")
local Probe = {}
function Probe:update(dt: number)
    local a = Maths.twice(1)
    local b = Maths.twice(a) + Maths.twice(3)
    self.sum = a + b
end
return Probe
",
    );
    let mut scene = Scene::new("t");
    let e = scene.spawn("Box", None);
    scene.insert(
        e,
        Scripts {
            slots: vec![ScriptSlot::new(ScriptRef::new("Probe"))],
        },
    );
    let d = Debugger::new();
    let events = d.connect();
    d.set_breakpoints(
        &dir.join("Lib").join("Maths.luau").to_string_lossy(),
        vec![Breakpoint {
            line: 3,
            ..Default::default()
        }],
    );
    d.set_breakpoints(
        "Probe.luau",
        vec![Breakpoint {
            line: 5,
            log: Some("a is {a}".into()),
            ..Default::default()
        }],
    );
    let rt = Runtime::new_debugged(&scene, &Source(dir.clone()), &d);
    let Ok(mut rt) = rt else {
        unreachable!("{:?}", rt.err());
    };
    let c = client(&d, move |d| {
        let mut seen = Vec::new();
        let mut logs = Vec::new();
        let next = |seen: &mut Vec<String>, logs: &mut Vec<String>| loop {
            match events.recv_timeout(Duration::from_secs(5)) {
                Ok(Event::Stopped { reason, .. }) => {
                    let st = d.stack();
                    let top = st.first().cloned();
                    let v = d.evaluate("v", None).map(|v| v.value).unwrap_or_default();
                    seen.push(format!(
                        "{reason:?} {} {} v={v}",
                        top.as_ref()
                            .and_then(|f| f.chunk.clone())
                            .unwrap_or_default(),
                        top.map_or(0, |f| f.line),
                    ));
                    return;
                }
                Ok(Event::Output(o)) => logs.push(o),
                Ok(Event::Continued) => {}
                Err(_) => return,
            }
        };
        // A frame: three calls.
        for _ in 0..3 {
            next(&mut seen, &mut logs);
            d.resume(Resume::Continue);
        }
        // The next frame's first: out of it, back in the script.
        next(&mut seen, &mut logs);
        d.resume(Resume::StepOut);
        next(&mut seen, &mut logs);
        d.set_breakpoints(&dir.join("Lib/Maths.luau").to_string_lossy(), Vec::new());
        d.resume(Resume::Continue);
        (seen, logs)
    });
    frames(&mut scene, &mut rt, 3);
    let (seen, logs) = joined(c);
    assert_eq!(
        seen,
        [
            "Breakpoint Lib/Maths.luau 3 v=1",
            "Breakpoint Lib/Maths.luau 3 v=2",
            "Breakpoint Lib/Maths.luau 3 v=3",
            "Breakpoint Lib/Maths.luau 3 v=1",
            "Step Probe.luau 5 v=nil",
        ],
        "{seen:#?}"
    );
    // Once a frame (the second's as the step stopped there), though its line is many
    // instructions, a call between them.
    assert_eq!(logs, ["a is 2", "a is 2"]);
    assert!(
        rt.take_logs()
            .iter()
            .all(|l| l.level != crate::Level::Error)
    );
}

/// Without a client nothing stops, its breakpoints set or not; with one gone, they go.
#[test]
fn nothing_stops_without_a_client() {
    let d = Debugger::new();
    d.set_breakpoints(
        "Probe.luau",
        vec![Breakpoint {
            line: 7,
            ..Default::default()
        }],
    );
    let (mut scene, mut rt, _) = probe("alone", COUNTER, &d);
    frames(&mut scene, &mut rt, 3);
    assert!(!d.is_paused());
    let events = d.connect();
    d.set_breakpoints(
        "Probe.luau",
        vec![Breakpoint {
            line: 7,
            ..Default::default()
        }],
    );
    d.detach();
    frames(&mut scene, &mut rt, 3);
    assert!(
        events
            .try_iter()
            .all(|e| !matches!(e, Event::Stopped { .. }))
    );
}

// ---- The Debug Adapter Protocol ----

fn send(s: &mut TcpStream, seq: i64, command: &str, arguments: Value) {
    let body = json!({ "seq": seq, "type": "request", "command": command, "arguments": arguments })
        .to_string();
    let _ = write!(s, "Content-Length: {}\r\n\r\n{body}", body.len());
}

fn receive(r: &mut impl BufRead) -> Option<Value> {
    let mut length = 0;
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim();
        if line.is_empty() {
            break;
        }
        if let Some(n) = line.strip_prefix("Content-Length:") {
            length = n.trim().parse().ok()?;
        }
    }
    let mut body = vec![0; length];
    r.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

/// The answer to request `seq`, or the event named, whichever's wanted (others skipped).
fn wait_for(r: &mut impl BufRead, want: impl Fn(&Value) -> bool) -> Option<Value> {
    loop {
        let m = receive(r)?;
        if want(&m) {
            return Some(m);
        }
    }
}

/// Visual Studio Code's session, over TCP: initialized, breakpoints in a file of the project
/// (its full path), stopped there, its stack, scopes and variables, an expression, then on.
#[test]
fn a_client_debugs_over_the_debug_adapter_protocol() {
    let d = Debugger::new();
    let Ok(port) = serve(d.clone(), 0) else {
        return;
    };
    let (mut scene, mut rt, dir) = probe("dap", COUNTER, &d);
    d.set_root(Some(dir.clone()));
    let file = dir.join("Probe.luau");
    let path = file.to_string_lossy().into_owned();
    let c = std::thread::spawn(move || -> Vec<String> {
        let mut seen = Vec::new();
        let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)) else {
            return seen;
        };
        let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
        let Ok(read) = s.try_clone() else {
            return seen;
        };
        let mut r = BufReader::new(read);
        let response =
            |seq: i64| move |m: &Value| m["type"] == "response" && m["request_seq"] == seq;
        send(&mut s, 1, "initialize", json!({ "adapterID": "umbara" }));
        let init = wait_for(&mut r, response(1));
        seen.push(format!(
            "{}",
            init.is_some_and(|m| m["body"]["supportsConditionalBreakpoints"] == true)
        ));
        send(&mut s, 2, "attach", json!({}));
        send(
            &mut s,
            3,
            "setBreakpoints",
            json!({ "source": { "path": path }, "breakpoints": [{ "line": 7 }] }),
        );
        let set = wait_for(&mut r, response(3));
        seen.push(format!(
            "{}",
            set.map_or(Value::Null, |m| m["body"]["breakpoints"][0]["verified"]
                .clone())
        ));
        send(&mut s, 4, "configurationDone", json!({}));
        let stop = wait_for(&mut r, |m| m["event"] == "stopped");
        seen.push(format!(
            "{}",
            stop.map_or(Value::Null, |m| m["body"]["reason"].clone())
        ));
        send(&mut s, 5, "stackTrace", json!({ "threadId": 1 }));
        let st = wait_for(&mut r, response(5)).unwrap_or_default();
        let top = &st["body"]["stackFrames"][0];
        seen.push(format!("{} {}", top["name"], top["line"]));
        let same = top["source"]["path"]
            .as_str()
            .is_some_and(|p| Path::new(p) == file);
        seen.push(format!("file {same}"));
        send(&mut s, 6, "scopes", json!({ "frameId": top["id"] }));
        let sc = wait_for(&mut r, response(6)).unwrap_or_default();
        let locals = sc["body"]["scopes"][0]["variablesReference"].clone();
        send(
            &mut s,
            7,
            "variables",
            json!({ "variablesReference": locals }),
        );
        let vars = wait_for(&mut r, response(7)).unwrap_or_default();
        let speed = vars["body"]["variables"]
            .as_array()
            .and_then(|v| v.iter().find(|x| x["name"] == "speed").cloned())
            .unwrap_or_default();
        seen.push(format!("speed {}", speed["value"]));
        send(
            &mut s,
            8,
            "evaluate",
            json!({ "expression": "speed + 1", "frameId": top["id"] }),
        );
        let ev = wait_for(&mut r, response(8)).unwrap_or_default();
        seen.push(format!("{}", ev["body"]["result"]));
        send(
            &mut s,
            9,
            "setBreakpoints",
            json!({ "source": { "path": file }, "breakpoints": [] }),
        );
        send(&mut s, 10, "continue", json!({ "threadId": 1 }));
        let cont = wait_for(&mut r, |m| m["event"] == "continued");
        seen.push(format!("continued {}", cont.is_some()));
        send(&mut s, 11, "disconnect", json!({}));
        let _ = wait_for(&mut r, response(11));
        seen
    });
    // The client attaches, then the game runs.
    for _ in 0..200 {
        if d.is_attached() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    // Frames until it's done: its breakpoints arrive while the game runs.
    for _ in 0..500 {
        if c.is_finished() {
            break;
        }
        frames(&mut scene, &mut rt, 1);
        std::thread::sleep(Duration::from_millis(5));
    }
    let Ok(seen) = c.join() else { unreachable!() };
    assert_eq!(
        seen,
        [
            "true",
            "true",
            "\"breakpoint\"",
            "\"update\" 7",
            "file true",
            "speed \"4\"",
            "\"5\"",
            "continued true",
        ],
        "{seen:#?}"
    );
}
