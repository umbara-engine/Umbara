//! A project's assets: every file under `Assets/` gets a `.meta` file beside it holding its
//! GUID, which is how scenes refer to it, so files can be moved or renamed (with their
//! `.meta`) without breaking anything. Importers read images and glTF models; the cache keeps
//! what was read until the file changes.
//!
//! Assets come from an [`AssetSource`]: the project's files in the editor ([`AssetDb`]), a
//! built game's [`pak::Pak`] in the player.

pub mod audio;
pub mod blender;
pub mod generated;
mod gltf_io;
pub mod graph;
pub mod identity;
pub mod import;
pub mod library;
pub mod lightmap;
pub mod lut;
pub mod material;
pub mod mesh;
pub mod model_file;
pub mod modeling;
pub mod occlusion;
#[cfg(feature = "import")]
pub mod package;
pub mod pak;
pub mod profile;
pub mod psd;
pub mod shader;
pub mod svg;
pub mod testing;
pub mod tga;
mod tiff;
pub mod vertex_cache;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

pub use audio::{AudioCompression, AudioImport};
pub use import::{
    ChannelProperty, ModelAnimation, ModelCamera, ModelChannel, ModelClip, ModelData, ModelForward,
    ModelImport, ModelLight, ModelLightKind, ModelMaterial, ModelMesh, ModelNode, ModelSkin,
    NormalsImport,
};
pub use library::{ImportCache, ImportJob, ImportKind};
pub use material::BackFaces;
pub use material::TextureCompression;
pub use material::{
    MaterialData, RenderTextureData, SurfaceMode, TextureFilter, TextureImport, TextureKind,
    TextureWrap,
};
pub use mesh::{BcFormat, BcImage, ImageData, MeshData, Meshlet};
pub use shader::{PropertyDecl, PropertyKind, PropertyValue, ShaderDecl, ShaderError};

/// What kind of asset a file is, from its extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AssetKind {
    Scene,
    Prefab,
    /// Input actions (`.uinput`): maps, actions and bindings.
    InputActions,
    /// A material (`.umat`).
    Material,
    /// A shader (`.ushader`): a WGSL surface function and its properties.
    Shader,
    /// A shader graph (`.ushadergraph`): nodes that make a shader.
    ShaderGraph,
    /// A render texture (`.urt`): an image cameras draw into.
    RenderTexture,
    /// A reflection probe's baked image (`.uprobe`).
    Probe,
    /// A scene's baked occlusion culling (`.uocc`): what's seen from where.
    Occlusion,
    /// A scene's baked lightmaps (`.ulmap`): light that bounced round it.
    Lightmap,
    /// A scene's baked navmesh (`.unav`): where agents can walk.
    NavMesh,
    /// A project's graphics settings (`.ugraphics`).
    GraphicsSettings,
    /// A project's physics settings (`.uphysics`).
    PhysicsSettings,
    /// A post-processing profile (`.upost`).
    PostProfile,
    /// A physics material (`.uphysmat`): friction and bounciness.
    PhysicsMaterial,
    /// An animation clip (`.uanim`): keyframed values over time.
    AnimationClip,
    /// An animator controller (`.uanimator`): states of clips and transitions.
    Animator,
    Script,
    /// A WebAssembly module (`.wasm`): a script compiled from another language.
    WasmModule,
    /// A terrain's data (`.uterrain`): heights, splat map, layers.
    TerrainData,
    /// A vertex cache (`.pc2`): where a mesh's vertices are, sample by sample.
    VertexCache,
    Texture,
    Model,
    Audio,
    /// A font (`.ttf`, `.otf`), for interface text.
    Font,
    /// A data file scripts read (`.json`, `.csv`, `.txt`).
    Data,
    /// A text style sheet (`.utextstyle`): named styles, fonts and sprites for rich text.
    TextStyle,
    Other,
}

impl AssetKind {
    pub fn of(path: &Path) -> AssetKind {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        match ext.as_str() {
            "uscene" => AssetKind::Scene,
            "uprefab" => AssetKind::Prefab,
            "uinput" => AssetKind::InputActions,
            "umat" => AssetKind::Material,
            "ushader" => AssetKind::Shader,
            "ushadergraph" => AssetKind::ShaderGraph,
            "urt" => AssetKind::RenderTexture,
            "uprobe" => AssetKind::Probe,
            "uocc" => AssetKind::Occlusion,
            "ulmap" => AssetKind::Lightmap,
            "unav" => AssetKind::NavMesh,
            "ugraphics" => AssetKind::GraphicsSettings,
            "uphysics" => AssetKind::PhysicsSettings,
            "upost" => AssetKind::PostProfile,
            "uphysmat" => AssetKind::PhysicsMaterial,
            "uanim" => AssetKind::AnimationClip,
            "uanimator" => AssetKind::Animator,
            // A visual script is compiled to Luau as it's read: a script like any other.
            "luau" | "lua" | "uscriptgraph" => AssetKind::Script,
            "wasm" => AssetKind::WasmModule,
            "uterrain" => AssetKind::TerrainData,
            "pc2" => AssetKind::VertexCache,
            "png" | "jpg" | "jpeg" | "tga" | "bmp" | "gif" | "webp" | "tif" | "tiff" | "qoi"
            | "dds" | "hdr" | "exr" | "psd" | "psb" | "svg" | "cube" => AssetKind::Texture,
            "gltf" | "glb" | "fbx" | "obj" | "blend" => AssetKind::Model,
            // A synth (`.usynth`) plays wherever a recorded clip does.
            "wav" | "ogg" | "mp3" | "flac" | "aif" | "aiff" | "m4a" | "usynth" => AssetKind::Audio,
            "ttf" | "otf" | "ufont" => AssetKind::Font,
            "utextstyle" => AssetKind::TextStyle,
            "json" | "csv" | "txt" => AssetKind::Data,
            _ => AssetKind::Other,
        }
    }
}

/// Whether `path` is a synth's file (`.usynth`): an audio clip made as it plays, kept as it is
/// (no import settings).
pub fn is_synth(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("usynth"))
}

/// Whether the file of an asset of `kind` at `path` names the assets it uses by GUID in its
/// text: scenes, prefabs, materials, profiles, settings, animators, clips (a flipbook's
/// textures), graphs, scripts, text styles, font families and synthesizers (their samples).
/// What a build reads to find what it packs, and what finding an asset's users reads.
pub fn names_assets(kind: AssetKind, path: &Path) -> bool {
    matches!(
        kind,
        AssetKind::Scene
            | AssetKind::Prefab
            | AssetKind::Material
            | AssetKind::PostProfile
            | AssetKind::GraphicsSettings
            | AssetKind::PhysicsSettings
            | AssetKind::PhysicsMaterial
            | AssetKind::Animator
            | AssetKind::AnimationClip
            | AssetKind::ShaderGraph
            | AssetKind::Script
            | AssetKind::TextStyle
    ) || is_synth(path)
        || (kind == AssetKind::Font
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("ufont")))
}

#[derive(Clone, Debug)]
pub struct AssetInfo {
    pub guid: String,
    pub path: PathBuf,
    pub kind: AssetKind,
    /// The file's or its `.meta`'s last change, whichever is later.
    pub modified: Option<SystemTime>,
    /// How it's imported, if it's a texture.
    pub texture: TextureImport,
    /// How it's imported, if it's a model.
    pub model: ModelImport,
    /// How it's imported, if it's an audio clip.
    pub audio: AudioImport,
}

impl AssetInfo {
    /// The file's name without its extension.
    pub fn name(&self) -> String {
        self.path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

/// Where imported assets are read from.
pub trait AssetSource {
    fn load_model(&self, guid: &str) -> Result<ModelData, String>;
    fn load_image(&self, guid: &str) -> Result<ImageData, String>;
    fn load_material(&self, guid: &str) -> Result<MaterialData, String>;
    /// How a texture is imported.
    fn texture_import(&self, guid: &str) -> TextureImport;
    fn load_render_texture(&self, guid: &str) -> Result<RenderTextureData, String>;
    /// A baked reflection probe, as its file holds it.
    fn load_probe(&self, guid: &str) -> Result<Vec<u8>, String>;
    /// A text asset (settings, post-processing profiles) as its file holds it.
    fn load_text(&self, guid: &str) -> Result<String, String>;
    /// An audio clip's file, as it is (the audio engine decodes it).
    fn load_audio(&self, guid: &str) -> Result<Vec<u8>, String> {
        Err(format!("no audio clip {guid}"))
    }
    /// A font's file, as it is.
    fn load_font(&self, guid: &str) -> Result<Vec<u8>, String> {
        Err(format!("no font {guid}"))
    }
    /// An SVG texture's file, as it is (to draw it sharp at any size); other textures have
    /// none.
    fn load_vector(&self, guid: &str) -> Result<Vec<u8>, String> {
        Err(format!("no SVG image {guid}"))
    }
    /// A vertex cache's file (`.pc2`).
    fn load_vertex_cache(&self, guid: &str) -> Result<Vec<u8>, String> {
        Err(format!("no vertex cache {guid}"))
    }
    /// A scene's baked occlusion culling, as its file holds it.
    fn load_occlusion(&self, guid: &str) -> Result<Vec<u8>, String> {
        Err(format!("no occlusion data {guid}"))
    }
    /// A scene's baked lightmaps' bytes (`.ulmap`).
    fn load_lightmap(&self, guid: &str) -> Result<Vec<u8>, String> {
        Err(format!("no lightmap {guid}"))
    }
    /// A scene's baked navmesh's bytes (`.unav`).
    fn load_navmesh(&self, guid: &str) -> Result<Vec<u8>, String> {
        Err(format!("no navmesh {guid}"))
    }
    /// A terrain's data's bytes (`.uterrain`).
    fn load_terrain(&self, guid: &str) -> Result<Vec<u8>, String> {
        Err(format!("no terrain data {guid}"))
    }
    /// The model or image file `guid` as an import another thread can run, if the source has
    /// files (not a pak).
    fn import_job(&self, _guid: &str, _kind: ImportKind) -> Option<ImportJob> {
        None
    }
}

impl AssetSource for AssetDb {
    fn load_model(&self, guid: &str) -> Result<ModelData, String> {
        match self.get(guid) {
            Some(a) if a.kind == AssetKind::Model => match &self.import_cache {
                Some(c) => c.model(guid, &a.path, &a.model),
                None => import::load_model(&a.path).map(|m| m.with_import(&a.model)),
            },
            Some(a) => Err(format!("{} is not a model", a.path.display())),
            None => Err(format!("no asset {guid}")),
        }
    }

    fn load_image(&self, guid: &str) -> Result<ImageData, String> {
        match self.get(guid) {
            Some(a) if a.kind == AssetKind::Texture => match &self.import_cache {
                Some(c) => c.image(guid, &a.path),
                None => import::load_image(&a.path),
            },
            _ => Err(format!("no texture {guid}")),
        }
    }

    fn load_material(&self, guid: &str) -> Result<MaterialData, String> {
        match self.get(guid) {
            Some(a) if a.kind == AssetKind::Material => std::fs::read_to_string(&a.path)
                .map_err(|e| e.to_string())
                .and_then(|t| MaterialData::from_ron(&t))
                .map_err(|e| format!("{}: {e}", a.path.display())),
            _ => Err(format!("no material {guid}")),
        }
    }

    fn texture_import(&self, guid: &str) -> TextureImport {
        self.get(guid).map(|a| a.texture).unwrap_or_default()
    }

    fn load_vector(&self, guid: &str) -> Result<Vec<u8>, String> {
        match self.get(guid) {
            Some(a) if a.kind == AssetKind::Texture && is_svg_path(&a.path) => {
                std::fs::read(&a.path).map_err(|e| format!("{}: {e}", a.path.display()))
            }
            _ => Err(format!("no SVG image {guid}")),
        }
    }

    fn load_render_texture(&self, guid: &str) -> Result<RenderTextureData, String> {
        match self.get(guid) {
            Some(a) if a.kind == AssetKind::RenderTexture => std::fs::read_to_string(&a.path)
                .map_err(|e| e.to_string())
                .and_then(|t| RenderTextureData::from_ron(&t))
                .map_err(|e| format!("{}: {e}", a.path.display())),
            _ => Err(format!("no render texture {guid}")),
        }
    }

    fn load_probe(&self, guid: &str) -> Result<Vec<u8>, String> {
        match self.get(guid) {
            Some(a) if a.kind == AssetKind::Probe => {
                std::fs::read(&a.path).map_err(|e| e.to_string())
            }
            _ => Err(format!("no reflection probe {guid}")),
        }
    }

    fn load_vertex_cache(&self, guid: &str) -> Result<Vec<u8>, String> {
        match self.get(guid) {
            Some(a) if a.kind == AssetKind::VertexCache => {
                std::fs::read(&a.path).map_err(|e| e.to_string())
            }
            _ => Err(format!("no vertex cache {guid}")),
        }
    }

    fn load_occlusion(&self, guid: &str) -> Result<Vec<u8>, String> {
        match self.get(guid) {
            Some(a) if a.kind == AssetKind::Occlusion => {
                std::fs::read(&a.path).map_err(|e| e.to_string())
            }
            _ => Err(format!("no occlusion data {guid}")),
        }
    }

    fn load_navmesh(&self, guid: &str) -> Result<Vec<u8>, String> {
        match self.get(guid) {
            Some(a) if a.kind == AssetKind::NavMesh => {
                std::fs::read(&a.path).map_err(|e| e.to_string())
            }
            _ => Err(format!("no navmesh {guid}")),
        }
    }

    fn load_lightmap(&self, guid: &str) -> Result<Vec<u8>, String> {
        match self.get(guid) {
            Some(a) if a.kind == AssetKind::Lightmap => {
                std::fs::read(&a.path).map_err(|e| e.to_string())
            }
            _ => Err(format!("no lightmap {guid}")),
        }
    }

    fn load_terrain(&self, guid: &str) -> Result<Vec<u8>, String> {
        match self.get(guid) {
            Some(a) if a.kind == AssetKind::TerrainData => {
                std::fs::read(&a.path).map_err(|e| e.to_string())
            }
            _ => Err(format!("no terrain data {guid}")),
        }
    }

    fn load_text(&self, guid: &str) -> Result<String, String> {
        match self.get(guid) {
            Some(a) => {
                std::fs::read_to_string(&a.path).map_err(|e| format!("{}: {e}", a.path.display()))
            }
            None => Err(format!("no asset {guid}")),
        }
    }

    /// The clip as its import settings make it (converted once, then from the import cache);
    /// a synth's file as it is.
    fn load_audio(&self, guid: &str) -> Result<Vec<u8>, String> {
        match self.get(guid) {
            Some(a) if a.kind == AssetKind::Audio && is_synth(&a.path) => {
                std::fs::read(&a.path).map_err(|e| format!("{}: {e}", a.path.display()))
            }
            Some(a) if a.kind == AssetKind::Audio => match &self.import_cache {
                Some(cache) => cache.audio(guid, &a.path, &a.audio),
                None => {
                    let bytes =
                        std::fs::read(&a.path).map_err(|e| format!("{}: {e}", a.path.display()))?;
                    audio::apply(&bytes, &a.audio).map_err(|e| format!("{}: {e}", a.path.display()))
                }
            },
            Some(a) => Err(format!("{} is not an audio clip", a.path.display())),
            None => Err(format!("no asset {guid}")),
        }
    }

    fn load_font(&self, guid: &str) -> Result<Vec<u8>, String> {
        match self.get(guid) {
            Some(a) if a.kind == AssetKind::Font => {
                std::fs::read(&a.path).map_err(|e| format!("{}: {e}", a.path.display()))
            }
            Some(a) => Err(format!("{} is not a font", a.path.display())),
            None => Err(format!("no asset {guid}")),
        }
    }

    fn import_job(&self, guid: &str, kind: ImportKind) -> Option<ImportJob> {
        let a = self.get(guid)?;
        let ok = match kind {
            ImportKind::Model => a.kind == AssetKind::Model,
            ImportKind::Image => a.kind == AssetKind::Texture,
        };
        ok.then(|| ImportJob {
            guid: guid.to_owned(),
            path: a.path.clone(),
            kind,
            cache: self.import_cache.clone(),
            max_size: a.texture.max_size,
            model: a.model.clone(),
        })
    }
}

#[derive(Serialize, Deserialize)]
struct Meta {
    guid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    texture: Option<TextureImport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<ModelImport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    audio: Option<AudioImport>,
}

pub const META_EXT: &str = "meta";

/// The first GUID a `.meta`'s text names (`guid = "…"`), even when the rest doesn't read.
fn guid_in(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let rest = line
            .trim()
            .strip_prefix("guid")?
            .trim_start()
            .strip_prefix('=')?;
        let g = rest.trim().trim_matches('"');
        (!g.is_empty() && g.chars().all(|c| c.is_ascii_hexdigit() || c == '-'))
            .then(|| g.to_owned())
    })
}

