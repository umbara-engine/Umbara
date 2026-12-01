//! The Hierarchy driven as a person would: dragging rows to parent and unparent, its row
//! menu, selecting with Ctrl and Shift, and opening and closing rows.

mod common;

use common::*;
use egui::{Key, Modifiers, vec2};
use egui_kittest::kittest::Queryable;

fn parent_of(h: &H, name: &str) -> Option<String> {
    let s = h.state().scene();
    s.find(name).and_then(|e| s.parent(e)).map(|p| s.name(p))
}

/// The Cube dragged onto the Ground's row goes under it (keeping where it is in the world);
/// dragged to the empty space under the rows, back to the top. Each is one undo.
#[test]
fn rows_dragged_onto_rows_become_children() {
    let (mut h, dir) = editor("reparent");
    let world = position(&h, "Cube");
    let from = in_hierarchy(&h, "Cube");
    let to = in_hierarchy(&h, "Ground");
    drag(&mut h, from, to);
    assert_eq!(parent_of(&h, "Cube").as_deref(), Some("Ground"));
    let s = h.state().scene();
    let now = s
        .find("Cube")
        .map(|e| s.global_matrix(e).w_axis.truncate())
        .unwrap_or_default();
    assert!(
        now.distance(world) < 1e-4,
        "it stays where it was: {world} {now}"
    );
    // Back to the top: to the space under the rows.
    let from = in_hierarchy(&h, "Cube");
    let empty = in_hierarchy(&h, "Ground") + vec2(0.0, 300.0);
    drag(&mut h, from, empty);
    assert_eq!(parent_of(&h, "Cube"), None);
    ctrl(&mut h, Key::Z);
    assert_eq!(parent_of(&h, "Cube").as_deref(), Some("Ground"));
    ctrl(&mut h, Key::Z);
    assert_eq!(parent_of(&h, "Cube"), None);
    let _ = std::fs::remove_dir_all(dir);
}

/// A row's menu: Create Child makes an empty under it; Duplicate, Rename and Delete act on it.
#[test]
fn the_row_menu_creates_duplicates_renames_and_deletes() {
    let (mut h, dir) = editor("row-menu");
    let row = in_hierarchy(&h, "Cube");
    right_click(&mut h, row);
    // A submenu: Create Child > Create Empty.
    let p = at(&h, "Create Child ⏵");
    h.event(egui::Event::PointerMoved(p));
    frames(&mut h, 3);
    let q = at(&h, "Create Empty");
    click(&mut h, q);
    let s = h.state().scene();
    let children = s.find("Cube").map(|c| s.children(c).len()).unwrap_or(0);
    assert_eq!(children, 1, "a child made");

    let row = in_hierarchy(&h, "Cube");
    right_click(&mut h, row);
    let p = at(&h, "Duplicate");
    click(&mut h, p);
    let count = |h: &H, name: &str| {
        let s = h.state().scene();
        s.walk()
            .into_iter()
            .filter(|&e| s.name(e).starts_with(name))
            .count()
    };
    assert!(count(&h, "Cube") >= 2, "duplicated");

    let row = in_hierarchy(&h, "Ground");
    right_click(&mut h, row);
    let p = at(&h, "Rename");
    click(&mut h, p);
    keys(&mut h, Modifiers::COMMAND, Key::A);
    type_text(&mut h, "Floor");
    press(&mut h, Key::Enter);
    assert!(h.state().scene().find("Floor").is_some(), "renamed");

    let row = in_hierarchy(&h, "Floor");
    right_click(&mut h, row);
    let p = at(&h, "Delete");
    click(&mut h, p);
    assert!(h.state().scene().find("Floor").is_none(), "deleted");
    let _ = std::fs::remove_dir_all(dir);
}

/// Ctrl+click adds a row to the selection (and takes it away again); Shift+click selects the
/// rows between.
#[test]
fn rows_are_selected_with_ctrl_and_shift() {
    let (mut h, dir) = editor("row-select");
    let first = in_hierarchy(&h, "Main Camera");
    click(&mut h, first);
    let cube = in_hierarchy(&h, "Cube");
    click_with(&mut h, cube, Modifiers::COMMAND);
    let mut names = h.state().selected_names();
    names.sort();
    assert_eq!(names, ["Cube", "Main Camera"]);
    click_with(&mut h, cube, Modifiers::COMMAND);
    assert_eq!(h.state().selected_names(), ["Main Camera"]);
    // From the row clicked last (the camera) to the Cube.
    click(&mut h, first);
    click_with(&mut h, cube, Modifiers::SHIFT);
    let names = h.state().selected_names();
    assert!(names.len() >= 4, "the rows between: {names:?}");
    for n in ["Main Camera", "Directional Light", "Ground", "Cube"] {
        assert!(names.iter().any(|x| x == n), "{n} in {names:?}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// A row with children opens and closes with its arrow (and the keyboard's).
#[test]
fn rows_open_and_close() {
    let (mut h, dir) = editor("row-fold");
    {
        let s = h.state_mut().scene_mut();
        let Some(cube) = s.find("Cube") else {
            unreachable!()
        };
        s.spawn("Handle", Some(cube));
    }
    frames(&mut h, 2);
    let cube = in_hierarchy(&h, "Cube");
    click(&mut h, cube);
    press(&mut h, Key::ArrowRight);
    assert!(shows(&h, "Handle"), "open");
    press(&mut h, Key::ArrowLeft);
    assert!(!shows(&h, "Handle"), "closed");
    let _ = std::fs::remove_dir_all(dir);
}

/// A parent with thousands of children open (a forest's trees): only the rows in view are laid
/// out, so the panel stays cheap; the last child, picked elsewhere, is still scrolled to.
#[test]
fn long_lists_lay_out_only_the_rows_in_view() {
    let (mut h, dir) = editor("long-list");
    {
        let s = h.state_mut().scene_mut();
        let trees = s.spawn("Forest", None);
        for i in 0..2000 {
            s.spawn(&format!("Tree {i}"), Some(trees));
        }
    }
    frames(&mut h, 2);
    // Picked as the Scene view picks: its parent opens and its row is scrolled to.
    assert!(h.state_mut().select("Tree 1999"));
    frames(&mut h, 4);
    assert!(shows(&h, "Tree 1999"), "scrolled to");
    let laid_out = h.query_all_by_label_contains("Tree ").count();
    assert!(laid_out < 100, "{laid_out} rows laid out");
    assert!(!shows(&h, "Tree 0"), "the first rows are out of view");
    let _ = std::fs::remove_dir_all(dir);
}
