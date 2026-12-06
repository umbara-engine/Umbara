//! The editors opened from assets, driven as a person would: the Shader Graph and Input
//! Actions windows; and the Console, Undo History, the command palette and Export Package.

mod common;

use std::path::Path;

use common::*;
use egui::{Key, Modifiers, vec2};
use egui_kittest::kittest::Queryable;

/// Double-clicks a folder, then a file in it, in the Project panel.
fn open_in_project(h: &mut H, folder: Option<&str>, file: &str) {
    if let Some(f) = folder {
        let p = project_item(h, f);
        double_click(h, p);
        frames(h, 2);
    }
    let p = project_item(h, file);
    double_click(h, p);
    frames(h, 3);
}

/// An item of the Project panel's file area (not the folder tree, not the Inspector).
fn project_item(h: &H, label: &str) -> egui::Pos2 {
    let inspector = h.state().inspector_rect();
    h.query_all_by_label(label)
        .map(|n| n.rect().center())
        .filter(|p| p.x > 280.0 && !inspector.is_some_and(|r| r.contains(*p)))
        .max_by(|a, b| a.y.total_cmp(&b.y))
        .unwrap_or_else(|| unreachable!("no {label} in the Project panel"))
}

fn nodes_in(path: &Path) -> usize {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| umbara_assets::graph::ShaderGraph::from_ron(&t).ok())
        .map_or(0, |g| g.nodes.len())
}

/// A shader graph opens with a double-click; a node added from the canvas's menu is saved
/// with it; Delete takes the selected node away; undo brings it back.
#[test]
fn shader_graphs_are_edited_in_their_window() {
    let (mut h, dir) = editor("shader-graph");
    let file = root(&dir).join("Assets/Lit.ushadergraph");
    let text = umbara_assets::graph::ShaderGraph::standard()
        .to_ron()
        .unwrap_or_default();
    let _ = std::fs::write(&file, text);
    ctrl(&mut h, Key::R);
    open_in_project(&mut h, None, "Lit.ushadergraph");
    assert!(shows(&h, "Shader Graph · Lit"), "open");
    let before = nodes_in(&file);
    // The canvas: the window's middle.
    let canvas = at(&h, "Shader Graph · Lit") + vec2(0.0, 260.0);
    right_click(&mut h, canvas);
    let input = at(&h, "Input ⏵");
    h.event(egui::Event::PointerMoved(input));
    frames(&mut h, 3);
    let time = at(&h, "Time");
    click(&mut h, time);
    frames(&mut h, 3);
    assert_eq!(nodes_in(&file), before + 1, "added and saved");
    // The new node is selected: Delete (over the window) removes it.
    h.event(egui::Event::PointerMoved(canvas));
    press(&mut h, Key::Delete);
    frames(&mut h, 2);
    assert_eq!(nodes_in(&file), before, "deleted");
    let _ = std::fs::remove_dir_all(dir);
}

/// The Input Actions window: an action added to the first map is saved; undo takes it away.
#[test]
fn input_actions_are_added_in_their_window() {
    let (mut h, dir) = editor("input-actions");
    let file = root(&dir).join("Assets/Settings/Input.uinput");
    let actions = |p: &Path| {
        std::fs::read_to_string(p)
            .ok()
            .and_then(|t| umbara_script::InputActions::from_ron(&t).ok())
            .map_or(0, |a| a.maps.first().map_or(0, |m| m.actions.len()))
    };
    let before = actions(&file);
    open_in_project(&mut h, Some("Settings"), "Input.uinput");
    assert!(shows(&h, "Input Actions · Input"), "open");
    // The whole game's gamepad dead zones, under the maps.
    assert!(shows(&h, "Stick Dead Zone") && shows(&h, "Trigger Dead Zone"));
    // The headers' Add buttons: Action Maps' on the left, Actions' right of it.
    let add = h
        .query_all_by_label("Add")
        .map(|n| n.rect().center())
        .max_by(|a, b| a.x.total_cmp(&b.x))
        .unwrap_or_else(|| unreachable!());
    click(&mut h, add);
    frames(&mut h, 2);
    assert_eq!(actions(&file), before + 1, "added and saved");
    let zones = std::fs::read_to_string(&file)
        .ok()
        .and_then(|t| umbara_script::InputActions::from_ron(&t).ok())
        .map(|a| a.dead_zones);
    assert_eq!(
        zones,
        Some(umbara_script::DeadZones::default()),
        "saved with it"
    );
    h.event(egui::Event::PointerMoved(egui::pos2(100.0, 400.0)));
    ctrl(&mut h, Key::Z);
    frames(&mut h, 2);
    assert_eq!(actions(&file), before, "undone");
    let _ = std::fs::remove_dir_all(dir);
}

