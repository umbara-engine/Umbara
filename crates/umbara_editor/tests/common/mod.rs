//! What the editor's end-to-end tests share: a new project open in an editor, and the mouse
//! and keyboard as a person would use them.
#![allow(dead_code)]

use std::path::PathBuf;

use egui::{Key, Modifiers, Pos2, pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use umbara_editor::app::App;
use umbara_editor::project::Project;

pub type H = Harness<'static, App>;

/// A new project, open in an editor; and the folder it's in (removed by the test).
pub fn editor(tag: &str) -> (H, PathBuf) {
    editor_on(tag, false)
}

/// [`editor`] with the GPU (the Scene and Game views drawn, as in the real editor); none
/// without one.
pub fn editor_with_gpu(tag: &str) -> Option<(H, PathBuf)> {
    let ok = std::panic::catch_unwind(|| {
        let _ = Harness::builder().wgpu().build_ui(|_ui| {});
    });
    ok.is_ok().then(|| editor_on(tag, true))
}

fn editor_on(tag: &str, gpu: bool) -> (H, PathBuf) {
    watchdog();
    let parent = std::env::temp_dir().join(format!("umbara-e2e-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&parent);
    let _ = std::fs::create_dir_all(&parent);
    let project = Project::create(&parent, "Test");
    let Ok(project) = project else {
        unreachable!("{:?}", project.err());
    };
    let builder = Harness::builder().with_size([1600.0, 940.0]);
    let builder = if gpu { builder.wgpu() } else { builder };
    let mut h = builder.build_eframe(|cc| App::new(cc));
    h.state_mut().open_project(&project.root);
    frames(&mut h, 3);
    (h, parent)
}

/// Ends the test program if it runs for ten minutes: a test stuck in a loop fails instead
/// of spinning on.
fn watchdog() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(600));
            eprintln!("end-to-end tests still running after ten minutes: stopped");
            std::process::exit(124);
        });
    });
}

/// The project's folder.
pub fn root(dir: &std::path::Path) -> PathBuf {
    dir.join("Test")
}

thread_local! {
    /// The input's clock: the harness doesn't move it, and egui needs it to tell a
    /// double-click (and a long press) from two clicks.
    static NOW: std::cell::Cell<f64> = const { std::cell::Cell::new(1.0) };
}

/// One frame, a 60th of a second after the last.
pub fn step(h: &mut H) {
    let t = NOW.with(|n| {
        n.set(n.get() + 1.0 / 60.0);
        n.get()
    });
    h.input_mut().time = Some(t);
    h.step();
}

pub fn frames(h: &mut H, n: usize) {
    for _ in 0..n {
        step(h);
    }
}

/// Lets `seconds` go by on the input's clock (no frames drawn).
pub fn wait(seconds: f64) {
    NOW.with(|n| n.set(n.get() + seconds));
}

/// A left double-click at `pos`, a moment after any other click (egui would count a third
/// click within 0.6 s as a triple-click).
pub fn double_click(h: &mut H, pos: Pos2) {
    wait(1.0);
    h.event(egui::Event::PointerMoved(pos));
    step(h);
    for _ in 0..2 {
        for pressed in [true, false] {
            button(
                h,
                pos,
                egui::PointerButton::Primary,
                pressed,
                Modifiers::NONE,
            );
            step(h);
        }
    }
    frames(h, 2);
}

pub fn keys(h: &mut H, modifiers: Modifiers, key: Key) {
    h.key_press_modifiers(modifiers, key);
    frames(h, 2);
}

pub fn ctrl(h: &mut H, key: Key) {
    keys(h, Modifiers::COMMAND, key);
}

pub fn ctrl_shift(h: &mut H, key: Key) {
    keys(h, Modifiers::COMMAND | Modifiers::SHIFT, key);
}

pub fn press(h: &mut H, key: Key) {
    h.key_press(key);
    frames(h, 2);
}

pub fn type_text(h: &mut H, text: &str) {
    h.event(egui::Event::Text(text.to_owned()));
    frames(h, 2);
}

