//! The LOD Group's bar in the Inspector, driven as a person would: its levels side by side, a
//! border dragged (and undone), a level removed from a zone's menu, and the camera marking how
//! tall the Scene view sees the object.

mod common;

use common::*;
use egui::Key;
use egui_kittest::kittest::{NodeT, Queryable};
use umbara_scene::components::{LodGroup, MeshRenderer};

fn lod(h: &H) -> LodGroup {
    let s = h.state().scene();
    s.find("Tree")
        .and_then(|e| s.get::<LodGroup>(e))
        .unwrap_or_else(|| unreachable!("the Tree's LOD group"))
}

/// A Tree with an LOD group, its LOD 0 a cube, selected.
fn tree(tag: &str) -> (H, std::path::PathBuf) {
    let (mut h, dir) = editor(tag);
    {
        let s = h.state_mut().scene_mut();
        let g = s.spawn("Tree", None);
        s.insert(g, LodGroup::default());
        let l0 = s.spawn("Tree LOD0", Some(g));
        s.insert(l0, MeshRenderer::with_mesh("builtin:cube"));
    }
    assert!(h.state_mut().select("Tree"));
    frames(&mut h, 3);
    (h, dir)
}

#[test]
fn lod_borders_drag_and_undo() {
    let (mut h, dir) = tree("lod-drag");
    for zone in ["LOD 0", "LOD 1", "LOD 2", "LOD 3", "Culled"] {
        assert!(shows(&h, zone), "{zone} on the bar");
    }
    assert!(!shows(&h, "Lod 1"), "its number fields give way to the bar");
    let p = in_inspector(&h, "LOD 1 border");
    // Left is closer: LOD 1 takes over sooner.
    drag(&mut h, p, egui::pos2(p.x - 40.0, p.y));
    frames(&mut h, 2);
    let moved = lod(&h).lod1;
    assert!(
        moved > 0.55 && moved < 1.0,
        "LOD 1 from {moved} of the screen"
    );
    ctrl(&mut h, Key::Z);
    frames(&mut h, 2);
    assert!((lod(&h).lod1 - 0.5).abs() < 1e-6, "undone");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn lod_levels_are_removed_from_their_zone() {
    let (mut h, dir) = tree("lod-remove");
    let p = in_inspector(&h, "LOD 2");
    right_click(&mut h, p);
    let q = at(&h, "Remove LOD 2");
    click(&mut h, q);
    frames(&mut h, 2);
    let l = lod(&h);
    assert_eq!(
        (l.lod1, l.lod2, l.lod3),
        (0.5, 0.1, 0.0),
        "LOD 3 became LOD 2"
    );
    assert!(!shows(&h, "LOD 3"));
    let _ = std::fs::remove_dir_all(dir);
}

/// The camera above the bar: how tall the Scene view's camera sees the tree (its LOD 0's
/// cube), as the game measures it.
#[test]
fn the_lod_bar_marks_the_scene_cameras_view() {
    let (h, dir) = tree("lod-camera");
    let label = h
        .query_all_by_label_contains("Scene view camera: ")
        .next()
        .and_then(|n| n.accesskit_node().label())
        .unwrap_or_else(|| unreachable!("the camera's mark"));
    let shown: f32 = label
        .trim_start_matches("Scene view camera: ")
        .trim_end_matches('%')
        .parse()
        .unwrap_or_else(|_| unreachable!("a percentage: {label}"));
    let cam = h.state().scene_view_camera();
    let size = 3f32.sqrt();
    let distance = cam.position().length();
    let expected = LodGroup::screen_height(size, distance, cam.fov.to_radians(), None) * 100.0;
    assert!(
        (shown - expected).abs() < 0.6,
        "{shown}% shown, {expected}% seen"
    );
    let _ = std::fs::remove_dir_all(dir);
}
