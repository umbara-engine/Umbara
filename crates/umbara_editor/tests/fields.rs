//! The Inspector's special fields driven as a person would: a script's curve (keys added and
//! removed in its editor), its gradient (keys added and removed), a colour picked with the
//! hue slider.

mod common;

use common::*;
use egui::{Key, Modifiers, vec2};
use egui_kittest::kittest::Queryable;
use umbara_scene::components::{ScriptValue, Scripts};

const SCRIPT: &str = r#"--!strict
local Wave = GameScript()
Wave.height = Curve({ { 0, 0 }, { 0.5, 1 }, { 1, 0 } }, true)
Wave.tint = Gradient({ { 0, Color(1, 0, 0) }, { 1, Color(0, 0, 1) } })
Wave.glow = Color(1, 1, 1)
return Wave
"#;

/// A project with the Wave script on the Cube, the Cube selected.
fn with_script(tag: &str) -> (H, std::path::PathBuf) {
    let (mut h, dir) = editor(tag);
    let script = root(&dir).join("Assets/Scripts/Wave.luau");
    let _ = std::fs::write(&script, SCRIPT);
    h.state_mut().refresh();
    frames(&mut h, 3);
    h.state_mut().drop_asset_on(&script, "Cube");
    frames(&mut h, 2);
    assert!(h.state_mut().select("Cube"));
    frames(&mut h, 4);
    (h, dir)
}

/// The value the Cube's Wave has set for `field` (none: the script's own).
fn field(h: &H, name: &str) -> Option<ScriptValue> {
    let s = h.state().scene();
    let cube = s.find("Cube")?;
    let scripts = s.get::<Scripts>(cube)?;
    scripts
        .slots
        .first()?
        .fields
        .iter()
        .find(|f| f.name == name)
        .map(|f| f.value.clone())
}

/// The curve's editor: a double-click adds a key; a key's × takes one away.
#[test]
fn curve_keys_are_added_and_removed() {
    let (mut h, dir) = with_script("curve-edit");
    let p = in_inspector(&h, "Curve");
    click(&mut h, p);
    assert!(shows(&h, "Curve keys"), "its editor opens");
    let graph = at(&h, "Curve keys");
    double_click(&mut h, graph + vec2(-100.0, -30.0));
    let keys = |h: &H| match field(h, "height") {
        Some(ScriptValue::Curve(c)) => c.keys.len(),
        _ => 3,
    };
    assert_eq!(keys(&h), 4, "a key added");
    let remove = h
        .query_all_by_label("×")
        .map(|n| n.rect().center())
        .next()
        .unwrap_or_else(|| unreachable!("each key has its ×"));
    click(&mut h, remove);
    assert_eq!(keys(&h), 3, "one taken away");
    let _ = std::fs::remove_dir_all(dir);
}

/// The gradient's editor: Add Key and Remove Key.
#[test]
fn gradient_keys_are_added_and_removed() {
    let (mut h, dir) = with_script("gradient-edit");
    let p = in_inspector(&h, "Gradient");
    click(&mut h, p);
    let keys = |h: &H| match field(h, "tint") {
        Some(ScriptValue::Gradient(g)) => g.keys.len(),
        _ => 2,
    };
    click_label(&mut h, "Add Key");
    assert_eq!(keys(&h), 3, "added");
    click_label(&mut h, "Remove Key");
    assert_eq!(keys(&h), 2, "removed");
    let _ = std::fs::remove_dir_all(dir);
}