/// How many rows of the Console (not the status bar under it) read "Something broke".
fn in_console(h: &H) -> usize {
    h.query_all_by_label_contains("Something broke")
        .filter(|n| n.rect().center().y < 915.0)
        .count()
}

/// The Console shows what the editor logs; its error filter hides errors; Clear empties it.
#[test]
fn the_console_filters_and_clears() {
    let (mut h, dir) = editor("console");
    h.state_mut().log_error("Something broke");
    click_label(&mut h, "Console");
    frames(&mut h, 2);
    assert!(in_console(&h) > 0, "listed");
    let p = at(&h, "Show errors");
    click(&mut h, p);
    assert_eq!(in_console(&h), 0, "hidden");
    let p = at(&h, "Show errors");
    click(&mut h, p);
    click_label(&mut h, "Clear");
    assert_eq!(in_console(&h), 0, "cleared");
    assert!(h.state().console_errors().is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

/// Edit > Undo History lists what was done; a click on an earlier step goes back to it.
#[test]
fn the_undo_history_goes_back_to_a_step() {
    let (mut h, dir) = editor("undo-history");
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 1);
    ctrl(&mut h, Key::D);
    ctrl(&mut h, Key::D);
    let cubes = |h: &H| {
        let s = h.state().scene();
        s.walk()
            .into_iter()
            .filter(|&e| s.name(e).starts_with("Cube"))
            .count()
    };
    assert_eq!(cubes(&h), 3);
    menu(&mut h, &["Edit", "Undo History"]);
    assert!(shows(&h, "Undo History"));
    // The first of the two duplicates: after it, two cubes.
    let steps: Vec<egui::Pos2> = h
        .query_all_by_label_contains("Duplicate")
        .map(|n| n.rect().center())
        .collect();
    assert!(steps.len() >= 2, "both listed");
    let first = steps
        .iter()
        .copied()
        .min_by(|a, b| a.y.total_cmp(&b.y))
        .unwrap_or_else(|| unreachable!());
    click(&mut h, first);
    assert_eq!(cubes(&h), 2, "back to after the first");
    let _ = std::fs::remove_dir_all(dir);
}

/// The command palette (Ctrl+Shift+K) runs a command typed into it.
#[test]
fn the_command_palette_runs_commands() {
    let (mut h, dir) = editor("palette");
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 1);
    keys(&mut h, Modifiers::COMMAND | Modifiers::SHIFT, Key::K);
    type_text(&mut h, "duplicate");
    press(&mut h, Key::Enter);
    let s = h.state().scene();
    let cubes = s
        .walk()
        .into_iter()
        .filter(|&e| s.name(e).starts_with("Cube"))
        .count();
    assert_eq!(cubes, 2);
    let _ = std::fs::remove_dir_all(dir);
}

