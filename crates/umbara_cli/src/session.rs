//! A project opened from the command line: its manifest, its assets (with the editor's import
//! cache), and its settings as the editor reads them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use umbara_assets::{AssetCache, AssetDb, AssetKind, Refresh};
use umbara_editor::project::{LIBRARY, Project};
use umbara_scene::Scene;
use umbara_scene::components::PrefabLink;
use umbara_scene::prefab::{self, Prefab};
use umbara_scene::settings::{GraphicsSettings, PhysicsSettings};

pub struct Session {
    pub project: Project,
    pub db: AssetDb,
    pub cache: AssetCache,
    /// What the asset database said when it looked (`.meta` problems).
    pub refresh: Refresh,
    /// Prefabs (and models as prefabs) read so far.
    prefabs: HashMap<String, Rc<Prefab>>,
    /// The files an edit wrote besides its scene (a prefab, a terrain's data), each with what
    /// it held before (none: it's new): put back if the edit fails ([`Session::undo_writes`]).
    written: Vec<(PathBuf, Option<Vec<u8>>)>,
}

impl Session {
    /// The project at `path`, or the one `path` is inside of.
    pub fn open(path: &str) -> Result<Session, String> {
        // Canonical, without Windows' `\\?\` prefix: paths as the editor and the system name
        // them (in the import cache's list of a model's files, in packages' names).
        let start = std::fs::canonicalize(path)
            .map(|p| umbara_assets::plain_path(&p))
            .map_err(|e| format!("{path}: {e}"))?;
        let root = start
            .ancestors()
            .find(|d| d.join(umbara_editor::project::PROJECT_FILE).is_file())
            .ok_or_else(|| format!("{path} isn't in an Umbara project (no umbara.toml)"))?
            .to_owned();
        let mut project = Project::open(&root)?;
        // Last opened by an older editor: up to date now; by a newer one: said.
        if let umbara_editor::project::VersionCheck::Newer(v) = project.bring_up_to_date()? {
            eprintln!(
                "umbara-cli: {} was last opened with a newer Umbara ({v}) than this one ({}): \
                 what it added may not be read",
                project.name,
                env!("CARGO_PKG_VERSION")
            );
        }
        let (mut db, refresh) = AssetDb::open(&project.assets());
        db.set_import_cache(Some(root.join(LIBRARY).join("Imported")));
        Ok(Session {
            project,
            db,
            cache: AssetCache::default(),
            refresh,
            prefabs: HashMap::new(),
            written: Vec::new(),
        })
    }

    /// Writes a file of the edit under way (whole or not at all), noting what it held.
    pub fn write(&mut self, path: &Path, contents: impl AsRef<[u8]>) -> Result<(), String> {
        self.note(path);
        umbara_assets::write_atomic(path, contents).map_err(|e| format!("{}: {e}", self.rel(path)))
    }

    /// A new asset of the edit under way, with its `.meta` (see
    /// [`umbara_assets::write_new_asset`]): its GUID.
    pub fn write_new_asset(
        &mut self,
        path: &Path,
        contents: impl AsRef<[u8]>,
    ) -> Result<String, String> {
        self.note(path);
        self.note(&umbara_assets::meta_path(path));
        umbara_assets::write_new_asset(path, contents)
    }

    fn note(&mut self, path: &Path) {
        if !self.written.iter().any(|(p, _)| p == path) {
            self.written
                .push((path.to_owned(), std::fs::read(path).ok()));
        }
    }

    /// Puts back the files the failed edit wrote: as they were, or gone if they're new.
    pub fn undo_writes(&mut self) {
        for (path, before) in self.written.drain(..).rev() {
            let _ = match before {
                Some(bytes) => umbara_assets::write_atomic(&path, bytes),
                None => std::fs::remove_file(&path),
            };
        }
        self.db.refresh();
    }

    pub fn root(&self) -> &Path {
        &self.project.root
    }

    /// `p` relative to the project, with `/`: how messages name files.
    pub fn rel(&self, p: &Path) -> String {
        p.strip_prefix(self.root())
            .unwrap_or(p)
            .to_string_lossy()
            .replace('\\', "/")
    }

    /// A file named on the command line: relative to the working folder, the project or
    /// `Assets/`.
    pub fn file(&self, name: &str) -> Option<PathBuf> {
        [
            PathBuf::from(name),
            self.root().join(name),
            self.project.assets().join(name),
        ]
        .into_iter()
        .find(|p| p.is_file())
        .and_then(|p| std::fs::canonicalize(p).ok())
        .map(|p| umbara_assets::plain_path(&p))
    }

    /// The asset a name stands for: a GUID, or a path.
    pub fn asset(&self, name: &str) -> Option<String> {
        if self.db.get(name).is_some() {
            return Some(name.to_owned());
        }
        let path = self.file(name)?;
        self.db.guid(&path).map(str::to_owned)
    }

