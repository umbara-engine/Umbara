//! Building a game: the project's assets cooked into a `.upak`, next to a copy of the player
//! for the chosen platform, laid out as that platform expects.
//!
//! ```text
//! Windows   MyGame/My Game.exe        + My Game.upak
//! Linux     MyGame/My Game            + My Game.upak
//! macOS     My Game.app/Contents/MacOS/My Game
//!                       .../Resources/game.upak  + Info.plist
//! Web       MyGame/index.html         + game.upak, the player (umbara_player_bg.wasm and
//!                                       its scripts): any web server can serve the folder
//! ```
//!
//! The player isn't compiled for each game: it's a template, the same `umbara_player` binary
//! for every game, built once per platform. The editor looks for templates in `templates/<os>/`
//! next to itself (or in `../templates/`, where `scripts/build-web.ps1` leaves the web player
//! during development), and for its own platform also next to itself (where `cargo build`
//! leaves `umbara_player`). Games don't need a compiler, and any platform with a template can
//! be built from any other.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use umbara_assets::pak::{
    GameManifest, PakAsset, PakWriter, WindowSettings, encode_model_for_build,
};
use umbara_assets::{AssetDb, AssetKind};
use umbara_scene::Scene;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Platform {
    #[default]
    Windows,
    Linux,
    #[serde(rename = "macOS")]
    MacOs,
    /// A browser, with WebGPU: the player as WebAssembly, and a page that starts it.
    Web,
}

/// What the web player is besides its WebAssembly (the template): the scripts that load it
/// and the page, copied beside it into every web build.
pub const WEB_FILES: [&str; 4] = ["umbara_player.js", "umbara.js", "wasi.js", "index.html"];

impl Platform {
    pub const ALL: [Platform; 4] = [
        Platform::Windows,
        Platform::Linux,
        Platform::MacOs,
        Platform::Web,
    ];

    /// The platform this program runs on.
    pub fn host() -> Option<Platform> {
        if cfg!(target_os = "windows") {
            Some(Platform::Windows)
        } else if cfg!(target_os = "linux") {
            Some(Platform::Linux)
        } else if cfg!(target_os = "macos") {
            Some(Platform::MacOs)
        } else {
            None
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Platform::Windows => "Windows",
            Platform::Linux => "Linux",
            Platform::MacOs => "macOS",
            Platform::Web => "Web",
        }
    }

    /// The folder its template is in, under `templates/`.
    pub fn folder(self) -> &'static str {
        match self {
            Platform::Windows => "windows",
            Platform::Linux => "linux",
            Platform::MacOs => "macos",
            Platform::Web => "web",
        }
    }

    /// The player's file name on this platform.
    pub fn player_file(self) -> &'static str {
        match self {
            Platform::Windows => "umbara_player.exe",
            Platform::Linux | Platform::MacOs => "umbara_player",
            Platform::Web => "umbara_player_bg.wasm",
        }
    }

    /// The platform called `name` (its label or folder, in any case).
    pub fn named(name: &str) -> Option<Platform> {
        Platform::ALL
            .into_iter()
            .find(|p| p.label().eq_ignore_ascii_case(name) || p.folder().eq_ignore_ascii_case(name))
    }

    /// Whether a game built for it runs on this computer (Build And Run): its own platform's
    /// games, and web games (in the browser).
    pub fn runs_here(self) -> bool {
        self == Platform::Web || Platform::host() == Some(self)
    }
}

/// The build settings a project keeps (in `umbara.toml`, under `[build]`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BuildSettings {
    /// The game's name: its window's title and its files' names. Empty: the project's name.
    pub name: String,
    /// The GUID of the scene the game starts in. Empty: the first of `scenes`, or the open
    /// scene.
    pub main_scene: String,
    /// Scenes In Build, in order: the first is where the game starts. Only these scenes (and
    /// what they use) go in the build; none listed, every scene of the project does.
    pub scenes: Vec<String>,
    pub platform: Platform,
    pub window: WindowSettings,
    /// Where builds go, relative to the project. Empty: `Builds/<platform>`.
    pub output: String,
    /// The game's version ("1.2.0"), shown in its file's properties. Empty: 1.0.0.
    pub version: String,
    /// Who makes it, shown in its file's properties.
    pub company: String,
    /// The GUID of the texture used as the game's icon (its file and its window). Empty: the
    /// engine's.
    pub icon: String,
}

/// The player for `platform`, if there is one: `templates/<os>/` beside the editor (or one
/// folder up, as in `target/`), or the editor's own folder for the platform it runs on.
pub fn find_template(platform: Platform, editor_dir: &Path) -> Option<PathBuf> {
    let file = platform.player_file();
    let mut places = vec![
        editor_dir
            .join("templates")
            .join(platform.folder())
            .join(file),
        editor_dir
            .join("../templates")
            .join(platform.folder())
            .join(file),
    ];
    if Platform::host() == Some(platform) {
        // An editor built for debugging (target/debug): a release player beside it
        // (target/release) at least as new as its own, so games run at their speed.
        let own = editor_dir.join(file);
        let release = editor_dir.join("../release").join(file);
        let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        if editor_dir.file_name().is_some_and(|n| n == "debug")
            && let (Some(r), Some(o)) = (modified(&release), modified(&own))
            && r >= o
        {
            places.push(release);
        }
        places.push(own);
    }
    places.into_iter().find(|p| p.is_file())
}

