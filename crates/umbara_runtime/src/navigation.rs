//! Baking a scene's navmesh (Window > Navigation, `umbara-cli navmesh`): its colliders that
//! don't move brought into a physics world of their own (with their meshes and terrains),
//! then baked as `umbara_script::navigation` says.

use std::path::{Path, PathBuf};

use umbara_assets::{AssetCache, AssetSource};
use umbara_nav::NavMesh;
use umbara_scene::Scene;

/// The scene's navmesh, baked from it as it is.
pub fn bake(
    scene: &Scene,
    src: &dyn AssetSource,
    cache: &mut AssetCache,
) -> Result<NavMesh, String> {
    crate::terrain::ensure(scene, src);
    let mut physics = umbara_physics::Physics::default();
    physics.ask_meshes(scene);
    for r in physics.wanted_meshes() {
        if let Some(m) = cache.mesh(src, &r) {
            physics.provide_mesh(&r, m);
        }
    }
    physics.sync(scene);
    umbara_script::navigation::bake(scene, &physics)
}

/// Where a scene's navmesh is written: "<Scene> NavMesh.unav" beside it.
pub fn file_for(scene_path: &Path) -> PathBuf {
    let stem = scene_path
        .file_stem()
        .map_or_else(|| "Scene".to_owned(), |s| s.to_string_lossy().into_owned());
    scene_path.with_file_name(format!("{stem} NavMesh.unav"))
}

/// What a bake made, in a line.
pub fn summary(mesh: &NavMesh) -> String {
    let tiles = (0..mesh.tile_count())
        .filter(|&k| mesh.tile(k).is_some_and(|t| !t.polys.is_empty()))
        .count();
    format!(
        "{} polygons in {tiles} tiles, {} links",
        mesh.poly_count(),
        mesh.offmesh_links().len()
    )
}