fn button(h: &mut H, pos: Pos2, button: egui::PointerButton, pressed: bool, modifiers: Modifiers) {
    h.event(egui::Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers,
    });
}

/// Holds `modifiers` (as the keyboard would) for what follows; `Modifiers::NONE` lets go.
pub fn hold(h: &mut H, modifiers: Modifiers) {
    h.event(egui::Event::ModifiersChanged(modifiers));
}

/// A left click at `pos`, with `modifiers` held.
pub fn click_with(h: &mut H, pos: Pos2, modifiers: Modifiers) {
    hold(h, modifiers);
    h.event(egui::Event::PointerMoved(pos));
    step(h);
    for pressed in [true, false] {
        button(h, pos, egui::PointerButton::Primary, pressed, modifiers);
        step(h);
    }
    hold(h, Modifiers::NONE);
    frames(h, 2);
}

pub fn click(h: &mut H, pos: Pos2) {
    click_with(h, pos, Modifiers::NONE);
}

/// A left click at `pos` pressed and let go within one frame, as a quick hand (or a touchpad's
/// tap) gives it.
pub fn quick_click(h: &mut H, pos: Pos2) {
    h.event(egui::Event::PointerMoved(pos));
    step(h);
    // Straight into the next frame's input: the harness gives each queued event a frame.
    for pressed in [true, false] {
        h.input_mut().events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
    }
    step(h);
    frames(h, 2);
}

/// A right click at `pos` (a context menu).
pub fn right_click(h: &mut H, pos: Pos2) {
    h.event(egui::Event::PointerMoved(pos));
    step(h);
    for pressed in [true, false] {
        button(
            h,
            pos,
            egui::PointerButton::Secondary,
            pressed,
            Modifiers::NONE,
        );
        step(h);
    }
    frames(h, 2);
}

/// A drag with the left button from `from` to `to`, in `steps` moves, `modifiers` held.
pub fn drag_with(h: &mut H, from: Pos2, to: Pos2, steps: usize, modifiers: Modifiers) {
    hold(h, modifiers);
    h.event(egui::Event::PointerMoved(from));
    step(h);
    button(h, from, egui::PointerButton::Primary, true, modifiers);
    step(h);
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let p = from + (to - from) * t;
        h.event(egui::Event::PointerMoved(p));
        step(h);
    }
    // A moment over where it's dropped, as a hand would.
    h.event(egui::Event::PointerMoved(to));
    step(h);
    button(h, to, egui::PointerButton::Primary, false, modifiers);
    step(h);
    hold(h, Modifiers::NONE);
    frames(h, 2);
}

/// A drag with another button (the middle one pans the Scene view).
pub fn drag_button(h: &mut H, from: Pos2, to: Pos2, which: egui::PointerButton) {
    h.event(egui::Event::PointerMoved(from));
    step(h);
    button(h, from, which, true, Modifiers::NONE);
    step(h);
    for i in 1..=8 {
        let p = from + (to - from) * (i as f32 / 8.0);
        h.event(egui::Event::PointerMoved(p));
        step(h);
    }
    button(h, to, which, false, Modifiers::NONE);
    frames(h, 2);
}

pub fn drag(h: &mut H, from: Pos2, to: Pos2) {
    drag_with(h, from, to, 8, Modifiers::NONE);
}

/// The middle of the widget read as `label` (or, without one, the first whose label starts
/// with it: a submenu's "3D Object ⏵", a menu item's "Save  Ctrl+S").
pub fn at(h: &H, label: &str) -> Pos2 {
    let exact: Vec<Pos2> = h
        .query_all_by_label(label)
        .map(|n| n.rect().center())
        .collect();
    match exact.as_slice() {
        [one] => return *one,
        [] => {}
        many => {
            // A menu's item over a field of the same name in the Inspector: the item.
            let inspector = h.state().inspector_rect();
            return many
                .iter()
                .copied()
                .find(|p| !inspector.is_some_and(|r| r.contains(*p)))
                .unwrap_or(many[0]);
        }
    }
    h.query_all_by_label_contains(label)
        .next()
        .map(|n| n.rect().center())
        .unwrap_or_else(|| unreachable!("nothing reads as {label:?}"))
}

