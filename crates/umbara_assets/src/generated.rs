//! Meshes and textures made while a game runs (by scripts, `Mesh.create`, `Texture.create`)
//! or by the editor (a spline's extrusion), not read from files: kept here by name
//! (`gen:mesh:3`), where [`crate::AssetCache`] finds them as it finds any other. Replacing one
//! draws the new one from the next frame on.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use crate::{ImageData, MeshData, TextureImport};

/// What every generated asset's name starts with.
pub const PREFIX: &str = "gen:";

#[derive(Default)]
struct Store {
    meshes: HashMap<String, Arc<MeshData>>,
    images: HashMap<String, (Arc<ImageData>, TextureImport)>,
    materials: HashMap<String, Arc<crate::MaterialData>>,
}

fn store() -> MutexGuard<'static, Store> {
    static STORE: OnceLock<Mutex<Store>> = OnceLock::new();
    STORE
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

static NEXT: AtomicU64 = AtomicU64::new(1);
static REVISION: AtomicU64 = AtomicU64::new(0);

/// Whether `r` names a generated asset.
pub fn is_generated(r: &str) -> bool {
    r.starts_with(PREFIX)
}

/// A new name for a generated asset of `kind` ("mesh", "texture"), never given before.
pub fn new_name(kind: &str) -> String {
    format!("{PREFIX}{kind}:{}", NEXT.fetch_add(1, Ordering::Relaxed))
}

/// Goes up whenever a generated asset is set or removed: what was made from them may be out
/// of date.
pub fn revision() -> u64 {
    REVISION.load(Ordering::Relaxed)
}

fn changed() {
    REVISION.fetch_add(1, Ordering::Relaxed);
}

pub fn set_mesh(name: &str, mesh: MeshData) -> Arc<MeshData> {
    let m = Arc::new(mesh);
    store().meshes.insert(name.to_owned(), m.clone());
    changed();
    m
}

pub fn mesh(name: &str) -> Option<Arc<MeshData>> {
    store().meshes.get(name).cloned()
}

pub fn set_material(name: &str, material: crate::MaterialData) {
    store()
        .materials
        .insert(name.to_owned(), Arc::new(material));
    changed();
}

pub fn material(name: &str) -> Option<Arc<crate::MaterialData>> {
    store().materials.get(name).cloned()
}

pub fn set_image(name: &str, image: ImageData, import: TextureImport) {
    store()
        .images
        .insert(name.to_owned(), (Arc::new(image), import));
    changed();
}

pub fn image(name: &str) -> Option<(Arc<ImageData>, TextureImport)> {
    store().images.get(name).cloned()
}

/// Forgets `name` (drawn as missing from then on).
pub fn remove(name: &str) {
    let mut s = store();
    let had = s.meshes.remove(name).is_some()
        | s.images.remove(name).is_some()
        | s.materials.remove(name).is_some();
    drop(s);
    if had {
        changed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Generated assets are kept by name, replaced and removed; each change is counted.
    #[test]
    fn generated_assets_are_kept_by_name() {
        let a = new_name("mesh");
        let b = new_name("mesh");
        assert_ne!(a, b);
        assert!(is_generated(&a) && !is_generated("builtin:cube"));
        let before = revision();
        let tri = MeshData::new(
            vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            None,
            None,
            vec![0, 1, 2],
        );
        set_mesh(&a, tri.clone());
        assert!(revision() > before);
        assert_eq!(mesh(&a).map(|m| m.indices.len()), Some(3));
        assert!(mesh(&b).is_none());
        remove(&a);
        assert!(mesh(&a).is_none());
        let t = new_name("texture");
        let img = ImageData {
            width: 1,
            height: 1,
            rgba: vec![255, 0, 0, 255],
            bc: None,
            hdr: Vec::new(),
        };
        set_image(&t, img, TextureImport::default());
        assert_eq!(image(&t).map(|(i, _)| i.rgba[0]), Some(255));
        remove(&t);
    }
}
