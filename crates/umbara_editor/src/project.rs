//! An Umbara project on disk: a folder with `umbara.toml` and the game's files under `Assets/`.
//!
//! ```text
//! MyGame/
//! ├── umbara.toml
//! ├── Assets/      what the Project panel shows
//! │   ├── Materials/
//! │   ├── Models/
//! │   ├── Scenes/
//! │   ├── Scripts/
//! │   └── Textures/
//! ├── Packages/    the packages imported into it (`.umbarapkg`)
//! ├── Library/     the editor's cache and state (not versioned)
//! └── Builds/      exported games (not versioned)
//! ```

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use umbara_runtime::export::BuildSettings;
use umbara_scene::settings::{GraphicsSettings, PhysicsSettings};
use umbara_scene::tags::TagsAndLayers;

pub const PROJECT_FILE: &str = "umbara.toml";
/// The game's files: `Assets`.
pub const ASSETS: &str = "Assets";
/// What the editor keeps for itself.
pub const LIBRARY: &str = "Library";

#[derive(Serialize, Deserialize)]
struct Manifest {
    project: Section,
    #[serde(default)]
    build: BuildSettings,
    #[serde(default)]
    input_system: InputSystem,
    #[serde(default)]
    tags_and_layers: TagsAndLayers,
    #[serde(default)]
    settings: SettingsAssets,
}

/// The settings assets the project uses (Edit > Project Settings), by GUID.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SettingsAssets {
    /// A `.ugraphics`.
    pub graphics: String,
    /// A `.uphysics`.
    pub physics: String,
}

/// Where new projects go unless another folder is chosen: "Umbara Projects" in the user's
/// Documents folder. That's the system's Documents folder on Windows (wherever it was moved,
/// OneDrive included) and macOS (`~/Documents`), and on Linux the XDG documents folder
/// (`XDG_DOCUMENTS_DIR`, usually `~/Documents`), else `~/Documents`; the home folder if there
/// is no such folder at all.
pub fn default_projects_dir() -> PathBuf {
    let docs = dirs::document_dir()
        .or_else(|| {
            dirs::home_dir()
                .map(|h| h.join("Documents"))
                .filter(|d| d.is_dir())
        })
        .or_else(dirs::home_dir)
        .unwrap_or_default();
    docs.join("Umbara Projects")
}

/// Where a new project's settings assets go.
pub const SETTINGS_DIR: &str = "Settings";

/// The files a new project starts with, under `Assets/` (the settings assets once it's first
/// opened): what [`Project::is_untouched`] looks for.
pub const NEW_PROJECT_ASSETS: [&str; 6] = [
    "Scenes/Main.uscene",
    "Scripts/Rotator.luau",
    "Settings/Input.uinput",
    "Settings/Post Process.upost",
    "Settings/Graphics.ugraphics",
    "Settings/Physics.uphysics",
];

/// Which input actions asset the project uses (Edit > Project Settings > Input).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InputSystem {
    /// The `.uinput`'s GUID; empty: the first in the project, or the default actions.
    pub actions: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Section {
    name: String,
    /// The editor version that last opened the project (and brought its files up to date):
    /// what a newer one checks to know whether they need migrating.
    umbara: String,
    /// The editor version that created it (projects older than this field: the version
    /// that last opened them before it, as nothing older is known).
    #[serde(default)]
    created: String,
}

/// "Umbara 0.2.0": the editor's name and version, as its window's title ends.
pub fn editor_title() -> String {
    format!("Umbara {}", env!("CARGO_PKG_VERSION"))
}

/// A version's numbers (`major.minor.patch`; what's after a `-` or `+` left out, missing
/// numbers 0).
fn version_numbers(v: &str) -> [u32; 3] {
    let core = v.trim().split(['-', '+']).next().unwrap_or_default();
    let mut out = [0; 3];
    for (slot, part) in out.iter_mut().zip(core.split('.')) {
        *slot = part.trim().parse().unwrap_or(0);
    }
    out
}

/// How a project's version compares with this editor's, once opened (see
/// [`Project::bring_up_to_date`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VersionCheck {
    /// The same version.
    Current,
    /// Last opened by an older editor (its version): now this one's (migrations, when
    /// there are, run here).
    Updated(String),
    /// Last opened by a newer editor (its version): left as it is; things it has may not
    /// open here.
    Newer(String),
}

#[derive(Clone, Debug)]
pub struct Project {
    pub root: PathBuf,
    pub name: String,
    /// How the game is built (File > Build Settings), kept in `umbara.toml`.
    pub build: BuildSettings,
    /// The input actions scripts use (Edit > Project Settings).
    pub input_system: InputSystem,
    /// Tags and layer names (Edit > Project Settings).
    pub tags_and_layers: TagsAndLayers,
    /// What `umbara.toml` asked for that can't be (said by `umbara-cli check` and the
    /// editor's console).
    pub warnings: Vec<String>,
    /// The graphics and physics settings assets it uses (Edit > Project Settings).
    pub settings: SettingsAssets,
    section: Section,
}

