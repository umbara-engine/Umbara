//! Packages (`.umbarapkg`): assets carried from one project to another, with a name, an
//! author, a description, a version and an icon.
//!
//! A package is a zip archive:
//!
//! ```text
//! package.toml          what it is (name, author, version…), the files it holds and,
//!                       made from a whole game, the project's settings
//! icon.png              its icon (optional)
//! Assets/…              the files, as they were under the project's Assets folder,
//! Assets/….meta         each with its .meta: GUIDs travel, so references keep working
//! ```
//!
//! A project notes the packages imported into it under `Packages/` (beside `Assets/`): a
//! folder for each, with its `package.toml` (and the files it put where) and its icon.

use std::collections::{BTreeSet, HashSet};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

/// A package file's extension.
pub const EXT: &str = "umbarapkg";
/// Where a project notes the packages imported into it (beside `Assets/`).
pub const PACKAGES_DIR: &str = "Packages";
const MANIFEST: &str = "package.toml";
const ICON: &str = "icon.png";
/// The longest side a package's icon keeps (a bigger picture is made this size).
pub const ICON_SIZE: u32 = 256;
/// What a package's files may add up to, unpacked (a bad or hostile archive stops there).
const MAX_SIZE: u64 = 8 << 30;

/// What a package is: shown before importing it, and kept by the projects it's imported into.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Manifest {
    pub name: String,
    /// Who made it: a person, a studio.
    pub author: String,
    pub description: String,
    /// Its version (`1.2.0`): an import over an older one is an update.
    pub version: String,
    /// The editor version it was made with.
    pub made_with: String,
    /// Its files, as paths under `Assets/` (with `/`).
    pub files: Vec<String>,
    /// The project's settings it was made with, when it carries a whole game: `umbara.toml`'s
    /// `build`, `input_system`, `tags_and_layers` and `settings` tables (the editor reads
    /// and applies them).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<toml::Table>,
}

/// A package imported into a project: what it is, when, and where its files went.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Installed {
    #[serde(flatten)]
    pub manifest: Manifest,
    /// When (seconds since 1970, UTC).
    pub imported: u64,
    /// Where each of its files went, under `Assets/` (a file it updated may have been moved
    /// in the project: it went there).
    pub placed: Vec<String>,
    /// Its folder under `Packages/` (not saved: where it was read from).
    #[serde(skip)]
    pub folder: PathBuf,
    /// The project's own files that referred to an asset it replaced, and now refer to its
    /// file instead (relative to the project, with `/`; not saved).
    #[serde(skip)]
    pub rewritten: Vec<String>,
}

impl Installed {
    /// Its icon's file, if it has one.
    pub fn icon(&self) -> Option<PathBuf> {
        let p = self.folder.join(ICON);
        p.is_file().then_some(p)
    }
}

/// A file in a package.
#[derive(Clone, Debug)]
pub struct Entry {
    /// Its path under `Assets/` (with `/`).
    pub path: String,
    pub bytes: Vec<u8>,
    /// Its `.meta`, and the GUID in it.
    pub meta: Option<Vec<u8>>,
    pub guid: Option<String>,
}

/// A package read from its file.
#[derive(Clone, Debug)]
pub struct Package {
    pub manifest: Manifest,
    /// Its icon (PNG).
    pub icon: Option<Vec<u8>>,
    pub entries: Vec<Entry>,
}

/// What importing a file of a package does in a project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Not in the project: added.
    New,
    /// There already, the same: nothing changes.
    Same,
    /// There, different: replaced.
    Changed,
    /// There under another path (its GUID): replaced where it is now.
    Moved(String),
    /// Another file (another GUID) is at its path: left alone, unless chosen: then replaced,
    /// what used the other asset using this one.
    Conflict,
}

/// A package's file, and what importing it does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Planned {
    pub path: String,
    /// Where it goes, under `Assets/`.
    pub target: String,
    pub status: Status,
}

/// A package's icon from a picture (PNG, JPEG, WebP…): made [`ICON_SIZE`] pixels at most a
/// side, its shape kept (a smaller one stays as it is), as PNG.
pub fn icon_png(path: &Path) -> Result<Vec<u8>, String> {
    let img = image::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let img = if img.width().max(img.height()) > ICON_SIZE {
        img.thumbnail(ICON_SIZE, ICON_SIZE)
    } else {
        img
    };
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(out.into_inner())
}