/// The folder of the running program, where templates are looked for.
pub fn editor_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_owned))
        .unwrap_or_default()
}

/// Where a player looks for its game, in order: `<exe name>.upak` and `game.upak` beside it,
/// then `../Resources/game.upak` (inside a macOS app).
pub fn pak_candidates(exe: &Path) -> Vec<PathBuf> {
    let dir = exe.parent().unwrap_or(Path::new("."));
    let mut out = Vec::new();
    if let Some(stem) = exe.file_stem() {
        let mut name = stem.to_owned();
        name.push(".upak");
        out.push(dir.join(name));
    }
    out.push(dir.join("game.upak"));
    out.push(dir.join("../Resources/game.upak"));
    out
}

/// `name` as a file name: characters that can't be in one become `_`.
pub fn file_name(name: &str) -> String {
    let s: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let s = s.trim_matches('.').trim().to_owned();
    if s.is_empty() { "Game".to_owned() } else { s }
}

/// The assets a game needs: every scene (any can be loaded by name), and what they and the
/// prefabs they hold refer to, through and through (models, textures, scripts, prefabs), plus
/// the game's icon. The rest of the project stays out of the pak.
pub fn used_assets(db: &AssetDb, roots: &[String]) -> std::collections::HashSet<String> {
    used_assets_of(db, &[], roots)
}

/// [`used_assets`] from `scenes` (Scenes In Build) instead of every scene: the project's
/// other scenes, and what only they use, stay out. Empty: every scene.
pub fn used_assets_of(
    db: &AssetDb,
    scenes: &[String],
    roots: &[String],
) -> std::collections::HashSet<String> {
    let mut used: std::collections::HashSet<String> = std::collections::HashSet::new();
    let all: Vec<(String, AssetKind, PathBuf)> = db
        .all()
        .iter()
        .map(|a| (a.guid.clone(), a.kind, a.path.clone()))
        .collect();
    // Scripts may name data files by their path under Assets/ rather than by GUID.
    let assets_dir = db.root();
    let data_paths: Vec<(String, String)> = all
        .iter()
        .filter(|(_, k, _)| *k == AssetKind::Data)
        .filter_map(|(g, _, p)| {
            let rel = p.strip_prefix(assets_dir).ok()?;
            Some((g.clone(), rel.to_string_lossy().replace('\\', "/")))
        })
        .collect();
    // And the modules they require, by their path from the script.
    let script_paths: Vec<(String, String)> = all
        .iter()
        .filter(|(_, k, _)| *k == AssetKind::Script)
        .filter_map(|(g, _, p)| {
            let rel = p.strip_prefix(assets_dir).ok()?;
            Some((g.clone(), rel.to_string_lossy().replace('\\', "/")))
        })
        .collect();
    let mut todo: Vec<String> = all
        .iter()
        .filter(|(g, k, _)| *k == AssetKind::Scene && (scenes.is_empty() || scenes.contains(g)))
        .map(|(g, _, _)| g.clone())
        .collect();
    todo.extend(roots.iter().filter(|r| !r.is_empty()).cloned());
    // Assets by GUID; GUIDs as the database makes them (32 hex digits) are found in a file
    // by looking up each such stretch of it, any others by searching for each.
    let by_guid: std::collections::HashMap<&str, (AssetKind, &Path)> = all
        .iter()
        .map(|(g, k, p)| (g.as_str(), (*k, p.as_path())))
        .collect();
    let odd: Vec<&str> = all
        .iter()
        .map(|(g, _, _)| g.as_str())
        .filter(|g| !is_plain_guid(g))
        .collect();
    // Each script's name as another script would quote it (`add_component("Inventory")`).
    let quoted_scripts: Vec<(&str, [String; 3])> = script_paths
        .iter()
        .map(|(g, rel)| {
            let file = rel.rsplit('/').next().unwrap_or(rel);
            let name = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
            (
                g.as_str(),
                ['"', '\'', '`'].map(|q| format!("{q}{name}{q}")),
            )
        })
        .collect();
    while let Some(g) = todo.pop() {
        if !used.insert(g.clone()) {
            continue;
        }
        let Some(&(kind, path)) = by_guid.get(g.as_str()) else {
            continue;
        };
        let kind = &kind;
        // A model: the materials its import settings put in place of its own.
        if *kind == AssetKind::Model
            && let Some(a) = db.get(&g)
        {
            todo.extend(
                a.model
                    .remap
                    .values()
                    .filter(|r| !used.contains(*r))
                    .cloned(),
            );
        }
        // A terrain's data names its layers' pictures in its (binary) header.
        if *kind == AssetKind::TerrainData
            && let Ok(bytes) = std::fs::read(path)
            && let Ok(t) = umbara_scene::terrain::TerrainData::from_bytes(&bytes)
        {
            for l in &t.layers {
                let g = &l.texture.0;
                if !g.is_empty() && !used.contains(g) {
                    todo.push(g.clone());
                }
            }
        }
        // Scenes, prefabs, settings, clips (a sprite flipbook's textures), graphs, scripts,
        // font families and synthesizers (their samples) name what they use by GUID.
        if umbara_assets::names_assets(*kind, path)
            && let Ok(text) = std::fs::read_to_string(path)
        {
            // A visual script requires what its Luau does.
            let text = match umbara_script::visual::source_of(path, text.as_bytes().to_vec()) {
                Ok(code) if *kind == AssetKind::Script => String::from_utf8(code).unwrap_or(text),
                _ => text,
            };
            guid_windows(&text, &mut |w| {
                if by_guid.contains_key(w) && !used.contains(w) {
                    todo.push(w.to_owned());
                }
            });
            for other in &odd {
                if !used.contains(*other) && text.contains(other) {
                    todo.push((*other).to_owned());
                }
            }
            if *kind == AssetKind::Script {
                for (g, rel) in &data_paths {
                    if !used.contains(g) && text.contains(rel.as_str()) {
                        todo.push(g.clone());
                    }
                }
                let me = script_paths
                    .iter()
                    .find(|(x, _)| *x == g)
                    .map(|(_, p)| p.clone())
                    .unwrap_or_default();
                for wanted in umbara_script::modules::requires(&text) {
                    let Ok(cands) = umbara_script::modules::candidates(&me, &wanted) else {
                        continue;
                    };
                    if let Some((m, _)) = script_paths.iter().find(|(_, p)| cands.contains(p)) {
                        todo.push(m.clone());
                    }
                }
                // And the scripts it adds by name (`add_component("Inventory")`): any whose
                // name it writes as a string.
                for (g, quoted) in &quoted_scripts {
                    if !used.contains(*g) && quoted.iter().any(|q| text.contains(q.as_str())) {
                        todo.push((*g).to_owned());
                    }
                }
            }
        }
    }
    used
}