/// A new project's `AGENTS.md`, for the coding agents that work on it: its layout, the rules
/// they'd otherwise break (the `.meta` files) and how to check their work with `umbara-cli`.
pub const AGENTS_TEMPLATE: &str = include_str!("agents.md");

/// The project `name`'s `AGENTS.md`, with this editor's version (and its docs). LF line ends
/// whatever the template was checked out with.
pub fn agents_md(name: &str) -> String {
    AGENTS_TEMPLATE
        .replace("\r\n", "\n")
        .replace("{name}", name)
        .replace("{version}", env!("CARGO_PKG_VERSION"))
}

const STARTER_SCRIPT: &str = r#"--!strict
-- A Luau script. Add it to an entity (drag it onto the entity, or Add Component > Script)
-- and press Play.

local Rotator = GameScript()

-- Fields like this one show in the inspector, where each entity can set its own.
Rotator.speed = 45.0

function Rotator:start()
    print("Rotating " .. self.entity.name)
end

function Rotator:update(dt: number)
    self.transform:rotate(vector.create(0, self.speed * dt, 0))
end

return Rotator
"#;

/// What the editor remembers per project (in `Library/`, not versioned).
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct EditorState {
    /// The scene open last, relative to the project.
    last_scene: Option<String>,
}

impl Project {
    /// Opens the project in `root`, which must hold an `umbara.toml`.
    pub fn open(root: &Path) -> Result<Project, String> {
        let file = root.join(PROJECT_FILE);
        let text = std::fs::read_to_string(&file)
            .map_err(|e| format!("{} is not an Umbara project: {e}", root.display()))?;
        let manifest: Manifest =
            toml::from_str(&text).map_err(|e| format!("{}: {e}", file.display()))?;
        let assets = root.join(ASSETS);
        if !assets.is_dir() {
            std::fs::create_dir_all(&assets).map_err(|e| format!("{}: {e}", assets.display()))?;
        }
        Ok(Project {
            root: root.to_owned(),
            name: manifest.project.name.clone(),
            build: manifest.build,
            input_system: manifest.input_system,
            warnings: manifest.tags_and_layers.dropped(),
            tags_and_layers: manifest.tags_and_layers.normalized(),
            settings: manifest.settings,
            section: manifest.project,
        })
    }

    /// The editor version that created the project.
    pub fn created_with(&self) -> &str {
        if self.section.created.is_empty() {
            &self.section.umbara
        } else {
            &self.section.created
        }
    }

    /// The editor version that last opened it.
    pub fn opened_with(&self) -> &str {
        &self.section.umbara
    }

    /// The project checked against this editor's version as it's opened: last opened by an
    /// older one, it's brought up to date (`umbara.toml` then says this version); by a newer
    /// one, it's left as it is.
    pub fn bring_up_to_date(&mut self) -> Result<VersionCheck, String> {
        self.bring_up_to_date_for(env!("CARGO_PKG_VERSION"))
    }

    fn bring_up_to_date_for(&mut self, editor: &str) -> Result<VersionCheck, String> {
        let was = self.section.umbara.clone();
        let (theirs, ours) = (version_numbers(&was), version_numbers(editor));
        if theirs > ours {
            return Ok(VersionCheck::Newer(was));
        }
        let created_missing = self.section.created.is_empty();
        if theirs == ours && !created_missing {
            return Ok(VersionCheck::Current);
        }
        // Migrations from `was` go here, once there are any.
        if created_missing {
            self.section.created = was.clone();
        }
        self.section.umbara = editor.to_owned();
        self.save_build_settings()?;
        Ok(if theirs == ours {
            VersionCheck::Current
        } else {
            VersionCheck::Updated(was)
        })
    }

