//! Where a frame's time goes on the CPU: named scopes, nested, recorded on the thread that
//! turned recording on (the editor's Profiler, while it's shown) and almost free otherwise.
//! It lives in the lowest crate so that every other one can time its work.
//!
//! ```
//! use umbara_assets::profile;
//! profile::set_recording(true);
//! {
//!     let _s = profile::scope("Physics");
//! }
//! let frame = profile::end_frame();
//! assert_eq!(frame.map(|f| f.scopes[0].name), Some("Physics"));
//! profile::set_recording(false);
//! ```

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use web_time::Instant;

/// Whether some thread records (a quick check before looking at its own).
static ANY: AtomicBool = AtomicBool::new(false);

/// One scope of a frame: its name, how deep (0: outermost), when it began after the frame
/// did and how long it took, in milliseconds.
#[derive(Clone, Debug, PartialEq)]
pub struct Scope {
    pub name: &'static str,
    pub depth: u8,
    pub start_ms: f32,
    pub ms: f32,
}

/// A recorded frame: its whole time and its scopes, in the order they began.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frame {
    pub ms: f32,
    pub scopes: Vec<Scope>,
}

impl Frame {
    /// Each name's time summed (of scopes at `depth`), in the order they first came.
    pub fn totals(&self, depth: u8) -> Vec<(&'static str, f32)> {
        let mut out: Vec<(&'static str, f32)> = Vec::new();
        for s in self.scopes.iter().filter(|s| s.depth == depth) {
            match out.iter_mut().find(|(n, _)| *n == s.name) {
                Some((_, ms)) => *ms += s.ms,
                None => out.push((s.name, s.ms)),
            }
        }
        out
    }
}

struct Recorder {
    on: bool,
    began: Instant,
    depth: u8,
    scopes: Vec<Scope>,
}

thread_local! {
    static RECORDER: RefCell<Recorder> = RefCell::new(Recorder {
        on: false,
        began: Instant::now(),
        depth: 0,
        scopes: Vec::new(),
    });
}

/// The most scopes a frame keeps (past it, they're dropped: a runaway loop can't fill memory).
const MAX_SCOPES: usize = 4096;

/// Starts or stops recording on this thread.
pub fn set_recording(on: bool) {
    RECORDER.with(|r| {
        let mut r = r.borrow_mut();
        r.on = on;
        r.depth = 0;
        r.scopes.clear();
        r.began = Instant::now();
    });
    ANY.store(on, Ordering::Relaxed);
}

/// Whether this thread records.
pub fn recording() -> bool {
    ANY.load(Ordering::Relaxed) && RECORDER.with(|r| r.borrow().on)
}

/// Times what happens until the guard it returns is dropped, as `name`.
#[must_use = "the scope ends when this is dropped"]
pub fn scope(name: &'static str) -> Guard {
    if !ANY.load(Ordering::Relaxed) {
        return Guard(None);
    }
    Guard(RECORDER.with(|r| {
        let mut r = r.borrow_mut();
        if !r.on || r.scopes.len() >= MAX_SCOPES {
            return None;
        }
        let start_ms = r.began.elapsed().as_secs_f32() * 1000.0;
        let depth = r.depth;
        r.depth = r.depth.saturating_add(1);
        r.scopes.push(Scope {
            name,
            depth,
            start_ms,
            ms: 0.0,
        });
        Some(r.scopes.len() - 1)
    }))
}

/// Ends the scope it was made for when dropped.
pub struct Guard(Option<usize>);

impl Guard {
    /// Names the scope `name` instead: for a stretch whose name is known only at its end.
    pub fn rename(&self, name: &'static str) {
        let Some(i) = self.0 else {
            return;
        };
        RECORDER.with(|r| {
            if let Some(s) = r.borrow_mut().scopes.get_mut(i) {
                s.name = name;
            }
        });
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let Some(i) = self.0 else {
            return;
        };
        RECORDER.with(|r| {
            let mut r = r.borrow_mut();
            let now = r.began.elapsed().as_secs_f32() * 1000.0;
            r.depth = r.depth.saturating_sub(1);
            if let Some(s) = r.scopes.get_mut(i) {
                s.ms = now - s.start_ms;
            }
        });
    }
}

/// Recorded frames averaged: the whole frame, each scope (indented by depth, in the order
/// they first came) and what no outermost scope covers (as `other`), one a line.
pub fn summary<'a>(frames: impl IntoIterator<Item = &'a Frame>, other: &str) -> String {
    let mut scopes: Vec<(&'static str, u8, f32)> = Vec::new();
    let (mut n, mut whole, mut known) = (0usize, 0.0f32, 0.0f32);
    for f in frames {
        n += 1;
        whole += f.ms;
        for s in &f.scopes {
            if s.depth == 0 {
                known += s.ms;
            }
            match scopes
                .iter_mut()
                .find(|(m, d, _)| *m == s.name && *d == s.depth)
            {
                Some(e) => e.2 += s.ms,
                None => scopes.push((s.name, s.depth, s.ms)),
            }
        }
    }
    let per = n.max(1) as f32;
    let mut out = format!("CPU frame {:.2} ms ({n} frames)\n", whole / per);
    for (name, depth, ms) in scopes {
        let pad = "  ".repeat(usize::from(depth) + 1);
        out += &format!("{pad}{:.2} ms  {name}\n", ms / per);
    }
    out += &format!("  {:.2} ms  {other}\n", ((whole - known) / per).max(0.0));
    out
}

/// Ends the frame recorded on this thread since the last call (`None` when not recording),
/// and starts the next.
pub fn end_frame() -> Option<Frame> {
    RECORDER.with(|r| {
        let mut r = r.borrow_mut();
        if !r.on {
            return None;
        }
        let frame = Frame {
            ms: r.began.elapsed().as_secs_f32() * 1000.0,
            scopes: std::mem::take(&mut r.scopes),
        };
        r.began = Instant::now();
        r.depth = 0;
        Some(frame)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Recording is on or off for every thread at once: one test at a time.
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn alone() -> std::sync::MutexGuard<'static, ()> {
        ONE_AT_A_TIME
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[test]
    fn scopes_are_renamed() {
        let _alone = alone();
        set_recording(true);
        {
            let s = scope("Unknown");
            s.rename("Known");
        }
        let f = end_frame();
        set_recording(false);
        let names: Vec<&str> = f.iter().flat_map(|f| &f.scopes).map(|s| s.name).collect();
        assert_eq!(names, ["Known"]);
    }

    #[test]
    fn scopes_nest_and_add_up() {
        let _alone = alone();
        assert!(end_frame().is_none(), "nothing while not recording");
        {
            let _s = scope("Ignored");
        }
        set_recording(true);
        assert!(recording());
        {
            let _a = scope("Scripts");
            {
                let _b = scope("Update");
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            let _c = scope("Update");
        }
        let Some(f) = end_frame() else {
            unreachable!("recording")
        };
        let names: Vec<(&str, u8)> = f.scopes.iter().map(|s| (s.name, s.depth)).collect();
        assert_eq!(names, [("Scripts", 0), ("Update", 1), ("Update", 1)]);
        assert!(f.scopes[0].ms >= f.scopes[1].ms && f.scopes[1].ms >= 1.5);
        assert!(f.ms >= f.scopes[0].ms);
        let totals = f.totals(1);
        assert_eq!(totals.len(), 1, "the same name summed");
        // Another thread doesn't record into this one's frame.
        std::thread::spawn(|| {
            let _s = scope("Elsewhere");
        })
        .join()
        .ok();
        assert!(end_frame().is_some_and(|f| f.scopes.is_empty()));
        set_recording(false);
        assert!(end_frame().is_none());
    }
}