/// Whether `g` is a GUID as the asset database makes them: 32 lowercase hex digits.
fn is_plain_guid(g: &str) -> bool {
    g.len() == 32
        && g.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Calls `f` with every stretch of 32 lowercase hex digits in `text` (each place a GUID could
/// be, overlapping ones in a longer run included): one pass over the text, whatever the
/// number of assets.
fn guid_windows(text: &str, f: &mut dyn FnMut(&str)) {
    let bytes = text.as_bytes();
    let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
    let mut i = 0;
    while i < bytes.len() {
        if !hex(bytes[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && hex(bytes[i]) {
            i += 1;
        }
        // ASCII throughout, so every index here is a character's start.
        for s in start..(i + 1).saturating_sub(32).max(start) {
            f(&text[s..s + 32]);
        }
    }
}

/// How far a build has got, and whether it was cancelled (shared with the thread running it).
#[derive(Debug, Default)]
pub struct Progress {
    /// Assets cooked, of `total`.
    pub done: std::sync::atomic::AtomicUsize,
    pub total: std::sync::atomic::AtomicUsize,
    /// Set to stop the build (between assets).
    pub cancel: std::sync::atomic::AtomicBool,
    /// What it's doing: a [`Stage`] as a number.
    pub stage: std::sync::atomic::AtomicU8,
}

/// What a build is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Finding the assets the game uses.
    Preparing,
    /// Cooking them into the pak ([`Progress::get`] says how many).
    Cooking,
    /// Writing the pak and the player.
    Writing,
}

impl Progress {
    /// (done, total).
    pub fn get(&self) -> (usize, usize) {
        use std::sync::atomic::Ordering;
        (
            self.done.load(Ordering::Relaxed),
            self.total.load(Ordering::Relaxed),
        )
    }

    pub fn stage(&self) -> Stage {
        match self.stage.load(std::sync::atomic::Ordering::Relaxed) {
            0 => Stage::Preparing,
            1 => Stage::Cooking,
            _ => Stage::Writing,
        }
    }

    fn set_stage(&self, stage: Stage) {
        let n = match stage {
            Stage::Preparing => 0,
            Stage::Cooking => 1,
            Stage::Writing => 2,
        };
        self.stage.store(n, std::sync::atomic::Ordering::Relaxed);
    }

    /// How far along the build is, 0 to 1: cooking is most of it, writing the rest.
    pub fn fraction(&self) -> f32 {
        let (done, total) = self.get();
        match self.stage() {
            Stage::Preparing => 0.0,
            Stage::Cooking if total == 0 => 0.0,
            Stage::Cooking => 0.95 * done.min(total) as f32 / total as f32,
            Stage::Writing => 0.95,
        }
    }
}

/// [`make_pak_with`], without progress.
pub fn make_pak(db: &AssetDb, manifest: GameManifest) -> Result<PakWriter, String> {
    make_pak_with(db, manifest, &Progress::default())
}

/// The project's assets the game uses ([`used_assets_of`] its Scenes In Build, or every scene
/// when it lists none) as a pak: scenes as they are (checked
/// to load), scripts compiled to bytecode, models cooked (their images block-compressed),
/// textures block-compressed for the GPU with their mips (or as their files when their size
/// doesn't allow it). Assets are cooked on every core; textures and models through the
/// import cache's cooked results, so an unchanged one isn't compressed again. Fails on the
/// first asset that can't go in, saying which.
pub fn make_pak_with(
    db: &AssetDb,
    mut manifest: GameManifest,
    progress: &Progress,
) -> Result<PakWriter, String> {
    use std::sync::atomic::Ordering;

    let mut pak = PakWriter::default();
    manifest.assets.clear();
    manifest.engine = env!("CARGO_PKG_VERSION").to_owned();
    // What the settings refer to (the default post-processing profile, the default physics
    // material) is used too.
    let roots: Vec<String> = db
        .all()
        .iter()
        .filter(|a| {
            manifest.graphics.contains(a.guid.as_str())
                || manifest.physics.contains(a.guid.as_str())
        })
        .map(|a| a.guid.clone())
        .chain([manifest.icon.clone(), manifest.main_scene.clone()])
        .collect();
    let used = used_assets_of(db, &manifest.scenes, &roots);
    let assets: Vec<&umbara_assets::AssetInfo> =
        db.all().iter().filter(|a| used.contains(&a.guid)).collect();
    progress.total.store(assets.len(), Ordering::Relaxed);
    progress.done.store(0, Ordering::Relaxed);
    progress.set_stage(Stage::Cooking);
    type Cooked = Result<Option<(&'static str, Vec<u8>)>, String>;
    let results: Vec<std::sync::Mutex<Option<Cooked>>> =
        assets.iter().map(|_| std::sync::Mutex::new(None)).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    std::thread::scope(|s| {
        for _ in 0..threads.min(assets.len().max(1)) {
            s.spawn(|| {
                loop {
                    if progress.cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(asset) = assets.get(i) else {
                        break;
                    };
                    let cooked = cook(db, asset);
                    if let Ok(mut slot) = results[i].lock() {
                        *slot = Some(cooked);
                    }
                    progress.done.fetch_add(1, Ordering::Relaxed);
                }
            });
        }
    });
    if progress.cancel.load(Ordering::Relaxed) {
        return Err("The build was cancelled".to_owned());
    }
    for (asset, result) in assets.iter().zip(results) {
        let rel = relative_path(db, asset);
        let Some((kind, bytes)) = result
            .into_inner()
            .ok()
            .flatten()
            .unwrap_or_else(|| Err(format!("{rel}: not cooked")))?
        else {
            continue;
        };
        pak.add(format!("{kind}/{}", asset.guid), bytes);
        manifest.assets.push(PakAsset {
            guid: asset.guid.clone(),
            path: rel,
            kind: kind.to_owned(),
            texture: (asset.kind == AssetKind::Texture).then_some(asset.texture),
        });
    }
    let first = manifest
        .assets
        .iter()
        .find(|a| a.guid == manifest.main_scene && a.kind == "scene");
    if first.is_none() {
        return Err("Choose the scene the game starts in (it must be saved in Assets)".to_owned());
    }
    let text = toml::to_string(&manifest).map_err(|e| e.to_string())?;
    pak.add("manifest", text.into_bytes());
    Ok(pak)
}

/// An asset's path under `Assets/`, with forward slashes (as the pak's manifest keeps it).
fn relative_path(db: &AssetDb, asset: &umbara_assets::AssetInfo) -> String {
    asset
        .path
        .strip_prefix(db.root())
        .unwrap_or(&asset.path)
        .display()
        .to_string()
        .replace('\\', "/")
}

/// One asset as the pak keeps it: its kind of blob and its bytes (`None`: it travels another
/// way, or not at all).
fn cook(
    db: &AssetDb,
    asset: &umbara_assets::AssetInfo,
) -> Result<Option<(&'static str, Vec<u8>)>, String> {
    let rel = relative_path(db, asset);
    let read = || std::fs::read(&asset.path).map_err(|e| format!("{rel}: {e}"));
    // Through the import cache's cooked results when the project has one.
    let cooked = |key: &str, f: &dyn Fn() -> Result<Vec<u8>, String>| match db.import_cache() {
        Some(c) => c.cooked(&asset.guid, &asset.path, key, f),
        None => f(),
    };
    Ok(Some(match asset.kind {
        AssetKind::Scene => {
            let bytes = read()?;
            let text = String::from_utf8_lossy(&bytes);
            Scene::from_ron("check", &text).map_err(|e| format!("{rel}: {e}"))?;
            ("scene", bytes)
        }
        AssetKind::Prefab => {
            let bytes = read()?;
            let text = String::from_utf8_lossy(&bytes);
            umbara_scene::prefab::Prefab::from_ron("check", &text)
                .map_err(|e| format!("{rel}: {e}"))?;
            ("prefab", bytes)
        }
        AssetKind::Script | AssetKind::WasmModule => {
            let source = umbara_script::visual::source_of(&asset.path, read()?)
                .map_err(|e| format!("{rel}: {e}"))?;
            ("script", umbara_script::compile(&source, &rel)?)
        }
        AssetKind::Model => {
            // Its images block-compressed (once, then from the cooked results).
            // What it's made of: its file and settings, the files it was read from (its
            // textures beside it: edited, it's cooked again) and how models are written.
            let model = umbara_assets::AssetSource::load_model(db, &asset.guid)?;
            let sources: Vec<String> = model
                .sources
                .iter()
                .map(|p| umbara_assets::library::fingerprint(p))
                .collect();
            let key = format!(
                "model:{}:{:?}:{}",
                umbara_assets::pak::MODEL_VERSION,
                asset.model,
                sources.join(",")
            );
            let bytes = cooked(&key, &|| {
                encode_model_for_build(&model).map_err(|e| format!("{rel}: {e}"))
            })?;
            ("model", bytes)
        }
        AssetKind::Material => {
            let bytes = read()?;
            umbara_assets::MaterialData::from_ron(&String::from_utf8_lossy(&bytes))
                .map_err(|e| format!("{rel}: {e}"))?;
            ("material", bytes)
        }
        AssetKind::Shader | AssetKind::ShaderGraph => {
            let bytes = read()?;
            let mut text = String::from_utf8_lossy(&bytes).into_owned();
            // A graph goes as the shader it makes.
            if asset.kind == AssetKind::ShaderGraph {
                text = umbara_assets::graph::ShaderGraph::from_ron(&text)
                    .and_then(|g| g.to_shader())
                    .map_err(|e| format!("{rel}: {e}"))?;
            }
            let decl =
                umbara_assets::ShaderDecl::parse(&text).map_err(|e| format!("{rel}: {e}"))?;
            umbara_render::custom::check(&decl).map_err(|e| format!("{rel}: {e}"))?;
            ("text", text.into_bytes())
        }
        AssetKind::RenderTexture => {
            let bytes = read()?;
            umbara_assets::RenderTextureData::from_ron(&String::from_utf8_lossy(&bytes))
                .map_err(|e| format!("{rel}: {e}"))?;
            ("rendertexture", bytes)
        }
        AssetKind::Probe => ("probe", read()?),
        AssetKind::TerrainData => {
            let bytes = read()?;
            umbara_scene::terrain::TerrainData::from_bytes(&bytes)
                .map_err(|e| format!("{rel}: {e}"))?;
            ("terrain", bytes)
        }
        AssetKind::VertexCache => {
            let bytes = read()?;
            umbara_assets::vertex_cache::VertexCacheData::from_pc2(&bytes)
                .map_err(|e| format!("{rel}: {e}"))?;
            ("vertexcache", bytes)
        }
        AssetKind::Occlusion => {
            let bytes = read()?;
            umbara_assets::occlusion::OcclusionData::from_bytes(&bytes)
                .map_err(|e| format!("{rel}: {e}"))?;
            ("occlusion", bytes)
        }
        AssetKind::NavMesh => {
            let bytes = read()?;
            umbara_nav::NavMesh::from_bytes(&bytes).map_err(|e| format!("{rel}: {e}"))?;
            ("navmesh", bytes)
        }
        AssetKind::Lightmap => {
            let bytes = read()?;
            umbara_assets::lightmap::LightmapData::from_bytes(&bytes)
                .map_err(|e| format!("{rel}: {e}"))?;
            ("lightmap", bytes)
        }
        AssetKind::PostProfile => {
            let bytes = read()?;
            umbara_scene::components::PostProfile::from_ron(&String::from_utf8_lossy(&bytes))
                .map_err(|e| format!("{rel}: {e}"))?;
            ("text", bytes)
        }
        AssetKind::Animator => {
            let bytes = read()?;
            umbara_scene::animator::AnimatorController::from_ron(&String::from_utf8_lossy(&bytes))
                .map_err(|e| format!("{rel}: {e}"))?;
            ("text", bytes)
        }
        AssetKind::AnimationClip => {
            let bytes = read()?;
            umbara_scene::animation::AnimationClip::from_ron(&String::from_utf8_lossy(&bytes))
                .map_err(|e| format!("{rel}: {e}"))?;
            ("text", bytes)
        }
        AssetKind::PhysicsMaterial => {
            let bytes = read()?;
            umbara_scene::components::PhysicsMaterial::from_ron(&String::from_utf8_lossy(&bytes))
                .map_err(|e| format!("{rel}: {e}"))?;
            ("text", bytes)
        }
        // The project's settings travel in the manifest.
        AssetKind::GraphicsSettings | AssetKind::PhysicsSettings => return Ok(None),
        // SVG images as they are: drawn at the size they're wanted (sharp in the interface).
        AssetKind::Texture if umbara_assets::is_svg_path(&asset.path) => {
            let bytes = read()?;
            umbara_assets::svg::Svg::parse(&bytes).map_err(|e| format!("{rel}: {e}"))?;
            ("vector", bytes)
        }
        AssetKind::Texture => {
            let settings = asset.texture;
            // The blob's kind, then its bytes: compressed once, then from the cooked results.
            let extension = asset
                .path
                .extension()
                .map(|e| e.to_string_lossy().to_lowercase());
            // `2`: images kept so the player can read them (before, a TGA went as its file).
            let blob = cooked(&format!("texture2:{settings:?}"), &|| {
                let bytes = read()?;
                // As its file's kind says, as the editor reads it: a TGA's bytes don't say.
                let full = umbara_assets::pak::decode_image_as(&bytes, extension.as_deref())
                    .map_err(|e| format!("{rel}: {e}"))?;
                let size = (full.width, full.height);
                let img = umbara_assets::import::fit_size(full, settings.max_size);
                let (tag, out) = match img.to_bc_with(settings.kind, settings.compression) {
                    Some(bc) => (
                        b't',
                        umbara_assets::pak::encode_bc(img.width, img.height, &bc),
                    ),
                    // HDR uncompressed: half floats, at the size the settings allow.
                    None if img.is_hdr() => (b't', umbara_assets::pak::encode_hdr(&img)),
                    // Its file when the player reads it as it is (a PNG, a JPEG, not made
                    // smaller), a PNG otherwise (a TGA): never what the player can't read.
                    None if size == (img.width, img.height)
                        && umbara_assets::pak::decode_image(&bytes).is_ok() =>
                    {
                        (b'i', bytes)
                    }
                    None => (
                        b'i',
                        umbara_assets::pak::encode_png(&img).map_err(|e| format!("{rel}: {e}"))?,
                    ),
                };
                let mut blob = vec![tag];
                blob.extend_from_slice(&out);
                Ok(blob)
            })?;
            let kind = if blob.first() == Some(&b't') {
                "texture"
            } else {
                "image"
            };
            (kind, blob.get(1..).unwrap_or_default().to_vec())
        }
        // Data files as they are: scripts read them.
        AssetKind::Data => {
            let bytes = read()?;
            std::str::from_utf8(&bytes).map_err(|_| format!("{rel}: not UTF-8 text"))?;
            ("data", bytes)
        }
        // Fonts as they are (families too): the interface reads them.
        AssetKind::Font => ("font", read()?),
        AssetKind::TextStyle => {
            let bytes = read()?;
            umbara_scene::text::TextStyleSheet::from_ron(&String::from_utf8_lossy(&bytes))
                .map_err(|e| format!("{rel}: {e}"))?;
            ("text", bytes)
        }
        // Clips as their import settings make them (Vorbis, mono): the audio engine
        // decodes them.
        AssetKind::Audio => {
            use umbara_assets::AssetSource;
            ("audio", db.load_audio(&asset.guid)?)
        }
        // The input actions travel in the manifest.
        AssetKind::InputActions | AssetKind::Other => return Ok(None),
    }))
}

/// What a build made.
#[derive(Clone, Debug)]
pub struct Built {
    /// The program to run.
    pub exe: PathBuf,
    /// The pak, and its size in bytes.
    pub pak: PathBuf,
    pub pak_size: u64,
    /// What to hand out: the folder, or the `.app`.
    pub output: PathBuf,
    /// What went less than right without stopping the build (an icon that couldn't be set).
    pub notes: Vec<String>,
    /// What the pak holds, and how much of it each part takes.
    pub report: BuildReport,
}

/// What a built game's pak holds: each asset's kind, path and size (stored: as it takes room
/// in the pak, compressed or not).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BuildReport {
    pub entries: Vec<ReportEntry>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReportEntry {
    /// The asset's path in `Assets/` (the manifest and settings: their name).
    pub path: String,
    pub kind: String,
    pub raw: u64,
    pub stored: u64,
}

/// A size for people: bytes, KB or MB.
pub fn size_text(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1 << 20 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / f64::from(1 << 20))
    }
}

impl BuildReport {
    /// The report from a pak's blobs and its manifest (for the assets' paths).
    pub fn new(sizes: &[umbara_assets::pak::PakEntrySize], manifest: &GameManifest) -> Self {
        let entries = sizes
            .iter()
            .map(|s| {
                let (kind, guid) = s.name.split_once('/').unwrap_or((s.name.as_str(), ""));
                let path = manifest
                    .assets
                    .iter()
                    .find(|a| a.guid == guid)
                    .map_or_else(|| s.name.clone(), |a| a.path.clone());
                ReportEntry {
                    path,
                    kind: kind.to_owned(),
                    raw: s.raw,
                    stored: s.stored,
                }
            })
            .collect();
        BuildReport { entries }
    }

    pub fn total(&self) -> u64 {
        self.entries.iter().map(|e| e.stored).sum()
    }

    /// The report as lines for the console: the total, each kind's share, the largest assets.
    pub fn lines(&self) -> Vec<String> {
        let total = self.total().max(1);
        let raw: u64 = self.entries.iter().map(|e| e.raw).sum();
        let mut out = vec![format!(
            "The pak holds {} in {} entries ({} before compression):",
            size_text(self.total()),
            self.entries.len(),
            size_text(raw)
        )];
        let mut kinds: Vec<(String, u64, usize)> = Vec::new();
        for e in &self.entries {
            match kinds.iter_mut().find(|k| k.0 == e.kind) {
                Some(k) => {
                    k.1 += e.stored;
                    k.2 += 1;
                }
                None => kinds.push((e.kind.clone(), e.stored, 1)),
            }
        }
        kinds.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        for (kind, size, n) in kinds {
            out.push(format!(
                "  {:>5.1}%  {:>9}  {kind} ({n})",
                size as f64 * 100.0 / total as f64,
                size_text(size)
            ));
        }
        let mut largest: Vec<&ReportEntry> = self.entries.iter().collect();
        largest.sort_by(|a, b| b.stored.cmp(&a.stored).then(a.path.cmp(&b.path)));
        out.push("Largest:".to_owned());
        for e in largest.into_iter().take(10) {
            out.push(format!(
                "  {:>9}  {}  ({})",
                size_text(e.stored),
                e.path,
                e.kind
            ));
        }
        out
    }
}

/// Builds the game into `out`: the pak, a copy of the `template` player and, for macOS, the
/// app bundle around them.
pub fn export(
    db: &AssetDb,
    manifest: GameManifest,
    platform: Platform,
    template: &Path,
    out: &Path,
) -> Result<Built, String> {
    export_with(db, manifest, platform, template, out, &Progress::default())
}

/// [`export`], reporting its progress (and stopping when cancelled) through `progress`.
pub fn export_with(
    db: &AssetDb,
    manifest: GameManifest,
    platform: Platform,
    template: &Path,
    out: &Path,
    progress: &Progress,
) -> Result<Built, String> {
    let name = file_name(&manifest.name);
    let info = ExeInfo {
        name: manifest.name.clone(),
        version: manifest.version.clone(),
        company: manifest.company.clone(),
        file: String::new(),
    };
    let icon = (!manifest.icon.is_empty())
        .then(|| db.path(&manifest.icon))
        .flatten()
        .and_then(|p| image::open(p).ok());
    progress.set_stage(Stage::Preparing);
    let pak = make_pak_with(db, manifest, progress)?;
    progress.set_stage(Stage::Writing);
    let packed_manifest: GameManifest = pak
        .get("manifest")
        .and_then(|b| std::str::from_utf8(b).ok())
        .and_then(|t| toml::from_str(t).ok())
        .unwrap_or_default();
    let io = |p: &Path| {
        let p = p.to_owned();
        move |e: std::io::Error| format!("{}: {e}", p.display())
    };
    let (output, exe, pak_path) = match platform {
        Platform::Windows => (
            out.to_owned(),
            out.join(format!("{name}.exe")),
            out.join(format!("{name}.upak")),
        ),
        Platform::Linux => (
            out.to_owned(),
            out.join(&name),
            out.join(format!("{name}.upak")),
        ),
        Platform::MacOs => {
            let app = out.join(format!("{name}.app"));
            let contents = app.join("Contents");
            (
                app.clone(),
                contents.join("MacOS").join(&name),
                contents.join("Resources").join("game.upak"),
            )
        }
        // The page is what's opened; the player is copied beside it.
        Platform::Web => (
            out.to_owned(),
            out.join("index.html"),
            out.join("game.upak"),
        ),
    };
    for file in [&exe, &pak_path] {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(io(dir))?;
        }
    }
    if platform == Platform::Web {
        let title = manifest_name(&packed_manifest, &name);
        copy_web_player(template, out, &title)?;
        // The project's own page files (Web/ beside Assets/): over the player's.
        if let Some(web) = db.root().parent().map(|p| p.join(WEB_FOLDER))
            && web.is_dir()
        {
            copy_page_files(&web, out, &title)?;
        }
    } else {
        std::fs::copy(template, &exe).map_err(io(template))?;
        make_executable(&exe)?;
    }
    let sizes = pak.write(&pak_path)?;
    let report = BuildReport::new(&sizes, &packed_manifest);
    let mut notes = Vec::new();
    match platform {
        Platform::Windows => {
            let info = ExeInfo {
                file: format!("{name}.exe"),
                ..info
            };
            if let Err(e) = stamp_windows_exe(&exe, &info, icon.as_ref()) {
                notes.push(format!("The game's icon and version weren't set: {e}"));
            }
        }
        Platform::MacOs => {
            let plist = output.join("Contents").join("Info.plist");
            std::fs::write(&plist, info_plist(&name, &version_text(&info.version)))
                .map_err(io(&plist))?;
        }
        Platform::Linux => {
            // Desktops show the window's icon; a copy next to the game for launchers.
            if let Some(img) = &icon {
                let png = output.join(format!("{name}.png"));
                if let Err(e) = img.to_rgba8().save(&png) {
                    notes.push(format!("{}: {e}", png.display()));
                }
            }
        }
        // The browser's tab shows the icon (the page links `icon.png`).
        Platform::Web => {
            if let Some(img) = &icon {
                let png = output.join("icon.png");
                let small = img.resize(64, 64, image::imageops::FilterType::Lanczos3);
                if let Err(e) = small.to_rgba8().save(&png) {
                    notes.push(format!("{}: {e}", png.display()));
                }
            }
        }
    }
    let pak_size = std::fs::metadata(&pak_path).map(|m| m.len()).unwrap_or(0);
    Ok(Built {
        exe,
        pak: pak_path,
        pak_size,
        output,
        notes,
        report,
    })
}

/// The game's name as people read it (its title), else its file name.
fn manifest_name(manifest: &GameManifest, file: &str) -> String {
    if manifest.name.trim().is_empty() {
        file.to_owned()
    } else {
        manifest.name.trim().to_owned()
    }
}

/// The web player beside `template` (its WebAssembly) copied into `out`, its page titled
/// `title`.
fn copy_web_player(template: &Path, out: &Path, title: &str) -> Result<(), String> {
    let from = template.parent().unwrap_or(Path::new("."));
    let wasm = out.join(Platform::Web.player_file());
    std::fs::copy(template, &wasm).map_err(|e| format!("{}: {e}", template.display()))?;
    for file in WEB_FILES {
        let src = from.join(file);
        let missing = |e: std::io::Error| {
            format!(
                "The web player is incomplete ({}: {e}): build it again with \
                 scripts/build-web.ps1",
                src.display()
            )
        };
        if file == "index.html" {
            let page = std::fs::read_to_string(&src).map_err(missing)?;
            let dst = out.join(file);
            std::fs::write(&dst, web_page(&page, title))
                .map_err(|e| format!("{}: {e}", dst.display()))?;
        } else {
            std::fs::copy(&src, out.join(file)).map_err(missing)?;
        }
    }
    Ok(())
}

/// The project's folder (beside `Assets/`) whose files a web build carries beside the player:
/// its own `index.html` in place of the player's, scripts and pictures it uses.
pub const WEB_FOLDER: &str = "Web";

/// Copies `from`'s files (and folders) into `out`: `.html` files with the game's title.
fn copy_page_files(from: &Path, out: &Path, title: &str) -> Result<(), String> {
    let entries = std::fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))?;
    for e in entries.flatten() {
        let src = e.path();
        let dst = out.join(e.file_name());
        let failed = |e: std::io::Error| format!("{}: {e}", src.display());
        if src.is_dir() {
            std::fs::create_dir_all(&dst).map_err(failed)?;
            copy_page_files(&src, &dst, title)?;
        } else if src
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("html"))
        {
            let page = std::fs::read_to_string(&src).map_err(failed)?;
            std::fs::write(&dst, web_page(&page, title)).map_err(failed)?;
        } else {
            std::fs::copy(&src, &dst).map_err(failed)?;
        }
    }
    Ok(())
}