/// Clicks the widget read as `label`.
pub fn click_label(h: &mut H, label: &str) {
    h.get_by_label(label).click();
    frames(h, 2);
}

/// Opens menus and submenus by their labels, clicking the last: `["Entity", "3D Object",
/// "Terrain"]`.
pub fn menu(h: &mut H, path: &[&str]) {
    // What already reads as the items, before the menu opens (a tab named like an item).
    let before: Vec<Vec<Pos2>> = path.iter().map(|l| positions(h, l)).collect();
    for (i, label) in path.iter().enumerate() {
        let sub = i + 1 < path.len() && i > 0;
        let p = if sub {
            at(h, &format!("{label} ⏵"))
        } else if i > 0 {
            appeared(h, label, &before[i])
        } else {
            at(h, label)
        };
        if sub {
            // A submenu opens on hover.
            h.event(egui::Event::PointerMoved(p));
            frames(h, 3);
        } else {
            click(h, p);
        }
    }
}

/// Where every widget reading exactly as `label` is.
pub fn positions(h: &H, label: &str) -> Vec<Pos2> {
    h.query_all_by_label(label)
        .map(|n| n.rect().center())
        .collect()
}

/// The widget reading as `label` that wasn't at any of `before` (a menu's item, not the tab
/// of the same name).
pub fn appeared(h: &H, label: &str, before: &[Pos2]) -> Pos2 {
    positions(h, label)
        .into_iter()
        .find(|p| !before.iter().any(|b| b.distance(*p) < 1.0))
        .unwrap_or_else(|| at(h, label))
}

/// Whether some widget reads as `label`.
pub fn shows(h: &H, label: &str) -> bool {
    h.query_by_label(label).is_some()
}

/// Where a point of the world shows in the Scene view.
pub fn on_screen(h: &H, world: glam::Vec3) -> Pos2 {
    h.state()
        .scene_view_point(world)
        .unwrap_or_else(|| unreachable!("{world} is in front of the camera"))
}

pub fn point(x: f32, y: f32) -> Pos2 {
    pos2(x, y)
}

/// The name of the entity at the top of the selection, if any.
pub fn selected(h: &H) -> Option<String> {
    h.state().selected_name()
}

/// The Cube's (or any entity's) position.
pub fn position(h: &H, name: &str) -> glam::Vec3 {
    let s = h.state().scene();
    s.find(name)
        .map(|e| s.transform(e).position)
        .unwrap_or_else(|| unreachable!("{name} is in the scene"))
}

/// The widget read as `label` inside `area` (the Inspector, the Hierarchy…): names show in
/// more than one panel.
pub fn within(h: &H, label: &str, area: egui::Rect) -> Pos2 {
    let exact: Vec<Pos2> = h
        .query_all_by_label(label)
        .map(|n| n.rect().center())
        .filter(|p| area.contains(*p))
        .collect();
    if let Some(p) = exact.first() {
        return *p;
    }
    h.query_all_by_label_contains(label)
        .map(|n| n.rect().center())
        .find(|p| area.contains(*p))
        .unwrap_or_else(|| unreachable!("nothing reads as {label:?} there"))
}

/// The widget read as `label` in the Inspector.
pub fn in_inspector(h: &H, label: &str) -> Pos2 {
    let r = h
        .state()
        .inspector_rect()
        .unwrap_or_else(|| unreachable!("the Inspector shows"));
    within(h, label, r)
}

/// The row read as `label` in the Hierarchy (the panel on the left).
pub fn in_hierarchy(h: &H, label: &str) -> Pos2 {
    within(
        h,
        label,
        egui::Rect::from_min_max(egui::pos2(0.0, 60.0), egui::pos2(268.0, 660.0)),
    )
}

/// What the last change was called (the Edit menu's Undo label).
pub fn last_label(h: &H) -> Option<String> {
    h.state()
        .history()
        .undo_actions()
        .last()
        .map(|a| a.label.clone())
}