    /// Creates the project `name` in a new folder inside `parent`.
    pub fn create(parent: &Path, name: &str) -> Result<Project, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("The project needs a name".to_owned());
        }
        if name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']) {
            return Err(format!("\"{name}\" can't be a folder name"));
        }
        let root = parent.join(name);
        if root.exists() {
            return Err(format!("{} already exists", root.display()));
        }
        let io = |e: std::io::Error| format!("{}: {e}", root.display());
        for dir in ["Materials", "Models", "Scenes", "Scripts", "Textures"] {
            std::fs::create_dir_all(root.join(ASSETS).join(dir)).map_err(io)?;
        }
        let manifest = Manifest {
            project: Section {
                name: name.to_owned(),
                umbara: env!("CARGO_PKG_VERSION").to_owned(),
                created: env!("CARGO_PKG_VERSION").to_owned(),
            },
            build: BuildSettings::default(),
            input_system: InputSystem::default(),
            tags_and_layers: TagsAndLayers::default(),
            settings: SettingsAssets::default(),
        };
        let text = toml::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
        umbara_assets::write_atomic(root.join(PROJECT_FILE), text).map_err(io)?;
        umbara_assets::write_atomic(root.join(".gitignore"), "/Library\n/Builds\n/Screenshots\n")
            .map_err(io)?;
        umbara_assets::write_atomic(root.join(".gitattributes"), crate::vcs::GITATTRIBUTES)
            .map_err(io)?;
        umbara_assets::write_atomic(root.join("AGENTS.md"), agents_md(name)).map_err(io)?;
        umbara_assets::write_atomic(root.join("Assets/Scripts/Rotator.luau"), STARTER_SCRIPT)
            .map_err(io)?;
        // The default actions: Gameplay (Move, Look, Jump, Fire, Sprint) and UI.
        let actions = umbara_script::InputActions::default().to_ron()?;
        let settings = root.join(ASSETS).join(SETTINGS_DIR);
        std::fs::create_dir_all(&settings).map_err(io)?;
        umbara_assets::write_atomic(settings.join("Input.uinput"), actions).map_err(io)?;
        // The default post-processing profile, which the main scene's global volume names
        // (and the graphics settings, once they're made, put under every volume).
        let profile = umbara_assets::write_new_asset(
            &settings.join("Post Process.upost"),
            umbara_scene::components::PostProfile::default().to_ron(),
        )?;
        let mut scene = umbara_scene::Scene::default_3d("New Scene");
        if let Some(v) = scene.find("Post Process Volume") {
            scene.insert(
                v,
                umbara_scene::components::Volume {
                    profile: umbara_scene::components::PostProfileRef::new(profile),
                    ..Default::default()
                },
            );
        }
        let main = root.join("Assets/Scenes/Main.uscene");
        umbara_assets::write_atomic(&main, scene.to_ron().unwrap_or_default()).map_err(io)?;
        let project = Project::open(&root)?;
        project.set_last_scene(&main);
        Ok(project)
    }

    fn state_file(&self) -> PathBuf {
        self.root.join(LIBRARY).join("editor.toml")
    }

    /// The scene to open: the one open last, or the first in `Assets/`.
    pub fn last_scene(&self) -> Option<PathBuf> {
        let state: EditorState = std::fs::read_to_string(self.state_file())
            .ok()
            .and_then(|t| toml::from_str(&t).ok())
            .unwrap_or_default();
        state
            .last_scene
            .map(|rel| self.root.join(rel))
            .filter(|p| p.is_file())
            .or_else(|| first_scene(&self.assets()))
    }

    /// Where the Scene view's camera was left in each scene (`Library/SceneViews.ron`), by
    /// the scene's path in the project.
    fn scene_views(&self) -> std::collections::BTreeMap<String, crate::viewport::EditorCamera> {
        std::fs::read_to_string(self.root.join(LIBRARY).join("SceneViews.ron"))
            .ok()
            .and_then(|t| ron::from_str(&t).ok())
            .unwrap_or_default()
    }

    /// The scene's path as the project names it (`None`: not in the project).
    fn scene_key(&self, scene: &Path) -> Option<String> {
        let rel = scene.strip_prefix(&self.root).ok()?;
        Some(rel.to_string_lossy().replace('\\', "/"))
    }

    /// Where the Scene view's camera was left in `scene`, if it was.
    pub fn scene_view(&self, scene: &Path) -> Option<crate::viewport::EditorCamera> {
        let key = self.scene_key(scene)?;
        self.scene_views().remove(&key)
    }

    /// Remembers where the Scene view's camera is in `scene`, for when it opens again.
    pub fn set_scene_view(&self, scene: &Path, camera: crate::viewport::EditorCamera) {
        let Some(key) = self.scene_key(scene) else {
            return;
        };
        let mut views = self.scene_views();
        if views.get(&key) == Some(&camera) {
            return;
        }
        views.insert(key, camera);
        if let Ok(text) = ron::ser::to_string_pretty(&views, ron::ser::PrettyConfig::default()) {
            let _ = std::fs::create_dir_all(self.root.join(LIBRARY));
            let _ =
                umbara_assets::write_atomic(self.root.join(LIBRARY).join("SceneViews.ron"), text);
        }
    }

    pub fn set_last_scene(&self, path: &Path) {
        let rel = path.strip_prefix(&self.root).unwrap_or(path);
        let state = EditorState {
            last_scene: Some(rel.to_string_lossy().replace('\\', "/")),
        };
        if let Ok(text) = toml::to_string(&state) {
            let _ = std::fs::create_dir_all(self.root.join(LIBRARY));
            let _ = umbara_assets::write_atomic(self.state_file(), text);
        }
    }

    /// Makes sure the project has its graphics and physics settings assets: the ones it
    /// names, else the first of each kind, else new ones in `Assets/Settings/` (with a
    /// post-processing profile for the graphics' default). A new project gets them so.
    /// True when files were written: the asset database should look again.
    pub fn ensure_settings(&mut self, db: &umbara_assets::AssetDb) -> Result<bool, String> {
        use umbara_assets::AssetKind;
        let dir = self.assets().join(SETTINGS_DIR);
        let has = |guid: &str, kind: AssetKind| db.get(guid).is_some_and(|a| a.kind == kind);
        let mut changed = false;
        let mut wrote = false;
        if !has(&self.settings.graphics, AssetKind::GraphicsSettings) {
            changed = true;
            match db.of_kind(AssetKind::GraphicsSettings).next() {
                Some(a) => self.settings.graphics = a.guid.clone(),
                None => {
                    let mut g = GraphicsSettings::default();
                    if g.post_profile.0.is_empty() {
                        let profile = match db.of_kind(AssetKind::PostProfile).next() {
                            Some(p) => p.guid.clone(),
                            None => umbara_assets::write_new_asset(
                                &dir.join("Post Process.upost"),
                                umbara_scene::components::PostProfile::default().to_ron(),
                            )?,
                        };
                        g.post_profile = umbara_scene::components::PostProfileRef::new(profile);
                    }
                    self.settings.graphics = umbara_assets::write_new_asset(
                        &dir.join("Graphics.ugraphics"),
                        g.to_ron(),
                    )?;
                    wrote = true;
                }
            }
        }
        if !has(&self.settings.physics, AssetKind::PhysicsSettings) {
            changed = true;
            match db.of_kind(AssetKind::PhysicsSettings).next() {
                Some(a) => self.settings.physics = a.guid.clone(),
                None => {
                    let p = PhysicsSettings::default();
                    self.settings.physics =
                        umbara_assets::write_new_asset(&dir.join("Physics.uphysics"), p.to_ron())?;
                    wrote = true;
                }
            }
        }
        if changed {
            self.save_build_settings()?;
        }
        Ok(wrote)
    }

    /// Writes the build settings back to `umbara.toml`.
    pub fn save_build_settings(&self) -> Result<(), String> {
        let manifest = Manifest {
            project: self.section.clone(),
            build: self.build.clone(),
            input_system: self.input_system.clone(),
            tags_and_layers: self.tags_and_layers.clone(),
            settings: self.settings.clone(),
        };
        let text = toml::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
        let file = self.root.join(PROJECT_FILE);
        umbara_assets::write_atomic(&file, text).map_err(|e| format!("{}: {e}", file.display()))
    }

    /// Whether the project still holds only what a new one starts with (the files of
    /// [`NEW_PROJECT_ASSETS`], their `.meta`, empty folders) and no packages: a whole game's
    /// package imported into it replaces its scene and settings, and sets it up as the game.
    pub fn is_untouched(&self) -> bool {
        fn only_starters(dir: &Path, assets: &Path) -> bool {
            let Ok(rd) = std::fs::read_dir(dir) else {
                return true;
            };
            rd.flatten().all(|e| {
                let p = e.path();
                if p.is_dir() {
                    return only_starters(&p, assets);
                }
                let rel = p
                    .strip_prefix(assets)
                    .map(|r| r.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_default();
                let rel = rel
                    .strip_suffix(&format!(".{}", umbara_assets::META_EXT))
                    .unwrap_or(&rel);
                NEW_PROJECT_ASSETS.contains(&rel)
            })
        }
        umbara_assets::package::installed(&self.root).is_empty()
            && only_starters(&self.assets(), &self.assets())
    }

    /// The settings a package of the whole game carries (`umbara.toml`'s `build`, without
    /// its platform and output folder, `input_system`, `tags_and_layers` and `settings`).
    pub fn package_settings(&self) -> toml::Table {
        let mut out = toml::Table::new();
        let mut put = |key: &str, value: Result<toml::Table, toml::ser::Error>| {
            if let Ok(t) = value {
                out.insert(key.to_owned(), toml::Value::Table(t));
            }
        };
        let mut build = toml::Table::try_from(&self.build);
        if let Ok(b) = &mut build {
            b.remove("platform");
            b.remove("output");
        }
        put("build", build);
        put("input_system", toml::Table::try_from(&self.input_system));
        put(
            "tags_and_layers",
            toml::Table::try_from(&self.tags_and_layers),
        );
        put("settings", toml::Table::try_from(&self.settings));
        out
    }

    /// Takes the settings a package carries ([`Project::package_settings`]) into this
    /// project, the assets they name being here (`exists`, by GUID), and saves them. Tags are
    /// added; the package's layer names fill this project's unnamed layers; the input actions
    /// and the graphics and physics settings become the package's; its Scenes In Build are
    /// added, and a project with none takes its whole Build Settings (but the platform and
    /// output folder). Returns what was left out.
    pub fn apply_package_settings(
        &mut self,
        settings: &toml::Table,
        exists: &dyn Fn(&str) -> bool,
    ) -> Result<Vec<String>, String> {
        fn section<T: serde::de::DeserializeOwned + Default>(t: &toml::Table, key: &str) -> T {
            t.get(key)
                .and_then(|v| v.clone().try_into().ok())
                .unwrap_or_default()
        }
        let mut notes = Vec::new();
        let tl: TagsAndLayers = section(settings, "tags_and_layers");
        for tag in tl.tags {
            if !tag.is_empty() && !self.tags_and_layers.tags.contains(&tag) {
                self.tags_and_layers.tags.push(tag);
            }
        }
        let first = umbara_scene::tags::FIRST_USER_LAYER;
        for (i, name) in tl.layers.iter().enumerate().skip(first) {
            let Some(ours) = self.tags_and_layers.layers.get_mut(i) else {
                break;
            };
            if name.is_empty() || ours == name {
                continue;
            }
            if ours.is_empty() {
                *ours = name.clone();
            } else {
                notes.push(format!(
                    "layer {i} is \"{ours}\" here: the package's \"{name}\" left out"
                ));
            }
        }
        let input: InputSystem = section(settings, "input_system");
        if !input.actions.is_empty() && exists(&input.actions) {
            self.input_system.actions = input.actions;
        }
        let assets: SettingsAssets = section(settings, "settings");
        if !assets.graphics.is_empty() && exists(&assets.graphics) {
            self.settings.graphics = assets.graphics;
        }
        if !assets.physics.is_empty() && exists(&assets.physics) {
            self.settings.physics = assets.physics;
        }
        let build: BuildSettings = section(settings, "build");
        let scenes: Vec<String> = build.scenes.iter().filter(|g| exists(g)).cloned().collect();
        if self.build.scenes.is_empty() && self.build.main_scene.is_empty() {
            let BuildSettings {
                name,
                main_scene,
                window,
                version,
                company,
                icon,
                ..
            } = build;
            self.build = BuildSettings {
                name,
                main_scene: if exists(&main_scene) {
                    main_scene
                } else {
                    String::new()
                },
                scenes,
                window,
                version,
                company,
                icon: if exists(&icon) { icon } else { String::new() },
                ..std::mem::take(&mut self.build)
            };
        } else {
            for g in scenes {
                if !self.build.scenes.contains(&g) {
                    self.build.scenes.push(g);
                }
            }
        }
        self.tags_and_layers = std::mem::take(&mut self.tags_and_layers).normalized();
        self.save_build_settings()?;
        Ok(notes)
    }

    pub fn assets(&self) -> PathBuf {
        self.root.join(ASSETS)
    }

    /// Where scripts' names start (`Scripts/Rotator.luau`, as errors and the debugger's stack
    /// show them): the folder the asset database reads.
    pub fn scripts_root(&self) -> PathBuf {
        self.assets()
    }

    /// Where the Game view's screenshots go unless told otherwise.
    pub fn screenshots(&self) -> PathBuf {
        self.root.join("Screenshots")
    }

    /// Where builds go unless told otherwise.
    pub fn builds(&self) -> PathBuf {
        self.root.join("Builds")
    }
}