/// A colour field's picker: the white colour made saturated (a click in the square's top
/// right; white has no hue to turn), then its hue dragged along: a colour, not a grey.
#[test]
fn colours_are_picked() {
    let (mut h, dir) = with_script("colour-pick");
    let swatch = h
        .query_all_by_label("Edit colour")
        .map(|n| n.rect().center())
        .filter(|p| h.state().inspector_rect().is_some_and(|r| r.contains(*p)))
        .max_by(|a, b| a.y.total_cmp(&b.y))
        .unwrap_or_else(|| unreachable!("the Glow field"));
    click(&mut h, swatch);
    let square = at(&h, "Saturation and value");
    // Full saturation, full value: the top right.
    click(&mut h, square + vec2(60.0, -60.0));
    let hue = at(&h, "Hue");
    drag_with(&mut h, hue, hue + vec2(60.0, 0.0), 6, Modifiers::NONE);
    press(&mut h, Key::Escape);
    let glow = match field(&h, "glow") {
        Some(ScriptValue::Color(c)) => Some(c),
        _ => None,
    };
    let Some(c) = glow else {
        unreachable!("the colour was set: {:?}", field(&h, "glow"))
    };
    let (lo, hi) = (c.r.min(c.g).min(c.b), c.r.max(c.g).max(c.b));
    assert!(hi - lo > 0.3, "a colour, not a grey: {c:?}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A script's header menu: Copy Component, then on another entity Add Component > Paste
/// Component As New (the script with its values, added beside what it has), and later Paste
/// Component Values onto that same script (its values only); undoable.
#[test]
fn scripts_are_copied_and_pasted_with_their_values() {
    use umbara_scene::components::Color;
    let (mut h, dir) = with_script("script-copy");
    let set_glow = |h: &mut H, entity: &str, c: Color| {
        let s = h.state_mut().scene_mut();
        let Some(e) = s.find(entity) else {
            unreachable!("{entity}")
        };
        if let Some(mut scripts) = s.get::<Scripts>(e) {
            if let Some(slot) = scripts.slots.first_mut() {
                slot.set_field("glow", ScriptValue::Color(c));
            }
            s.insert(e, scripts);
        }
    };
    let glow = |h: &H, entity: &str| {
        let s = h.state().scene();
        let e = s.find(entity)?;
        s.get::<Scripts>(e)?.slots.first()?.field("glow").cloned()
    };
    let menu = |h: &mut H, item: &str| {
        let p = in_inspector(h, "Wave (Script)");
        right_click(h, p);
        let q = at(h, item);
        click(h, q);
        frames(h, 2);
    };
    let first = Color::rgb(0.2, 0.4, 0.6);
    set_glow(&mut h, "Cube", first);
    frames(&mut h, 2);
    menu(&mut h, "Copy Component");
    // On the Ground: a new Wave with the Cube's values.
    assert!(h.state_mut().select("Ground"));
    frames(&mut h, 2);
    let p = in_inspector(&h, "Add Component");
    click(&mut h, p);
    let q = at(&h, "Paste Component As New (Wave (Script))");
    click(&mut h, q);
    frames(&mut h, 2);
    assert_eq!(
        glow(&h, "Ground"),
        Some(ScriptValue::Color(first)),
        "pasted with its values"
    );
    // Later: the Cube's new values onto the Ground's Wave.
    let second = Color::rgb(0.9, 0.1, 0.3);
    assert!(h.state_mut().select("Cube"));
    set_glow(&mut h, "Cube", second);
    frames(&mut h, 2);
    menu(&mut h, "Copy Component");
    assert!(h.state_mut().select("Ground"));
    frames(&mut h, 3);
    menu(&mut h, "Paste Component Values");
    assert_eq!(
        glow(&h, "Ground"),
        Some(ScriptValue::Color(second)),
        "values pasted"
    );
    let ground_scripts = |h: &H| {
        let s = h.state().scene();
        s.find("Ground")
            .and_then(|e| s.get::<Scripts>(e))
            .map_or(0, |s| s.slots.len())
    };
    assert_eq!(ground_scripts(&h), 1, "onto the same script, not another");
    ctrl(&mut h, Key::Z);
    assert_eq!(
        glow(&h, "Ground"),
        Some(ScriptValue::Color(first)),
        "undone"
    );
    let _ = std::fs::remove_dir_all(dir);
}
