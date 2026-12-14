//! What importing produced, kept in the project's `Library/Imported/` so that opening a project
//! again doesn't import everything again, and importing in the background, on worker threads,
//! so the editor keeps answering while a large project loads.
//!
//! An imported asset's file is `<GUID>.<kind>`: a fingerprint of the source (its size and
//! modification time, and the importer's version) and the result, compressed with zstd. A
//! source whose fingerprint changed is imported again; the cache can be deleted at any time.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};

use crate::ModelData;
use crate::import;
use crate::mesh::ImageData;
use crate::pak::{decode_model, encode_model};

/// Bumped when an importer changes what it produces: what was cached before is imported again.
pub const IMPORTER_VERSION: u32 = 12;

const MAGIC: &[u8; 4] = b"UIA1";

/// The folder imported assets are kept in.
#[derive(Clone, Debug, PartialEq)]
pub struct ImportCache {
    dir: PathBuf,
}

impl ImportCache {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        ImportCache { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// A model imported with `settings`, from the cache if neither its file nor they changed
    /// since.
    pub fn model(
        &self,
        guid: &str,
        path: &Path,
        settings: &import::ModelImport,
    ) -> Result<ModelData, String> {
        let file = self.dir.join(format!("{guid}.model"));
        let print = format!("{}:{settings:?}", fingerprint(path));
        // The header: the model's print, then a line per file it was read from, with its own,
        // then a line per warning its import gave (after a tab, where a file's name would be).
        if let Some((sources, warnings, bytes)) = read_with_sources(&file, &print)
            && let Ok(mut m) = decode_model(&bytes)
        {
            m.sources = sources;
            m.warnings = warnings;
            return Ok(m);
        }
        let model = import::load_model(path)?.with_import(settings);
        if let Ok(bytes) = encode_model(&model) {
            let mut header = print;
            for s in &model.sources {
                header.push_str(&format!("\n{}\t{}", s.display(), fingerprint(s)));
            }
            for w in &model.warnings {
                header.push_str(&format!("\n\t{}", escape_line(w)));
            }
            write(&file, &header, &bytes);
        }
        Ok(model)
    }

    /// An audio clip as `settings` make it, from the cache if neither its file nor they
    /// changed since (the file itself when they keep it).
    pub fn audio(
        &self,
        guid: &str,
        path: &Path,
        settings: &crate::audio::AudioImport,
    ) -> Result<Vec<u8>, String> {
        let shown = |e: String| format!("{}: {e}", path.display());
        if settings.keeps_file() {
            return std::fs::read(path).map_err(|e| shown(e.to_string()));
        }
        let file = self.dir.join(format!("{guid}.audio"));
        let print = format!("{}:{settings:?}", fingerprint(path));
        if let Some(b) = read(&file, &print) {
            return Ok(b);
        }
        let bytes = std::fs::read(path).map_err(|e| shown(e.to_string()))?;
        let out = crate::audio::apply(&bytes, settings).map_err(shown)?;
        write(&file, &print, &out);
        Ok(out)
    }

    /// What `cook` makes of asset `guid` (at `path`) for a build, kept by `key` (what the
    /// result depends on besides the file: its settings): made again only when the file or
    /// the key changed. A texture's block compression, a model's compressed images.
    pub fn cooked(
        &self,
        guid: &str,
        path: &Path,
        key: &str,
        cook: impl FnOnce() -> Result<Vec<u8>, String>,
    ) -> Result<Vec<u8>, String> {
        let file = self.dir.join(format!("{guid}.cooked"));
        let print = format!("{}:{key}", fingerprint(path));
        if let Some(b) = read(&file, &print) {
            return Ok(b);
        }
        let out = cook()?;
        write(&file, &print, &out);
        Ok(out)
    }

    /// An image file's pixels, from the cache if its file hasn't changed since.
    pub fn image(&self, guid: &str, path: &Path) -> Result<ImageData, String> {
        let file = self.dir.join(format!("{guid}.image"));
        let print = fingerprint(path);
        if let Some(img) = read(&file, &print).and_then(|b| decode_pixels(&b)) {
            return Ok(img);
        }
        let img = import::load_image(path)?;
        write(&file, &print, &encode_pixels(&img));
        Ok(img)
    }
}

/// What tells whether a source changed: the importer's version, its size and when it was
/// last modified.
/// What says whether a file changed: its size and when it was last written.
pub fn fingerprint(path: &Path) -> String {
    let meta = std::fs::metadata(path).ok();
    let len = meta.as_ref().map_or(0, std::fs::Metadata::len);
    let modified = meta
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    format!("{IMPORTER_VERSION}:{len}:{modified}")
}

/// `text` on one line: its backslashes and line breaks escaped.
fn escape_line(text: &str) -> String {
    text.replace('\\', "\\\\").replace('\n', "\\n")
}

/// [`escape_line`] undone.
fn unescape_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some(x) => out.push(x),
            None => out.push('\\'),
        }
    }
    out
}