/// The web player's page with the game's title (`{{NAME}}`), escaped for HTML.
pub fn web_page(template: &str, title: &str) -> String {
    let escaped = title
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;");
    template.replace("{{NAME}}", &escaped)
}

/// What a Windows game's file says about itself (Properties > Details).
#[derive(Clone, Debug, Default)]
pub struct ExeInfo {
    pub name: String,
    pub version: String,
    pub company: String,
    /// The file's name ("My Game.exe").
    pub file: String,
}

/// "1.2" → "1.2.0"; empty → "1.0.0".
pub fn version_text(v: &str) -> String {
    let parts = version_parts(v);
    format!("{}.{}.{}", parts[0], parts[1], parts[2])
}

/// A version's four numbers (missing or unreadable ones are 0; empty is 1.0.0.0).
pub fn version_parts(v: &str) -> [u16; 4] {
    let v = v.trim();
    if v.is_empty() {
        return [1, 0, 0, 0];
    }
    let mut out = [0u16; 4];
    for (slot, part) in out.iter_mut().zip(v.split('.')) {
        *slot = part
            .chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .parse()
            .unwrap_or(0);
    }
    out
}

/// Writes the game's icon (when given) and version info into a copied Windows player, so
/// Explorer, the taskbar and the file's properties show the game rather than the engine.
pub fn stamp_windows_exe(
    exe: &Path,
    info: &ExeInfo,
    icon: Option<&image::DynamicImage>,
) -> Result<(), String> {
    use editpe::types::VersionU32;
    let mut image = editpe::Image::parse_file(exe).map_err(|e| e.to_string())?;
    let mut res = image.resource_directory().cloned().unwrap_or_default();
    if let Some(icon) = icon {
        res.set_main_icon(icon).map_err(|e| e.to_string())?;
    }
    let mut vi = res
        .get_version_info()
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    let p = version_parts(&info.version);
    let packed = VersionU32 {
        major: (u32::from(p[0]) << 16) | u32::from(p[1]),
        minor: (u32::from(p[2]) << 16) | u32::from(p[3]),
    };
    vi.info.file_version = packed;
    vi.info.product_version = packed;
    if vi.strings.is_empty() {
        vi.strings.push(editpe::VersionStringTable {
            // US English, Unicode.
            key: "040904B0".to_owned(),
            strings: Default::default(),
        });
    }
    let version = version_text(&info.version);
    for table in &mut vi.strings {
        for (k, v) in [
            ("ProductName", info.name.as_str()),
            ("FileDescription", info.name.as_str()),
            ("CompanyName", info.company.as_str()),
            ("FileVersion", version.as_str()),
            ("ProductVersion", version.as_str()),
            ("OriginalFilename", info.file.as_str()),
            ("InternalName", info.name.as_str()),
        ] {
            table.strings.insert(k.to_owned(), v.to_owned());
        }
        table.strings.shift_remove("LegalCopyright");
    }
    res.set_version_info(&vi).map_err(|e| e.to_string())?;
    image
        .set_resource_directory(res)
        .map_err(|e| e.to_string())?;
    image.write_file(exe).map_err(|e| e.to_string())
}

