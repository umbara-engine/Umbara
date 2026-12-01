//! Scenes loaded over several frames (`Scene.load_async`, and a game's first scene behind
//! its splash): read in the background, then the assets they draw with loaded, so a loading
//! screen keeps moving. From a source other threads can read (a game's pak) the assets are
//! loaded on the same thread as the scene, into a cache of its own that joins the game's
//! when it's done: a big model or texture doesn't stop a frame. Otherwise they're loaded a
//! few at a time between frames.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use web_time::Instant;

use umbara_assets::{AssetCache, AssetSource};
use umbara_scene::Scene;
use umbara_scene::components::MeshRenderer;

/// What a scene needs loaded before it draws without a hitch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Preload {
    Mesh(String),
    Material(String),
    Image(String),
}

/// The meshes, materials and textures a scene's renderers use, each once.
pub fn assets_of(scene: &Scene) -> Vec<Preload> {
    let mut out: Vec<Preload> = Vec::new();
    let mut add = |p: Preload| {
        if !out.contains(&p) {
            out.push(p);
        }
    };
    for e in scene.walk() {
        if let Some(mr) = scene.get::<MeshRenderer>(e) {
            if !mr.mesh.0.is_empty() {
                add(Preload::Mesh(mr.mesh.0.clone()));
            }
            if !mr.material.0.is_empty() {
                add(Preload::Material(mr.material.0.clone()));
            }
            if !mr.texture.0.is_empty() {
                add(Preload::Image(mr.texture.0.clone()));
            }
        }
    }
    out
}

/// Loads one into the cache (a material's textures with it).
pub fn preload(src: &dyn AssetSource, cache: &mut AssetCache, p: &Preload) {
    match p {
        Preload::Mesh(r) => {
            let _ = cache.mesh(src, r);
        }
        Preload::Image(r) => {
            let _ = cache.image(src, r);
        }
        Preload::Material(r) => {
            if let Some(m) = cache.material(src, r) {
                for t in m.textures() {
                    let _ = cache.image(src, t);
                }
            }
        }
    }
}

/// A source of assets other threads can read too.
pub type SharedSource = Arc<dyn AssetSource + Send + Sync>;

/// What the other thread made: the scene, and (from a shared source) its assets loaded.
type Read = Result<(Scene, Option<AssetCache>), String>;

/// `todo` grouped by the file each comes from (a model's meshes and materials together, so
/// it's read once), in the order they're first met.
fn by_file(todo: Vec<Preload>) -> Vec<Vec<Preload>> {
    let mut groups: Vec<(String, Vec<Preload>)> = Vec::new();
    let mut at: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for p in todo {
        let (Preload::Mesh(r) | Preload::Material(r) | Preload::Image(r)) = &p;
        let file = r.split(['#', '@']).next().unwrap_or(r).to_owned();
        match at.get(&file) {
            Some(&i) => groups[i].1.push(p),
            None => {
                at.insert(file.clone(), groups.len());
                groups.push((file, vec![p]));
            }
        }
    }
    groups.into_iter().map(|(_, g)| g).collect()
}

/// `groups` loaded on several threads at once (decompressing and decoding a big model or
/// texture takes long: one thread left the others idle), each into a cache of its own,
/// then all in one. `done` counts each asset loaded.
fn preload_all(
    src: &(dyn AssetSource + Send + Sync),
    groups: &[Vec<Preload>],
    done: &AtomicUsize,
) -> AssetCache {
    let threads = std::thread::available_parallelism()
        .map_or(4, std::num::NonZeroUsize::get)
        .clamp(1, 8)
        .min(groups.len().max(1));
    let next = AtomicUsize::new(0);
    let caches: Vec<AssetCache> = std::thread::scope(|s| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                s.spawn(|| {
                    let mut cache = AssetCache::default();
                    while let Some(group) = groups.get(next.fetch_add(1, Ordering::Relaxed)) {
                        for p in group {
                            preload(src, &mut cache, p);
                            done.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    cache
                })
            })
            .collect();
        workers
            .into_iter()
            .map(|w| w.join().unwrap_or_default())
            .collect()
    });
    let mut all = AssetCache::default();
    for c in caches {
        all.absorb(c);
    }
    all
}