/// A cached model's sources, warnings and bytes.
type Cached = (Vec<PathBuf>, Vec<String>, Vec<u8>);

/// A cached model, if its own print matches and none of the files it was read from changed
/// since (or went, or came).
fn read_with_sources(file: &Path, print: &str) -> Option<Cached> {
    let bytes = std::fs::read(file).ok()?;
    let rest = bytes.strip_prefix(MAGIC.as_slice())?;
    let (len, rest) = rest.split_first_chunk::<4>()?;
    let len = u32::from_le_bytes(*len) as usize;
    let (stored, payload) = (rest.get(..len)?, rest.get(len..)?);
    let stored = std::str::from_utf8(stored).ok()?;
    let mut lines = stored.split('\n');
    if lines.next()? != print {
        return None;
    }
    let mut sources = Vec::new();
    let mut warnings = Vec::new();
    for line in lines {
        let (p, fp) = line.split_once('\t')?;
        if p.is_empty() {
            warnings.push(unescape_line(fp));
            continue;
        }
        // Without Windows' `\\?\` prefix (a command line's canonical paths gave it): as the
        // editor names the files when they change.
        let p = crate::plain_path(Path::new(p));
        if fingerprint(&p) != fp {
            return None;
        }
        sources.push(p);
    }
    Some((sources, warnings, zstd::decode_all(payload).ok()?))
}

/// An imported asset's bytes, if the file is there and its fingerprint matches.
fn read(file: &Path, print: &str) -> Option<Vec<u8>> {
    let bytes = std::fs::read(file).ok()?;
    let rest = bytes.strip_prefix(MAGIC.as_slice())?;
    let (len, rest) = rest.split_first_chunk::<4>()?;
    let len = u32::from_le_bytes(*len) as usize;
    let (stored, payload) = (rest.get(..len)?, rest.get(len..)?);
    if stored != print.as_bytes() {
        return None;
    }
    zstd::decode_all(payload).ok()
}

/// Keeps an imported asset (through a temporary file: a crash midway leaves nothing half
/// written). A cache that can't be written is only slower.
fn write(file: &Path, print: &str, bytes: &[u8]) {
    let Ok(payload) = zstd::encode_all(bytes, 1) else {
        return;
    };
    let mut out = Vec::with_capacity(payload.len() + print.len() + 8);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&(print.len() as u32).to_le_bytes());
    out.extend_from_slice(print.as_bytes());
    out.extend_from_slice(&payload);
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // Unique per thread: two workers may write the same asset.
    let tmp = file
        .with_extension(format!("tmp{:?}", std::thread::current().id()).replace(['(', ')'], ""));
    if std::fs::write(&tmp, out).is_ok() && std::fs::rename(&tmp, file).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// An image's pixels as they're cached: size, 8-bit RGBA, then half floats if it's HDR.
fn encode_pixels(img: &ImageData) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 + img.rgba.len() + img.hdr.len() * 2);
    out.extend_from_slice(&img.width.to_le_bytes());
    out.extend_from_slice(&img.height.to_le_bytes());
    out.extend_from_slice(&(img.rgba.len() as u32).to_le_bytes());
    out.extend_from_slice(&img.rgba);
    out.extend_from_slice(&(img.hdr.len() as u32).to_le_bytes());
    for v in &img.hdr {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

fn decode_pixels(b: &[u8]) -> Option<ImageData> {
    let u32_at = |at: usize| -> Option<u32> {
        b.get(at..at + 4)
            .and_then(|s| s.try_into().ok())
            .map(u32::from_le_bytes)
    };
    let (width, height, n) = (u32_at(0)?, u32_at(4)?, u32_at(8)? as usize);
    let rgba = b.get(12..12 + n)?.to_vec();
    let h = u32_at(12 + n)? as usize;
    let hdr_bytes = b.get(16 + n..16 + n + h * 2)?;
    let hdr = hdr_bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    let expected = (width as usize) * (height as usize) * 4;
    (rgba.len() == expected && (h == 0 || h == expected)).then_some(ImageData {
        width,
        height,
        rgba,
        bc: None,
        hdr,
    })
}

/// What an import is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ImportKind {
    Model,
    Image,
}