#[cfg(unix)]
fn make_executable(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// On Windows there is no executable bit; a Linux or macOS build copied from here needs
/// `chmod +x` there (archives made on Windows usually keep no permissions).
#[cfg(not(unix))]
fn make_executable(_: &Path) -> Result<(), String> {
    Ok(())
}

fn info_plist(name: &str, version: &str) -> String {
    let escaped = name
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let id: String = name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_lowercase();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>{escaped}</string>
    <key>CFBundleDisplayName</key>
    <string>{escaped}</string>
    <key>CFBundleExecutable</key>
    <string>{escaped}</string>
    <key>CFBundleIdentifier</key>
    <string>games.umbara.{id}</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>{version}</string>
    <key>CFBundleVersion</key>
    <string>{version}</string>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every place a GUID could be is looked up: alone, quoted, inside a longer run of hex
    /// digits; nothing shorter, and no capitals (GUIDs are made lowercase).
    #[test]
    fn guid_windows_find_every_place_a_guid_could_be() {
        let g = "0123456789abcdef0123456789abcdef";
        let mut found = Vec::new();
        let text = format!(
            "base_map: \"{g}\", short: \"abc\", upper: \"{}\", run: \"f{g}\"",
            g.to_uppercase()
        );
        guid_windows(&text, &mut |w| found.push(w.to_owned()));
        assert_eq!(found.iter().filter(|w| *w == g).count(), 2, "{found:?}");
        assert_eq!(
            found.len(),
            3,
            "the run's two windows and the first: {found:?}"
        );
        assert!(is_plain_guid(g));
        assert!(!is_plain_guid("builtin:cube"));
    }
}