/// `path` without Windows' verbatim prefix (`\\?\C:\…`, `\\?\UNC\server\…`), which
/// [`std::fs::canonicalize`] gives: the path as the rest of the system (a file watcher, the
/// editor) names it. Other paths are as they are.
pub fn plain_path(path: &Path) -> PathBuf {
    let Some(s) = path.to_str() else {
        return path.to_owned();
    };
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    match s.strip_prefix(r"\\?\") {
        // A drive's path (`C:\…`), not a volume's GUID or a device's.
        Some(rest) if rest.len() >= 2 && rest.as_bytes()[1] == b':' => PathBuf::from(rest),
        _ => path.to_owned(),
    }
}

/// The `.meta` file that goes with `path`.
/// A new image's `.meta`, written before the project finds it: how it's to be imported (its
/// GUID given when it's found).
pub fn write_texture_meta(path: &Path, settings: TextureImport) -> Result<(), String> {
    let text = toml::to_string(&Meta {
        guid: String::new(),
        texture: Some(settings),
        model: None,
        audio: None,
    })
    .map_err(|e| e.to_string())?;
    write_atomic(meta_path(path), text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Whether `write_atomic` put the whole file in place and left nothing beside it.
#[cfg(test)]
#[test]
fn atomic_writes_leave_the_file_alone() {
    let dir = std::env::temp_dir().join(format!("umbara_atomic_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let file = dir.join("Main.scene");
    let _ = std::fs::write(&file, "old, and longer than the new");
    assert!(write_atomic(&file, "new").is_ok());
    assert_eq!(std::fs::read_to_string(&file).ok().as_deref(), Some("new"));
    assert_eq!(std::fs::read_dir(&dir).map(|d| d.count()).unwrap_or(0), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

pub fn meta_path(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".");
    s.push(META_EXT);
    PathBuf::from(s)
}

/// Writes `contents` to `path` whole or not at all: into a hidden file beside it, then put in
/// its place. A crash or a full disk midway leaves the old file as it was, and what watches
/// the folder never reads it half written. The new file is on the disk before it takes the
/// old one's place (a power cut can't leave an empty file where the scene was).
pub fn write_atomic(path: impl AsRef<Path>, contents: impl AsRef<[u8]>) -> std::io::Result<()> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = path.as_ref();
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(
        ".{name}.{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let written = std::fs::File::create(&tmp).and_then(|mut f| {
        f.write_all(contents.as_ref())?;
        f.sync_all()
    });
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        // Some file systems won't put one file over another (or it's held open): written
        // in place then.
        Err(_) => {
            let _ = std::fs::remove_file(&tmp);
            std::fs::write(path, contents)
        }
    }
}

fn new_guid() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// Writes a new asset file (its folders made) and its `.meta` with a new GUID, which it
/// returns: so what refers to it can be written at once, before the database looks again.
pub fn write_new_asset(path: &Path, contents: impl AsRef<[u8]>) -> Result<String, String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    write_atomic(path, contents).map_err(|e| format!("{}: {e}", path.display()))?;
    let guid = new_guid();
    let meta = toml::to_string(&Meta {
        guid: guid.clone(),
        texture: None,
        model: None,
        audio: None,
    })
    .map_err(|e| e.to_string())?;
    let mp = meta_path(path);
    write_atomic(&mp, meta).map_err(|e| format!("{}: {e}", mp.display()))?;
    Ok(guid)
}

/// The assets of a project, by GUID and by path.
#[derive(Default)]
pub struct AssetDb {
    root: PathBuf,
    assets: Vec<AssetInfo>,
    by_guid: HashMap<String, usize>,
    by_path: HashMap<PathBuf, usize>,
    /// Where imports are kept between sessions (`Library/Imported`); none: imported each time.
    import_cache: Option<ImportCache>,
    /// Goes up when a refresh finds assets added, removed, moved or changed.
    revision: u64,
    /// `.meta` files' text as last read, by path, with their time: read again only when it
    /// changes (a refresh looks at every one).
    meta_texts: HashMap<PathBuf, (Option<SystemTime>, String)>,
}

/// What a refresh found: assets whose file changed (to be read again) and problems.
#[derive(Default, Debug)]
pub struct Refresh {
    pub changed: Vec<String>,
    pub errors: Vec<String>,
    /// What was fixed but may be a mistake (often from version control): `.meta` files left
    /// without their file, or two files with one GUID.
    pub warnings: Vec<String>,
}

impl AssetDb {
    pub fn open(root: &Path) -> (AssetDb, Refresh) {
        let mut db = AssetDb {
            root: root.to_owned(),
            ..Default::default()
        };
        let r = db.refresh();
        (db, r)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// What goes up when a refresh finds assets added, removed, moved or changed.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Keeps imported models and images in `dir` (see [`library`]), or not.
    pub fn set_import_cache(&mut self, dir: Option<PathBuf>) {
        self.import_cache = dir.map(ImportCache::new);
    }

    /// Scans `Assets/` again: new files get a `.meta`, `.meta` files whose file is gone are
    /// removed, and modified files are reported.
    pub fn refresh(&mut self) -> Refresh {
        let mut out = Refresh::default();
        let mut files = Vec::new();
        let mut metas = Vec::new();
        walk(&self.root, &mut files, &mut metas);
        // Where two files carry one GUID (a file copied with its .meta), the first looked at
        // keeps it: so those already known come first, then the shorter path (a copy's name
        // is mostly its original's and more: "Rock - Copy.png", "Rock (1).png"), then by name.
        // The directory's own order (which differs between systems) never decides.
        files.sort_by_cached_key(|p| {
            (
                !self.by_path.contains_key(p),
                p.as_os_str().len(),
                p.clone(),
            )
        });
        let old: HashMap<String, Option<SystemTime>> = self
            .assets
            .iter()
            .map(|a| (a.guid.clone(), a.modified))
            .collect();
        let mut assets = Vec::with_capacity(files.len());
        let mut seen: HashMap<String, PathBuf> = HashMap::new();
        let mut unreadable: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
        let shown = |p: &Path| {
            p.strip_prefix(&self.root)
                .unwrap_or(p)
                .to_string_lossy()
                .replace('\\', "/")
        };
        let mtime = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        let mut meta_texts = HashMap::new();
        for path in files {
            let meta = meta_path(&path);
            // Its text as last read while its time stays the same.
            let meta_time = mtime(&meta);
            let text = match self.meta_texts.remove(&meta) {
                Some((t, text)) if t.is_some() && t == meta_time => Some(text),
                _ => std::fs::read_to_string(&meta).ok(),
            };
            if let Some(t) = &text {
                meta_texts.insert(meta.clone(), (meta_time, t.clone()));
            }
            let read = text.as_deref().and_then(|t| toml::from_str::<Meta>(t).ok());
            // A .meta that doesn't read (conflict markers from a merge, a typo) keeps the GUID
            // it names, and is left as it is for its owner to fix: a new GUID would break
            // everything that refers to the asset.
            let read = match (read, text.as_deref().map(guid_in)) {
                (Some(m), _) => Some(m),
                (None, Some(Some(guid))) => {
                    out.warnings.push(format!(
                        "{} can't be read (a merge conflict?): {} keeps its GUID, with default \
                         import settings until the file is fixed",
                        shown(&meta),
                        shown(&path)
                    ));
                    unreadable.insert(path.clone());
                    Some(Meta {
                        guid,
                        texture: None,
                        model: None,
                        audio: None,
                    })
                }
                _ => None,
            };
            let texture = read
                .as_ref()
                .and_then(|m| m.texture)
                .unwrap_or_else(|| TextureImport::for_path(&path));
            let model = read
                .as_ref()
                .and_then(|m| m.model.clone())
                .unwrap_or_default();
            let audio = read.as_ref().and_then(|m| m.audio).unwrap_or_default();
            if let Some(m) = &read
                && let Some(first) = seen.get(&m.guid)
            {
                out.warnings.push(format!(
                    "{} has the GUID of {} (a copy, or a merge that took both?): it gets a \
                     new one, and what pointed at the GUID keeps pointing at {}",
                    shown(&path),
                    shown(first),
                    shown(first)
                ));
            }
            let guid = match read {
                // A copied file comes with a copy of the .meta: the copy gets a GUID of its own.
                Some(m) if !m.guid.is_empty() && !seen.contains_key(&m.guid) => m.guid,
                // Not rewritten while it's unreadable (the owner fixes it).
                Some(_) if unreadable.contains(&path) => new_guid(),
                read => {
                    let guid = new_guid();
                    // A copy keeps the import settings it was copied with.
                    let read = read.unwrap_or(Meta {
                        guid: String::new(),
                        texture: None,
                        model: None,
                        audio: None,
                    });
                    let text = toml::to_string(&Meta {
                        guid: guid.clone(),
                        texture: read.texture,
                        model: read.model,
                        audio: read.audio,
                    })
                    .unwrap_or_default();
                    if let Err(e) = write_atomic(&meta, text) {
                        out.errors.push(format!("{}: {e}", meta.display()));
                    }
                    guid
                }
            };
            seen.insert(guid.clone(), path.clone());
            let modified = mtime(&path).max(mtime(&meta));
            if old.get(&guid).is_some_and(|m| *m != modified) {
                out.changed.push(guid.clone());
            }
            assets.push(AssetInfo {
                guid,
                kind: AssetKind::of(&path),
                path,
                modified,
                texture,
                model,
                audio,
            });
        }
        // Orphaned .meta files: their asset is gone.
        for meta in metas {
            let file = meta.with_extension("");
            if !file.exists() && std::fs::remove_file(&meta).is_ok() {
                out.warnings.push(format!(
                    "Removed {}: its file is gone (deleted, or the .meta was committed \
                     without it)",
                    shown(&meta)
                ));
            }
        }
        assets.sort_by(|a, b| a.path.cmp(&b.path));
        let same = self.assets.len() == assets.len()
            && self
                .assets
                .iter()
                .zip(&assets)
                .all(|(a, b)| a.path == b.path && a.guid == b.guid);
        if !same || !out.changed.is_empty() {
            self.revision += 1;
        }
        self.by_guid = assets
            .iter()
            .enumerate()
            .map(|(i, a)| (a.guid.clone(), i))
            .collect();
        self.by_path = assets
            .iter()
            .enumerate()
            .map(|(i, a)| (a.path.clone(), i))
            .collect();
        self.assets = assets;
        self.meta_texts = meta_texts;
        out
    }

    /// Where imports and cooked build results are kept between sessions, if anywhere.
    pub fn import_cache(&self) -> Option<&ImportCache> {
        self.import_cache.as_ref()
    }

    /// Changes how a texture is imported (written to its `.meta`; the next refresh reads it
    /// again).
    pub fn set_texture_import(
        &mut self,
        guid: &str,
        settings: TextureImport,
    ) -> Result<(), String> {
        let Some(&i) = self.by_guid.get(guid) else {
            return Err(format!("no asset {guid}"));
        };
        self.assets[i].texture = settings;
        self.write_meta(i)
    }

    /// Changes how a model is imported (written to its `.meta`; the next refresh reads it
    /// again).
    pub fn set_model_import(&mut self, guid: &str, settings: ModelImport) -> Result<(), String> {
        let Some(&i) = self.by_guid.get(guid) else {
            return Err(format!("no asset {guid}"));
        };
        self.assets[i].model = settings;
        self.write_meta(i)
    }

    /// Changes how an audio clip is imported (written to its `.meta`; the next refresh reads
    /// it again).
    pub fn set_audio_import(&mut self, guid: &str, settings: AudioImport) -> Result<(), String> {
        let Some(&i) = self.by_guid.get(guid) else {
            return Err(format!("no asset {guid}"));
        };
        self.assets[i].audio = settings;
        self.write_meta(i)
    }

    /// Writes asset `i`'s `.meta`: its GUID and the import settings that apply to it.
    fn write_meta(&self, i: usize) -> Result<(), String> {
        let a = &self.assets[i];
        let meta = meta_path(&a.path);
        let text = toml::to_string(&Meta {
            guid: a.guid.clone(),
            texture: (a.kind == AssetKind::Texture).then_some(a.texture),
            model: (a.kind == AssetKind::Model && a.model != ModelImport::default())
                .then_some(a.model.clone()),
            audio: (a.kind == AssetKind::Audio
                && !is_synth(&a.path)
                && a.audio != AudioImport::default())
            .then_some(a.audio),
        })
        .map_err(|e| e.to_string())?;
        write_atomic(&meta, text).map_err(|e| format!("{}: {e}", meta.display()))
    }

    pub fn get(&self, guid: &str) -> Option<&AssetInfo> {
        self.by_guid.get(guid).and_then(|&i| self.assets.get(i))
    }

    /// The assets that refer to any of `guids`, by path: those naming them by GUID (see
    /// [`names_assets`]), scripts naming them by GUID, (data files) by their path or (other
    /// scripts) by their name, and models whose import puts them in place of their own
    /// materials. A terrain's data names its layers' pictures in a binary header, which this
    /// crate doesn't read: callers look there themselves. The assets in `guids` themselves
    /// aren't listed.
    pub fn references(&self, guids: &[String]) -> Vec<PathBuf> {
        let wanted: std::collections::HashSet<&str> = guids.iter().map(String::as_str).collect();
        let data_paths: Vec<String> = self
            .assets
            .iter()
            .filter(|a| a.kind == AssetKind::Data && wanted.contains(a.guid.as_str()))
            .filter_map(|a| a.path.strip_prefix(&self.root).ok())
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .collect();
        // Scripts other scripts name: by their name, quoted (`add_component("Inventory")`,
        // `require("./Inventory")`).
        let script_names: Vec<String> = self
            .assets
            .iter()
            .filter(|a| a.kind == AssetKind::Script && wanted.contains(a.guid.as_str()))
            .filter_map(|a| a.path.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
        let names_script = |text: &str| {
            script_names.iter().any(|name| {
                ['"', '\'', '`'].iter().any(|q| {
                    text.contains(&format!("{q}{name}{q}")) || text.contains(&format!("/{name}{q}"))
                })
            })
        };
        let mut out: Vec<PathBuf> = self
            .assets
            .iter()
            .filter(|a| !wanted.contains(a.guid.as_str()))
            .filter(|a| {
                if a.kind == AssetKind::Model
                    && a.model.remap.values().any(|g| wanted.contains(g.as_str()))
                {
                    return true;
                }
                if !names_assets(a.kind, &a.path) {
                    return false;
                }
                let Ok(text) = std::fs::read_to_string(&a.path) else {
                    return false;
                };
                wanted.iter().any(|g| !g.is_empty() && text.contains(g))
                    || (a.kind == AssetKind::Script
                        && (data_paths.iter().any(|p| text.contains(p.as_str()))
                            || names_script(&text)))
            })
            .map(|a| a.path.clone())
            .collect();
        out.sort();
        out
    }

    /// The GUIDs of the asset at `path`, or of every asset under it (a folder).
    pub fn guids_under(&self, path: &Path) -> Vec<String> {
        self.assets
            .iter()
            .filter(|a| a.path == path || a.path.starts_with(path))
            .map(|a| a.guid.clone())
            .collect()
    }

    pub fn path(&self, guid: &str) -> Option<&Path> {
        self.get(guid).map(|a| a.path.as_path())
    }

    pub fn guid(&self, path: &Path) -> Option<&str> {
        self.by_path
            .get(path)
            .and_then(|&i| self.assets.get(i))
            .map(|a| a.guid.as_str())
    }

    pub fn all(&self) -> &[AssetInfo] {
        &self.assets
    }

    pub fn of_kind(&self, kind: AssetKind) -> impl Iterator<Item = &AssetInfo> {
        self.assets.iter().filter(move |a| a.kind == kind)
    }
}

/// Files and `.meta` files under `dir`, skipping hidden ones.
fn walk(dir: &Path, files: &mut Vec<PathBuf>, metas: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            walk(&path, files, metas);
        } else if path.extension().is_some_and(|e| e == META_EXT) {
            metas.push(path);
        } else {
            files.push(path);
        }
    }
}

/// Moves a file to the trash together with its `.meta`.
#[cfg(feature = "import")]
pub fn trash(path: &Path) -> Result<(), String> {
    trash::delete(path).map_err(|e| e.to_string())?;
    let meta = meta_path(path);
    if meta.exists() {
        let _ = trash::delete(&meta);
    }
    Ok(())
}

/// A number no asset cache's generation has had (so two caches' never match by chance).
fn next_generation() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Imported assets, read once and kept until their file changes.
#[derive(Default)]
pub struct AssetCache {
    models: HashMap<String, Result<Arc<ModelData>, String>>,
    images: HashMap<String, Result<Arc<ImageData>, String>>,
    materials: HashMap<String, Result<Arc<MaterialData>, String>>,
    render_textures: HashMap<String, Option<RenderTextureData>>,
    probes: HashMap<String, Option<Arc<Vec<u8>>>>,
    /// Simplified meshes (`ref@level`).
    lods: HashMap<String, Arc<MeshData>>,
    texts: HashMap<String, Option<Arc<String>>>,
    shaders: HashMap<String, Result<Arc<ShaderDecl>, ShaderError>>,
    audio: HashMap<String, Option<Arc<Vec<u8>>>>,
    fonts: HashMap<String, Option<Arc<Vec<u8>>>>,
    /// Imports models and images on other threads, when on ([`AssetCache::import_in_background`]).
    importer: Option<library::Importer>,
    /// Goes up whenever what the cache holds changes for something made from it: an import
    /// finishing in the background, a file forgotten, another cache's assets taken in. Not a
    /// first read: whatever needed it would have read it then (it made each lazy load, a
    /// texture shown for the first time, resolve every material and batch again).
    generation: u64,
    /// Models' import warnings, to be told.
    warnings: Vec<String>,
    /// What was read before the scene changed ([`AssetCache::set_aside`]): taken back when
    /// read again, let go with the rest ([`AssetCache::let_go`]).
    aside: Aside,
    /// The generated assets read while [`AssetCache::watch_generated`] watches.
    generated_read: Vec<String>,
    watching: u32,
}

/// What an [`AssetCache`] holds, set aside.
#[derive(Default)]
struct Aside {
    models: HashMap<String, Result<Arc<ModelData>, String>>,
    images: HashMap<String, Result<Arc<ImageData>, String>>,
    materials: HashMap<String, Result<Arc<MaterialData>, String>>,
    render_textures: HashMap<String, Option<RenderTextureData>>,
    probes: HashMap<String, Option<Arc<Vec<u8>>>>,
    lods: HashMap<String, Arc<MeshData>>,
    texts: HashMap<String, Option<Arc<String>>>,
    shaders: HashMap<String, Result<Arc<ShaderDecl>, ShaderError>>,
    audio: HashMap<String, Option<Arc<Vec<u8>>>>,
    fonts: HashMap<String, Option<Arc<Vec<u8>>>>,
}

impl Aside {
    /// Forgets `g` (its file changed).
    fn forget(&mut self, g: &str) {
        self.models.remove(g);
        self.images.remove(g);
        self.materials.remove(g);
        self.render_textures.remove(g);
        self.probes.remove(g);
        self.texts.remove(g);
        self.shaders.remove(g);
        self.audio.remove(g);
        self.fonts.remove(g);
        self.lods.retain(|r, _| !r.starts_with(g));
    }

    fn len(&self) -> usize {
        self.models.len()
            + self.images.len()
            + self.materials.len()
            + self.render_textures.len()
            + self.probes.len()
            + self.lods.len()
            + self.texts.len()
            + self.shaders.len()
            + self.audio.len()
            + self.fonts.len()
    }
}

/// `key` taken back from `aside` into `held`, if it's there and not held.
fn back<V>(held: &mut HashMap<String, V>, aside: &mut HashMap<String, V>, key: &str) {
    if !aside.is_empty()
        && !held.contains_key(key)
        && let Some(v) = aside.remove(key)
    {
        held.insert(key.to_owned(), v);
    }
}

impl AssetCache {
    /// Sets aside everything read so far (a scene changes): what's read again before
    /// [`AssetCache::let_go`] is taken back as it was, not read again; the rest is let go
    /// then. What only the last scene read doesn't stay for the rest of the game.
    pub fn set_aside(&mut self) {
        fn put<V>(from: &mut HashMap<String, V>, into: &mut HashMap<String, V>) {
            if into.is_empty() {
                std::mem::swap(from, into);
            } else {
                into.extend(from.drain());
            }
        }
        let a = &mut self.aside;
        put(&mut self.models, &mut a.models);
        put(&mut self.images, &mut a.images);
        put(&mut self.materials, &mut a.materials);
        put(&mut self.render_textures, &mut a.render_textures);
        put(&mut self.probes, &mut a.probes);
        put(&mut self.lods, &mut a.lods);
        put(&mut self.texts, &mut a.texts);
        put(&mut self.shaders, &mut a.shaders);
        put(&mut self.audio, &mut a.audio);
        put(&mut self.fonts, &mut a.fonts);
    }

    /// Lets go of what [`AssetCache::set_aside`] set aside and nothing read since (what the
    /// scene before needed, the scene now doesn't). Returns how many assets that was.
    pub fn let_go(&mut self) -> usize {
        let n = self.aside.len();
        self.aside = Aside::default();
        n
    }

    /// Takes in what `other` loaded (on another thread, say) that this hasn't: what this
    /// holds already stays as it is.
    pub fn absorb(&mut self, other: AssetCache) {
        fn join<V>(into: &mut HashMap<String, V>, from: HashMap<String, V>) {
            for (k, v) in from {
                into.entry(k).or_insert(v);
            }
        }
        join(&mut self.models, other.models);
        join(&mut self.images, other.images);
        join(&mut self.materials, other.materials);
        join(&mut self.render_textures, other.render_textures);
        join(&mut self.probes, other.probes);
        join(&mut self.lods, other.lods);
        join(&mut self.texts, other.texts);
        join(&mut self.shaders, other.shaders);
        join(&mut self.audio, other.audio);
        join(&mut self.fonts, other.fonts);
        self.warnings.extend(other.warnings);
        self.generation = next_generation();
    }

    /// What goes up whenever an asset is imported (in the background), forgotten or taken
    /// from another cache, or a generated one changes: while it stays the same, whatever was
    /// made from the cache's assets still holds.
    pub fn generation(&self) -> u64 {
        // Generated assets (made by scripts, or along splines) count too.
        self.generation.wrapping_add(generated::revision())
    }

    /// As [`AssetCache::generation`], without generated assets: what was made from files
    /// only holds while it stays the same. What was made from generated assets too also
    /// needs [`generated::stamp`] of those it read ([`AssetCache::watch_generated`]).
    pub fn file_generation(&self) -> u64 {
        self.generation
    }

    /// Starts noting the generated assets read: what's read until [`AssetCache::watched`]
    /// with the number this gives. Watches nest.
    pub fn watch_generated(&mut self) -> usize {
        self.watching += 1;
        self.generated_read.len()
    }

    /// The generated assets read since `from` ([`AssetCache::watch_generated`]), each once.
    pub fn watched(&mut self, from: usize) -> Vec<String> {
        let mut read: Vec<String> = self.generated_read.get(from..).unwrap_or_default().to_vec();
        read.sort_unstable();
        read.dedup();
        self.watching = self.watching.saturating_sub(1);
        if self.watching == 0 {
            self.generated_read.clear();
        }
        read
    }

    /// Notes generated asset `r` as read (by what reads it from a cache of its own: what
    /// watches sees it all the same).
    pub fn read_generated(&mut self, r: &str) {
        if self.watching > 0 {
            self.generated_read.push(r.to_owned());
        }
    }

    /// An audio clip's file bytes.
    pub fn audio(&mut self, src: &dyn AssetSource, guid: &str) -> Option<Arc<Vec<u8>>> {
        if guid.is_empty() {
            return None;
        }
        back(&mut self.audio, &mut self.aside.audio, guid);
        self.audio
            .entry(guid.to_owned())
            .or_insert_with(|| src.load_audio(guid).ok().map(Arc::new))
            .clone()
    }

    /// A font's file (`None` if it can't be read), loaded once.
    pub fn font(&mut self, src: &dyn AssetSource, guid: &str) -> Option<Arc<Vec<u8>>> {
        if guid.is_empty() {
            return None;
        }
        back(&mut self.fonts, &mut self.aside.fonts, guid);
        self.fonts
            .entry(guid.to_owned())
            .or_insert_with(|| src.load_font(guid).ok().map(Arc::new))
            .clone()
    }

    /// Imports models and images for drawing on `threads` worker threads: until one is ready,
    /// [`mesh`](Self::mesh), [`image`](Self::image), [`texture`](Self::texture) and model
    /// [`material`](Self::material)s give nothing, and [`poll`](Self::poll) takes in what's
    /// ready. [`model`](Self::model) still imports at once. Zero threads: off.
    pub fn import_in_background(&mut self, threads: usize) {
        self.importer = (threads > 0).then(|| library::Importer::new(threads));
    }

    /// Takes in what background imports finished; whether anything did.
    pub fn poll(&mut self) -> bool {
        let Some(imp) = &mut self.importer else {
            return false;
        };
        let done = imp.finished();
        let any = !done.is_empty();
        if any {
            self.generation = next_generation();
        }
        for (guid, result) in done {
            match result {
                library::Imported::Model(r) => {
                    if let Ok(m) = &r {
                        self.warnings.extend(m.warnings.iter().cloned());
                    }
                    self.models.insert(guid, r.map(Arc::new));
                }
                library::Imported::Image(r) => {
                    self.images.insert(guid, r.map(Arc::new));
                }
            }
        }
        any
    }

    /// Background imports done and asked for since they started; `None` when there are none.
    pub fn import_progress(&self) -> Option<(usize, usize)> {
        self.importer.as_ref().and_then(library::Importer::progress)
    }

    /// Drops the background imports that haven't started: those assets stay missing until
    /// their file changes or the cache is cleared.
    pub fn cancel_imports(&mut self) {
        let Some(imp) = &mut self.importer else {
            return;
        };
        for (guid, kind) in imp.cancel() {
            self.generation = next_generation();
            let cancelled = "import cancelled".to_owned();
            match kind {
                ImportKind::Model => {
                    self.models.insert(guid, Err(cancelled));
                }
                ImportKind::Image => {
                    self.images.insert(guid, Err(cancelled));
                }
            }
        }
    }

    /// Whether the image `r` was read (or failed to be, or is being imported).
    pub fn has_image(&self, r: &str) -> bool {
        self.images.contains_key(r) || self.aside.images.contains_key(r)
    }

    /// Lets go of the image `r`, read for a passing use (a thumbnail made from it): read
    /// again if asked again. Whatever was made from it keeps its own (it holds the image).
    pub fn forget_image(&mut self, r: &str) {
        self.images.remove(r);
        self.aside.images.remove(r);
    }

    /// Whether the model `guid` was read (or failed to be): [`model`](Self::model) then gives
    /// it at once.
    pub fn has_model(&self, guid: &str) -> bool {
        self.models.contains_key(guid) || self.aside.models.contains_key(guid)
    }

    /// A model for drawing: imported in the background if that's on (`None` until then).
    pub fn model_for_drawing(
        &mut self,
        src: &dyn AssetSource,
        guid: &str,
    ) -> Option<Arc<ModelData>> {
        back(&mut self.models, &mut self.aside.models, guid);
        if let Some(m) = self.models.get(guid) {
            return m.as_ref().ok().cloned();
        }
        if let Some(imp) = &mut self.importer
            && let Some(job) = src.import_job(guid, ImportKind::Model)
        {
            imp.ask(job);
            return None;
        }
        self.model(src, guid).ok()
    }

    /// Forgets assets whose file changed, so they are read again.
    pub fn invalidate(&mut self, guids: &[String]) {
        if !guids.is_empty() {
            self.generation = next_generation();
        }
        for g in guids {
            if let Some(imp) = &mut self.importer {
                imp.forget(g);
            }
            self.models.remove(g);
            self.images.remove(g);
            self.materials.remove(g);
            self.render_textures.remove(g);
            self.probes.remove(g);
            self.texts.remove(g);
            self.shaders.remove(g);
            self.audio.remove(g);
            self.fonts.remove(g);
            self.lods.retain(|r, _| !r.starts_with(g.as_str()));
            self.aside.forget(g);
        }
    }

    /// Forgets the models read from any of `paths` (a glTF's buffer or texture, an OBJ's
    /// materials): they're imported again when next asked for. Returns their GUIDs.
    pub fn invalidate_sources(&mut self, paths: &[PathBuf]) -> Vec<String> {
        let stale: Vec<String> = self
            .models
            .iter()
            .chain(&self.aside.models)
            .filter(|(_, m)| {
                m.as_ref()
                    .is_ok_and(|m| m.sources.iter().any(|s| paths.contains(s)))
            })
            .map(|(g, _)| g.clone())
            .collect();
        self.invalidate(&stale);
        stale
    }

    /// A render texture's settings, if `guid` is one.
    pub fn render_texture(
        &mut self,
        src: &dyn AssetSource,
        guid: &str,
    ) -> Option<RenderTextureData> {
        if guid.is_empty() || guid.contains('#') {
            return None;
        }
        back(
            &mut self.render_textures,
            &mut self.aside.render_textures,
            guid,
        );
        if let Some(r) = self.render_textures.get(guid) {
            return *r;
        }
        let r = src.load_render_texture(guid).ok();
        self.render_textures.insert(guid.to_owned(), r);
        r
    }

    /// A text asset's contents (settings, post-processing profiles).
    /// A shader: a built-in one ([`shader::STANDARD`], [`shader::UNLIT`]) or a `.ushader`
    /// read and parsed (its header; the WGSL is checked by the renderer).
    pub fn shader(
        &mut self,
        src: &dyn AssetSource,
        r: &str,
    ) -> Result<Arc<ShaderDecl>, ShaderError> {
        back(&mut self.shaders, &mut self.aside.shaders, r);
        if let Some(s) = self.shaders.get(r) {
            return s.clone();
        }
        let result = match ShaderDecl::builtin(r) {
            Some(b) => Ok(b),
            None => match self.text(src, r) {
                // A shader graph: the shader it makes.
                Some(text) if graph::is_graph(&text) => graph::ShaderGraph::from_ron(&text)
                    .and_then(|g| g.to_shader())
                    .map_err(|message| ShaderError { line: 0, message })
                    .and_then(|code| ShaderDecl::parse(&code)),
                Some(text) => ShaderDecl::parse(&text),
                None => Err(ShaderError {
                    line: 0,
                    message: format!("there is no shader {r}"),
                }),
            },
        }
        .map(Arc::new);
        self.shaders.insert(r.to_owned(), result.clone());
        result
    }

    pub fn text(&mut self, src: &dyn AssetSource, guid: &str) -> Option<Arc<String>> {
        if guid.is_empty() {
            return None;
        }
        back(&mut self.texts, &mut self.aside.texts, guid);
        if let Some(t) = self.texts.get(guid) {
            return t.clone();
        }
        let t = src.load_text(guid).ok().map(Arc::new);
        self.texts.insert(guid.to_owned(), t.clone());
        t
    }

    /// A baked reflection probe's bytes.
    pub fn probe(&mut self, src: &dyn AssetSource, guid: &str) -> Option<Arc<Vec<u8>>> {
        if guid.is_empty() {
            return None;
        }
        back(&mut self.probes, &mut self.aside.probes, guid);
        if let Some(p) = self.probes.get(guid) {
            return p.clone();
        }
        let p = src.load_probe(guid).ok().map(Arc::new);
        self.probes.insert(guid.to_owned(), p.clone());
        p
    }

    pub fn model(&mut self, src: &dyn AssetSource, guid: &str) -> Result<Arc<ModelData>, String> {
        back(&mut self.models, &mut self.aside.models, guid);
        if let Some(m) = self.models.get(guid) {
            return m.clone();
        }
        let result = src.load_model(guid).map(Arc::new);
        if let Ok(m) = &result {
            self.warnings.extend(m.warnings.iter().cloned());
        }
        self.models.insert(guid.to_owned(), result.clone());
        result
    }

    /// What models imported since this was last asked didn't bring in as their files have it.
    pub fn take_warnings(&mut self) -> Vec<String> {
        std::mem::take(&mut self.warnings)
    }

    /// A mesh: `builtin:name`, or `GUID#mN` (mesh N of a model); either followed by `@L`
    /// for its level of detail L (simplified, see [`MeshData::lod`]).
    pub fn mesh(&mut self, src: &dyn AssetSource, r: &str) -> Option<Arc<MeshData>> {
        if generated::is_generated(r) {
            // Made while running: as it is (no levels of detail).
            let r = r.split('@').next().unwrap_or(r);
            self.read_generated(r);
            return generated::mesh(r);
        }
        if let Some((base, level)) = r.rsplit_once('@') {
            let level: u32 = level.parse().ok()?;
            back(&mut self.lods, &mut self.aside.lods, r);
            if let Some(m) = self.lods.get(r) {
                return Some(m.clone());
            }
            let lod = Arc::new(self.mesh(src, base)?.lod(level));
            self.lods.insert(r.to_owned(), lod.clone());
            return Some(lod);
        }
        if let Some(name) = r.strip_prefix("builtin:") {
            return mesh::builtin(name);
        }
        let (guid, part) = r.split_once('#')?;
        let i: usize = part.strip_prefix('m')?.parse().ok()?;
        let model = self.model_for_drawing(src, guid)?;
        model.meshes.get(i).map(|m| m.data.clone())
    }

    /// A texture: an image file's GUID, or `GUID#tN` (image N of a model).
    pub fn image(&mut self, src: &dyn AssetSource, r: &str) -> Option<Arc<ImageData>> {
        if r.is_empty() {
            return None;
        }
        if generated::is_generated(r) {
            self.read_generated(r);
            return generated::image(r).map(|(i, _)| i);
        }
        // A sprite sheet's frame: the sheet's image (its part is the frame's rectangle).
        if let Some((guid, _)) = material::sprite_frame(r) {
            return self.image(src, guid);
        }
        if let Some((guid, part)) = r.split_once('#') {
            let i: usize = part.strip_prefix('t')?.parse().ok()?;
            let model = self.model_for_drawing(src, guid)?;
            return model.images.get(i).cloned();
        }
        back(&mut self.images, &mut self.aside.images, r);
        if let Some(img) = self.images.get(r) {
            return img.as_ref().ok().cloned();
        }
        if let Some(imp) = &mut self.importer
            && let Some(job) = src.import_job(r, ImportKind::Image)
        {
            imp.ask(job);
            return None;
        }
        let settings = src.texture_import(r);
        let result = src
            .load_image(r)
            .map(|img| Arc::new(import::fit_size(img, settings.max_size)));
        self.images.insert(r.to_owned(), result.clone());
        result.ok()
    }

    /// A texture with how it's read: an image file's import settings, or a model's own
    /// (colour, unless the model says it's a normal or mask map).
    pub fn texture(
        &mut self,
        src: &dyn AssetSource,
        r: &str,
    ) -> Option<(Arc<ImageData>, TextureImport)> {
        if generated::is_generated(r) {
            self.read_generated(r);
            return generated::image(r);
        }
        let img = self.image(src, r)?;
        if let Some((guid, _)) = material::sprite_frame(r) {
            return Some((img, src.texture_import(guid)));
        }
        let settings = match r.split_once('#') {
            Some((guid, part)) => {
                let i: usize = part.strip_prefix('t')?.parse().ok()?;
                let model = self.model_for_drawing(src, guid)?;
                TextureImport {
                    kind: model.image_kinds.get(i).copied().unwrap_or_default(),
                    filter: model.image_samplers.get(i).map(|s| s.0).unwrap_or_default(),
                    wrap: model.image_samplers.get(i).map(|s| s.1).unwrap_or_default(),
                    ..Default::default()
                }
            }
            None => src.texture_import(r),
        };
        Some((img, settings))
    }

    /// The part of its image a texture reference shows: a sprite frame's rectangle (x, y,
    /// width, height from 0 to 1), or all of it.
    pub fn frame_rect(&self, src: &dyn AssetSource, r: &str) -> [f32; 4] {
        match material::sprite_frame(r) {
            Some((guid, n)) => src.texture_import(guid).frame_rect(n),
            None => [0.0, 0.0, 1.0, 1.0],
        }
    }

    /// A material: a `.umat`'s GUID, or `GUID#matN` (the material of a model's mesh N, or the
    /// project's material its import settings put in its place).
    pub fn material(&mut self, src: &dyn AssetSource, r: &str) -> Option<Arc<MaterialData>> {
        self.material_of(src, r, true)
    }

    /// [`Self::material`]; `remapped`: whether a model material's remap is followed (once, so
    /// two models remapped to each other's can't go round).
    fn material_of(
        &mut self,
        src: &dyn AssetSource,
        r: &str,
        remapped: bool,
    ) -> Option<Arc<MaterialData>> {
        if r.is_empty() {
            return None;
        }
        if generated::is_generated(r) {
            self.read_generated(r);
            return generated::material(r);
        }
        if let Some((guid, part)) = r.split_once('#') {
            let i: usize = part.strip_prefix("mat")?.parse().ok()?;
            let model = self.model_for_drawing(src, guid)?;
            let mesh = model.meshes.get(i)?;
            if remapped
                && let Some(to) = &mesh.material.remap
                && let Some(m) = self.material_of(src, to, false)
            {
                return Some(m);
            }
            return Some(Arc::new(mesh.material(guid)));
        }
        back(&mut self.materials, &mut self.aside.materials, r);
        if let Some(m) = self.materials.get(r) {
            return m.as_ref().ok().cloned();
        }
        let result = src.load_material(r).map(Arc::new);
        self.materials.insert(r.to_owned(), result.clone());
        result.ok()
    }
}

/// Whether `path` is an SVG file (by its extension).
pub fn is_svg_path(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("svg"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Texts and models, counted as they're read.
    #[derive(Default)]
    struct Counted(std::cell::Cell<u32>);

    impl AssetSource for Counted {
        fn load_model(&self, g: &str) -> Result<ModelData, String> {
            Err(g.to_owned())
        }
        fn load_image(&self, g: &str) -> Result<ImageData, String> {
            Err(g.to_owned())
        }
        fn load_material(&self, g: &str) -> Result<MaterialData, String> {
            Err(g.to_owned())
        }
        fn texture_import(&self, _: &str) -> TextureImport {
            TextureImport::default()
        }
        fn load_render_texture(&self, g: &str) -> Result<RenderTextureData, String> {
            Err(g.to_owned())
        }
        fn load_probe(&self, g: &str) -> Result<Vec<u8>, String> {
            Err(g.to_owned())
        }
        fn load_text(&self, g: &str) -> Result<String, String> {
            self.0.set(self.0.get() + 1);
            Ok(format!("text of {g}"))
        }
    }

    /// Set aside at a scene change: what's read again comes back without being read again;
    /// the rest is let go, and read again if it's asked for after.
    #[test]
    fn assets_set_aside_are_taken_back_or_let_go() {
        let src = Counted::default();
        let mut cache = AssetCache::default();
        for g in ["kept", "left"] {
            assert!(cache.text(&src, g).is_some());
        }
        assert_eq!(src.0.get(), 2);
        cache.set_aside();
        assert_eq!(
            cache.text(&src, "kept").as_deref().map(String::as_str),
            Some("text of kept")
        );
        assert_eq!(src.0.get(), 2, "taken back");
        assert_eq!(cache.let_go(), 1, "the one not read again");
        assert_eq!(cache.let_go(), 0);
        assert!(cache.text(&src, "kept").is_some());
        assert_eq!(src.0.get(), 2, "still held");
        assert!(cache.text(&src, "left").is_some());
        assert_eq!(src.0.get(), 3, "read again");
    }

    #[test]
    fn files_get_a_meta_that_keeps_their_guid() {
        let dir = std::env::temp_dir().join(format!("umbara-assets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let Ok(()) = std::fs::create_dir_all(dir.join("sub")) else {
            return;
        };
        let _ = std::fs::write(dir.join("sub/a.luau"), "return {}");
        let (db, r) = AssetDb::open(&dir);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        let Some(guid) = db.guid(&dir.join("sub/a.luau")).map(str::to_owned) else {
            unreachable!("the script is found");
        };
        assert!(meta_path(&dir.join("sub/a.luau")).is_file());
        assert_eq!(db.get(&guid).map(|a| a.kind), Some(AssetKind::Script));

        // Renamed with its .meta: same GUID.
        let _ = std::fs::rename(dir.join("sub/a.luau"), dir.join("b.luau"));
        let _ = std::fs::rename(
            meta_path(&dir.join("sub/a.luau")),
            meta_path(&dir.join("b.luau")),
        );
        let (db, _) = AssetDb::open(&dir);
        assert_eq!(db.guid(&dir.join("b.luau")), Some(guid.as_str()));

        // A copy with its .meta: a GUID of its own, and a warning.
        let _ = std::fs::copy(dir.join("b.luau"), dir.join("c.luau"));
        let _ = std::fs::copy(
            meta_path(&dir.join("b.luau")),
            meta_path(&dir.join("c.luau")),
        );
        let (db, r) = AssetDb::open(&dir);
        assert_eq!(db.guid(&dir.join("b.luau")), Some(guid.as_str()));
        assert_ne!(db.guid(&dir.join("c.luau")), Some(guid.as_str()));
        assert_eq!(r.warnings.len(), 1, "{:?}", r.warnings);
        assert!(r.warnings[0].starts_with("c.luau has the GUID of b.luau"));

        // A .meta without its file goes, with a warning.
        let _ = std::fs::remove_file(dir.join("b.luau"));
        let (_, r) = AssetDb::open(&dir);
        assert!(!meta_path(&dir.join("b.luau")).exists());
        assert_eq!(
            r.warnings,
            [
                "Removed b.luau.meta: its file is gone (deleted, or the .meta was committed without it)"
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Of a file copied with its .meta, the original keeps the GUID, whatever the copy is
    /// called and whatever order the folder lists them in; the copy's new .meta keeps the
    /// import settings it was copied with.
    #[test]
    fn copies_get_a_new_guid_and_keep_their_import_settings() {
        let dir = std::env::temp_dir().join(format!("umbara-copies-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let rock = dir.join("rock.png");
        let _ = std::fs::write(&rock, b"not read");
        let (mut db, _) = AssetDb::open(&dir);
        let Some(guid) = db.guid(&rock).map(str::to_owned) else {
            unreachable!("the texture is found");
        };
        let settings = TextureImport {
            kind: TextureKind::NormalMap,
            max_size: 512,
            ..TextureImport::default()
        };
        let Ok(()) = db.set_texture_import(&guid, settings) else {
            unreachable!("the .meta is written");
        };
        // "rock - Copy.png" lists before "rock.png"; "a.png" too, and is as long.
        let copy = dir.join("rock - Copy.png");
        let other = dir.join("a.png");
        for c in [&copy, &other] {
            let _ = std::fs::copy(&rock, c);
            let _ = std::fs::copy(meta_path(&rock), meta_path(c));
        }
        // The database open: the file it knows keeps its GUID.
        let r = db.refresh();
        assert_eq!(db.guid(&rock), Some(guid.as_str()), "{:?}", r.warnings);
        assert_ne!(db.guid(&copy), Some(guid.as_str()));
        assert_ne!(db.guid(&other), Some(guid.as_str()));
        assert_eq!(r.warnings.len(), 2, "{:?}", r.warnings);
        // The copies' settings are written with their new GUID: read again, still there.
        let (db, _) = AssetDb::open(&dir);
        for c in [&copy, &other] {
            let a = db.guid(c).and_then(|g| db.get(g));
            assert_eq!(a.map(|a| a.texture), Some(settings), "{}", c.display());
        }
        // Opened afresh with a copy whose name is longer: the original keeps its GUID.
        let _ = std::fs::remove_file(&other);
        let _ = std::fs::remove_file(meta_path(&other));
        let _ = std::fs::copy(meta_path(&rock), meta_path(&copy));
        let (db, _) = AssetDb::open(&dir);
        assert_eq!(db.guid(&rock), Some(guid.as_str()));
        assert_ne!(db.guid(&copy), Some(guid.as_str()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// With background imports on, models and images arrive a few frames later; the
    /// project's import cache keeps them for the next time.
    #[test]
    fn models_and_images_import_in_the_background() {
        let dir = std::env::temp_dir().join(format!("umbara-bg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let Ok(()) = std::fs::create_dir_all(dir.join("Assets")) else {
            return;
        };
        let _ = std::fs::write(dir.join("Assets/tri.gltf"), TRIANGLE_GLTF);
        let img = ImageData {
            width: 1,
            height: 1,
            rgba: vec![9, 8, 7, 255],
            ..Default::default()
        };
        let Ok(png) = pak::encode_png(&img) else {
            unreachable!("encoded");
        };
        let _ = std::fs::write(dir.join("Assets/a.png"), png);
        let (mut db, _) = AssetDb::open(&dir.join("Assets"));
        db.set_import_cache(Some(dir.join("Library/Imported")));
        let (Some(tri), Some(a)) = (
            db.guid(&dir.join("Assets/tri.gltf")).map(str::to_owned),
            db.guid(&dir.join("Assets/a.png")).map(str::to_owned),
        ) else {
            unreachable!("found");
        };
        let mut cache = AssetCache::default();
        cache.import_in_background(2);
        let mesh = format!("{tri}#m0");
        assert!(cache.mesh(&db, &mesh).is_none(), "not yet");
        assert!(cache.image(&db, &a).is_none(), "not yet");
        assert_eq!(cache.import_progress(), Some((0, 2)));
        let asked = cache.generation();
        let start = web_time::Instant::now();
        while cache.import_progress().is_some() && start.elapsed().as_secs() < 20 {
            cache.poll();
            std::thread::yield_now();
        }
        assert!(cache.mesh(&db, &mesh).is_some());
        assert_eq!(cache.image(&db, &a).map(|i| i.rgba.clone()), Some(img.rgba));
        assert_ne!(cache.generation(), asked, "what arrived counts");
        assert!(dir.join(format!("Library/Imported/{tri}.model")).is_file());
        assert!(dir.join(format!("Library/Imported/{a}.image")).is_file());
        // The next session reads them from the cache (at once, without background imports);
        // a first read changes nothing made before (whatever needed it read it then), a
        // forgotten one does.
        let mut fresh = AssetCache::default();
        let before = fresh.generation();
        assert!(fresh.mesh(&db, &mesh).is_some());
        assert!(fresh.image(&db, &a).is_some());
        assert_eq!(fresh.generation(), before);
        fresh.invalidate(std::slice::from_ref(&a));
        assert_ne!(fresh.generation(), before);
        // Cancelled before starting: missing until the file changes.
        let mut cache = AssetCache::default();
        cache.import_in_background(1);
        for _ in 0..3 {
            let _ = cache.image(&db, &a);
            let _ = cache.mesh(&db, &mesh);
        }
        cache.cancel_imports();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A model's import settings are kept in its `.meta` and applied when it's read.
    #[test]
    fn models_import_as_their_settings_say() {
        let dir = std::env::temp_dir().join(format!("umbara-mimport-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let Ok(()) = std::fs::create_dir_all(&dir) else {
            return;
        };
        let _ = std::fs::write(dir.join("tri.gltf"), TRIANGLE_GLTF);
        let (mut db, _) = AssetDb::open(&dir);
        let Some(g) = db.guid(&dir.join("tri.gltf")).map(str::to_owned) else {
            unreachable!("found");
        };
        let settings = ModelImport {
            scale: 2.0,
            normals: NormalsImport::Flat,
            materials: false,
            forward: ModelForward::PosZ,
            hidden: vec!["Cube/Lid".into()],
            clips: vec![ModelClip {
                name: "Open".into(),
                source: "Lid".into(),
                start: 0.0,
                end: 0.5,
            }],
            remap: Default::default(),
            bake_scale: true,
            root_at_origin: false,
        };
        assert_eq!(db.set_model_import(&g, settings.clone()), Ok(()));
        let (db, _) = AssetDb::open(&dir);
        assert_eq!(
            db.get(&g).map(|a| a.model.clone()),
            Some(settings),
            "kept in the .meta"
        );
        let Ok(m) = db.load_model(&g) else {
            unreachable!("imported");
        };
        // Scaled, and turned round (its top node).
        assert!(
            m.nodes[0]
                .position
                .distance(glam::Vec3::new(-2.0, 4.0, -6.0))
                < 1e-4,
            "{}",
            m.nodes[0].position
        );
        assert_eq!(
            m.meshes[0].data.max,
            glam::Vec3::new(2.0, 2.0, 0.0),
            "meshes scaled"
        );
        assert_eq!(m.meshes[0].data.positions.len(), 3, "a vertex per corner");
        assert_eq!(m.meshes[0].color, [1.0; 4], "no materials");
        assert!(m.images.is_empty());
        // The default settings leave the model as the file has it, and the .meta clean.
        let mut db = db;
        assert_eq!(db.set_model_import(&g, ModelImport::default()), Ok(()));
        let meta = std::fs::read_to_string(meta_path(&dir.join("tri.gltf"))).unwrap_or_default();
        assert!(!meta.contains("model"), "{meta}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn model_materials_are_remapped_to_the_projects() {
        let dir = std::env::temp_dir().join(format!("umbara-remap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let Ok(()) = std::fs::create_dir_all(&dir) else {
            return;
        };
        let _ = std::fs::write(dir.join("tri.gltf"), TRIANGLE_GLTF);
        let paint = material::MaterialData {
            cutoff: 0.123,
            ..Default::default()
        };
        let _ = std::fs::write(dir.join("Paint.umat"), paint.to_ron().unwrap_or_default());
        let (mut db, _) = AssetDb::open(&dir);
        let (Some(g), Some(p)) = (
            db.guid(&dir.join("tri.gltf")).map(str::to_owned),
            db.guid(&dir.join("Paint.umat")).map(str::to_owned),
        ) else {
            unreachable!("found");
        };
        let r = format!("{g}#mat0");
        let mut cache = AssetCache::default();
        assert_eq!(
            db.load_model(&g).map(|m| m.meshes[0].material.name.clone()),
            Ok("Material 0".to_owned()),
            "an unnamed glTF material is named by its number"
        );
        assert!(cache.material(&db, &r).is_some_and(|m| m.cutoff != 0.123));
        // Remapped: the project's material, wherever the model's is named.
        let mut settings = ModelImport::default();
        settings.remap.insert("Material 0".into(), p.clone());
        assert_eq!(db.set_model_import(&g, settings), Ok(()));
        let (db, _) = AssetDb::open(&dir);
        let mut cache = AssetCache::default();
        assert!(cache.material(&db, &r).is_some_and(|m| m.cutoff == 0.123));
        // A remap to a material that isn't there: the model's own.
        let mut settings = ModelImport::default();
        settings.remap.insert("Material 0".into(), "gone".into());
        let mut db = db;
        assert_eq!(db.set_model_import(&g, settings), Ok(()));
        let mut cache = AssetCache::default();
        assert!(cache.material(&db, &r).is_some_and(|m| m.cutoff != 0.123));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// One triangle, its buffer inline, at (1, 2, 3), orange.
    pub const TRIANGLE_GLTF: &str = r#"{"asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}], "nodes": [{"name": "Tri", "translation": [1, 2, 3], "mesh": 0}], "meshes": [{"name": "Triangle", "primitives": [{"attributes": {"POSITION": 0}, "indices": 1, "material": 0}]}], "materials": [{"pbrMetallicRoughness": {"baseColorFactor": [1, 0.5, 0.25, 1]}}], "buffers": [{"byteLength": 44, "uri": "data:application/octet-stream;base64,AAAAAAAAAAAAAAAAAACAPwAAAAAAAAAAAAAAAAAAgD8AAAAAAAABAAIAAAA="}], "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 36}, {"buffer": 0, "byteOffset": 36, "byteLength": 6}], "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0]}, {"bufferView": 1, "componentType": 5123, "count": 3, "type": "SCALAR"}]}"#;

    #[test]
    fn gltf_models_are_read() {
        let dir = std::env::temp_dir().join(format!("umbara-gltf-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("tri.gltf");
        let _ = std::fs::write(&path, TRIANGLE_GLTF);
        let (db, _) = AssetDb::open(&dir);
        let Some(guid) = db.guid(&path).map(str::to_owned) else {
            unreachable!("the model is found");
        };
        let mut cache = AssetCache::default();
        let model = cache.model(&db, &guid);
        let Ok(model) = model else {
            unreachable!("{:?}", model.err());
        };
        assert_eq!(model.meshes.len(), 1);
        assert_eq!(model.meshes[0].color, [1.0, 0.5, 0.25, 1.0]);
        assert_eq!(model.nodes[0].position, glam::Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(model.roots, vec![0]);
        // Normals were missing: computed, facing +Z.
        let mesh = cache.mesh(&db, &format!("{guid}#m0"));
        assert!(mesh.is_some_and(|m| m.normals[0] == [0.0, 0.0, 1.0]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A quad in two materials (red, and blue with a texture next to the file).
    const QUAD_OBJ: &str = "mtllib quad.mtl
o Quad
v 0 0 0
v 1 0 0
v 1 1 0
v 0 1 0
vt 0 0
vt 1 0
vt 1 1
vt 0 1
vn 0 0 1
usemtl Red
f 1/1/1 2/2/1 3/3/1
usemtl Blue
f 1/1/1 3/3/1 4/4/1
";

    const QUAD_MTL: &str = "newmtl Red
Kd 1 0 0
newmtl Blue
Kd 0 0 1
map_Kd blue.png
";

    /// A triangle 100 units across in a file measured in centimeters, with a red material.
    const TRIANGLE_FBX: &str = "; FBX 7.4.0 project file
FBXHeaderExtension:  {
	FBXHeaderVersion: 1003
	FBXVersion: 7400
}
GlobalSettings:  {
	Version: 1000
	Properties70:  {
		P: \"UpAxis\", \"int\", \"Integer\", \"\",1
		P: \"UpAxisSign\", \"int\", \"Integer\", \"\",1
		P: \"FrontAxis\", \"int\", \"Integer\", \"\",2
		P: \"FrontAxisSign\", \"int\", \"Integer\", \"\",1
		P: \"CoordAxis\", \"int\", \"Integer\", \"\",0
		P: \"CoordAxisSign\", \"int\", \"Integer\", \"\",1
		P: \"UnitScaleFactor\", \"double\", \"Number\", \"\",1
	}
}
Objects:  {
	Geometry: 1000, \"Geometry::Tri\", \"Mesh\" {
		Vertices: *9 {
			a: 0,0,0,100,0,0,0,100,0
		}
		PolygonVertexIndex: *3 {
			a: 0,1,-3
		}
	}
	Model: 2000, \"Model::Tri\", \"Mesh\" {
		Version: 232
		Properties70:  {
			P: \"Lcl Translation\", \"Lcl Translation\", \"\", \"A\",200,0,0
		}
	}
	Material: 3000, \"Material::Red\", \"\" {
		ShadingModel: \"phong\"
		Properties70:  {
			P: \"DiffuseColor\", \"Color\", \"\", \"A\",1,0,0
		}
	}
}
Connections:  {
	C: \"OO\",2000,0
	C: \"OO\",1000,2000
	C: \"OO\",3000,2000
}
";

    #[test]
    fn obj_models_are_read_with_their_materials_and_textures() {
        let dir = std::env::temp_dir().join(format!("umbara-obj-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join("quad.obj"), QUAD_OBJ);
        let _ = std::fs::write(dir.join("quad.mtl"), QUAD_MTL);
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 255, 255]));
        let _ = img.save(dir.join("blue.png"));
        let model = import::load_model(&dir.join("quad.obj"));
        let Ok(model) = model else {
            unreachable!("{:?}", model.err());
        };
        assert_eq!(model.meshes.len(), 2, "one mesh per material");
        let red = model.meshes.iter().find(|m| m.color[0] > 0.9);
        let blue = model.meshes.iter().find(|m| m.color[2] > 0.9);
        assert!(red.is_some_and(|m| m.texture.is_none() && m.data.indices.len() == 3));
        assert!(blue.is_some_and(|m| m.texture == Some(0)));
        assert_eq!(model.images.len(), 1);
        // UVs flipped to rows going down: the corner at v = 0 reads 1.
        let Some(red) = red else { unreachable!() };
        assert!(red.data.uvs.iter().any(|uv| uv == &[0.0, 1.0]));
        assert_eq!(model.roots.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A model naming a texture that isn't beside it finds it elsewhere in the project, by
    /// name (whatever the case), or by its name with another extension; not outside one.
    #[test]
    fn models_find_their_textures_anywhere_in_the_project() {
        let dir = std::env::temp_dir().join(format!("umbara-texfind-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let models = dir.join("Assets/Models");
        let textures = dir.join("Assets/Art/Textures");
        let _ = std::fs::create_dir_all(&models);
        let _ = std::fs::create_dir_all(&textures);
        let _ = std::fs::write(models.join("quad.obj"), QUAD_OBJ);
        let _ = std::fs::write(
            models.join("quad.mtl"),
            QUAD_MTL.replace("map_Kd blue.png", r"map_Kd C:\Work\Art\blue.psd"),
        );
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 255, 255]));
        let _ = img.save(textures.join("Blue.PNG"));
        let textured = |dir: &std::path::Path| {
            import::load_model(&dir.join("quad.obj"))
                .map(|m| m.images.len())
                .unwrap_or(99)
        };
        // Not a project yet: not looked for.
        assert_eq!(textured(&models), 0);
        let _ = std::fs::write(dir.join("umbara.toml"), "");
        assert_eq!(
            textured(&models),
            1,
            "found by its name with another extension"
        );
        let mut finder = import::TextureFinder::new(&models);
        assert_eq!(
            finder
                .find("blue.png")
                .and_then(|p| p.file_name().map(|n| n.to_owned())),
            Some("Blue.PNG".into())
        );
        assert!(finder.find("green.png").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fbx_models_are_read_in_meters() {
        let dir = std::env::temp_dir().join(format!("umbara-fbx-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("tri.fbx");
        let _ = std::fs::write(&path, TRIANGLE_FBX);
        let model = import::load_model(&path);
        let Ok(model) = model else {
            unreachable!("{:?}", model.err());
        };
        assert_eq!(model.meshes.len(), 1);
        assert_eq!(model.meshes[0].color, [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(model.meshes[0].material.surface, SurfaceMode::Opaque);
        // A 3ds Max glass: its transparency (a factor and a colour), not a PBR opacity.
        let glass = dir.join("glass.fbx");
        let _ = std::fs::write(
            &glass,
            TRIANGLE_FBX.replace(
                "P: \"DiffuseColor\", \"Color\", \"\", \"A\",1,0,0",
                "P: \"DiffuseColor\", \"Color\", \"\", \"A\",1,0,0
			P: \"TransparentColor\", \"Color\", \"\", \"A\",1,1,1
			P: \"TransparencyFactor\", \"Number\", \"\", \"A\",0.47",
            ),
        );
        let seen = import::load_model(&glass)
            .map(|m| (m.meshes[0].material.surface, m.meshes[0].color[3]));
        assert!(
            seen.as_ref()
                .is_ok_and(|(s, a)| *s == SurfaceMode::Transparent && (a - 0.53).abs() < 1e-3),
            "{seen:?}"
        );
        // Centimeters to meters: 100 → 1, and the node's 200 → 2.
        let max = model.meshes[0]
            .data
            .positions
            .iter()
            .fold(0.0f32, |m, p| m.max(p[0]).max(p[1]));
        assert!((max - 1.0).abs() < 1e-4, "{max}");
        let Some(&root) = model.roots.first() else {
            unreachable!()
        };
        let node = &model.nodes[root];
        assert_eq!(node.name, "Tri");
        assert!((node.position.x - 2.0).abs() < 1e-4, "{:?}", node.position);
        assert_eq!(node.meshes, vec![0]);
        // Normals were missing: made.
        assert!(
            model.meshes[0]
                .data
                .normals
                .iter()
                .all(|n| n[2].abs() > 0.99)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn kinds_by_extension() {
        assert_eq!(AssetKind::of(Path::new("a/b.GLB")), AssetKind::Model);
        assert_eq!(AssetKind::of(Path::new("Hero.FBX")), AssetKind::Model);
        assert_eq!(AssetKind::of(Path::new("rock.obj")), AssetKind::Model);
        assert_eq!(AssetKind::of(Path::new("x.uscene")), AssetKind::Scene);
        assert_eq!(AssetKind::of(Path::new("Tower.uprefab")), AssetKind::Prefab);
        assert_eq!(AssetKind::of(Path::new("x.png")), AssetKind::Texture);
        assert_eq!(AssetKind::of(Path::new("sky.hdr")), AssetKind::Texture);
        assert_eq!(
            AssetKind::of(Path::new("Ice.uphysmat")),
            AssetKind::PhysicsMaterial
        );
        assert_eq!(AssetKind::of(Path::new("sky.EXR")), AssetKind::Texture);
    }

    /// A `.cube` file is a texture, a lookup table: read as its strip (high dynamic range),
    /// kept exactly (never compressed), its settings a table's.
    #[test]
    fn cube_files_are_lookup_tables() {
        let dir = std::env::temp_dir().join(format!("umbara-cube-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let mut text = String::from("LUT_3D_SIZE 2\n");
        for i in 0..8 {
            text.push_str(&format!("{} 0.5 0.25\n", i as f32 / 8.0));
        }
        let path = dir.join("Warm.cube");
        let _ = std::fs::write(&path, text);
        assert_eq!(AssetKind::of(&path), AssetKind::Texture);
        let (db, r) = AssetDb::open(&dir);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        let Some(guid) = db.guid(&path).map(str::to_owned) else {
            unreachable!("found")
        };
        let settings = db.texture_import(&guid);
        assert_eq!(settings.kind, TextureKind::Lookup);
        assert_eq!(settings.compression, TextureCompression::None);
        assert!(!settings.mipmaps && !settings.srgb());
        let Ok(img) = import::load_image(&path) else {
            unreachable!("read")
        };
        assert!(img.is_hdr() && (img.width, img.height) == (4, 2));
        assert!(
            img.to_bc_with(TextureKind::Lookup, TextureCompression::High)
                .is_none()
        );
        let Ok(same) =
            pak::decode_image_as(&std::fs::read(&path).unwrap_or_default(), Some("cube"))
        else {
            unreachable!("read from its bytes")
        };
        assert_eq!(same.hdr, img.hdr);
        assert_eq!(
            TextureImport::for_path(Path::new("a.png")),
            TextureImport::default()
        );
        // A neutral strip written with its settings: found as a table.
        let strip = dir.join("Neutral LUT.png");
        let png = pak::encode_png(&lut::neutral(4)).unwrap_or_default();
        let _ = std::fs::write(&strip, png);
        assert!(write_texture_meta(&strip, TextureImport::lookup()).is_ok());
        let (db, r) = AssetDb::open(&dir);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        let guid = db.guid(&strip).map(str::to_owned).unwrap_or_default();
        assert!(!guid.is_empty(), "given a GUID");
        assert_eq!(db.texture_import(&guid).kind, TextureKind::Lookup);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hdr_and_exr_images_keep_their_range() {
        let dir = std::env::temp_dir().join(format!("umbara-hdr-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        // 8×4, a bright sun of 40 in one pixel, the rest a dim 0.25.
        let mut px = vec![0.25f32; 8 * 4 * 3];
        px[..3].copy_from_slice(&[40.0, 30.0, 20.0]);
        let Some(rgb) = image::Rgb32FImage::from_raw(8, 4, px) else {
            unreachable!()
        };
        let img = image::DynamicImage::ImageRgb32F(rgb);
        for ext in ["hdr", "exr"] {
            let path = dir.join(format!("sky.{ext}"));
            assert!(img.save(&path).is_ok(), "{ext} written");
            let Ok(read) = import::load_image(&path) else {
                unreachable!("{ext} read")
            };
            assert!(read.is_hdr(), "{ext}");
            assert_eq!((read.width, read.height), (8, 4));
            let f = read.hdr_f32();
            assert!(
                (f[0] - 40.0).abs() < 1.0,
                "{ext}: the sun stays bright: {}",
                f[0]
            );
            assert!((f[4] - 0.25).abs() < 0.02, "{ext}: {}", f[4]);
            // A preview for thumbnails, tonemapped: the sun near white, the rest grey.
            assert_eq!(read.rgba.len(), 8 * 4 * 4);
            assert!(read.rgba[0] > 250 && read.rgba[4] < 160 && read.rgba[4] > 60);
            // Compressed for builds as BC6H, the sun still bright.
            let bc = read.to_bc_with(TextureKind::Color, TextureCompression::Normal);
            assert!(bc.as_ref().is_some_and(|b| b.format == BcFormat::Bc6h));
            let packed = ImageData {
                bc: bc.map(std::sync::Arc::new),
                rgba: Vec::new(),
                hdr: Vec::new(),
                ..read.clone()
            };
            let back = packed.decoded();
            assert!(back.is_hdr(), "{ext}: BC6H decodes to HDR");
            let g = back.hdr_f32();
            assert!(
                (g[0] - 40.0).abs() < 4.0,
                "{ext}: BC6H keeps the sun: {}",
                g[0]
            );
            assert!(
                read.to_bc_with(TextureKind::Color, TextureCompression::None)
                    .is_none()
            );
            // Scaled down, it stays HDR.
            let small = import::fit_size(read, 4);
            assert!(small.is_hdr());
            assert_eq!((small.width, small.height), (4, 2));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A test picture: a gradient with a sharp edge and alpha.
    fn picture(w: u32, h: u32) -> ImageData {
        let mut rgba = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let edge = if x < w / 2 { 30 } else { 220 };
                rgba.extend_from_slice(&[(x * 255 / w) as u8, (y * 255 / h) as u8, edge, 255]);
            }
        }
        ImageData {
            width: w,
            height: h,
            rgba,
            bc: None,
            hdr: Vec::new(),
        }
    }

    /// The mean difference per channel between two pictures.
    fn error(a: &ImageData, b: &ImageData) -> f64 {
        let sum: u64 = a
            .rgba
            .iter()
            .zip(&b.rgba)
            .map(|(x, y)| u64::from(x.abs_diff(*y)))
            .sum();
        sum as f64 / a.rgba.len() as f64
    }

    #[test]
    fn high_quality_compression_is_bc7_and_closer() {
        let img = picture(64, 64);
        let pack = |c| {
            let bc = img.to_bc_with(TextureKind::Color, c);
            ImageData {
                bc: bc.map(std::sync::Arc::new),
                rgba: Vec::new(),
                ..img.clone()
            }
        };
        let (normal, high) = (
            pack(TextureCompression::Normal),
            pack(TextureCompression::High),
        );
        assert_eq!(normal.bc.as_ref().map(|b| b.format), Some(BcFormat::Bc1));
        let bc7 = high.bc.as_ref();
        assert!(bc7.is_some_and(|b| b.format == BcFormat::Bc7 && b.levels.len() == 7));
        let (e1, e7) = (error(&img, &normal.decoded()), error(&img, &high.decoded()));
        assert!(e7 < 1.5 && e7 < e1, "BC7 {e7:.2} vs BC1 {e1:.2}");
        // In the pak and back.
        let Some(bc) = high.bc.as_deref() else {
            unreachable!()
        };
        let back = pak::decode_bc(&pak::encode_bc(64, 64, bc));
        assert!(back.is_ok_and(|b| b.bc.as_deref() == Some(bc)));
    }

    #[test]
    fn tiff_qoi_and_dds_files_are_textures() {
        let dir = std::env::temp_dir().join(format!("umbara-formats-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let img = picture(16, 8);
        let Some(rgba) = image::RgbaImage::from_raw(16, 8, img.rgba.clone()) else {
            unreachable!()
        };
        for ext in ["tiff", "tif", "qoi", "dds", "psd", "psb"] {
            assert_eq!(
                AssetKind::of(Path::new(&format!("a.{ext}"))),
                AssetKind::Texture
            );
        }
        for ext in ["tiff", "qoi"] {
            let path = dir.join(format!("pic.{ext}"));
            assert!(rgba.save(&path).is_ok(), "{ext} written");
            let read = import::load_image(&path);
            assert!(
                read.is_ok_and(|r| r.rgba == img.rgba),
                "{ext} reads back exactly"
            );
        }
        // A Photoshop file: its merged image, by its extension.
        let path = dir.join("pic.psd");
        let gray = crate::psd::tests::psd([2, 1], 8, 1, &[vec![10, 250]], true, 0, true);
        assert!(std::fs::write(&path, gray).is_ok());
        let read = import::load_image(&path);
        assert!(
            read.is_ok_and(|r| r.rgba == [10, 10, 10, 255, 250, 250, 250, 255]),
            "psd reads its merged image"
        );
        // A DDS as tools write them (BC7), read back close to the picture.
        let Ok(surface) = (image_dds::SurfaceRgba8 {
            width: 16,
            height: 8,
            depth: 1,
            layers: 1,
            mipmaps: 1,
            data: &img.rgba[..],
        })
        .encode(
            image_dds::ImageFormat::BC7RgbaUnormSrgb,
            image_dds::Quality::Normal,
            image_dds::Mipmaps::GeneratedAutomatic,
        ) else {
            unreachable!("encoded")
        };
        let Ok(dds) = surface.to_dds() else {
            unreachable!("a DDS")
        };
        let mut bytes = Vec::new();
        assert!(dds.write(&mut bytes).is_ok());
        let path = dir.join("pic.dds");
        let _ = std::fs::write(&path, &bytes);
        let read = import::load_image(&path);
        let _ = std::fs::remove_dir_all(&dir);
        let Ok(read) = read else {
            unreachable!("{:?}", read.err())
        };
        assert_eq!((read.width, read.height), (16, 8));
        assert!(error(&img, &read) < 6.0, "{}", error(&img, &read));
        // From memory too (in a pak or a model).
        assert!(pak::decode_image(&bytes).is_ok_and(|r| r.width == 16));
    }

    #[test]
    fn audio_import_settings_convert_clips_once() {
        let dir = std::env::temp_dir().join(format!("umbara-audio-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(dir.join("Assets"));
        let pcm = audio::Pcm {
            sample_rate: 22_050,
            channels: 2,
            samples: (0..22_050 * 2)
                .map(|i| ((i / 2) as f32 * 0.05).sin() * 0.3)
                .collect(),
        };
        let wav = audio::encode_wav(&pcm);
        let _ = std::fs::write(dir.join("Assets/beep.wav"), &wav);
        for ext in ["aif", "aiff", "m4a"] {
            assert_eq!(
                AssetKind::of(Path::new(&format!("a.{ext}"))),
                AssetKind::Audio
            );
        }
        let (mut db, _) = AssetDb::open(&dir);
        db.set_import_cache(Some(dir.join("Library/Imported")));
        let Some(g) = db.guid(&dir.join("Assets/beep.wav")).map(str::to_owned) else {
            unreachable!("found")
        };
        assert_eq!(db.load_audio(&g).as_deref(), Ok(&wav[..]), "kept as it is");
        let settings = AudioImport {
            compression: AudioCompression::Vorbis,
            mono: true,
            quality: 0.3,
        };
        assert_eq!(db.set_audio_import(&g, settings), Ok(()));
        // Read back from the .meta.
        let _ = db.refresh();
        assert_eq!(db.get(&g).map(|a| a.audio), Some(settings));
        let ogg = db.load_audio(&g);
        assert!(
            ogg.as_ref()
                .is_ok_and(|b| b.starts_with(b"OggS") && b.len() < wav.len() / 8)
        );
        assert!(
            dir.join(format!("Library/Imported/{g}.audio")).is_file(),
            "kept"
        );
        assert_eq!(db.load_audio(&g), ogg, "the same from the cache");
        let decoded = ogg.and_then(|b| audio::decode(&b));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(decoded.is_ok_and(|p| p.channels == 1));
    }

    /// Synths are audio clips, read as they are (however they're set to be imported), and
    /// name the recorded clips they play.
    #[test]
    fn synths_are_audio_clips_kept_as_they_are() {
        let dir = std::env::temp_dir().join(format!("umbara-synth-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(dir.join("Assets"));
        let _ = std::fs::write(dir.join("Assets/beep.wav"), b"RIFF");
        assert_eq!(AssetKind::of(Path::new("Engine.usynth")), AssetKind::Audio);
        assert_eq!(AssetKind::of(Path::new("Engine.USYNTH")), AssetKind::Audio);
        assert!(is_synth(Path::new("a/Engine.usynth")) && !is_synth(Path::new("beep.wav")));
        let (mut db, _) = AssetDb::open(&dir);
        db.set_import_cache(Some(dir.join("Library/Imported")));
        let Some(beep) = db.guid(&dir.join("Assets/beep.wav")).map(str::to_owned) else {
            unreachable!("found")
        };
        let text = format!(r#"Synth(nodes: [("s", Sample(clip: "{beep}"))], output: "s")"#);
        let _ = std::fs::write(dir.join("Assets/Engine.usynth"), &text);
        let _ = db.refresh();
        let Some(g) = db
            .guid(&dir.join("Assets/Engine.usynth"))
            .map(str::to_owned)
        else {
            unreachable!("found")
        };
        assert_eq!(db.get(&g).map(|a| a.kind), Some(AssetKind::Audio));
        let settings = AudioImport {
            compression: AudioCompression::Vorbis,
            mono: true,
            quality: 0.3,
        };
        let _ = db.set_audio_import(&g, settings);
        let read = db.load_audio(&g);
        assert_eq!(read.as_deref(), Ok(text.as_bytes()), "as it is");
        let meta = std::fs::read_to_string(dir.join("Assets/Engine.usynth.meta"));
        assert!(
            meta.is_ok_and(|m| !m.contains("compression")),
            "no import settings"
        );
        let refs = db.references(std::slice::from_ref(&beep));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(refs, [dir.join("Assets/Engine.usynth")]);
    }

    #[test]
    fn references_are_found_by_guid_and_by_path() {
        let dir = std::env::temp_dir().join(format!("umbara-refs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(dir.join("Levels"));
        let _ = std::fs::write(dir.join("Levels/one.json"), "{}");
        let _ = std::fs::write(dir.join("rock.png"), b"not really");
        let (db, _) = AssetDb::open(&dir);
        let guid = |p: &str| db.guid(&dir.join(p)).unwrap_or_default().to_owned();
        let (rock, one) = (guid("rock.png"), guid("Levels/one.json"));
        let _ = std::fs::write(dir.join("Rock.umat"), format!("base_map: \"{rock}\""));
        let _ = std::fs::write(
            dir.join("Loader.luau"),
            "local l = Data.json(\"Levels/one.json\")",
        );
        let _ = std::fs::write(dir.join("Unrelated.luau"), "return {}");
        let (db, _) = AssetDb::open(&dir);
        let rel = |v: Vec<PathBuf>| -> Vec<String> {
            v.iter()
                .map(|p| {
                    p.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                })
                .collect()
        };
        assert_eq!(
            rel(db.references(std::slice::from_ref(&rock))),
            ["Rock.umat"]
        );
        assert_eq!(
            rel(db.references(std::slice::from_ref(&one))),
            ["Loader.luau"],
            "by its path"
        );
        // A text style and a font family name theirs by GUID too; a model's import, the
        // materials it puts in place of its own; scripts, the scripts they add or require
        // by name.
        let _ = std::fs::write(dir.join("Title.utextstyle"), format!("(fill: \"{rock}\")"));
        let _ = std::fs::write(dir.join("Sans.ufont"), format!("(regular: \"{rock}\")"));
        let _ = std::fs::write(dir.join("Crate.obj"), "v 0 0 0\n");
        let _ = std::fs::write(dir.join("Inventory.luau"), "return {}");
        let _ = std::fs::write(
            dir.join("Player.luau"),
            "local inv = self.entity:add_component(\"Inventory\")",
        );
        let (mut db, _) = AssetDb::open(&dir);
        let material = guid("Rock.umat");
        let crate_ = db
            .guid(&dir.join("Crate.obj"))
            .unwrap_or_default()
            .to_owned();
        let mut import = ModelImport::default();
        import.remap.insert("Wood".into(), material.clone());
        let _ = db.set_model_import(&crate_, import);
        let mut found = rel(db.references(std::slice::from_ref(&rock)));
        found.sort();
        assert_eq!(found, ["Rock.umat", "Sans.ufont", "Title.utextstyle"]);
        assert_eq!(
            rel(db.references(std::slice::from_ref(&material))),
            ["Crate.obj"]
        );
        let inventory = db
            .guid(&dir.join("Inventory.luau"))
            .unwrap_or_default()
            .to_owned();
        assert_eq!(rel(db.references(&[inventory])), ["Player.luau"]);
        // A folder: the assets in it.
        assert_eq!(db.guids_under(&dir.join("Levels")), [one]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A glTF whose geometry is in a .bin beside it: the import cache notices when the .bin
    /// changes (not only the .gltf), and the editor's cache forgets models read from it.
    #[test]
    fn models_are_imported_again_when_their_files_change() {
        let dir = std::env::temp_dir().join(format!("umbara-deps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let bin = |x: f32| {
            let mut b = Vec::new();
            for v in [0.0, 0.0, 0.0, x, 0.0, 0.0, 0.0, 1.0, 0.0f32] {
                b.extend_from_slice(&v.to_le_bytes());
            }
            for i in [0u16, 1, 2, 0] {
                b.extend_from_slice(&i.to_le_bytes());
            }
            b
        };
        let _ = std::fs::write(dir.join("tri.bin"), bin(1.0));
        let gltf = r#"{"asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}],
            "nodes": [{"mesh": 0}], "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "indices": 1}]}],
            "buffers": [{"byteLength": 44, "uri": "tri.bin"}],
            "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 36}, {"buffer": 0, "byteOffset": 36, "byteLength": 6}],
            "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0]},
                {"bufferView": 1, "componentType": 5123, "count": 3, "type": "SCALAR"}]}"#;
        let _ = std::fs::write(dir.join("tri.gltf"), gltf);
        let cache = library::ImportCache::new(dir.join("Library"));
        let path = dir.join("tri.gltf");
        let first = cache.model("g", &path, &ModelImport::default());
        assert!(
            first
                .as_ref()
                .is_ok_and(|m| m.sources == [dir.join("tri.bin")])
        );
        let x = |m: &Result<ModelData, String>| {
            m.as_ref().ok().map(|m| m.meshes[0].data.positions[1][0])
        };
        assert_eq!(x(&first), Some(1.0));
        // From the cache: the same, its sources known.
        let again = cache.model("g", &path, &ModelImport::default());
        assert!(again.as_ref().is_ok_and(|m| m.sources.len() == 1));
        // The .bin changes (a later time, another size): imported again.
        std::thread::sleep(std::time::Duration::from_millis(20));
        let mut wider = bin(3.0);
        wider.extend_from_slice(&[0, 0, 0, 0]);
        let _ = std::fs::write(dir.join("tri.bin"), wider);
        let changed = cache.model("g", &path, &ModelImport::default());
        assert_eq!(x(&changed), Some(3.0));
        // The editor's cache forgets a model read from a changed file.
        let mut ac = AssetCache::default();
        if let Ok(m) = changed {
            ac.models.insert("g".into(), Ok(std::sync::Arc::new(m)));
        }
        assert_eq!(ac.invalidate_sources(&[dir.join("tri.bin")]), ["g"]);
        assert!(ac.models.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Through the import cache, a model keeps its import's warnings; a texture it names that
    /// isn't there yet is looked for again once it comes; the files it was read from are named
    /// without Windows' `\\?\` prefix, as the editor names them when they change.
    #[test]
    fn cached_models_keep_their_warnings_and_wait_for_their_textures() {
        let dir = std::env::temp_dir().join(format!("umbara-cachewarn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let cache = library::ImportCache::new(dir.join("Library"));
        let default = ModelImport::default();
        // An OBJ whose blue.png isn't there yet.
        let _ = std::fs::write(dir.join("quad.obj"), QUAD_OBJ);
        let _ = std::fs::write(dir.join("quad.mtl"), QUAD_MTL);
        let images = |m: Result<ModelData, String>| m.map(|m| m.images.len()).ok();
        assert_eq!(
            images(cache.model("q", &dir.join("quad.obj"), &default)),
            Some(0)
        );
        assert_eq!(
            images(cache.model("q", &dir.join("quad.obj"), &default)),
            Some(0)
        );
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 255, 255]));
        let _ = img.save(dir.join("blue.png"));
        assert_eq!(
            images(cache.model("q", &dir.join("quad.obj"), &default)),
            Some(1)
        );
        // A glTF whose image is missing: told the first time and the next.
        let _ = std::fs::write(dir.join("tri.bin"), [0u8; 36]);
        let gltf = r#"{"asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}],
            "nodes": [{"mesh": 0}], "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
            "images": [{"uri": "gone.png"}],
            "buffers": [{"byteLength": 36, "uri": "tri.bin"}],
            "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 36}],
            "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [0, 0, 0]}]}"#;
        let _ = std::fs::write(dir.join("tri.gltf"), gltf);
        // As a command line names it (canonical: `\\?\C:\…` on Windows).
        let path = std::fs::canonicalize(dir.join("tri.gltf")).unwrap_or(dir.join("tri.gltf"));
        let first = cache.model("t", &path, &default);
        let Ok(first) = first else {
            unreachable!("{:?}", first.err());
        };
        assert!(!first.warnings.is_empty());
        let again = cache.model("t", &path, &default);
        let Ok(again) = again else {
            unreachable!("{:?}", again.err());
        };
        assert_eq!(again.warnings, first.warnings);
        assert!(!again.sources.is_empty());
        for s in &again.sources {
            assert_eq!(*s, plain_path(s));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Files are put in place whole: written over, they hold the new text and nothing is
    /// left beside them.
    #[test]
    fn files_are_written_whole() {
        let dir = std::env::temp_dir().join(format!("umbara-atomic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let f = dir.join("a.uscene");
        assert!(write_atomic(&f, "first").is_ok());
        assert!(write_atomic(&f, "second").is_ok());
        assert_eq!(std::fs::read_to_string(&f).ok().as_deref(), Some("second"));
        let left: Vec<_> = std::fs::read_dir(&dir)
            .map(|rd| rd.flatten().map(|e| e.file_name()).collect())
            .unwrap_or_default();
        assert_eq!(left, ["a.uscene"]);
        // A folder that isn't there: an error, nothing made.
        assert!(write_atomic(dir.join("no/b.uscene"), "x").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn verbatim_paths_are_made_plain() {
        let plain = |s: &str| plain_path(std::path::Path::new(s));
        assert_eq!(
            plain(r"\\?\C:\Game\Assets"),
            PathBuf::from(r"C:\Game\Assets")
        );
        assert_eq!(
            plain(r"\\?\UNC\server\share\a"),
            PathBuf::from(r"\\server\share\a")
        );
        assert_eq!(
            plain(r"\\?\Volume{1234}\a"),
            PathBuf::from(r"\\?\Volume{1234}\a")
        );
        assert_eq!(plain("/home/me/Game"), PathBuf::from("/home/me/Game"));
    }

    /// A refresh that finds nothing new leaves the revision as it was; a .meta is read again
    /// once it's edited.
    #[test]
    fn refreshes_count_changes_and_read_metas_again_only_when_edited() {
        let dir = std::env::temp_dir().join(format!("umbara-revision-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join("a.luau"), "return {}");
        let (mut db, _) = AssetDb::open(&dir);
        let first = db.revision();
        let _ = db.refresh();
        assert_eq!(db.revision(), first, "nothing changed");
        let _ = std::fs::write(dir.join("b.luau"), "return {}");
        let _ = db.refresh();
        assert_ne!(db.revision(), first, "a file came");
        // A .meta edited (a merge brought another GUID): read again.
        let meta = dir.join("a.luau.meta");
        std::thread::sleep(std::time::Duration::from_millis(20));
        let _ = std::fs::write(
            &meta,
            "guid = \"cafe0001\"
",
        );
        let _ = db.refresh();
        assert_eq!(db.guid(&dir.join("a.luau")), Some("cafe0001"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A .meta left with merge conflict markers keeps the GUID it names (the first), with a
    /// warning, and isn't rewritten: what refers to the asset still finds it.
    #[test]
    fn unreadable_metas_keep_their_guid() {
        let dir = std::env::temp_dir().join(format!("umbara-badmeta-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join("a.luau"), "return {}");
        let conflicted =
            "<<<<<<< HEAD\nguid = \"aaaa1111\"\n=======\nguid = \"bbbb2222\"\n>>>>>>> other\n";
        let _ = std::fs::write(dir.join("a.luau.meta"), conflicted);
        let (db, r) = AssetDb::open(&dir);
        assert_eq!(db.guid(&dir.join("a.luau")), Some("aaaa1111"));
        assert!(
            r.warnings.iter().any(|w| w.contains("can't be read")),
            "{:?}",
            r.warnings
        );
        let left = std::fs::read_to_string(dir.join("a.luau.meta")).unwrap_or_default();
        assert_eq!(left, conflicted, "left for its owner to fix");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