/// A path under `Assets/` as packages write it, or `None` if it isn't one (absolute, or out
/// of the folder with `..`).
fn clean(rel: &str) -> Option<String> {
    let rel = rel.replace('\\', "/");
    let p = Path::new(&rel);
    let mut parts = Vec::new();
    for c in p.components() {
        match c {
            Component::Normal(s) => parts.push(s.to_str()?.to_owned()),
            Component::CurDir => {}
            _ => return None,
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

fn rel_of(assets: &Path, file: &Path) -> Option<String> {
    clean(&file.strip_prefix(assets).ok()?.to_string_lossy())
}

/// The GUID a `.meta` holds.
fn meta_guid(meta: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(meta).ok()?;
    let v: toml::Table = toml::from_str(text).ok()?;
    v.get("guid")?.as_str().map(str::to_owned)
}

/// The files under `paths` (folders: what's in them, all the way down; `.meta` files left
/// out), as paths under `assets`.
pub fn expand(assets: &Path, paths: &[PathBuf]) -> Vec<String> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        let mut items: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        items.sort();
        for p in items {
            if p.is_dir() {
                walk(&p, out);
            } else {
                out.push(p);
            }
        }
    }
    let mut files = Vec::new();
    for p in paths {
        if p.is_dir() {
            walk(p, &mut files);
        } else if p.is_file() {
            files.push(p.clone());
        }
    }
    let mut seen = BTreeSet::new();
    files
        .iter()
        .filter(|p| p.extension().is_none_or(|e| e != crate::META_EXT))
        .filter_map(|p| rel_of(assets, p))
        .filter(|r| seen.insert(r.clone()))
        .collect()
}

/// The GUIDs a file's bytes mention: runs of 32 lowercase hexadecimal digits.
fn mentioned(bytes: &[u8]) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, &b) in bytes.iter().chain(std::iter::once(&b' ')).enumerate() {
        let hex = b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
        match (hex, start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                if i - s == 32
                    && let Ok(g) = std::str::from_utf8(&bytes[s..i])
                {
                    out.push(g);
                }
                start = None;
            }
            _ => {}
        }
    }
    out
}

/// `files` and what they use, all the way down (a prefab's materials, their textures and
/// shaders): the assets of `db` their contents mention by GUID. Paths under `db`'s root.
pub fn with_dependencies(db: &crate::AssetDb, files: &[String]) -> Vec<String> {
    let root = db.root();
    let mut out: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut todo: Vec<String> = files.to_vec();
    while let Some(rel) = todo.pop() {
        if !seen.insert(rel.clone()) {
            continue;
        }
        let path = root.join(&rel);
        out.push(rel);
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        // Pictures and sounds mention nothing; reading them through is only slow.
        if bytes.len() > 64 << 20 {
            continue;
        }
        let own = db.guid(&path).map(str::to_owned);
        for g in mentioned(&bytes) {
            if Some(g) == own.as_deref() {
                continue;
            }
            if let Some(p) = db.path(g)
                && let Some(r) = rel_of(root, p)
                && !seen.contains(&r)
            {
                todo.push(r);
            }
        }
    }
    let first: HashSet<&String> = files.iter().collect();
    // The ones asked for first, in their order; then what they use, sorted.
    let (mut asked, mut used): (Vec<String>, Vec<String>) =
        out.into_iter().partition(|r| first.contains(r));
    asked.sort_by_key(|r| files.iter().position(|f| f == r));
    used.sort();
    asked.extend(used);
    asked
}

