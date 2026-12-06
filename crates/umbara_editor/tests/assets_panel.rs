//! The Project panel driven as a person would: its Create menu, renaming, duplicating,
//! deleting, moving files into folders, searching and opening.

mod common;

use std::path::{Path, PathBuf};

use common::*;
use egui::{Key, Modifiers, vec2};
use egui_kittest::kittest::Queryable;

/// Somewhere empty in the panel's file area (below the folders a new project has).
fn empty_area(h: &H) -> egui::Pos2 {
    at(h, "Materials") + vec2(400.0, 60.0)
}

/// Right-click > Create > … in the folder shown (or, `into_materials`, on the Materials
/// folder: made in it, so the folder shown stays as it is).
fn create_in(h: &mut H, path: &[&str], into_materials: bool) {
    let p = if into_materials {
        at(h, "Materials")
    } else {
        empty_area(h)
    };
    let before: Vec<Vec<egui::Pos2>> = path.iter().map(|l| positions(h, l)).collect();
    right_click(h, p);
    let mut full = vec!["Create"];
    full.extend_from_slice(path);
    // The first is a submenu here: hovered, as the rest but the last.
    for (i, label) in full.iter().enumerate() {
        // Submenus read with their arrow.
        let q = if i + 1 < full.len() {
            at(h, &format!("{label} ⏵"))
        } else {
            appeared(h, label, &before[i - 1])
        };
        if i + 1 < full.len() {
            h.event(egui::Event::PointerMoved(q));
            frames(h, 3);
        } else {
            click(h, q);
        }
    }
    frames(h, 3);
}

fn create(h: &mut H, path: &[&str]) {
    create_in(h, path, false);
}

/// The file `label` in the Project panel (its name may show in the Inspector too).
fn file(h: &H, label: &str) -> egui::Pos2 {
    let inspector = h.state().inspector_rect();
    h.query_all_by_label(label)
        .map(|n| n.rect().center())
        .filter(|p| !inspector.is_some_and(|r| r.contains(*p)))
        .max_by(|a, b| a.y.total_cmp(&b.y))
        .unwrap_or_else(|| unreachable!("no file {label}"))
}

/// Whether a file of the project loads as its kind says (what `umbara-cli check` reads).
fn loads(path: &Path) -> Result<(), String> {
    use umbara_assets::AssetKind;
    let text = || std::fs::read_to_string(path).map_err(|e| e.to_string());
    match AssetKind::of(path) {
        AssetKind::Scene => text().and_then(|t| umbara_scene::Scene::from_ron("s", &t).map(|_| ())),
        AssetKind::Material => {
            text().and_then(|t| umbara_assets::MaterialData::from_ron(&t).map(|_| ()))
        }
        AssetKind::AnimationClip => {
            text().and_then(|t| umbara_scene::animation::AnimationClip::from_ron(&t).map(|_| ()))
        }
        AssetKind::Animator => text()
            .and_then(|t| umbara_scene::animator::AnimatorController::from_ron(&t).map(|_| ())),
        AssetKind::PostProfile => {
            text().and_then(|t| umbara_scene::components::PostProfile::from_ron(&t).map(|_| ()))
        }
        AssetKind::PhysicsMaterial => {
            text().and_then(|t| umbara_scene::components::PhysicsMaterial::from_ron(&t).map(|_| ()))
        }
        AssetKind::GraphicsSettings => {
            text().and_then(|t| umbara_scene::settings::GraphicsSettings::from_ron(&t).map(|_| ()))
        }
        AssetKind::PhysicsSettings => {
            text().and_then(|t| umbara_scene::settings::PhysicsSettings::from_ron(&t).map(|_| ()))
        }
        AssetKind::InputActions => {
            text().and_then(|t| umbara_script::InputActions::from_ron(&t).map(|_| ()))
        }
        AssetKind::RenderTexture => {
            text().and_then(|t| umbara_assets::RenderTextureData::from_ron(&t).map(|_| ()))
        }
        AssetKind::ShaderGraph => text().and_then(|t| {
            umbara_assets::graph::ShaderGraph::from_ron(&t)
                .and_then(|g| g.to_shader())
                .map(|_| ())
        }),
        AssetKind::Shader => text().and_then(|t| {
            umbara_assets::shader::ShaderDecl::parse(&t)
                .map(|_| ())
                .map_err(|e| format!("{e:?}"))
        }),
        AssetKind::Script => text().and_then(|t| {
            let t = umbara_script::visual::source_of(path, t.into_bytes())?;
            umbara_script::compile(&t, "s")
                .map(|_| ())
                .map_err(|e| e.to_string())
        }),
        AssetKind::Audio if umbara_assets::is_synth(path) => {
            text().and_then(|t| umbara_audio::read_synth(t.as_bytes(), &mut |_| None).map(|_| ()))
        }
        _ => text().map(|_| ()),
    }
}

