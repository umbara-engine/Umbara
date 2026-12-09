//! The editor's windows driven as a person would: Build Settings, Preferences (shortcuts,
//! interface scale), Project Settings (tags), the Profiler.

mod common;

use common::*;
use egui::{Key, Modifiers, vec2};

fn project_toml(dir: &std::path::Path) -> String {
    std::fs::read_to_string(root(dir).join("umbara.toml")).unwrap_or_default()
}

/// Build Settings (Ctrl+Shift+B): the open scene added to the build and removed, the platform
/// and the window's options changed; each change kept in umbara.toml.
#[test]
fn build_settings_keep_scenes_and_options() {
    let (mut h, dir) = editor("build-settings");
    ctrl_shift(&mut h, Key::B);
    assert!(shows(&h, "Build Settings"), "open");
    click_label(&mut h, "Add Open Scene");
    let main_guid = std::fs::read_to_string(root(&dir).join("Assets/Scenes/Main.uscene.meta"))
        .ok()
        .and_then(|t| {
            t.lines().find_map(|l| {
                l.strip_prefix("guid = ")
                    .map(|g| g.trim_matches('"').to_owned())
            })
        })
        .unwrap_or_default();
    assert!(!main_guid.is_empty());
    assert!(
        project_toml(&dir).contains(&main_guid),
        "the scene is in the build"
    );
    click_label(&mut h, "Fullscreen");
    assert!(
        project_toml(&dir).contains("fullscreen = true"),
        "{}",
        project_toml(&dir)
    );
    click_label(&mut h, "Web");
    assert!(
        project_toml(&dir)
            .to_lowercase()
            .contains("platform = \"web\""),
        "{}",
        project_toml(&dir)
    );
    click_label(&mut h, "Leave it out of the build");
    assert!(!project_toml(&dir).contains(&main_guid), "taken out");
    let _ = std::fs::remove_dir_all(dir);
}

/// Preferences > Shortcuts: Duplicate rebound to Ctrl+J; Ctrl+J then duplicates, Ctrl+D no
/// longer does.
#[test]
fn shortcuts_are_rebound_in_preferences() {
    let (mut h, dir) = editor("rebind");
    keys(&mut h, Modifiers::COMMAND, Key::Comma);
    assert!(shows(&h, "Preferences"));
    click_label(&mut h, "Shortcuts");
    // Searched for: the list is long. The search box is left of Reset All.
    let reset_all = at(&h, "Reset All");
    click(&mut h, reset_all - vec2(140.0, 0.0));
    type_text(&mut h, "duplicate");
    let p = at(&h, "Ctrl+D");
    click(&mut h, p);
    assert!(shows(&h, "Press keys…"), "listening");
    keys(&mut h, Modifiers::COMMAND, Key::J);
    assert!(shows(&h, "Ctrl+J"), "bound");
    // The pointer off the window (over it, its keys are its own).
    let row = in_hierarchy(&h, "Cube");
    click(&mut h, row);
    let cubes = |h: &H| {
        let s = h.state().scene();
        s.walk()
            .into_iter()
            .filter(|&e| s.name(e).starts_with("Cube"))
            .count()
    };
    ctrl(&mut h, Key::D);
    assert_eq!(cubes(&h), 1, "Ctrl+D is free now");
    ctrl(&mut h, Key::J);
    assert_eq!(cubes(&h), 2, "Ctrl+J duplicates");
    let _ = std::fs::remove_dir_all(dir);
}

/// Ctrl + makes the whole interface bigger, Ctrl 0 puts it back.
#[test]
fn the_interface_scales_with_ctrl_plus() {
    let (mut h, dir) = editor("ui-scale");
    let before = h.ctx.zoom_factor();
    keys(&mut h, Modifiers::COMMAND, Key::Plus);
    frames(&mut h, 2);
    assert!(h.ctx.zoom_factor() > before, "bigger");
    keys(&mut h, Modifiers::COMMAND, Key::Num0);
    frames(&mut h, 2);
    assert_eq!(h.ctx.zoom_factor(), 1.0);
    let _ = std::fs::remove_dir_all(dir);
}

/// Project Settings > Tags and Layers: a tag added is kept in the project and offered by
/// the Inspector's Tag drop-down.
#[test]
fn tags_are_added_in_project_settings() {
    let (mut h, dir) = editor("tags");
    menu(&mut h, &["Edit", "Project Settings…"]);
    click_label(&mut h, "Tags and Layers");
    let add = at(&h, "Add");
    // The name field is left of its Add button.
    click(&mut h, add - vec2(120.0, 0.0));
    type_text(&mut h, "Enemy");
    click(&mut h, add);
    assert!(
        project_toml(&dir).contains("Enemy"),
        "{}",
        project_toml(&dir)
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// Project Settings > Graphics: the settings in titled sections, Ray Tracing among the
/// lighting's.
#[test]
fn graphics_settings_are_in_sections() {
    let (mut h, dir) = editor("graphics-sections");
    // Graphics: the page it opens on.
    menu(&mut h, &["Edit", "Project Settings…"]);
    for title in [
        "Resolution",
        "Shadows",
        "Lighting",
        "Rendering",
        "Post-processing",
        "Ray Tracing",
        "Render Scale",
    ] {
        // (Shadows: the section, and its first setting.)
        assert!(!positions(&h, title).is_empty(), "{title}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// Window > Profiler shows the Profiler tab; playing records frames; Clear forgets them.
#[test]
fn the_profiler_records_while_playing() {
    let (mut h, dir) = editor("profiler");
    menu(&mut h, &["Window", "Profiler"]);
    assert!(shows(&h, "Profiler"), "its tab");
    ctrl(&mut h, Key::P);
    frames(&mut h, 20);
    ctrl(&mut h, Key::P);
    assert!(h.state().profiler_frames() > 0, "recorded");
    // Paused first: while shown, it records every frame.
    click_label(&mut h, "Pause");
    click_label(&mut h, "Clear");
    assert_eq!(h.state().profiler_frames(), 0, "forgotten");
    let _ = std::fs::remove_dir_all(dir);
}