/// Writes a package of `files` (paths under `assets`, with their `.meta`) to `out`.
pub fn export(
    assets: &Path,
    files: &[String],
    manifest: &Manifest,
    icon: Option<&[u8]>,
    out: &Path,
) -> Result<(), String> {
    if manifest.name.trim().is_empty() {
        return Err("a package needs a name".into());
    }
    if files.is_empty() {
        return Err("a package needs files".into());
    }
    let mut m = manifest.clone();
    m.files = files.to_vec();
    let fail = |e: &dyn std::fmt::Display| format!("{}: {e}", out.display());
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir).map_err(|e| fail(&e))?;
    }
    let file = std::fs::File::create(out).map_err(|e| fail(&e))?;
    let mut zip = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .large_file(true);
    let text = toml::to_string_pretty(&m).map_err(|e| e.to_string())?;
    zip.start_file(MANIFEST, opts).map_err(|e| fail(&e))?;
    zip.write_all(text.as_bytes()).map_err(|e| fail(&e))?;
    if let Some(icon) = icon {
        zip.start_file(ICON, opts).map_err(|e| fail(&e))?;
        zip.write_all(icon).map_err(|e| fail(&e))?;
    }
    for rel in files {
        let rel = clean(rel).ok_or_else(|| format!("{rel}: not a path in Assets"))?;
        let path = assets.join(&rel);
        let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        zip.start_file(format!("Assets/{rel}"), opts)
            .map_err(|e| fail(&e))?;
        zip.write_all(&bytes).map_err(|e| fail(&e))?;
        let meta = crate::meta_path(&path);
        if let Ok(meta) = std::fs::read(&meta) {
            zip.start_file(format!("Assets/{rel}.{}", crate::META_EXT), opts)
                .map_err(|e| fail(&e))?;
            zip.write_all(&meta).map_err(|e| fail(&e))?;
        }
    }
    zip.finish().map_err(|e| fail(&e))?;
    Ok(())
}

/// Reads a package's file.
pub fn read(path: &Path) -> Result<Package, String> {
    let fail = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let file = std::fs::File::open(path).map_err(|e| fail(&e))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| fail(&e))?;
    let mut manifest = None;
    let mut icon = None;
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut metas: std::collections::HashMap<String, Vec<u8>> = Default::default();
    let mut total = 0u64;
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).map_err(|e| fail(&e))?;
        if f.is_dir() {
            continue;
        }
        let name = f.name().replace('\\', "/");
        let mut bytes = Vec::new();
        // Read no more than what's left of the limit (a size the archive states may lie).
        let left = MAX_SIZE.saturating_sub(total);
        (&mut f)
            .take(left + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| fail(&e))?;
        total += bytes.len() as u64;
        if total > MAX_SIZE {
            return Err(fail(&"too big to import"));
        }
        if name == MANIFEST {
            let text = String::from_utf8(bytes).map_err(|e| fail(&e))?;
            manifest = Some(toml::from_str::<Manifest>(&text).map_err(|e| fail(&e))?);
        } else if name == ICON {
            icon = Some(bytes);
        } else if let Some(rel) = name.strip_prefix("Assets/") {
            let Some(rel) = clean(rel) else {
                return Err(fail(&format!("{name}: a path out of Assets")));
            };
            match rel.strip_suffix(&format!(".{}", crate::META_EXT)) {
                Some(of) => {
                    metas.insert(of.to_owned(), bytes);
                }
                None => files.push((rel, bytes)),
            }
        }
    }
    let manifest = manifest.ok_or_else(|| fail(&"not a package (no package.toml)"))?;
    let entries = files
        .into_iter()
        .map(|(path, bytes)| {
            let meta = metas.remove(&path);
            let guid = meta.as_deref().and_then(meta_guid);
            Entry {
                path,
                bytes,
                meta,
                guid,
            }
        })
        .collect();
    Ok(Package {
        manifest,
        icon,
        entries,
    })
}

/// What importing each of `pkg`'s files into the project of `db` would do.
pub fn plan(pkg: &Package, db: &crate::AssetDb) -> Vec<Planned> {
    let root = db.root();
    pkg.entries
        .iter()
        .map(|e| {
            let here = root.join(&e.path);
            let elsewhere = e
                .guid
                .as_deref()
                .and_then(|g| db.path(g))
                .and_then(|p| rel_of(root, p))
                .filter(|r| *r != e.path);
            let (target, status) = match elsewhere {
                Some(r) => {
                    let same = std::fs::read(root.join(&r)).is_ok_and(|b| b == e.bytes);
                    let status = if same {
                        Status::Same
                    } else {
                        Status::Moved(r.clone())
                    };
                    (r, status)
                }
                None if !here.exists() => (e.path.clone(), Status::New),
                None => {
                    let theirs = db.guid(&here).map(str::to_owned);
                    let status = match (&e.guid, theirs) {
                        (Some(a), Some(b)) if *a != b => Status::Conflict,
                        _ if std::fs::read(&here).is_ok_and(|b| b == e.bytes) => Status::Same,
                        _ => Status::Changed,
                    };
                    (e.path.clone(), status)
                }
            };
            Planned {
                path: e.path.clone(),
                target,
                status,
            }
        })
        .collect()
}

