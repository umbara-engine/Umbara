//! Watching a project's assets from a thread of its own.
//!
//! The editor reads `Assets/` again (`AssetDb::refresh`) when files change outside it. Doing
//! that every couple of seconds on the editor's own thread cost a frame (40 ms in a project of
//! some 800 files: every file's times looked at, every `.meta` read): the game in Play stuttered
//! each time. Here a thread walks the folder now and then and compares every file's name, size
//! and time with the last walk; the editor reads `Assets/` again only when this says something
//! changed.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// A thread watching a folder: whether anything in it changed since it was last asked.
pub struct AssetWatch {
    changed: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl AssetWatch {
    /// Watches `root`, walking it every `every`.
    pub fn start(root: PathBuf, every: Duration) -> AssetWatch {
        let changed = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (changed, stop) = (changed.clone(), stop.clone());
            std::thread::Builder::new()
                .name("asset watch".into())
                .spawn(move || {
                    let mut last = fingerprint(&root);
                    while !stop.load(Ordering::Acquire) {
                        // Waits in short naps, so a stop isn't kept waiting.
                        let start = Instant::now();
                        while start.elapsed() < every && !stop.load(Ordering::Acquire) {
                            std::thread::sleep(Duration::from_millis(50).min(every));
                        }
                        if stop.load(Ordering::Acquire) {
                            break;
                        }
                        let now = fingerprint(&root);
                        if now != last {
                            last = now;
                            changed.store(true, Ordering::Release);
                        }
                    }
                })
                .ok()
        };
        AssetWatch {
            changed,
            stop,
            thread,
        }
    }

    /// Whether anything changed since this was last asked (asking clears it).
    pub fn take_changed(&self) -> bool {
        self.changed.swap(false, Ordering::AcqRel)
    }
}

impl Drop for AssetWatch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Every file under `root` (`.meta`s too, not hidden ones): its path, size and time, as one
/// number.
fn fingerprint(root: &Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut files = Vec::new();
    walk(root, &mut files);
    files.sort();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for f in files {
        f.hash(&mut h);
    }
    h.finish()
}

fn walk(dir: &Path, out: &mut Vec<(PathBuf, u64, u128)>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            walk(&entry.path(), out);
        } else {
            let time = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos());
            out.push((entry.path(), meta.len(), time));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file added, changed or removed is noticed (once); nothing changing, nothing.
    #[test]
    fn changes_in_the_folder_are_noticed() {
        let dir = std::env::temp_dir().join(format!("umbara-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(dir.join("Sub"));
        let _ = std::fs::write(dir.join("a.txt"), "a");
        let watch = AssetWatch::start(dir.clone(), Duration::from_millis(20));
        let waits = |watch: &AssetWatch| {
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(5) {
                if watch.take_changed() {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            false
        };
        std::thread::sleep(Duration::from_millis(100));
        assert!(!watch.take_changed(), "nothing changed yet");
        let _ = std::fs::write(dir.join("Sub/b.txt"), "b");
        assert!(waits(&watch), "a file added");
        assert!(!watch.take_changed(), "asked once");
        let _ = std::fs::write(dir.join("a.txt"), "a longer");
        assert!(waits(&watch), "a file changed");
        let _ = std::fs::remove_file(dir.join("Sub/b.txt"));
        assert!(waits(&watch), "a file removed");
        drop(watch);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