/// An import that can run on another thread: the asset's file and where to cache it.
#[derive(Clone, Debug)]
pub struct ImportJob {
    pub guid: String,
    pub path: PathBuf,
    pub kind: ImportKind,
    pub cache: Option<ImportCache>,
    /// Images: the largest side they're kept at (0: as they are).
    pub max_size: u32,
    /// Models: how they're imported.
    pub model: import::ModelImport,
}

pub(crate) enum Imported {
    Model(Result<ModelData, String>),
    Image(Result<ImageData, String>),
}

impl ImportJob {
    /// As [`ImportJob::run`], a panic in the importer (a damaged file it didn't expect)
    /// reported as the asset's error: it stayed "importing" for the session, its worker
    /// gone.
    pub(crate) fn run_caught(&self) -> Imported {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.run())).unwrap_or_else(
            |panic| {
                let why = panic
                    .downcast_ref::<&str>()
                    .map(|s| (*s).to_owned())
                    .or_else(|| panic.downcast_ref::<String>().cloned())
                    .unwrap_or_default();
                let e = format!("{}: the importer failed on it ({why})", self.path.display());
                match self.kind {
                    ImportKind::Model => Imported::Model(Err(e)),
                    ImportKind::Image => Imported::Image(Err(e)),
                }
            },
        )
    }

    pub(crate) fn run(&self) -> Imported {
        match (self.kind, &self.cache) {
            (ImportKind::Model, Some(c)) => {
                Imported::Model(c.model(&self.guid, &self.path, &self.model))
            }
            (ImportKind::Model, None) => {
                Imported::Model(import::load_model(&self.path).map(|m| m.with_import(&self.model)))
            }
            (ImportKind::Image, cache) => Imported::Image(
                match cache {
                    Some(c) => c.image(&self.guid, &self.path),
                    None => import::load_image(&self.path),
                }
                .map(|img| import::fit_size(img, self.max_size)),
            ),
        }
    }
}

type Queue = Arc<(Mutex<VecDeque<(u64, ImportJob)>>, Condvar)>;

/// Worker threads importing what's asked of them; results are picked up with
/// [`Importer::finished`].
pub(crate) struct Importer {
    queue: Queue,
    results: Receiver<(u64, String, ImportKind, Imported)>,
    /// Asked for and not finished: each import's ticket (a result whose ticket doesn't match
    /// was overtaken, by a change to the file or a cancel).
    pending: HashMap<(String, ImportKind), u64>,
    next_ticket: u64,
    /// Imports asked for since the importer was last idle, for progress.
    started: usize,
    stop: Arc<AtomicBool>,
}

impl Importer {
    pub fn new(threads: usize) -> Importer {
        let queue: Queue = Arc::new((Mutex::new(VecDeque::new()), Condvar::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, results) = channel();
        for i in 0..threads.max(1) {
            let (queue, stop, tx): (Queue, _, Sender<_>) =
                (queue.clone(), stop.clone(), tx.clone());
            let _ = std::thread::Builder::new()
                .name(format!("umbara-import-{i}"))
                .spawn(move || worker(&queue, &stop, &tx));
        }
        Importer {
            queue,
            results,
            pending: HashMap::new(),
            next_ticket: 0,
            started: 0,
            stop,
        }
    }

    /// Queues `job` unless it's already pending.
    pub fn ask(&mut self, job: ImportJob) {
        let key = (job.guid.clone(), job.kind);
        if self.pending.contains_key(&key) {
            return;
        }
        self.next_ticket += 1;
        let ticket = self.next_ticket;
        self.pending.insert(key, ticket);
        self.started += 1;
        let (lock, cv) = &*self.queue;
        if let Ok(mut q) = lock.lock() {
            q.push_back((ticket, job));
        }
        cv.notify_one();
    }

    /// What finished since last asked (overtaken imports left out).
    pub fn finished(&mut self) -> Vec<(String, Imported)> {
        let mut out = Vec::new();
        while let Ok((ticket, guid, kind, result)) = self.results.try_recv() {
            let key = (guid, kind);
            if self.pending.get(&key) == Some(&ticket) {
                self.pending.remove(&key);
                out.push((key.0, result));
            }
        }
        if self.pending.is_empty() {
            self.started = 0;
        }
        out
    }

    /// Forgets an import (its file changed): its result, when it comes, is dropped.
    pub fn forget(&mut self, guid: &str) {
        self.pending.retain(|(g, _), _| g != guid);
    }

    /// Imports finished and asked for, since the importer was last idle; `None` when idle.
    pub fn progress(&self) -> Option<(usize, usize)> {
        (!self.pending.is_empty()).then(|| (self.started - self.pending.len(), self.started))
    }

    /// Drops what hasn't started; returns the assets dropped. Imports running finish.
    pub fn cancel(&mut self) -> Vec<(String, ImportKind)> {
        let (lock, _) = &*self.queue;
        let dropped: Vec<(u64, ImportJob)> = lock
            .lock()
            .map(|mut q| q.drain(..).collect())
            .unwrap_or_default();
        dropped
            .into_iter()
            .map(|(_, job)| {
                let key = (job.guid, job.kind);
                self.pending.remove(&key);
                key
            })
            .collect()
    }
}

impl Drop for Importer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let (lock, cv) = &*self.queue;
        if let Ok(mut q) = lock.lock() {
            q.clear();
        }
        cv.notify_all();
    }
}