/// The first `.uscene` under `dir`, depth first, in name order.
fn first_scene(dir: &Path) -> Option<PathBuf> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .collect();
    entries.sort();
    entries
        .iter()
        .find(|p| p.extension().is_some_and(|e| e == "uscene"))
        .cloned()
        .or_else(|| {
            entries
                .iter()
                .filter(|p| p.is_dir())
                .find_map(|d| first_scene(d))
        })
}

/// Scripts, prefabs and data files of a project, read from its files: what its game runs
/// with in the editor (and from the command line).
pub struct ProjectSource<'a>(pub &'a umbara_assets::AssetDb);

impl umbara_script::ScriptSource for ProjectSource<'_> {
    fn assets_folder(&self) -> Option<std::path::PathBuf> {
        Some(self.0.root().to_owned())
    }

    fn script(&self, guid: &str) -> Result<umbara_script::ScriptCode, String> {
        match self.0.path(guid) {
            Some(path) => umbara_script::ScriptCode::read(path, self.0.root()),
            None => Err(format!("a script ({guid}) is missing from the project")),
        }
    }

    fn prefab(&self, guid: &str) -> Option<umbara_scene::SceneData> {
        let path = self.0.path(guid)?;
        if umbara_assets::AssetKind::of(path) != umbara_assets::AssetKind::Prefab {
            return None;
        }
        ron::from_str(&std::fs::read_to_string(path).ok()?).ok()
    }

    fn modules(&self) -> Vec<umbara_script::ScriptCode> {
        self.0
            .of_kind(umbara_assets::AssetKind::Script)
            .filter_map(|a| umbara_script::ScriptCode::read(&a.path, self.0.root()).ok())
            .collect()
    }

    fn scripts(&self) -> Vec<(String, umbara_script::ScriptCode)> {
        self.0
            .of_kind(umbara_assets::AssetKind::Script)
            .filter_map(|a| {
                let code = umbara_script::ScriptCode::read(&a.path, self.0.root()).ok()?;
                Some((a.guid.clone(), code))
            })
            .collect()
    }

    fn data_files(&self) -> Vec<umbara_script::data::DataFile> {
        let assets = self.0.root();
        self.0
            .of_kind(umbara_assets::AssetKind::Data)
            .filter_map(|a| {
                Some(umbara_script::data::DataFile {
                    guid: a.guid.clone(),
                    path: a
                        .path
                        .strip_prefix(assets)
                        .ok()?
                        .to_string_lossy()
                        .replace('\\', "/"),
                    text: std::fs::read_to_string(&a.path).ok()?,
                })
            })
            .collect()
    }

    fn post_profiles(&self) -> Vec<(String, umbara_scene::components::PostProfile)> {
        self.0
            .of_kind(umbara_assets::AssetKind::PostProfile)
            .filter_map(|a| {
                let text = std::fs::read_to_string(&a.path).ok()?;
                let p = umbara_scene::components::PostProfile::from_ron(&text).ok()?;
                Some((a.guid.clone(), p))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The debugger tells Visual Studio Code a stopped script's file from its name and the
    /// root the editor gives it: the script's own file, in a folder of `Assets`.
    #[test]
    fn the_debugger_finds_a_scripts_file_from_its_name() {
        use umbara_script::ScriptSource;
        let parent = std::env::temp_dir().join(format!("umbara-debug-root-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&parent);
        let _ = std::fs::create_dir_all(&parent);
        let Ok(p) = Project::create(&parent, "Debug Root") else {
            unreachable!("made");
        };
        let file = p.assets().join("Scripts").join("Probe.luau");
        let _ = std::fs::create_dir_all(p.assets().join("Scripts"));
        let _ = std::fs::write(&file, "return GameScript()\n");
        let (db, _) = umbara_assets::AssetDb::open(&p.assets());
        let Some(guid) = db.guid(&file).map(str::to_owned) else {
            unreachable!("the script is an asset");
        };
        let Ok(code) = ProjectSource(&db).script(&guid) else {
            unreachable!("read");
        };
        assert_eq!(code.name, "Scripts/Probe.luau");
        let d = umbara_script::Debugger::new();
        d.set_root(Some(p.scripts_root()));
        assert_eq!(
            std::path::PathBuf::from(d.script_path(&code.name)),
            file,
            "the file Visual Studio Code opens where the debugger stops"
        );
        let _ = std::fs::remove_dir_all(&parent);
    }

    /// A project knows what made it and what last opened it: an older editor's project is
    /// brought up to this one (what made it kept), a newer one's left alone.
    #[test]
    fn projects_keep_the_versions_that_made_and_opened_them() {
        let parent = std::env::temp_dir().join(format!("umbara-versions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&parent);
        let _ = std::fs::create_dir_all(&parent);
        let Ok(mut p) = Project::create(&parent, "Versions") else {
            unreachable!("made");
        };
        let ours = env!("CARGO_PKG_VERSION");
        assert_eq!((p.created_with(), p.opened_with()), (ours, ours));
        assert_eq!(p.bring_up_to_date(), Ok(VersionCheck::Current));
        // Made (and last opened) by an older editor, before `created` was kept.
        let file = p.root.join(PROJECT_FILE);
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let old = text
            .replace(&format!("umbara = \"{ours}\""), "umbara = \"0.0.9\"")
            .replace(&format!("created = \"{ours}\"\n"), "");
        let _ = std::fs::write(&file, old);
        let Ok(mut p) = Project::open(&p.root) else {
            unreachable!("opened");
        };
        assert_eq!(p.created_with(), "0.0.9");
        assert_eq!(
            p.bring_up_to_date_for("0.1.0"),
            Ok(VersionCheck::Updated("0.0.9".into()))
        );
        let Ok(again) = Project::open(&p.root) else {
            unreachable!("opened");
        };
        assert_eq!(
            (again.created_with(), again.opened_with()),
            ("0.0.9", "0.1.0")
        );
        // A newer editor's: left as it is.
        let Ok(mut p) = Project::open(&p.root) else {
            unreachable!("opened");
        };
        assert_eq!(
            p.bring_up_to_date_for("0.0.5"),
            Ok(VersionCheck::Newer("0.1.0".into()))
        );
        assert_eq!(p.opened_with(), "0.1.0");
        assert!(version_numbers("0.10.0") > version_numbers("0.9.3"));
        assert_eq!(version_numbers("1.2.3-beta+5"), [1, 2, 3]);
        assert_eq!(version_numbers("2"), [2, 0, 0]);
        let _ = std::fs::remove_dir_all(parent);
    }

    /// A game's settings taken by a project already under way: its tags added, its layer
    /// names only where the project's are unnamed (a named one told), its scenes added to
    /// Scenes In Build, and the rest of the project's Build Settings kept; assets not here
    /// aren't named. A new project, untouched until a file of its own is added.
    #[test]
    fn package_settings_merge_into_a_project_under_way() {
        let parent = std::env::temp_dir().join(format!("umbara-pkgset-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&parent);
        let _ = std::fs::create_dir_all(&parent);
        let Ok(mut game) = Project::create(&parent, "Game") else {
            unreachable!("made");
        };
        assert!(game.is_untouched(), "as made");
        let _ = std::fs::write(game.assets().join("Scripts/Ball.luau"), "return {}");
        assert!(!game.is_untouched(), "a file of its own");
        game.tags_and_layers.tags = vec!["Ball".into()];
        game.tags_and_layers.layers[8] = "Ball".into();
        game.tags_and_layers.layers[9] = "Floor".into();
        game.build.name = "Golf".into();
        game.build.main_scene = "a".repeat(32);
        game.build.scenes = vec!["a".repeat(32), "f".repeat(32)];
        game.settings.physics = "b".repeat(32);
        game.input_system.actions = "c".repeat(32);
        let settings = game.package_settings();

        let Ok(mut ours) = Project::create(&parent, "Ours") else {
            unreachable!("made");
        };
        ours.tags_and_layers.tags = vec!["Enemy".into()];
        ours.tags_and_layers.layers[8] = "Enemies".into();
        ours.build.name = "Ours".into();
        ours.build.scenes = vec!["d".repeat(32)];
        // Here: the game's first scene and its physics settings, not its other scene or its
        // input actions.
        let here = ["a".repeat(32), "b".repeat(32)];
        let exists = |g: &str| here.iter().any(|h| h == g);
        let notes = ours.apply_package_settings(&settings, &exists);
        let Ok(notes) = notes else {
            unreachable!("{notes:?}")
        };
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("\"Enemies\"") && notes[0].contains("\"Ball\""));
        let Ok(saved) = Project::open(&ours.root) else {
            unreachable!("opened");
        };
        assert_eq!(saved.tags_and_layers.tags, ["Enemy", "Ball"]);
        assert_eq!(saved.tags_and_layers.layers[8], "Enemies");
        assert_eq!(saved.tags_and_layers.layers[9], "Floor");
        assert_eq!(saved.build.name, "Ours");
        assert_eq!(saved.build.scenes, ["d".repeat(32), "a".repeat(32)]);
        assert_eq!(saved.settings.physics, "b".repeat(32));
        assert_eq!(saved.input_system.actions, "", "not here: left as it was");
        let _ = std::fs::remove_dir_all(parent);
    }

    /// A new project gets its settings assets in Assets/Settings.
    #[test]
    fn settings_become_assets() {
        use umbara_assets::{AssetDb, AssetKind};
        use umbara_scene::settings::GraphicsSettings;
        let parent = std::env::temp_dir().join(format!("umbara-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&parent);
        let Ok(()) = std::fs::create_dir_all(&parent) else {
            return;
        };
        let Ok(mut p) = Project::create(&parent, "New") else {
            unreachable!("created");
        };
        assert!(p.assets().join("Settings/Input.uinput").is_file());
        let (db, _) = AssetDb::open(&p.assets());
        assert_eq!(p.ensure_settings(&db), Ok(true));
        let (db, _) = AssetDb::open(&p.assets());
        assert_eq!(
            db.get(&p.settings.graphics).map(|a| a.kind),
            Some(AssetKind::GraphicsSettings)
        );
        assert_eq!(
            db.get(&p.settings.physics).map(|a| a.kind),
            Some(AssetKind::PhysicsSettings)
        );
        let graphics = db
            .path(&p.settings.graphics)
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|t| GraphicsSettings::from_ron(&t).ok())
            .unwrap_or_default();
        assert_eq!(
            db.get(&graphics.post_profile.0).map(|a| a.kind),
            Some(AssetKind::PostProfile),
            "the default post-processing profile"
        );
        // Opened again: nothing to make, the same assets.
        let Ok(mut again) = Project::open(&p.root) else {
            unreachable!("opens");
        };
        assert_eq!(again.ensure_settings(&db), Ok(false));
        assert_eq!(again.settings, p.settings);

        let _ = std::fs::remove_dir_all(&parent);
    }

    #[test]
    fn create_then_open() {
        let parent = std::env::temp_dir().join(format!("umbara-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&parent);
        let Ok(()) = std::fs::create_dir_all(&parent) else {
            return;
        };
        let created = Project::create(&parent, "Space Game");
        assert!(created.is_ok(), "{created:?}");
        let opened = Project::open(&parent.join("Space Game"));
        assert!(opened.as_ref().is_ok_and(|p| p.name == "Space Game"));
        assert!(
            parent
                .join("Space Game/Assets/Scripts/Rotator.luau")
                .is_file()
        );
        let opened = Project::open(&parent.join("Space Game"));
        let scene = opened.ok().and_then(|p| p.last_scene());
        assert!(
            scene
                .as_ref()
                .is_some_and(|s| s.ends_with("Assets/Scenes/Main.uscene")),
            "{scene:?}"
        );
        // The new project's scene loads, with its camera.
        let text = scene
            .and_then(|s| std::fs::read_to_string(s).ok())
            .unwrap_or_default();
        let loaded = umbara_scene::Scene::from_ron("Main", &text);
        assert!(loaded.is_ok_and(|s| s.main_camera().is_some()));
        // The starter script declares its field.
        let fields =
            umbara_script::script_fields(&parent.join("Space Game/Assets/Scripts/Rotator.luau"));
        assert!(fields.is_ok_and(|f| f.iter().any(|f| f.name == "speed")));
        assert!(
            parent
                .join("Space Game/Assets/Settings/Input.uinput")
                .is_file()
        );
        // Its AGENTS.md names it and this version's docs; .gitignore leaves out what each
        // machine makes.
        let agents = std::fs::read_to_string(parent.join("Space Game/AGENTS.md"));
        let version = env!("CARGO_PKG_VERSION");
        assert!(
            agents
                .as_ref()
                .is_ok_and(|a| a.starts_with("# Space Game\n")
                    && a.contains(&format!("Umbara/tree/v{version}/docs"))
                    && !a.contains('{')),
            "{agents:?}"
        );
        let ignore = std::fs::read_to_string(parent.join("Space Game/.gitignore"));
        assert!(ignore.is_ok_and(|i| i.lines().any(|l| l == "/Library")));
        // The default folders start with a capital.
        for dir in ["Materials", "Models", "Scenes", "Scripts", "Textures"] {
            let found = std::fs::read_dir(parent.join("Space Game/Assets"))
                .into_iter()
                .flatten()
                .flatten()
                .any(|e| e.file_name() == dir);
            assert!(found, "Assets/{dir}");
        }
        // Build and input settings survive in umbara.toml.
        if let Ok(mut p) = Project::open(&parent.join("Space Game")) {
            p.build.window.width = 800;
            p.input_system.actions = "abc".into();
            p.tags_and_layers.add_tag("Enemy");
            p.tags_and_layers.layers[9] = "Enemies".into();
            assert!(p.save_build_settings().is_ok());
            let again = Project::open(&parent.join("Space Game"));
            assert!(again.is_ok_and(|p| p.build.window.width == 800
                && p.input_system.actions == "abc"
                && p.tags_and_layers.all_tags().contains(&"Enemy".to_owned())
                && p.tags_and_layers.layer_index("Enemies") == Some(9)
                && p.name == "Space Game"));
        }
        // The script project: types for luau-lsp, VS Code told where they are.
        let root = parent.join("Space Game");
        assert!(crate::app::write_script_project(&root).is_ok_and(|w| w));
        let defs = std::fs::read_to_string(root.join("Library/Types/umbara.d.luau"));
        assert!(defs.is_ok_and(|d| d == umbara_script::DEFINITIONS));
        let vs = std::fs::read_to_string(root.join(".vscode/settings.json")).unwrap_or_default();
        assert!(vs.contains("Library/Types/umbara.d.luau"));
        // Debugging: attached to the editor's port, from the extension packed for VS Code.
        let launch = std::fs::read_to_string(root.join(".vscode/launch.json")).unwrap_or_default();
        let launch: serde_json::Value = serde_json::from_str(&launch).unwrap_or_default();
        assert_eq!(launch["configurations"][0]["type"], "umbara");
        assert_eq!(
            launch["configurations"][0]["port"],
            crate::preferences::DEBUGGER_PORT
        );
        let vsix = crate::app::debug_extension_vsix().unwrap_or_default();
        let names: Vec<String> = zip::ZipArchive::new(std::io::Cursor::new(vsix))
            .map(|z| z.file_names().map(str::to_owned).collect())
            .unwrap_or_default();
        for name in [
            "extension.vsixmanifest",
            "[Content_Types].xml",
            "extension/package.json",
            "extension/extension.js",
        ] {
            assert!(names.iter().any(|n| n == name), "{name} in {names:?}");
        }
        // Nothing new the second time, and settings someone wrote are left alone.
        let _ = std::fs::write(root.join(".vscode/settings.json"), "{}");
        assert!(crate::app::write_script_project(&root).is_ok_and(|w| !w));
        let vs = std::fs::read_to_string(root.join(".vscode/settings.json")).unwrap_or_default();
        assert_eq!(vs, "{}");
        // A second project of the same name is refused.
        assert!(Project::create(&parent, "Space Game").is_err());
        assert!(Project::create(&parent, "a/b").is_err());
        let _ = std::fs::remove_dir_all(&parent);
    }
}