/// A scene loading: read and parsed on another thread, then its assets loaded.
pub struct SceneLoad {
    pub op: u64,
    pub name: String,
    pub additive: bool,
    reading: Option<JoinHandle<Read>>,
    scene: Option<Scene>,
    todo: Vec<Preload>,
    total: usize,
    /// The other thread's assets loaded so far, and how many it has to (once it knows).
    background: Option<(Arc<AtomicUsize>, Arc<AtomicUsize>)>,
    error: Option<String>,
}

impl SceneLoad {
    /// Starts reading the scene `name` from `text` (its `.uscene`); its assets are loaded
    /// between frames ([`SceneLoad::step`]).
    pub fn start(op: u64, name: &str, additive: bool, text: String) -> SceneLoad {
        SceneLoad::begin(op, name, additive, text, None)
    }

    /// Starts reading the scene `name` from `text`, and loading its assets from `src`, on
    /// another thread (in the browser, which has none, as [`SceneLoad::start`] does).
    pub fn start_with(
        op: u64,
        name: &str,
        additive: bool,
        text: String,
        src: SharedSource,
    ) -> SceneLoad {
        SceneLoad::begin(op, name, additive, text, Some(src))
    }

    fn begin(
        op: u64,
        name: &str,
        additive: bool,
        text: String,
        src: Option<SharedSource>,
    ) -> SceneLoad {
        let mut load = SceneLoad {
            op,
            name: name.to_owned(),
            additive,
            reading: None,
            scene: None,
            todo: Vec::new(),
            total: 0,
            background: None,
            error: None,
        };
        // The browser has no threads: there it's read now.
        if cfg!(target_arch = "wasm32") {
            load.read(Scene::from_ron(name.to_owned(), &text), false);
            return load;
        }
        let owned = name.to_owned();
        let counts = src
            .as_ref()
            .map(|_| (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0))));
        let counted = counts.clone();
        load.reading = std::thread::Builder::new()
            .name("scene load".into())
            .spawn(move || {
                let scene = Scene::from_ron(owned, &text)?;
                let (Some(src), Some((done, total))) = (src, counted) else {
                    return Ok((scene, None));
                };
                let todo = assets_of(&scene);
                total.store(todo.len(), Ordering::Relaxed);
                let cache = preload_all(&*src, &by_file(todo), &done);
                Ok((scene, Some(cache)))
            })
            .ok();
        load.background = counts;
        if load.reading.is_none() {
            load.error = Some("the scene couldn't be read in the background".to_owned());
        }
        load
    }

    /// The scene as it was read: what it needs is loaded next (unless it's `loaded` already).
    fn read(&mut self, scene: Result<Scene, String>, loaded: bool) {
        match scene {
            Ok(scene) => {
                if !loaded {
                    self.todo = assets_of(&scene);
                    self.todo.reverse();
                    self.total = self.todo.len();
                }
                self.scene = Some(scene);
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// One that failed before it began (no such scene).
    pub fn failed(op: u64, name: &str, additive: bool, error: String) -> SceneLoad {
        SceneLoad {
            op,
            name: name.to_owned(),
            additive,
            reading: None,
            scene: None,
            todo: Vec::new(),
            total: 0,
            background: None,
            error: Some(error),
        }
    }

    /// Goes on for up to `budget` of this frame: how far it is, 0 to 1.
    pub fn step(&mut self, src: &dyn AssetSource, cache: &mut AssetCache, budget: Duration) -> f32 {
        let started = Instant::now();
        if let Some(r) = &self.reading
            && r.is_finished()
            && let Some(r) = self.reading.take()
        {
            match r.join() {
                Ok(Ok((scene, loaded))) => {
                    // Its assets loaded over there are the game's now (what the game loaded
                    // meanwhile stays as it is).
                    let done = loaded.is_some();
                    if let Some(loaded) = loaded {
                        cache.absorb(loaded);
                    }
                    self.read(Ok(scene), done);
                }
                Ok(Err(e)) => self.read(Err(e), false),
                Err(_) => self.error = Some("reading the scene failed".to_owned()),
            }
        }
        if self.scene.is_some() {
            while started.elapsed() < budget
                && let Some(p) = self.todo.pop()
            {
                preload(src, cache, &p);
            }
        }
        self.progress()
    }

    /// Reading is the first tenth; the assets, the rest.
    pub fn progress(&self) -> f32 {
        if self.scene.is_none() {
            // Loading on the other thread: as far as it's got.
            return match &self.background {
                Some((done, total)) if self.error.is_none() => {
                    let total = total.load(Ordering::Relaxed);
                    if total == 0 {
                        0.0
                    } else {
                        0.1 + 0.9 * done.load(Ordering::Relaxed).min(total) as f32 / total as f32
                    }
                }
                _ => 0.0,
            };
        }
        if self.total == 0 {
            return 1.0;
        }
        0.1 + 0.9 * (self.total - self.todo.len()) as f32 / self.total as f32
    }

    /// Read and its assets loaded (or it failed).
    pub fn finished(&self) -> bool {
        self.error.is_some() || (self.scene.is_some() && self.todo.is_empty())
    }

    /// The scene loaded, or why it couldn't be.
    pub fn take(&mut self) -> Result<Scene, String> {
        if let Some(e) = self.error.take() {
            return Err(e);
        }
        self.scene
            .take()
            .ok_or_else(|| "the scene isn't loaded yet".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use umbara_assets::{ImageData, MaterialData};

    struct NoAssets;

    impl AssetSource for NoAssets {
        fn load_model(&self, g: &str) -> Result<umbara_assets::ModelData, String> {
            Err(g.to_owned())
        }
        fn load_image(&self, g: &str) -> Result<ImageData, String> {
            Err(g.to_owned())
        }
        fn load_material(&self, g: &str) -> Result<MaterialData, String> {
            Err(g.to_owned())
        }
        fn texture_import(&self, _: &str) -> umbara_assets::TextureImport {
            Default::default()
        }
        fn load_render_texture(&self, g: &str) -> Result<umbara_assets::RenderTextureData, String> {
            Err(g.to_owned())
        }
        fn load_probe(&self, g: &str) -> Result<Vec<u8>, String> {
            Err(g.to_owned())
        }
        fn load_text(&self, g: &str) -> Result<String, String> {
            Err(g.to_owned())
        }
    }

    #[test]
    fn scenes_load_in_the_background_with_their_assets() {
        let mut scene = Scene::default_3d("Level");
        let cube = scene.spawn("Cube", None);
        scene.insert(cube, MeshRenderer::default());
        let list = assets_of(&scene);
        assert!(
            list.contains(&Preload::Mesh("builtin:cube".into())),
            "{list:?}"
        );
        assert_eq!(
            list.iter()
                .filter(|p| **p == Preload::Mesh("builtin:cube".into()))
                .count(),
            1,
            "each once"
        );
        let Ok(text) = scene.to_ron() else {
            unreachable!("a scene");
        };
        let mut load = SceneLoad::start(1, "Level", false, text);
        let src = NoAssets;
        let mut cache = AssetCache::default();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !load.finished() && Instant::now() < deadline {
            load.step(&src, &mut cache, Duration::from_millis(4));
        }
        assert!(load.finished());
        assert_eq!(load.progress(), 1.0);
        let Ok(loaded) = load.take() else {
            unreachable!("it loaded");
        };
        assert!(loaded.find("Cube").is_some());
        let mut bad = SceneLoad::start(2, "Broken", false, "not a scene".into());
        while !bad.finished() && Instant::now() < deadline {
            bad.step(&src, &mut cache, Duration::from_millis(4));
        }
        assert!(bad.take().is_err());
    }

    /// What a scene needs goes in groups by the file it comes from (a model's meshes and
    /// materials together, its levels of detail too), in the order they're met; loaded on
    /// several threads, all of it ends in one cache, each counted once.
    #[test]
    fn assets_load_grouped_by_file_on_several_threads() {
        let todo = vec![
            Preload::Mesh("car#m0".into()),
            Preload::Material("tyre".into()),
            Preload::Material("car#mat0".into()),
            Preload::Mesh("car#m1@2".into()),
            Preload::Image("tyre".into()),
            Preload::Mesh("builtin:cube".into()),
        ];
        let groups = by_file(todo);
        assert_eq!(
            groups,
            vec![
                vec![
                    Preload::Mesh("car#m0".into()),
                    Preload::Material("car#mat0".into()),
                    Preload::Mesh("car#m1@2".into()),
                ],
                vec![
                    Preload::Material("tyre".into()),
                    Preload::Image("tyre".into())
                ],
                vec![Preload::Mesh("builtin:cube".into())],
            ]
        );
        // Ten slow materials: on several threads, faster than one after another.
        let groups: Vec<Vec<Preload>> = (0..10)
            .map(|i| vec![Preload::Material(format!("slow{i}"))])
            .collect();
        let done = AtomicUsize::new(0);
        let started = Instant::now();
        let mut cache = preload_all(&Slow, &groups, &done);
        let took = started.elapsed();
        assert_eq!(done.load(Ordering::Relaxed), 10);
        for i in 0..10 {
            assert!(
                cache.material(&NoAssets, &format!("slow{i}")).is_some(),
                "{i}"
            );
        }
        if std::thread::available_parallelism().is_ok_and(|n| n.get() >= 4) {
            assert!(
                took < Duration::from_millis(2000),
                "{took:?} for 10 x 300 ms"
            );
        }
    }

    /// Slow to load: a material that takes a while (a big texture's decoding, say).
    struct Slow;

    impl AssetSource for Slow {
        fn load_model(&self, g: &str) -> Result<umbara_assets::ModelData, String> {
            Err(g.to_owned())
        }
        fn load_image(&self, g: &str) -> Result<ImageData, String> {
            Err(g.to_owned())
        }
        fn load_material(&self, _: &str) -> Result<MaterialData, String> {
            std::thread::sleep(Duration::from_millis(300));
            Ok(MaterialData::default())
        }
        fn texture_import(&self, _: &str) -> umbara_assets::TextureImport {
            Default::default()
        }
        fn load_render_texture(&self, g: &str) -> Result<umbara_assets::RenderTextureData, String> {
            Err(g.to_owned())
        }
        fn load_probe(&self, g: &str) -> Result<Vec<u8>, String> {
            Err(g.to_owned())
        }
        fn load_text(&self, g: &str) -> Result<String, String> {
            Err(g.to_owned())
        }
    }

    /// From a source other threads can read, a scene's assets load over there: however long
    /// one takes, a frame's step doesn't wait for it, and once loaded they're the cache's.
    #[test]
    fn shared_sources_load_assets_without_stopping_frames() {
        use umbara_scene::components::MaterialRef;
        let mut scene = Scene::default_3d("Level");
        let cube = scene.spawn("Cube", None);
        scene.insert(
            cube,
            MeshRenderer {
                material: MaterialRef("slow".into()),
                ..MeshRenderer::default()
            },
        );
        let Ok(text) = scene.to_ron() else {
            unreachable!("a scene");
        };
        let mut load = SceneLoad::start_with(1, "Level", false, text, Arc::new(Slow));
        let mut cache = AssetCache::default();
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut longest = Duration::ZERO;
        let mut steps = 0;
        while !load.finished() && Instant::now() < deadline {
            let started = Instant::now();
            let p = load.step(&NoAssets, &mut cache, Duration::from_millis(4));
            longest = longest.max(started.elapsed());
            assert!((0.0..=1.0).contains(&p));
            steps += 1;
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(load.finished());
        assert!(steps > 10, "it went on over many frames: {steps}");
        assert!(
            longest < Duration::from_millis(100),
            "a step took {longest:?}"
        );
        assert!(
            cache.material(&NoAssets, "slow").is_some(),
            "loaded over there, the cache's now"
        );
        let Ok(loaded) = load.take() else {
            unreachable!("it loaded");
        };
        assert!(loaded.find("Cube").is_some());
    }
}