/// The files (not `.meta`) directly in `dir`.
fn files(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|d| {
            d.flatten()
                .map(|e| e.path())
                .filter(|p| p.is_file() && p.extension().is_none_or(|e| e != "meta"))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// Every item of the panel's Create menu makes a file that loads as its kind, and no error
/// is logged.
#[test]
fn every_create_item_makes_an_asset_that_loads() {
    let (mut h, dir) = editor("create-assets");
    let assets = root(&dir).join("Assets/Materials");
    let items: &[&[&str]] = &[
        &["Luau Script"],
        &["Visual Script"],
        &["Scene"],
        &["Input Actions"],
        &["Material"],
        &["Shader"],
        &["Shader Graph", "Empty"],
        &["Shader Graph", "From Standard"],
        &["Shader Graph", "From Unlit"],
        &["Post-processing Shader Graph"],
        &["Post-processing Shader"],
        &["Render Texture"],
        &["Animation Clip"],
        &["Animator Controller"],
        &["Synth", "Empty"],
        &["Synth", "V8 Engine"],
        &["Synth", "Wind"],
        &["Synth", "Siren"],
        &["Synth", "Laser"],
        &["Synth", "Coin"],
        &["Physics Material"],
        &["Font Family"],
        &["Text Style Sheet"],
        &["Post-processing Profile"],
        &["Graphics Settings"],
        &["Physics Settings"],
    ];
    for item in items {
        let before = files(&assets);
        create_in(&mut h, item, true);
        // A name being typed (a script's): accepted as it is.
        press(&mut h, Key::Enter);
        let after = files(&assets);
        let new: Vec<&PathBuf> = after.iter().filter(|p| !before.contains(p)).collect();
        assert_eq!(new.len(), 1, "{item:?} made one file: {new:?}");
        assert!(loads(new[0]).is_ok(), "{item:?}: {:?}", loads(new[0]));
    }
    // Their .meta files, made when the panel looked again.
    ctrl(&mut h, Key::R);
    for f in files(&assets) {
        assert!(
            umbara_assets::meta_path(&f).exists(),
            "{} has its .meta",
            f.display()
        );
    }
    let errors = h.state().console_errors();
    assert!(errors.is_empty(), "{errors:?}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A folder made from the menu takes the name typed for it.
#[test]
fn new_folders_are_named_as_typed() {
    let (mut h, dir) = editor("new-folder");
    create(&mut h, &["Folder"]);
    keys(&mut h, egui::Modifiers::COMMAND, Key::A);
    type_text(&mut h, "Enemies");
    press(&mut h, Key::Enter);
    assert!(root(&dir).join("Assets/Enemies").is_dir());
    let _ = std::fs::remove_dir_all(dir);
}

/// F2 renames the selected file (and its .meta: its GUID stays); Ctrl+D duplicates it (a new
/// GUID); Delete takes the unused copy away.
#[test]
fn files_are_renamed_duplicated_and_deleted() {
    let (mut h, dir) = editor("file-ops");
    let assets = root(&dir).join("Assets");
    create(&mut h, &["Material"]);
    let made = assets.join("New Material.umat");
    assert!(made.is_file());
    ctrl(&mut h, Key::R);
    let guid = |p: &Path| {
        std::fs::read_to_string(umbara_assets::meta_path(p))
            .ok()
            .and_then(|t| {
                t.lines().find_map(|l| {
                    l.strip_prefix("guid = ")
                        .map(|g| g.trim_matches('"').to_owned())
                })
            })
    };
    let first = guid(&made);
    assert!(first.is_some());
    let p = file(&h, "New Material.umat");
    click(&mut h, p);
    press(&mut h, Key::F2);
    // The name is selected for typing over.
    keys(&mut h, egui::Modifiers::COMMAND, Key::A);
    type_text(&mut h, "Rust");
    press(&mut h, Key::Enter);
    let renamed = assets.join("Rust.umat");
    assert!(renamed.is_file() && !made.exists(), "renamed");
    assert_eq!(guid(&renamed), first, "its GUID kept");
    let p = file(&h, "Rust.umat");
    click(&mut h, p);
    ctrl(&mut h, Key::D);
    ctrl(&mut h, Key::R);
    let copies: Vec<PathBuf> = files(&assets)
        .into_iter()
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("Rust"))
        })
        .collect();
    assert_eq!(copies.len(), 2, "{copies:?}");
    let copy = copies
        .iter()
        .find(|p| **p != renamed)
        .cloned()
        .unwrap_or_default();
    assert_ne!(guid(&copy), first, "a GUID of its own");
    let name = copy
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let p = file(&h, &name);
    click(&mut h, p);
    press(&mut h, Key::Delete);
    frames(&mut h, 2);
    assert!(!copy.exists(), "deleted");
    let _ = std::fs::remove_dir_all(dir);
}

/// A file dragged onto a folder moves into it with its .meta (references keep working).
#[test]
fn files_dragged_onto_folders_move_into_them() {
    let (mut h, dir) = editor("move-file");
    let assets = root(&dir).join("Assets");
    create(&mut h, &["Material"]);
    ctrl(&mut h, Key::R);
    let from = file(&h, "New Material.umat");
    let to = at(&h, "Materials");
    drag(&mut h, from, to);
    frames(&mut h, 3);
    let moved = assets.join("Materials/New Material.umat");
    assert!(moved.is_file(), "moved");
    assert!(umbara_assets::meta_path(&moved).is_file(), "with its .meta");
    assert!(!assets.join("New Material.umat").exists());
    let _ = std::fs::remove_dir_all(dir);
}

/// The search box finds files anywhere under Assets.
#[test]
fn the_search_finds_files_in_folders() {
    let (mut h, dir) = editor("project-search");
    let _ = std::fs::write(root(&dir).join("Assets/Materials/Lava.umat"), "()");
    ctrl(&mut h, Key::R);
    assert!(!shows(&h, "Lava.umat"), "in a folder not shown");
    h.state_mut().set_project_filter("lava");
    frames(&mut h, 3);
    assert!(shows(&h, "Lava.umat"), "found");
    let _ = std::fs::remove_dir_all(dir);
}

/// A double-click on a scene opens it.
#[test]
fn scenes_open_with_a_double_click() {
    let (mut h, dir) = editor("open-scene");
    create(&mut h, &["Scene"]);
    ctrl(&mut h, Key::R);
    let pos = file(&h, "New Scene.uscene");
    double_click(&mut h, pos);
    // It loads in the background.
    for _ in 0..600 {
        if h.state().scene_title() == "New Scene" {
            break;
        }
        frames(&mut h, 1);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(h.state().scene_title(), "New Scene");
    let _ = std::fs::remove_dir_all(dir);
}

/// Ctrl+C as the window sends it: a Copy event (no key press). What it copied is also text
/// on the system's clipboard.
fn copy_event(h: &mut H) -> String {
    hold(h, Modifiers::COMMAND);
    h.event(egui::Event::Copy);
    step(h);
    hold(h, Modifiers::NONE);
    let copied = h
        .output()
        .platform_output
        .commands
        .iter()
        .find_map(|c| match c {
            egui::OutputCommand::CopyText(t) => Some(t.clone()),
            _ => None,
        })
        .unwrap_or_default();
    frames(h, 1);
    copied
}

/// Ctrl+V as the window sends it: a Paste event with the system's clipboard's text.
fn paste_event(h: &mut H, text: &str) {
    hold(h, Modifiers::COMMAND);
    h.event(egui::Event::Paste(text.to_owned()));
    step(h);
    hold(h, Modifiers::NONE);
    frames(h, 1);
}

fn cubes(h: &H) -> usize {
    let s = h.state().scene();
    s.walk()
        .into_iter()
        .filter(|&e| s.name(e) == "Cube")
        .count()
}

/// What's copied in one scene pastes into another opened after it, and into another editor
/// (through the system's clipboard), with the keys as the window sends them.
#[test]
fn entities_copied_in_one_scene_paste_into_another() {
    let (mut h, dir) = editor("paste-across");
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 1);
    let copied = copy_event(&mut h);
    assert!(copied.starts_with("// Umbara entities"), "{copied}");
    create(&mut h, &["Scene"]);
    ctrl(&mut h, Key::R);
    let pos = file(&h, "New Scene.uscene");
    double_click(&mut h, pos);
    for _ in 0..600 {
        if h.state().scene_title() == "New Scene" {
            break;
        }
        frames(&mut h, 1);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(h.state().scene_title(), "New Scene");
    // A new scene has a cube of its own.
    let before = cubes(&h);
    // The system's clipboard holding something else now: the entities copied still paste.
    paste_event(&mut h, "some text from elsewhere");
    assert_eq!(cubes(&h), before + 1, "pasted into the other scene");
    assert_eq!(h.state().selected_name().as_deref(), Some("Cube"));
    let _ = std::fs::remove_dir_all(dir);
    // Another editor, which copied nothing: it pastes what the clipboard's text holds.
    let (mut other, dir) = editor("paste-other");
    let before = cubes(&other);
    paste_event(&mut other, "not entities");
    assert_eq!(cubes(&other), before, "nothing copied, nothing pasted");
    paste_event(&mut other, &copied.replace('\n', "\r\n"));
    assert_eq!(cubes(&other), before + 1, "pasted from the text");
    assert_eq!(last_label(&other).as_deref(), Some("Paste Cube"));
    let _ = std::fs::remove_dir_all(dir);
}

/// A package opens for importing as the editor opened with it (`umbara Thing.umbarapkg`, a
/// double-click in the system's file browser) and double-clicked in the Project panel.
#[test]
fn packages_open_from_the_command_line_and_with_a_double_click() {
    use umbara_editor::app::package_argument;
    // What the editor is opened with: the package among its arguments, whatever the case.
    let args = |a: &[&str]| a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    assert_eq!(
        package_argument(&args(&["umbara", "C:/Downloads/Moss.UMBARAPKG"])),
        Some(PathBuf::from("C:/Downloads/Moss.UMBARAPKG"))
    );
    assert_eq!(package_argument(&args(&["umbara", "merge"])), None);
    let (mut h, dir) = editor("open-package");
    let other = dir.join("Other/Assets");
    let mat = umbara_assets::MaterialData::default()
        .to_ron()
        .unwrap_or_default();
    assert!(umbara_assets::write_new_asset(&other.join("Materials/Moss.umat"), mat).is_ok());
    // In the project's Assets, as if downloaded there.
    let file_path = root(&dir).join("Assets/Moss.umbarapkg");
    let r = umbara_assets::package::export(
        &other,
        &["Materials/Moss.umat".to_owned()],
        &umbara_assets::package::Manifest {
            name: "Moss".into(),
            ..Default::default()
        },
        None,
        &file_path,
    );
    assert!(r.is_ok(), "{r:?}");
    // As the editor opened with it: shown at once (a project is open).
    h.state_mut().open_package_file(&file_path);
    frames(&mut h, 2);
    assert!(h.state().importing_package());
    assert!(h.state().pending_package().is_none());
    click_label(&mut h, "Cancel");
    frames(&mut h, 2);
    assert!(!h.state().importing_package());
    // Double-clicked in the Project panel.
    ctrl(&mut h, Key::R);
    let pos = file(&h, "Moss.umbarapkg");
    double_click(&mut h, pos);
    frames(&mut h, 2);
    assert!(h.state().importing_package(), "double-clicked, it's shown");
    let _ = std::fs::remove_dir_all(dir);
}

/// An entity dragged from the Hierarchy onto a folder becomes a prefab in that folder (the
/// panel's empty space, under the folders, doesn't take it first).
#[test]
fn entities_dropped_on_folders_become_prefabs_there() {
    let (mut h, dir) = editor("entity-to-folder");
    let from = at(&h, "Cube");
    let to = file(&h, "Materials");
    drag(&mut h, from, to);
    frames(&mut h, 3);
    let prefab = root(&dir).join("Assets/Materials/Cube.uprefab");
    assert!(prefab.is_file(), "made in the folder");
    assert!(!root(&dir).join("Assets/Cube.uprefab").exists());
    let _ = std::fs::remove_dir_all(dir);
}

/// The open scene renamed (F2): still open, from its new file (Save writes there); moved to
/// the trash: left without a file, and unsaved.
#[test]
fn the_open_scene_follows_its_file() {
    let (mut h, dir) = editor("scene-file");
    let scenes = root(&dir).join("Assets/Scenes");
    assert_eq!(h.state().scene_title(), "Main");
    h.state_mut().set_project_filter("Main");
    frames(&mut h, 3);
    let p = file(&h, "Main.uscene");
    click(&mut h, p);
    press(&mut h, Key::F2);
    keys(&mut h, Modifiers::COMMAND, Key::A);
    type_text(&mut h, "Level");
    press(&mut h, Key::Enter);
    assert!(scenes.join("Level.uscene").is_file(), "renamed");
    assert_eq!(h.state().scene_title(), "Level");
    assert!(!h.state().has_unsaved_changes());
    // Deleted: no file, unsaved.
    h.state_mut().request_delete(&scenes.join("Level.uscene"));
    frames(&mut h, 2);
    assert!(!scenes.join("Level.uscene").exists(), "deleted");
    assert_eq!(h.state().scene_title(), "", "no file");
    assert!(h.state().has_unsaved_changes());
    let _ = std::fs::remove_dir_all(dir);
}

/// With the Project panel holding the keys, the scene's selection isn't cut (Ctrl+X),
/// hidden (H) or all selected (Ctrl+A, which selects the panel's files).
#[test]
fn scene_shortcuts_wait_while_the_project_panel_has_the_keys() {
    let (mut h, dir) = editor("project-keys");
    create(&mut h, &["Material"]);
    ctrl(&mut h, Key::R);
    let p = file(&h, "New Material.umat");
    click(&mut h, p);
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 2);
    hold(&mut h, Modifiers::COMMAND);
    h.event(egui::Event::Cut);
    step(&mut h);
    hold(&mut h, Modifiers::NONE);
    frames(&mut h, 2);
    assert_eq!(cubes(&h), 1, "not cut");
    press(&mut h, Key::H);
    assert!(!h.state().is_hidden_in_scene_view("Cube"), "not hidden");
    ctrl(&mut h, Key::A);
    assert_eq!(h.state().selected_names(), ["Cube"]);
    let _ = std::fs::remove_dir_all(dir);
}