/// A folder name for a package: its name, what a file name can't hold made `_`.
fn slug(name: &str) -> String {
    let s: String = name
        .trim()
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '.' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    if s.is_empty() { "Package".into() } else { s }
}

/// Imports the files of `pkg` the plan says (`chosen`: by their paths in the package; the
/// same are skipped, and a conflicting one replaces the other asset at its path, what
/// referred to that one referring to it) into the project at `project_root`, and notes the
/// package there. Returns where the files went (under `Assets/`).
pub fn install(
    pkg: &Package,
    planned: &[Planned],
    chosen: &HashSet<String>,
    project_root: &Path,
) -> Result<Installed, String> {
    let assets = project_root.join("Assets");
    let mut placed = Vec::new();
    // The GUIDs of the assets replaced at their paths, and the package's in their place.
    let mut swapped: Vec<(String, String)> = Vec::new();
    for p in planned {
        // The same file already there is the package's too.
        if p.status == Status::Same {
            placed.push(p.target.clone());
            continue;
        }
        if !chosen.contains(&p.path) {
            continue;
        }
        let Some(e) = pkg.entries.iter().find(|e| e.path == p.path) else {
            continue;
        };
        let target =
            clean(&p.target).ok_or_else(|| format!("{}: not a path in Assets", p.target))?;
        let path = assets.join(&target);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        if p.status == Status::Conflict
            && let Some(old) = std::fs::read(crate::meta_path(&path))
                .ok()
                .as_deref()
                .and_then(meta_guid)
            && let Some(new) = &e.guid
        {
            swapped.push((old, new.clone()));
        }
        crate::write_atomic(&path, &e.bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        if let Some(meta) = &e.meta {
            let mp = crate::meta_path(&path);
            crate::write_atomic(&mp, meta).map_err(|e| format!("{}: {e}", mp.display()))?;
        }
        placed.push(target);
    }
    // Noted in the project (an older version of it replaced).
    let packages = project_root.join(PACKAGES_DIR);
    let folder = packages.join(slug(&pkg.manifest.name));
    std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let installed = Installed {
        manifest: pkg.manifest.clone(),
        imported: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
        placed,
        folder: folder.clone(),
        rewritten: refer_anew(project_root, &swapped)?,
    };
    let text = toml::to_string_pretty(&installed).map_err(|e| e.to_string())?;
    std::fs::write(folder.join(MANIFEST), text)
        .map_err(|e| format!("{}: {e}", folder.display()))?;
    let icon = folder.join(ICON);
    match &pkg.icon {
        Some(bytes) => {
            std::fs::write(&icon, bytes).map_err(|e| format!("{}: {e}", icon.display()))?
        }
        None => {
            let _ = std::fs::remove_file(&icon);
        }
    }
    Ok(installed)
}

/// Makes the project's files (under `Assets/`, `.meta` files too, and `umbara.toml`) that
/// mention one of `swapped`'s first GUIDs mention its second instead. Returns them, relative to
/// the project.
fn refer_anew(project_root: &Path, swapped: &[(String, String)]) -> Result<Vec<String>, String> {
    if swapped.is_empty() {
        return Ok(Vec::new());
    }
    let mut files = vec![project_root.join("umbara.toml")];
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else {
                out.push(p);
            }
        }
    }
    walk(&project_root.join("Assets"), &mut files);
    let mut out = Vec::new();
    for f in files {
        // Pictures, sounds and meshes mention nothing (and aren't text).
        if std::fs::metadata(&f).map_or(true, |m| m.len() > 64 << 20) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&f) else {
            continue;
        };
        let mut new = text.clone();
        for (old, guid) in swapped {
            new = new.replace(old.as_str(), guid);
        }
        if new != text {
            crate::write_atomic(&f, new).map_err(|e| format!("{}: {e}", f.display()))?;
            if let Some(r) = f.strip_prefix(project_root).ok().and_then(|r| r.to_str()) {
                out.push(r.replace('\\', "/"));
            }
        }
    }
    out.sort();
    Ok(out)
}