/// Export Package on a folder: its files and what they use are listed; written where asked,
/// it reads back with them.
#[test]
fn packages_are_exported_from_the_project_panel() {
    let (mut h, dir) = editor("export-package");
    let assets = root(&dir).join("Assets");
    let _ = std::fs::create_dir_all(assets.join("Rocks"));
    let _ = std::fs::write(
        assets.join("Rocks/Rock.umat"),
        "(base_color: (r: 0.5, g: 0.5, b: 0.5))",
    );
    ctrl(&mut h, Key::R);
    let p = project_item(&h, "Rocks");
    right_click(&mut h, p);
    let q = at(&h, "Export Package…");
    click(&mut h, q);
    assert!(shows(&h, "Export Package"), "the window");
    assert!(
        h.query_all_by_label_contains("Rocks/Rock.umat").count() > 0,
        "listed"
    );
    // With the project's settings (for a whole game): its tags, layers, settings and Build
    // Settings, but not its platform or output folder.
    h.get_by_label("With the project's settings").click();
    frames(&mut h, 2);
    let out = dir.join("Rocks.umbarapkg");
    let ctx = h.ctx.clone();
    h.state_mut().export_package_to(&ctx, &out);
    frames(&mut h, 2);
    let pkg = umbara_assets::package::read(&out);
    let Ok(pkg) = pkg else {
        unreachable!("{:?}", pkg.err())
    };
    assert_eq!(pkg.manifest.name, "Rocks");
    assert_eq!(pkg.manifest.files, ["Rocks/Rock.umat"]);
    let Some(settings) = &pkg.manifest.project else {
        unreachable!("the project's settings")
    };
    for key in ["build", "input_system", "tags_and_layers", "settings"] {
        assert!(settings.contains_key(key), "{key}");
    }
    let build = settings.get("build").and_then(|b| b.as_table());
    assert!(build.is_some_and(|b| !b.contains_key("platform") && !b.contains_key("output")));
    assert!(!shows(&h, "Export Package"), "closed");
    let _ = std::fs::remove_dir_all(dir);
}