fn worker(queue: &Queue, stop: &AtomicBool, tx: &Sender<(u64, String, ImportKind, Imported)>) {
    let (lock, cv) = &**queue;
    loop {
        let job = {
            let Ok(mut q) = lock.lock() else {
                return;
            };
            loop {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                if let Some(job) = q.pop_front() {
                    break job;
                }
                q = match cv.wait(q) {
                    Ok(q) => q,
                    Err(_) => return,
                };
            }
        };
        let (ticket, job) = job;
        let result = job.run_caught();
        if tx.send((ticket, job.guid, job.kind, result)).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("umbara-lib-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn imports_are_kept_until_their_file_changes() -> Result<(), String> {
        let dir = temp("cache");
        let png = dir.join("a.png");
        let img = ImageData {
            width: 2,
            height: 1,
            rgba: vec![255, 0, 0, 255, 0, 0, 255, 255],
            ..Default::default()
        };
        std::fs::write(&png, crate::pak::encode_png(&img)?).map_err(|e| e.to_string())?;
        let cache = ImportCache::new(dir.join("Library"));
        assert_eq!(cache.image("g", &png)?.rgba, img.rgba);
        let cached = dir.join("Library/g.image");
        assert!(cached.is_file());
        // Read from the cache now.
        assert_eq!(cache.image("g", &png)?.rgba, img.rgba);
        // Changed: imported again.
        let blue = ImageData {
            width: 1,
            height: 1,
            rgba: vec![0, 0, 255, 255],
            ..Default::default()
        };
        std::fs::write(&png, crate::pak::encode_png(&blue)?).map_err(|e| e.to_string())?;
        assert_eq!(cache.image("g", &png)?.rgba, blue.rgba);
        // A damaged cache file is ignored.
        std::fs::write(&cached, b"UIA1garbage").map_err(|e| e.to_string())?;
        assert_eq!(cache.image("g", &png)?.rgba, blue.rgba);
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn pixels_round_trip_hdr_included() {
        let img = ImageData::from_hdr(1, 1, &[1.0, 2.0, 3.0, 1.0]);
        assert_eq!(decode_pixels(&encode_pixels(&img)), Some(img));
        assert_eq!(decode_pixels(&[1, 2, 3]), None);
    }

    #[test]
    fn background_imports_finish_and_can_be_cancelled() -> Result<(), String> {
        let dir = temp("bg");
        let png = dir.join("a.png");
        let img = ImageData {
            width: 1,
            height: 1,
            rgba: vec![1, 2, 3, 255],
            ..Default::default()
        };
        std::fs::write(&png, crate::pak::encode_png(&img)?).map_err(|e| e.to_string())?;
        let mut imp = Importer::new(2);
        let job = |guid: &str| ImportJob {
            guid: guid.to_owned(),
            path: png.clone(),
            kind: ImportKind::Image,
            cache: None,
            max_size: 0,
            model: Default::default(),
        };
        imp.ask(job("a"));
        imp.ask(job("a"));
        imp.ask(job("b"));
        assert_eq!(imp.progress(), Some((0, 2)), "asked once each");
        let mut got = Vec::new();
        let start = web_time::Instant::now();
        while got.len() < 2 && start.elapsed().as_secs() < 10 {
            got.extend(imp.finished());
            std::thread::yield_now();
        }
        got.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(got.len(), 2);
        assert!(matches!(&got[0].1, Imported::Image(Ok(i)) if i.rgba == img.rgba));
        assert_eq!(imp.progress(), None);
        // Forgotten: its result is dropped.
        imp.ask(job("c"));
        imp.forget("c");
        assert_eq!(imp.progress(), None);
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }
}