    /// A scene by path or by name (its file's name without `.uscene`); none: the one the
    /// editor had open last.
    pub fn scene_path(&self, name: Option<&str>) -> Result<PathBuf, String> {
        let Some(name) = name else {
            return self
                .project
                .last_scene()
                .ok_or_else(|| "the project has no scene".to_owned());
        };
        if let Some(p) = self
            .file(name)
            .filter(|p| AssetKind::of(p) == AssetKind::Scene)
        {
            return Ok(p);
        }
        self.db
            .of_kind(AssetKind::Scene)
            .find(|a| {
                a.path
                    .file_stem()
                    .is_some_and(|s| s.to_string_lossy().eq_ignore_ascii_case(name))
            })
            .map(|a| a.path.clone())
            .ok_or_else(|| format!("no scene {name:?} in the project"))
    }

    /// The scene `Scene.load` names: its file's name without `.uscene`, exactly, as the
    /// editor and the game find it (not a path).
    pub fn scene_named(&self, name: &str) -> Result<PathBuf, String> {
        self.db
            .of_kind(AssetKind::Scene)
            .find(|a| a.name() == name)
            .map(|a| a.path.clone())
            .ok_or_else(|| format!("there is no scene \"{name}\""))
    }

    /// A scene, its prefab and model instances brought up to date (as the editor opens it).
    pub fn load_scene(&mut self, path: &Path) -> Result<Scene, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", self.rel(path)))?;
        let name = path
            .file_stem()
            .map_or_else(|| "Scene".to_owned(), |s| s.to_string_lossy().into_owned());
        let mut scene =
            Scene::from_ron(name, &text).map_err(|e| format!("{}: {e}", self.rel(path)))?;
        self.sync(&mut scene);
        Ok(scene)
    }

    /// A prefab by GUID: a prefab file's, or a model's (what placing it makes).
    pub fn prefab(&mut self, guid: &str) -> Result<Rc<Prefab>, String> {
        if let Some(p) = self.prefabs.get(guid) {
            return Ok(p.clone());
        }
        let path = self
            .db
            .path(guid)
            .ok_or_else(|| format!("no asset {guid}"))?
            .to_owned();
        let p = match AssetKind::of(&path) {
            AssetKind::Model => {
                let model = self.cache.model(&self.db, guid)?;
                let name = path
                    .file_stem()
                    .map_or_else(|| "Model".to_owned(), |n| n.to_string_lossy().into_owned());
                umbara_editor::preview::model_prefab(guid, &name, &model)
            }
            AssetKind::Prefab => {
                let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
                Prefab::from_ron(guid, &text).map_err(|e| format!("{}: {e}", self.rel(&path)))?
            }
            _ => {
                return Err(format!(
                    "{} is neither a model nor a prefab",
                    self.rel(&path)
                ));
            }
        };
        let p = Rc::new(p);
        self.prefabs.insert(guid.to_owned(), p.clone());
        Ok(p)
    }

    /// Brings the scene's prefab and model instances up to date with their files, keeping
    /// what they change; returns how many there are.
    pub fn sync(&mut self, scene: &mut Scene) -> usize {
        let mut count = 0;
        for guid in prefab::used(scene) {
            let Ok(p) = self.prefab(&guid) else {
                continue;
            };
            for root in prefab::instances(scene, &guid) {
                prefab::sync(scene, root, &p);
                count += 1;
            }
        }
        count
    }

    /// Notes what each instance's entities change from their prefab (after an edit), so the
    /// next update keeps it.
    pub fn record_overrides(&mut self, scene: &mut Scene) {
        for e in scene.walk() {
            let Some(link) = scene.get::<PrefabLink>(e) else {
                continue;
            };
            if let Ok(p) = self.prefab(&link.prefab.0) {
                prefab::update_overrides(scene, e, &p);
            }
        }
    }

    pub fn graphics(&mut self) -> GraphicsSettings {
        let guid = self.project.settings.graphics.clone();
        self.cache
            .text(&self.db, &guid)
            .and_then(|t| GraphicsSettings::from_ron(&t).ok())
            .unwrap_or_default()
    }

    pub fn physics(&mut self) -> PhysicsSettings {
        let guid = self.project.settings.physics.clone();
        self.cache
            .text(&self.db, &guid)
            .and_then(|t| PhysicsSettings::from_ron(&t).ok())
            .unwrap_or_default()
    }

    /// The project's input actions: the ones it names, else the first, else the default.
    pub fn input_actions(&self) -> Result<umbara_script::InputActions, String> {
        let named = Some(self.project.input_system.actions.as_str())
            .filter(|g| !g.is_empty())
            .and_then(|g| self.db.path(g));
        let path = named.or_else(|| {
            self.db
                .of_kind(AssetKind::InputActions)
                .next()
                .map(|a| a.path.as_path())
        });
        match path {
            Some(p) => std::fs::read_to_string(p)
                .map_err(|e| e.to_string())
                .and_then(|t| umbara_script::InputActions::from_ron(&t))
                .map_err(|e| format!("{}: {e}", self.rel(p))),
            None => Ok(umbara_script::InputActions::default()),
        }
    }
}

/// The project argument and the rest, or a usage error.
pub fn open_first(args: &crate::args::Args, usage: &str) -> Result<Session, i32> {
    let Some(p) = args.positional.first() else {
        eprintln!("usage: umbara-cli {usage}");
        return Err(2);
    };
    Session::open(p).map_err(|e| {
        eprintln!("umbara-cli: {e}");
        1
    })
}