/// Two folders selected (a click, then a Ctrl-click; or a box dragged over both from the
/// space beside them): Export Package takes both.
#[test]
fn packages_take_every_file_selected() {
    let (mut h, dir) = editor("export-several");
    let assets = root(&dir).join("Assets");
    for (folder, file) in [("Rocks", "Rock"), ("Trees", "Tree")] {
        let _ = std::fs::create_dir_all(assets.join(folder));
        let _ = std::fs::write(
            assets.join(format!("{folder}/{file}.umat")),
            "(base_color: (r: 0.5, g: 0.5, b: 0.5))",
        );
    }
    ctrl(&mut h, Key::R);
    let rocks = project_item(&h, "Rocks");
    let trees = project_item(&h, "Trees");
    click(&mut h, rocks);
    click_with(&mut h, trees, Modifiers::COMMAND);
    right_click(&mut h, trees);
    let q = at(&h, "Export Package (2 selected)…");
    click(&mut h, q);
    assert!(shows(&h, "Export Package"), "the window");
    for file in ["Rocks/Rock.umat", "Trees/Tree.umat"] {
        assert!(
            h.query_all_by_label_contains(file).count() > 0,
            "{file} listed"
        );
    }
    let out = dir.join("Both.umbarapkg");
    let ctx = h.ctx.clone();
    h.state_mut().export_package_to(&ctx, &out);
    frames(&mut h, 2);
    let pkg = umbara_assets::package::read(&out);
    let Ok(pkg) = pkg else {
        unreachable!("{:?}", pkg.err())
    };
    let mut files = pkg.manifest.files.clone();
    files.sort();
    assert_eq!(files, ["Rocks/Rock.umat", "Trees/Tree.umat"]);
    assert!(pkg.manifest.project.is_none(), "no settings unless asked");

    // A box from the space right of the tiles, back over both (and the folders between).
    click(&mut h, rocks);
    let from = trees + vec2(90.0, 20.0);
    drag(&mut h, from, rocks + vec2(0.0, -10.0));
    right_click(&mut h, rocks);
    let q = at(&h, "Export Package (");
    click(&mut h, q);
    for file in ["Rocks/Rock.umat", "Trees/Tree.umat"] {
        assert!(
            h.query_all_by_label_contains(file).count() > 0,
            "the box took {file}"
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

fn script_graph(path: &Path) -> umbara_script::visual::ScriptGraph {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| umbara_script::visual::ScriptGraph::from_ron(&t).ok())
        .unwrap_or_default()
}

/// The Luau a visual script file is compiled to.
fn luau_of(path: &Path) -> String {
    std::fs::read(path)
        .ok()
        .and_then(|b| umbara_script::visual::source_of(path, b).ok())
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

/// A script converted from the Project panel opens as a visual script; a node found by
/// searching is linked into its update, as a person drags the links; a link dropped on the
/// canvas offers the nodes it can go into and links the one picked; undo takes it back.
#[test]
fn visual_scripts_are_converted_and_edited() {
    let (mut h, dir) = editor("visual-script");
    let script = root(&dir).join("Assets/Mover.luau");
    let _ = std::fs::write(
        &script,
        "local Mover = GameScript()\nMover.speed = 2\n\nfunction Mover:update(dt: number)\nend\n\nreturn Mover\n",
    );
    ctrl(&mut h, Key::R);
    frames(&mut h, 2);
    let item = project_item(&h, "Mover.luau");
    right_click(&mut h, item);
    click_label(&mut h, "Convert to Visual Script");
    frames(&mut h, 3);
    let file = root(&dir).join("Assets/Mover.uscriptgraph");
    assert!(file.exists(), "{:?}", h.state().console_errors());
    assert!(shows(&h, "Visual Script · Mover"), "opened");
    assert!(shows(&h, "Compiles"));
    assert_eq!(script_graph(&file).fields.len(), 1, "its field");
    // Space over the canvas: the search; Enter adds the first node found.
    let event = at(&h, "Event update");
    let canvas = event + vec2(260.0, 180.0);
    h.event(egui::Event::PointerMoved(canvas));
    frames(&mut h, 2);
    press(&mut h, Key::Space);
    frames(&mut h, 2);
    type_text(&mut h, "call:print");
    press(&mut h, Key::Enter);
    frames(&mut h, 3);
    let g = script_graph(&file);
    assert!(
        g.nodes.iter().any(|n| n.kind == "call:print"),
        "added and saved"
    );
    // The update's flow into it, its dt into its first argument.
    let from = at(&h, "Event update › out");
    let to = at(&h, "print ‹ in");
    drag(&mut h, from, to);
    let from = at(&h, "Event update › dt");
    let to = at(&h, "print ‹ arg1");
    drag(&mut h, from, to);
    frames(&mut h, 3);
    let code = luau_of(&file);
    assert!(code.contains("print(dt)"), "{code}");
    // dt dropped on the empty canvas: only what takes a number; math.abs, picked, is linked.
    let from = at(&h, "Event update › dt");
    drag(&mut h, from, canvas + vec2(0.0, 140.0));
    frames(&mut h, 2);
    type_text(&mut h, "math.abs");
    press(&mut h, Key::Enter);
    frames(&mut h, 3);
    let g = script_graph(&file);
    let Some(abs) = g.nodes.iter().find(|n| n.kind == "call:math.abs") else {
        unreachable!("{:?}", g.nodes)
    };
    assert!(
        g.links.iter().any(|l| l.to == abs.id && l.out == "dt"),
        "{:?}",
        g.links
    );
    // Undo, as many steps: the print's links go too.
    h.event(egui::Event::PointerMoved(point(100.0, 400.0)));
    for _ in 0..3 {
        ctrl(&mut h, Key::Z);
        frames(&mut h, 2);
    }
    let code = luau_of(&file);
    assert!(!code.contains("print(dt)"), "{code}");
    assert!(
        h.state().console_errors().is_empty(),
        "{:?}",
        h.state().console_errors()
    );
    let _ = std::fs::remove_dir_all(dir);
}
