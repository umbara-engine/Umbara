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
    /// Each name's [`revision`] when it was last set or removed.
    revisions: HashMap<String, u64>,
    /// How many hold each name ([`hold`]).
    holders: HashMap<String, u32>,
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

fn changed(s: &mut Store, name: &str) {
    let r = REVISION.fetch_add(1, Ordering::Relaxed) + 1;
    s.revisions.insert(name.to_owned(), r);
}

/// What `names` were made from, as one number: the same until one of them is set again or
/// removed (unlike [`revision`], which any generated asset moves).
pub fn stamp<'a>(names: impl IntoIterator<Item = &'a str>) -> u64 {
    use std::hash::{Hash, Hasher};
    let s = store();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for n in names {
        (n, s.revisions.get(n).copied().unwrap_or(0)).hash(&mut h);
    }
    h.finish()
}

pub fn set_mesh(name: &str, mesh: MeshData) -> Arc<MeshData> {
    let m = Arc::new(mesh);
    let mut s = store();
    s.meshes.insert(name.to_owned(), m.clone());
    changed(&mut s, name);
    m
}

pub fn mesh(name: &str) -> Option<Arc<MeshData>> {
    store().meshes.get(name).cloned()
}

pub fn set_material(name: &str, material: crate::MaterialData) {
    let mut s = store();
    s.materials.insert(name.to_owned(), Arc::new(material));
    changed(&mut s, name);
}

pub fn material(name: &str) -> Option<Arc<crate::MaterialData>> {
    store().materials.get(name).cloned()
}

pub fn set_image(name: &str, image: ImageData, import: TextureImport) {
    let mut s = store();
    s.images.insert(name.to_owned(), (Arc::new(image), import));
    changed(&mut s, name);
}

pub fn image(name: &str) -> Option<(Arc<ImageData>, TextureImport)> {
    store().images.get(name).cloned()
}

/// Notes one more holder of `name` (what made it, for a view of its own: two views of a
/// scene make its terrains' meshes by the same names). [`release`] lets go of it.
pub fn hold(name: &str) {
    *store().holders.entry(name.to_owned()).or_default() += 1;
}

/// One holder of `name` lets go of it: forgotten when none holds it (or none ever did).
pub fn release(name: &str) {
    let mut s = store();
    match s.holders.get_mut(name) {
        Some(n) if *n > 1 => *n -= 1,
        _ => {
            s.holders.remove(name);
            forget(&mut s, name);
        }
    }
}

/// Forgets `name` (drawn as missing from then on), whoever holds it.
pub fn remove(name: &str) {
    let mut s = store();
    s.holders.remove(name);
    forget(&mut s, name);
}

fn forget(s: &mut Store, name: &str) {
    let had = s.meshes.remove(name).is_some()
        | s.images.remove(name).is_some()
        | s.materials.remove(name).is_some();
    if had {
        // Unset again: what was made with it is out of date, as with any other change.
        REVISION.fetch_add(1, Ordering::Relaxed);
        s.revisions.remove(name);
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
        let stamp_a = stamp([a.as_str()]);
        assert_eq!(stamp([a.as_str()]), stamp_a, "the same while untouched");
        set_mesh(&b, tri.clone());
        assert_eq!(
            stamp([a.as_str()]),
            stamp_a,
            "another one changing doesn't move it"
        );
        remove(&b);
        remove(&a);
        assert_ne!(stamp([a.as_str()]), stamp_a, "removing it does");
        // Held twice (two views made it): kept until both let go.
        set_mesh(&a, tri.clone());
        hold(&a);
        hold(&a);
        release(&a);
        assert!(mesh(&a).is_some(), "one still holds it");
        release(&a);
        assert!(mesh(&a).is_none(), "gone with the last");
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