/// The packages imported into the project at `project_root`, by name.
pub fn installed(project_root: &Path) -> Vec<Installed> {
    let Ok(rd) = std::fs::read_dir(project_root.join(PACKAGES_DIR)) else {
        return Vec::new();
    };
    let mut out: Vec<Installed> = rd
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let folder = e.path();
            let text = std::fs::read_to_string(folder.join(MANIFEST)).ok()?;
            let mut i: Installed = toml::from_str(&text).ok()?;
            i.folder = folder;
            Some(i)
        })
        .collect();
    out.sort_by_key(|i| i.manifest.name.to_lowercase());
    out
}

/// Forgets a package (its note under `Packages/`), leaving its files.
pub fn forget(installed: &Installed) -> Result<(), String> {
    std::fs::remove_dir_all(&installed.folder)
        .map_err(|e| format!("{}: {e}", installed.folder.display()))
}

/// Whether a package was made with a newer editor than `running` (its `made_with`; an older
/// package, saying nothing, wasn't): its assets may use what this one can't read.
pub fn made_with_newer(made_with: &str, running: &str) -> bool {
    !made_with.trim().is_empty() && compare_versions(made_with, running).is_gt()
}

/// Compares two versions by their numbers (`1.10.0` after `1.9.2`, a leading `v` left out);
/// a pre-release (`1.0.0-beta`) comes before its release, pre-releases compared as text.
pub fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    let split = |v: &str| -> (Vec<u64>, Option<String>) {
        let v = v.trim().trim_start_matches(['v', 'V']);
        let v = v.split('+').next().unwrap_or_default();
        let (core, pre) = match v.split_once('-') {
            Some((c, p)) => (c, Some(p.to_owned())),
            None => (v, None),
        };
        let nums = core
            .split('.')
            .map(|n| n.trim().parse().unwrap_or(0))
            .collect();
        (nums, pre)
    };
    let ((x, xp), (y, yp)) = (split(a), split(b));
    for i in 0..x.len().max(y.len()) {
        let o = x.get(i).unwrap_or(&0).cmp(y.get(i).unwrap_or(&0));
        if o.is_ne() {
            return o;
        }
    }
    match (xp, yp) {
        (None, None) => std::cmp::Ordering::Equal,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (Some(_), None) => std::cmp::Ordering::Less,
        (Some(p), Some(q)) => p.cmp(&q),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("umbara-pkg-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::create_dir_all(root.join("Assets"));
        root
    }

    /// A material and the texture it uses, packed from one project and imported into
    /// another: the same files, the same GUIDs, and the package noted there.
    #[test]
    fn packages_carry_files_and_their_guids() {
        let a = project("from");
        let assets = a.join("Assets");
        let tex = crate::write_new_asset(&assets.join("Textures/Bark.png"), b"not really a png");
        let Ok(tex) = tex else { unreachable!() };
        let mat = format!("(shader: \"builtin:standard\", textures: {{\"albedo\": \"{tex}\"}})");
        let Ok(mat_guid) = crate::write_new_asset(&assets.join("Materials/Bark.umat"), &mat) else {
            unreachable!()
        };
        let (db, _) = crate::AssetDb::open(&assets);
        let files = with_dependencies(&db, &["Materials/Bark.umat".to_owned()]);
        assert_eq!(files, ["Materials/Bark.umat", "Textures/Bark.png"]);
        let manifest = Manifest {
            name: "Trees".into(),
            author: "Someone".into(),
            description: "Bark and leaves".into(),
            version: "1.2.0".into(),
            ..Default::default()
        };
        let file = a.join("Trees.umbarapkg");
        let r = export(&assets, &files, &manifest, Some(b"icon"), &file);
        assert!(r.is_ok(), "{r:?}");

        let pkg = read(&file);
        let Ok(pkg) = pkg else {
            unreachable!("{:?}", pkg.err())
        };
        assert_eq!(pkg.manifest.name, "Trees");
        assert_eq!(pkg.manifest.files, files);
        assert_eq!(pkg.icon.as_deref(), Some(&b"icon"[..]));

        let b = project("into");
        let (db_b, _) = crate::AssetDb::open(&b.join("Assets"));
        let planned = plan(&pkg, &db_b);
        assert!(planned.iter().all(|p| p.status == Status::New));
        let all: HashSet<String> = planned.iter().map(|p| p.path.clone()).collect();
        let r = install(&pkg, &planned, &all, &b);
        assert!(r.is_ok(), "{r:?}");
        let (db_b, _) = crate::AssetDb::open(&b.join("Assets"));
        assert_eq!(
            db_b.guid(&b.join("Assets/Materials/Bark.umat")),
            Some(mat_guid.as_str())
        );
        let list = installed(&b);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].manifest.version, "1.2.0");
        assert_eq!(list[0].placed.len(), 2);
        assert!(list[0].icon().is_some());

        // Imported again: nothing to do. With the material changed and moved: it's
        // replaced where it is now.
        let planned = plan(&pkg, &db_b);
        assert!(planned.iter().all(|p| p.status == Status::Same));
        let moved = b.join("Assets/Other/Bark.umat");
        let _ = std::fs::create_dir_all(moved.parent().unwrap_or(&b));
        let _ = std::fs::rename(b.join("Assets/Materials/Bark.umat"), &moved);
        let _ = std::fs::rename(
            crate::meta_path(&b.join("Assets/Materials/Bark.umat")),
            crate::meta_path(&moved),
        );
        let _ = std::fs::write(&moved, "(shader: \"builtin:unlit\")");
        let (db_b, _) = crate::AssetDb::open(&b.join("Assets"));
        let planned = plan(&pkg, &db_b);
        assert_eq!(planned[0].status, Status::Moved("Other/Bark.umat".into()));
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    /// A whole game's package: the project's settings travel with it (and are kept with the
    /// package where it's imported), and a scene another asset has the path of is left alone
    /// unless chosen, then replaced, the package's GUID with it.
    #[test]
    fn conflicts_are_replaced_when_chosen_and_settings_travel() {
        let a = project("game");
        let assets = a.join("Assets");
        let Ok(scene) = crate::write_new_asset(&assets.join("Scenes/Main.uscene"), "(game)") else {
            unreachable!()
        };
        let mut settings = toml::Table::new();
        let mut tags = toml::Table::new();
        tags.insert("tags".into(), toml::Value::Array(vec!["Ball".into()]));
        settings.insert("tags_and_layers".into(), toml::Value::Table(tags));
        let manifest = Manifest {
            name: "Game".into(),
            version: "0.1.1".into(),
            project: Some(settings.clone()),
            ..Default::default()
        };
        let file = a.join("Game.umbarapkg");
        let files = ["Scenes/Main.uscene".to_owned()];
        let r = export(&assets, &files, &manifest, None, &file);
        assert!(r.is_ok(), "{r:?}");
        let Ok(pkg) = read(&file) else { unreachable!() };
        assert_eq!(pkg.manifest.project.as_ref(), Some(&settings));

        // A new project's own Main scene, another asset at the same path.
        let b = project("fresh");
        let Ok(theirs) =
            crate::write_new_asset(&b.join("Assets/Scenes/Main.uscene"), "(new project)")
        else {
            unreachable!()
        };
        // And a scene of the project's that loads it.
        let menu = b.join("Assets/Scenes/Menu.uscene");
        let _ = std::fs::write(&menu, format!("(next: \"{theirs}\")"));
        let (db_b, _) = crate::AssetDb::open(&b.join("Assets"));
        let planned = plan(&pkg, &db_b);
        assert_eq!(planned[0].status, Status::Conflict);
        let none = HashSet::new();
        assert!(install(&pkg, &planned, &none, &b).is_ok());
        let main = b.join("Assets/Scenes/Main.uscene");
        assert_eq!(
            std::fs::read_to_string(&main).ok().as_deref(),
            Some("(new project)")
        );
        let (db_b, _) = crate::AssetDb::open(&b.join("Assets"));
        assert_eq!(db_b.guid(&main), Some(theirs.as_str()), "left alone");

        let all: HashSet<String> = planned.iter().map(|p| p.path.clone()).collect();
        let r = install(&pkg, &planned, &all, &b);
        let Ok(done) = r else { unreachable!("{r:?}") };
        assert_eq!(
            std::fs::read_to_string(&main).ok().as_deref(),
            Some("(game)")
        );
        // What loaded the replaced scene loads the package's.
        assert_eq!(done.rewritten, ["Assets/Scenes/Menu.uscene"]);
        assert_eq!(
            std::fs::read_to_string(&menu).ok(),
            Some(format!("(next: \"{scene}\")"))
        );
        let (db_b, _) = crate::AssetDb::open(&b.join("Assets"));
        assert_eq!(
            db_b.guid(&main),
            Some(scene.as_str()),
            "the package's asset now"
        );
        let list = installed(&b);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].manifest.project.as_ref(), Some(&settings));
        assert_eq!(list[0].placed, ["Scenes/Main.uscene"]);
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    /// A package can't write out of the project's Assets.
    #[test]
    fn paths_out_of_assets_are_refused() {
        assert_eq!(clean("Models/Tree.glb").as_deref(), Some("Models/Tree.glb"));
        assert_eq!(
            clean("./Models\\Tree.glb").as_deref(),
            Some("Models/Tree.glb")
        );
        assert_eq!(clean("../umbara.toml"), None);
        assert_eq!(clean("Models/../../x"), None);
        assert_eq!(clean("/etc/passwd"), None);
        let root = project("evil");
        let file = root.join("evil.umbarapkg");
        let Ok(f) = std::fs::File::create(&file) else {
            unreachable!()
        };
        let mut zip = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();
        let _ = zip.start_file(MANIFEST, opts);
        let _ = zip.write_all(b"name = \"Evil\"");
        let _ = zip.start_file("Assets/../../x.txt", opts);
        let _ = zip.write_all(b"x");
        let _ = zip.finish();
        assert!(read(&file).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A big picture becomes a 256-pixel icon of its shape; a small one keeps its size.
    #[test]
    fn icons_are_made_small() {
        let dir = project("icon");
        let big = dir.join("big.jpg");
        let small = dir.join("small.png");
        let _ = image::RgbImage::new(1024, 512).save(&big);
        let _ = image::RgbaImage::new(64, 32).save(&small);
        let size = |p: &Path| {
            icon_png(p)
                .ok()
                .and_then(|b| image::load_from_memory(&b).ok())
                .map(|i| (i.width(), i.height()))
        };
        assert_eq!(size(&big), Some((256, 128)));
        assert_eq!(size(&small), Some((64, 32)));
        assert!(icon_png(&dir.join("missing.png")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn versions_compare_by_their_numbers() {
        use std::cmp::Ordering::*;
        assert_eq!(compare_versions("1.10.0", "1.9.2"), Greater);
        assert_eq!(compare_versions("v2", "2.0.0"), Equal);
        assert_eq!(compare_versions("0.3.1", "0.3.1-beta"), Greater);
        assert_eq!(compare_versions("1.0.0-alpha", "1.0.0-beta"), Less);
    }

    /// A package from a newer editor is told apart; the same, an older one or one that
    /// doesn't say (made before packages noted it) isn't.
    #[test]
    fn packages_from_newer_editors_are_told_apart() {
        assert!(made_with_newer("0.2.0", "0.1.0"));
        assert!(made_with_newer("0.1.1", "0.1.0"));
        assert!(!made_with_newer("0.1.0", "0.1.0"));
        assert!(!made_with_newer("0.0.9", "0.1.0"));
        assert!(!made_with_newer("", "0.1.0"));
        // What an export writes, read back.
        let m = Manifest {
            made_with: "9.0.0".into(),
            ..Default::default()
        };
        let text = toml::to_string_pretty(&m).unwrap_or_default();
        let back: Manifest = toml::from_str(&text).unwrap_or_default();
        assert_eq!(back.made_with, "9.0.0");
    }
}
