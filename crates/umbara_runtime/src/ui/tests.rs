use super::*;
use glam::Vec2;

fn rect(anchor_min: Vec2, anchor_max: Vec2, pivot: Vec2, position: Vec2, size: Vec2) -> UiRect {
    UiRect {
        anchor_min,
        anchor_max,
        pivot,
        position,
        size,
    }
}

const SCREEN: [f32; 2] = [1920.0, 1080.0];

/// A canvas at half the screen's height (everything ×2), and an element on it.
fn canvas() -> (Scene, Entity) {
    let mut scene = Scene::new("t");
    let canvas = scene.spawn("Canvas", None);
    scene.insert(
        canvas,
        Canvas {
            reference_height: 540.0,
            ..Default::default()
        },
    );
    (scene, canvas)
}

fn pointer(p: Pos2, down: bool) -> UiInput {
    UiInput {
        pointer: Some(p),
        down,
        ..Default::default()
    }
}

/// What `interact` says but the pointer's own events (the tests below are about the
/// elements').
fn act(scene: &mut Scene, screen: [f32; 2], input: &UiInput, state: &mut UiState) -> Vec<UiEvent> {
    interact(scene, screen, input, state)
        .into_iter()
        .filter(|e| !matches!(e.kind, UiEventKind::Pointer(..)))
        .collect()
}

/// Pressed and released over `p`.
fn click(scene: &mut Scene, state: &mut UiState, p: Pos2) -> Vec<UiEvent> {
    let mut events = act(scene, SCREEN, &pointer(p, true), state);
    events.extend(act(scene, SCREEN, &pointer(p, false), state));
    events
}

#[test]
fn anchors_pivots_and_stretching() {
    let parent = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0));
    let r = place(&UiRect::default(), parent, 1.0);
    assert_eq!(
        r,
        Rect::from_center_size(pos2(400.0, 300.0), vec2(200.0, 60.0))
    );
    let corner = rect(
        Vec2::X,
        Vec2::X,
        Vec2::X,
        Vec2::new(-10.0, 10.0),
        Vec2::new(100.0, 40.0),
    );
    assert_eq!(
        place(&corner, parent, 1.0),
        Rect::from_min_max(pos2(690.0, 10.0), pos2(790.0, 50.0))
    );
    let bar = rect(
        Vec2::new(0.0, 1.0),
        Vec2::new(1.0, 1.0),
        Vec2::new(0.5, 1.0),
        Vec2::new(0.0, -20.0),
        Vec2::new(-40.0, 50.0),
    );
    assert_eq!(
        place(&bar, parent, 1.0),
        Rect::from_min_max(pos2(20.0, 530.0), pos2(780.0, 580.0))
    );
    assert_eq!(
        place(&UiRect::default(), parent, 2.0).size(),
        vec2(400.0, 120.0)
    );
}

/// A canvas scales with the screen by its height, its width or between them, or by a
/// constant factor; its elements (and what's clicked) follow.
#[test]
fn canvases_scale_by_width_height_or_a_constant() {
    use umbara_scene::components::CanvasScale;
    let size_on = |c: Canvas, screen: [f32; 2]| {
        let mut scene = Scene::new("t");
        let canvas = scene.spawn("Canvas", None);
        scene.insert(canvas, c);
        let e = scene.spawn("Image", Some(canvas));
        scene.insert(e, UiRect::default());
        scene.insert(e, UiImage::default());
        layout(&scene, screen, &UiState::default())[0].rect.size()
    };
    let reference = Canvas {
        reference_width: 1000.0,
        reference_height: 500.0,
        ..Default::default()
    };
    // A screen twice as wide as tall would be 2000 x 1000: this one is wider, 4000 x 1000.
    let wide = [4000.0, 1000.0];
    assert_eq!(
        size_on(reference, wide),
        vec2(400.0, 120.0),
        "by height: x2"
    );
    let by_width = Canvas {
        match_width_or_height: 0.0,
        ..reference
    };
    assert_eq!(size_on(by_width, wide), vec2(800.0, 240.0), "by width: x4");
    let between = Canvas {
        match_width_or_height: 0.5,
        ..reference
    };
    let s = size_on(between, wide);
    assert!(
        (s.x - 200.0 * 8f32.sqrt()).abs() < 0.01,
        "halfway (in log): x2.83, {s:?}"
    );
    let constant = Canvas {
        scale_mode: CanvasScale::ConstantScale,
        scale_factor: 1.5,
        ..reference
    };
    assert_eq!(size_on(constant, wide), vec2(300.0, 90.0));
    assert_eq!(
        size_on(constant, [800.0, 600.0]),
        vec2(300.0, 90.0),
        "any screen"
    );
}

#[test]
fn buttons_click_when_pressed_and_released_over_them() {
    let (mut scene, canvas) = canvas();
    let button = scene.spawn("Button", Some(canvas));
    scene.insert(button, UiRect::default());
    scene.insert(button, UiImage::default());
    scene.insert(button, UiButton::default());
    let mut state = UiState::default();
    let items = layout(&scene, SCREEN, &state);
    assert_eq!(items[0].rect.size(), vec2(400.0, 120.0), "scaled ×2");
    let on = pos2(960.0, 540.0);
    let events = click(&mut scene, &mut state, on);
    assert_eq!(
        events,
        [UiEvent {
            entity: button,
            kind: UiEventKind::Click
        }]
    );
    assert!(state.over_ui, "the game shouldn't take this click");
    // Pressed on it, released off it: no click.
    act(&mut scene, SCREEN, &pointer(on, true), &mut state);
    let off = pos2(10.0, 10.0);
    assert!(act(&mut scene, SCREEN, &pointer(off, false), &mut state).is_empty());
    assert!(!state.over_ui);
}

/// A button clicked and then hidden (a pause menu's Resume) isn't pressed again by Submit (the
/// Space a jump takes); a field hidden while typed into gives the keys back; clicking off
/// every button leaves nothing focused.
#[test]
fn hidden_elements_lose_the_focus() {
    let (mut scene, canvas) = canvas();
    let button = scene.spawn("Resume", Some(canvas));
    scene.insert(button, UiRect::default());
    scene.insert(button, UiImage::default());
    scene.insert(button, UiButton::default());
    let field = scene.spawn("Name", Some(canvas));
    scene.insert(
        field,
        UiRect {
            position: Vec2::new(0.0, -200.0),
            ..Default::default()
        },
    );
    scene.insert(field, UiInputField::default());
    let mut state = UiState::default();
    let on = pos2(960.0, 540.0);
    assert_eq!(click(&mut scene, &mut state, on).len(), 1);
    assert_eq!(state.focused, Some(button));
    let submit = UiInput {
        submit: true,
        ..Default::default()
    };
    scene.set_active(button, false);
    assert!(
        act(&mut scene, SCREEN, &submit, &mut state).is_empty(),
        "hidden, it isn't pressed"
    );
    assert_eq!(state.focused, None);
    // Shown again and clicked, then a click off it: nothing focused.
    scene.set_active(button, true);
    click(&mut scene, &mut state, on);
    click(&mut scene, &mut state, pos2(10.0, 10.0));
    assert_eq!(state.focused, None);
    assert!(act(&mut scene, SCREEN, &submit, &mut state).is_empty());
    // Typing into the field, which is hidden: no longer typed into.
    click(&mut scene, &mut state, pos2(960.0, 140.0));
    assert_eq!(state.editing, Some(field));
    scene.set_active(field, false);
    act(&mut scene, SCREEN, &UiInput::default(), &mut state);
    assert_eq!(state.editing, None);
}

/// An image that only shows (a crosshair) lets the game's clicks through; others take them,
/// and a button's always does.
#[test]
fn images_that_only_show_let_clicks_through() {
    let (mut scene, canvas) = canvas();
    let cross = scene.spawn("Crosshair", Some(canvas));
    scene.insert(cross, UiRect::default());
    scene.insert(
        cross,
        UiImage {
            raycast_target: false,
            ..Default::default()
        },
    );
    let mut state = UiState::default();
    let middle = pos2(960.0, 540.0);
    act(&mut scene, SCREEN, &pointer(middle, false), &mut state);
    assert!(!state.over_ui, "the game takes this click");
    scene.insert(cross, UiImage::default());
    act(&mut scene, SCREEN, &pointer(middle, false), &mut state);
    assert!(state.over_ui);
    scene.insert(
        cross,
        UiImage {
            raycast_target: false,
            ..Default::default()
        },
    );
    scene.insert(cross, UiButton::default());
    act(&mut scene, SCREEN, &pointer(middle, false), &mut state);
    assert!(state.over_ui, "a button takes it whatever its image says");
}

#[test]
fn toggles_sliders_and_input_fields_change_and_say_so() {
    let (mut scene, canvas) = canvas();
    let toggle = scene.spawn("Toggle", Some(canvas));
    scene.insert(
        toggle,
        UiRect {
            position: Vec2::new(0.0, -100.0),
            ..Default::default()
        },
    );
    scene.insert(toggle, UiToggle::default());
    let slider = scene.spawn("Slider", Some(canvas));
    scene.insert(slider, UiRect::default());
    scene.insert(
        slider,
        UiSlider {
            min: 0.0,
            max: 10.0,
            whole_numbers: true,
            ..Default::default()
        },
    );
    let field = scene.spawn("Name", Some(canvas));
    scene.insert(
        field,
        UiRect {
            position: Vec2::new(0.0, 100.0),
            ..Default::default()
        },
    );
    scene.insert(
        field,
        UiInputField {
            max_length: 3,
            ..Default::default()
        },
    );
    let mut state = UiState::default();
    // The toggle: its centre is 200 px above the screen's (×2).
    let events = click(&mut scene, &mut state, pos2(960.0, 340.0));
    assert_eq!(events[0].kind, UiEventKind::Value(UiValue::Bool(true)));
    assert!(scene.get::<UiToggle>(toggle).is_some_and(|t| t.is_on));
    // The slider (400 px wide, from x 760): a quarter of the way is 2.5, so 3.
    let events = click(&mut scene, &mut state, pos2(860.0, 540.0));
    assert_eq!(events[0].kind, UiEventKind::Value(UiValue::Number(3.0)));
    assert_eq!(scene.get::<UiSlider>(slider).map(|s| s.value), Some(3.0));
    // Focused, the arrows move it.
    let right = UiInput {
        navigate: Some((1, 0)),
        ..Default::default()
    };
    act(&mut scene, SCREEN, &right, &mut state);
    assert_eq!(scene.get::<UiSlider>(slider).map(|s| s.value), Some(4.0));
    // The field: clicked, typed into (three characters at most), submitted.
    click(&mut scene, &mut state, pos2(960.0, 740.0));
    assert_eq!(state.editing, Some(field));
    let typing = UiInput {
        text: "Ivy!".into(),
        ..Default::default()
    };
    let events = act(&mut scene, SCREEN, &typing, &mut state);
    assert_eq!(
        events[0].kind,
        UiEventKind::Value(UiValue::Text("Ivy".into()))
    );
    let fix = UiInput {
        backspace: 1,
        text: "a".into(),
        submit: true,
        ..Default::default()
    };
    let events = act(&mut scene, SCREEN, &fix, &mut state);
    assert_eq!(events[1].kind, UiEventKind::Submit("Iva".into()));
    assert_eq!(state.editing, None);
    // Space types a space, and goes on typing: only Enter (or a gamepad's south) submits.
    if let Some(mut f) = scene.get::<UiInputField>(field) {
        f.max_length = 0;
        scene.insert(field, f);
    }
    click(&mut scene, &mut state, pos2(960.0, 740.0));
    let mut keys = umbara_script::Input::default();
    keys.pressed.insert("space".into());
    keys.text = " ".into();
    let events = act(&mut scene, SCREEN, &ui_input(&keys, None), &mut state);
    assert_eq!(
        events,
        [UiEvent {
            entity: field,
            kind: UiEventKind::Value(UiValue::Text("Iva ".into()))
        }]
    );
    assert_eq!(state.editing, Some(field));
    let mut keys = umbara_script::Input::default();
    keys.pressed.insert("enter".into());
    let events = act(&mut scene, SCREEN, &ui_input(&keys, None), &mut state);
    assert_eq!(events[0].kind, UiEventKind::Submit("Iva ".into()));
    assert_eq!(state.editing, None);
}

/// A panel over buttons (an image that takes the pointer: a pause menu's backdrop) keeps
/// them from being clicked or lit through it; a button's own icon clicks the button.
#[test]
fn panels_on_top_keep_the_buttons_under_them_from_clicks() {
    let (mut scene, canvas) = canvas();
    let button = scene.spawn("Button", Some(canvas));
    scene.insert(button, UiRect::default());
    scene.insert(button, UiImage::default());
    scene.insert(button, UiButton::default());
    let icon = scene.spawn("Icon", Some(button));
    scene.insert(
        icon,
        UiRect {
            size: Vec2::new(20.0, 20.0),
            ..Default::default()
        },
    );
    scene.insert(icon, UiImage::default());
    let mut state = UiState::default();
    let on = pos2(960.0, 540.0);
    assert_eq!(
        click(&mut scene, &mut state, on).len(),
        1,
        "the icon clicks"
    );
    let panel = scene.spawn("Panel", Some(canvas));
    scene.insert(
        panel,
        UiRect {
            anchor_min: Vec2::ZERO,
            anchor_max: Vec2::ONE,
            size: Vec2::ZERO,
            ..Default::default()
        },
    );
    scene.insert(panel, UiImage::default());
    assert!(click(&mut scene, &mut state, on).is_empty(), "covered");
    assert_eq!(state.hovered, None);
    assert!(state.over_ui);
    // A panel that only shows lets it through.
    scene.insert(
        panel,
        UiImage {
            raycast_target: false,
            ..Default::default()
        },
    );
    assert_eq!(click(&mut scene, &mut state, on).len(), 1);
}

#[test]
fn layouts_stack_children_and_scrolls_cut_and_move_them() {
    let (mut scene, canvas) = canvas();
    let list = scene.spawn("List", Some(canvas));
    scene.insert(
        list,
        UiRect {
            size: Vec2::new(200.0, 100.0),
            ..Default::default()
        },
    );
    scene.insert(
        list,
        UiLayout {
            spacing: 10.0,
            padding: 0.0,
            ..Default::default()
        },
    );
    scene.insert(list, UiScroll::default());
    let mut rows = Vec::new();
    for i in 0..4 {
        let r = scene.spawn(&format!("Row{i}"), Some(list));
        scene.insert(
            r,
            UiRect {
                size: Vec2::new(50.0, 40.0),
                ..Default::default()
            },
        );
        scene.insert(r, UiButton::default());
        scene.insert(r, UiImage::default());
        rows.push(r);
    }
    let mut state = UiState::default();
    let items = layout(&scene, SCREEN, &state);
    // The list is 400 × 200 px at the centre: rows of 80 px, 20 px apart, its full width.
    let list_rect = Rect::from_center_size(pos2(960.0, 540.0), vec2(400.0, 200.0));
    let row =
        |items: &[UiItem], i: usize| items.iter().find(|x| x.entity == rows[i]).map(|x| x.rect);
    assert_eq!(
        row(&items, 1),
        Some(Rect::from_min_size(pos2(760.0, 540.0), vec2(400.0, 80.0)))
    );
    assert!(
        items
            .iter()
            .all(|i| i.entity == list || i.clip == list_rect)
    );
    // Row 3 is below the list: cut off, not clickable there.
    let below = pos2(960.0, 740.0);
    assert!(click(&mut scene, &mut state, below).is_empty());
    // Scrolled down (to its end: 4 rows of 40 and 3 gaps of 10, in a 100 px list).
    let wheel = UiInput {
        pointer: Some(pos2(960.0, 540.0)),
        wheel: -10.0,
        ..Default::default()
    };
    act(&mut scene, SCREEN, &wheel, &mut state);
    assert_eq!(scene.get::<UiScroll>(list).map(|s| s.offset.y), Some(90.0));
    let items = layout(&scene, SCREEN, &state);
    assert_eq!(row(&items, 3).map(|r| r.bottom()), Some(list_rect.bottom()));
}

#[test]
fn the_keyboard_moves_the_focus_and_submits() {
    let (mut scene, canvas) = canvas();
    let mut buttons = Vec::new();
    for (i, x) in [-150.0, 150.0].into_iter().enumerate() {
        let b = scene.spawn(&format!("B{i}"), Some(canvas));
        scene.insert(
            b,
            UiRect {
                position: Vec2::new(x, 0.0),
                ..Default::default()
            },
        );
        scene.insert(b, UiButton::default());
        buttons.push(b);
    }
    let mut state = UiState::default();
    let step = |dx: i8| UiInput {
        navigate: Some((dx, 0)),
        ..Default::default()
    };
    act(&mut scene, SCREEN, &step(1), &mut state);
    assert_eq!(state.focused, Some(buttons[0]), "the first one");
    act(&mut scene, SCREEN, &step(1), &mut state);
    assert_eq!(state.focused, Some(buttons[1]));
    act(&mut scene, SCREEN, &step(1), &mut state);
    assert_eq!(state.focused, Some(buttons[1]), "nothing further right");
    assert!(
        layout(&scene, SCREEN, &state)
            .iter()
            .any(|i| i.kind == UiKind::Focus)
    );
    let submit = UiInput {
        submit: true,
        ..Default::default()
    };
    let events = act(&mut scene, SCREEN, &submit, &mut state);
    assert_eq!(events[0].entity, buttons[1]);
    assert_eq!(events[0].kind, UiEventKind::Click);
}

/// A source with one font, "f" (the engine's own file, as if it were the project's).
struct FontSource;

impl umbara_assets::AssetSource for FontSource {
    fn load_model(&self, g: &str) -> Result<umbara_assets::ModelData, String> {
        Err(g.to_owned())
    }
    fn load_image(&self, g: &str) -> Result<umbara_assets::ImageData, String> {
        Err(g.to_owned())
    }
    fn load_material(&self, g: &str) -> Result<umbara_assets::MaterialData, String> {
        Err(g.to_owned())
    }
    fn texture_import(&self, _: &str) -> umbara_assets::TextureImport {
        Default::default()
    }
    fn load_render_texture(&self, g: &str) -> Result<umbara_assets::RenderTextureData, String> {
        Err(g.to_owned())
    }
    fn load_probe(&self, g: &str) -> Result<Vec<u8>, String> {
        Err(g.to_owned())
    }
    fn load_text(&self, g: &str) -> Result<String, String> {
        Err(g.to_owned())
    }
    fn load_font(&self, g: &str) -> Result<Vec<u8>, String> {
        match g {
            "f" => Ok(INTER.to_vec()),
            // A family whose regular face is "f".
            "family" => Ok(umbara_scene::text::FontFamily {
                regular: umbara_scene::components::FontRef::new("f"),
                ..Default::default()
            }
            .to_ron()
            .into_bytes()),
            // A family with no face, and a file that isn't a font.
            "empty-family" => Ok(umbara_scene::text::FontFamily::default()
                .to_ron()
                .into_bytes()),
            "broken" => Ok(b"not a font at all".to_vec()),
            _ => Err(g.to_owned()),
        }
    }
}

/// A source whose font "f" is Inter, or another font once `changed`.
struct ChangingFont {
    changed: std::cell::Cell<bool>,
}

impl umbara_assets::AssetSource for ChangingFont {
    fn load_model(&self, g: &str) -> Result<umbara_assets::ModelData, String> {
        Err(g.to_owned())
    }
    fn load_image(&self, g: &str) -> Result<umbara_assets::ImageData, String> {
        Err(g.to_owned())
    }
    fn load_material(&self, g: &str) -> Result<umbara_assets::MaterialData, String> {
        Err(g.to_owned())
    }
    fn texture_import(&self, _: &str) -> umbara_assets::TextureImport {
        Default::default()
    }
    fn load_render_texture(&self, g: &str) -> Result<umbara_assets::RenderTextureData, String> {
        Err(g.to_owned())
    }
    fn load_probe(&self, g: &str) -> Result<Vec<u8>, String> {
        Err(g.to_owned())
    }
    fn load_text(&self, g: &str) -> Result<String, String> {
        Err(g.to_owned())
    }
    fn load_font(&self, g: &str) -> Result<Vec<u8>, String> {
        if g != "f" {
            return Err(g.to_owned());
        }
        if !self.changed.get() {
            return Ok(INTER.to_vec());
        }
        let defaults = egui::FontDefinitions::default();
        let Some(other) = defaults.font_data.get("Ubuntu-Light") else {
            unreachable!("egui's fonts");
        };
        Ok(other.font.to_vec())
    }
}

/// A font is parsed once as it's loaded, and its texts laid out once; changed, it's parsed
/// again and its texts are laid out again in it.
#[test]
fn a_changed_font_is_parsed_and_laid_out_again() {
    use crate::text::{Fonts, LaidTexts, TextSettings};
    let src = ChangingFont {
        changed: std::cell::Cell::new(false),
    };
    let mut cache = umbara_assets::AssetCache::default();
    let mut fonts = Fonts::new();
    let mut kept = LaidTexts::default();
    let (Some(family), Some(again)) = (
        fonts.family(&src, &mut cache, "f"),
        fonts.family(&src, &mut cache, "f"),
    ) else {
        unreachable!("the font loads");
    };
    assert_eq!(family, again, "loaded once");
    let set = |family| TextSettings {
        text: "Wide text",
        size: 20.0,
        family,
        ..Default::default()
    };
    let first = kept.layout(&set(family.clone()), None, &[], &fonts);
    let _ = kept.layout(&set(family.clone()), None, &[], &fonts);
    assert_eq!(kept.made, 1);
    src.changed.set(true);
    cache.invalidate(&["f".to_owned()]);
    let Some(changed) = fonts.family(&src, &mut cache, "f") else {
        unreachable!("the font loads");
    };
    assert_ne!(changed.regular, family.regular, "parsed again");
    let now = kept.layout(&set(changed), None, &[], &fonts);
    assert_eq!(kept.made, 2);
    assert_ne!(now.size, first.size, "laid out in the other font");
}

#[test]
fn text_takes_its_font_from_the_next_frame() {
    let ctx = egui::Context::default();
    let mut textures = UiTextures::default();
    let mut cache = umbara_assets::AssetCache::default();
    let mut families = Vec::new();
    for _ in 0..3 {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            families.push(textures.font(ui.ctx(), &FontSource, &mut cache, "f"));
            // No font, or one that isn't there: the engine's.
            assert_eq!(
                textures.font(ui.ctx(), &FontSource, &mut cache, ""),
                egui::FontFamily::Proportional
            );
            assert_eq!(
                textures.font(ui.ctx(), &FontSource, &mut cache, "missing"),
                egui::FontFamily::Proportional
            );
        });
        out.textures_delta.clear();
    }
    assert_eq!(families[0], egui::FontFamily::Proportional, "not yet");
    assert!(matches!(&families[1], egui::FontFamily::Name(n) if n.starts_with("ui-font:f:")));
    assert_eq!(families[1], families[2], "added once");
    // Text in it lays out.
    let galley = ctx.fonts_mut(|f| {
        f.layout_no_wrap(
            "Hola".into(),
            egui::FontId::new(20.0, families[2].clone()),
            Color32::WHITE,
        )
    });
    assert!(galley.size().x > 20.0);
}

/// A group fades what's under it and can turn off its use and its taking the pointer.
#[test]
fn groups_fade_and_turn_off_what_is_under_them() {
    let (mut scene, canvas) = canvas();
    let panel = scene.spawn("Panel", Some(canvas));
    scene.insert(panel, UiRect::default());
    let button = scene.spawn("Button", Some(panel));
    scene.insert(button, UiRect::default());
    scene.insert(button, UiImage::default());
    scene.insert(button, UiButton::default());
    scene.insert(
        panel,
        UiGroup {
            alpha: 0.5,
            interactable: false,
            ..Default::default()
        },
    );
    let mut state = UiState::default();
    let on = pos2(960.0, 540.0);
    let items = layout(&scene, SCREEN, &state);
    let alpha = items.iter().find_map(|i| match &i.kind {
        UiKind::Image { color, .. } => Some(color.a()),
        _ => None,
    });
    assert!(alpha.is_some_and(|a| (120..=135).contains(&a)), "{alpha:?}");
    // Its effects fade with it: their colours, and the blurred picture behind.
    scene.insert(
        button,
        umbara_scene::components::UiEffects {
            enabled: true,
            glow: true,
            shadow: true,
            background_blur: umbara_scene::components::BackgroundBlur::Blur,
            ..Default::default()
        },
    );
    let fx_of = |scene: &Scene| {
        let items = layout(scene, SCREEN, &UiState::default());
        let fx = items.iter().find_map(|i| match &i.kind {
            UiKind::Image { fx: Some(fx), .. } => Some(**fx),
            _ => None,
        });
        let Some(fx) = fx else {
            unreachable!("the button's effects")
        };
        let (Some(glow), Some(shadow), Some(behind)) = (fx.glow, fx.shadow, fx.backdrop) else {
            unreachable!("{fx:?}")
        };
        (glow.0[3], shadow.0[3], behind.opacity)
    };
    let (glow, shadow, behind) = fx_of(&scene);
    assert_eq!(behind, 0.5);
    let solid = umbara_scene::components::UiEffects::default();
    assert!((glow - solid.glow_color.a * 0.5).abs() < 1e-6, "{glow}");
    assert!(
        (shadow - solid.shadow_color.a * 0.5).abs() < 1e-6,
        "{shadow}"
    );
    scene.insert(
        panel,
        UiGroup {
            alpha: 0.0,
            interactable: false,
            ..Default::default()
        },
    );
    assert_eq!(fx_of(&scene), (0.0, 0.0, 0.0), "none of them at 0");
    scene.insert(
        panel,
        UiGroup {
            alpha: 0.5,
            interactable: false,
            ..Default::default()
        },
    );
    assert!(click(&mut scene, &mut state, on).is_empty(), "not usable");
    assert!(state.over_ui, "it still takes the pointer");
    scene.insert(
        panel,
        UiGroup {
            blocks_pointer: false,
            ..Default::default()
        },
    );
    click(&mut scene, &mut state, on);
    assert!(!state.over_ui, "clicks go through to the game");
    scene.insert(panel, UiGroup::default());
    assert_eq!(click(&mut scene, &mut state, on).len(), 1);
}

/// The pointer's events: entering, pressing, dragging (by reference pixels) and clicking.
#[test]
fn elements_hear_the_pointer_enter_press_drag_and_click() {
    let (mut scene, canvas) = canvas();
    let card = scene.spawn("Card", Some(canvas));
    scene.insert(card, UiRect::default());
    scene.insert(
        card,
        UiImage {
            raycast_target: true,
            ..Default::default()
        },
    );
    let mut state = UiState::default();
    let kinds = |events: Vec<UiEvent>| -> Vec<(PointerEvent, egui::Vec2)> {
        events
            .into_iter()
            .filter_map(|e| match e.kind {
                UiEventKind::Pointer(k, d) if e.entity == card => Some((k, d.delta)),
                _ => None,
            })
            .collect()
    };
    let at = |x: f32, down: bool| pointer(pos2(x, 540.0), down);
    let zero = egui::Vec2::ZERO;
    let mut go = |x: f32, down: bool| kinds(interact(&mut scene, SCREEN, &at(x, down), &mut state));
    assert_eq!(go(960.0, false), [(PointerEvent::Enter, zero)]);
    assert_eq!(go(960.0, true), [(PointerEvent::Down, zero)]);
    // 20 px on the screen is 10 reference pixels (the canvas is twice its size).
    assert_eq!(
        go(980.0, true),
        [(PointerEvent::BeginDrag, egui::vec2(10.0, 0.0))]
    );
    assert_eq!(
        go(1000.0, true),
        [(PointerEvent::Drag, egui::vec2(10.0, 0.0))]
    );
    assert_eq!(
        go(1000.0, false),
        [(PointerEvent::Up, zero), (PointerEvent::EndDrag, zero)]
    );
    go(960.0, true);
    assert_eq!(
        go(960.0, false),
        [(PointerEvent::Up, zero), (PointerEvent::Click, zero)],
        "no drag: a click"
    );
    assert_eq!(go(10.0, false), [(PointerEvent::Exit, zero)]);
}

/// A dropdown opens its list when clicked; an option clicked (or chosen with the keys) is its
/// value, from 1.
#[test]
fn dropdowns_open_and_choose_an_option() {
    let (mut scene, canvas) = canvas();
    let dd = scene.spawn("Quality", Some(canvas));
    scene.insert(dd, UiRect::default());
    scene.insert(dd, UiDropdown::default());
    let mut state = UiState::default();
    let on = pos2(960.0, 540.0);
    assert!(click(&mut scene, &mut state, on).is_empty());
    assert_eq!(state.open_dropdown, Some(dd));
    let items = layout(&scene, SCREEN, &state);
    let options: Vec<Rect> = items
        .iter()
        .filter(|i| matches!(i.kind, UiKind::DropdownOption { .. }))
        .map(|i| i.rect)
        .collect();
    assert_eq!(options.len(), 3);
    // The third option, under the dropdown.
    let events = click(&mut scene, &mut state, options[2].center());
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, UiEventKind::Value(UiValue::Number(3.0)));
    assert_eq!(scene.get::<UiDropdown>(dd).map(|d| d.value), Some(3));
    assert_eq!(state.open_dropdown, None);
    // With the keys: open, up one, choose.
    click(&mut scene, &mut state, on);
    let up = UiInput {
        navigate: Some((0, -1)),
        ..Default::default()
    };
    act(&mut scene, SCREEN, &up, &mut state);
    let submit = UiInput {
        submit: true,
        ..Default::default()
    };
    let events = act(&mut scene, SCREEN, &submit, &mut state);
    assert_eq!(events[0].kind, UiEventKind::Value(UiValue::Number(2.0)));
    // A press elsewhere closes it.
    click(&mut scene, &mut state, on);
    click(&mut scene, &mut state, pos2(10.0, 10.0));
    assert_eq!(state.open_dropdown, None);
}

/// A world canvas shows where its entity is, smaller farther away.
#[test]
fn world_canvases_show_at_their_entity() {
    use umbara_scene::components::{Camera, CanvasMode, Transform};
    let mut scene = Scene::new("t");
    let cam = scene.spawn("Camera", None);
    scene.insert(cam, Camera::default());
    let near = scene.spawn("Near", None);
    let far = scene.spawn("Far", None);
    for (e, z) in [(near, -5.0), (far, -10.0)] {
        scene.set_transform(e, Transform::from_position(glam::Vec3::new(0.0, 0.0, z)));
        scene.insert(
            e,
            Canvas {
                render_mode: CanvasMode::World,
                reference_width: 200.0,
                reference_height: 50.0,
                ..Default::default()
            },
        );
        let bar = scene.spawn("Bar", Some(e));
        scene.insert(
            bar,
            UiRect {
                anchor_min: Vec2::ZERO,
                anchor_max: Vec2::ONE,
                size: Vec2::ZERO,
                ..Default::default()
            },
        );
        scene.insert(bar, UiImage::default());
    }
    let items = layout(&scene, SCREEN, &UiState::default());
    assert_eq!(items.len(), 2);
    // The far one first (under the near one), half as big; both in the middle.
    assert!(
        (items[0].rect.width() * 2.0 - items[1].rect.width()).abs() < 1.0,
        "{items:?}"
    );
    assert!((items[1].rect.center() - pos2(960.0, 540.0)).length() < 1.0);
    assert!(items[1].scale > items[0].scale);
}

/// Interface images are sampled as their import says: point filtering keeps pixel art sharp.
#[test]
fn interface_images_keep_their_filtering() {
    use umbara_assets::{TextureFilter, TextureImport};
    let with = |filter| {
        super::texture_options(&TextureImport {
            filter,
            ..Default::default()
        })
    };
    assert_eq!(with(TextureFilter::Point), egui::TextureOptions::NEAREST);
    assert_eq!(with(TextureFilter::Bilinear), egui::TextureOptions::LINEAR);
    assert_eq!(
        with(TextureFilter::Trilinear).mipmap_mode,
        Some(egui::TextureFilter::Linear)
    );
}

/// The rectangle a piece covers on screen, and the part of the texture it shows.
fn bounds(piece: &[(Pos2, Pos2)]) -> (egui::Rect, egui::Rect) {
    let mut r = egui::Rect::NOTHING;
    let mut t = egui::Rect::NOTHING;
    for &(p, uv) in piece {
        r.extend_with(p);
        t.extend_with(uv);
    }
    (r, t)
}

fn close(a: egui::Rect, b: egui::Rect) -> bool {
    (a.min - b.min).length() < 1e-3 && (a.max - b.max).length() < 1e-3
}

/// Sliced images keep their borders as they are and stretch the middle; without its middle,
/// only the frame.
#[test]
fn sliced_images_keep_their_borders() {
    let rect = egui::Rect::from_min_size(pos2(10.0, 20.0), egui::vec2(100.0, 60.0));
    let uv = egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    let mut look = ImageLook {
        kind: UiImageType::Sliced,
        border: [8.0; 4],
        ..Default::default()
    };
    let pieces = image_pieces(rect, uv, Some(egui::vec2(32.0, 32.0)), &look, 1.0);
    assert_eq!(pieces.len(), 9);
    let (r, t) = bounds(&pieces[0]);
    assert!(
        close(r, egui::Rect::from_min_size(rect.min, egui::vec2(8.0, 8.0))),
        "{r:?}"
    );
    assert!(
        close(
            t,
            egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(0.25, 0.25))
        ),
        "{t:?}"
    );
    let (r, t) = bounds(&pieces[4]);
    assert!(
        close(
            r,
            egui::Rect::from_min_max(pos2(18.0, 28.0), pos2(102.0, 72.0))
        ),
        "{r:?}"
    );
    assert!(close(
        t,
        egui::Rect::from_min_max(pos2(0.25, 0.25), pos2(0.75, 0.75))
    ));
    // Twice as big a pixel: twice the borders.
    look.pixel_scale = 2.0;
    let pieces = image_pieces(rect, uv, Some(egui::vec2(32.0, 32.0)), &look, 1.0);
    assert!((bounds(&pieces[0]).0.width() - 16.0).abs() < 1e-3);
    look.fill_center = false;
    let pieces = image_pieces(rect, uv, Some(egui::vec2(32.0, 32.0)), &look, 1.0);
    assert_eq!(pieces.len(), 8, "the frame alone");
}

/// Tiled images repeat at their size, the last tiles cut along with their texture.
#[test]
fn tiled_images_repeat_at_their_size() {
    let rect = egui::Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(80.0, 40.0));
    let uv = egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    let look = ImageLook {
        kind: UiImageType::Tiled,
        ..Default::default()
    };
    let pieces = image_pieces(rect, uv, Some(egui::vec2(32.0, 32.0)), &look, 1.0);
    assert_eq!(pieces.len(), 3 * 2);
    let (r, t) = bounds(&pieces[2]);
    assert!(
        close(
            r,
            egui::Rect::from_min_max(pos2(64.0, 0.0), pos2(80.0, 32.0))
        ),
        "{r:?}"
    );
    assert!(
        close(t, egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(0.5, 1.0))),
        "{t:?}"
    );
}

/// A rounded plain-colour bar's fill is cut as its rectangle is: round at its origin, square
/// at its moving edge until it nears the far end.
#[test]
fn rounded_bars_keep_their_corners() {
    let rect = egui::Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(34.0, 220.0));
    let bar = |amount| ImageLook {
        kind: UiImageType::Filled,
        fill_method: UiFillMethod::Vertical,
        fill_origin: UiFillOrigin::Bottom,
        fill_amount: amount,
        ..Default::default()
    };
    // Half full: rounded at the bottom only.
    let Some((part, c)) = rounded_bar(rect, &bar(0.5), 6.0) else {
        unreachable!("a vertical bar")
    };
    assert!(
        close(
            part,
            egui::Rect::from_min_max(pos2(0.0, 110.0), pos2(34.0, 220.0))
        ),
        "{part:?}"
    );
    assert_eq!((c.nw, c.ne, c.sw, c.se), (0, 0, 6, 6));
    // Full: all four, as the image's own.
    let Some((_, c)) = rounded_bar(rect, &bar(1.0), 6.0) else {
        unreachable!("a vertical bar")
    };
    assert_eq!((c.nw, c.ne, c.sw, c.se), (6, 6, 6, 6));
    // Nearly full: the top rounding in; barely filled: no deeper than the fill.
    let Some((_, c)) = rounded_bar(rect, &bar(1.0 - 3.0 / 220.0), 6.0) else {
        unreachable!("a vertical bar")
    };
    assert_eq!((c.nw, c.sw), (3, 6));
    let Some((_, c)) = rounded_bar(rect, &bar(2.0 / 220.0), 6.0) else {
        unreachable!("a vertical bar")
    };
    assert_eq!(c.sw, 2);
    // From the left: the left corners round.
    let left = ImageLook {
        fill_method: UiFillMethod::Horizontal,
        fill_origin: UiFillOrigin::Left,
        ..bar(0.5)
    };
    let Some((_, c)) = rounded_bar(rect, &left, 6.0) else {
        unreachable!("a horizontal bar")
    };
    assert_eq!((c.nw, c.sw, c.ne, c.se), (6, 6, 0, 0));
    // Radial: not a bar.
    let radial = ImageLook {
        fill_method: UiFillMethod::Radial,
        ..bar(0.5)
    };
    assert!(rounded_bar(rect, &radial, 6.0).is_none());
}

/// Filled images show as much as their amount: a bar from its origin, or a radial sweep.
#[test]
fn filled_images_show_their_amount() {
    let rect = egui::Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(100.0, 50.0));
    let uv = egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    let bar = |origin, method, amount| ImageLook {
        kind: UiImageType::Filled,
        fill_method: method,
        fill_origin: origin,
        fill_amount: amount,
        ..Default::default()
    };
    let one = |look: ImageLook| {
        let pieces = image_pieces(rect, uv, None, &look, 1.0);
        assert_eq!(pieces.len(), 1);
        bounds(&pieces[0])
    };
    let (r, t) = one(bar(UiFillOrigin::Left, UiFillMethod::Horizontal, 0.25));
    assert!(
        close(
            r,
            egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(25.0, 50.0))
        ),
        "{r:?}"
    );
    assert!(close(
        t,
        egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(0.25, 1.0))
    ));
    let (r, _) = one(bar(UiFillOrigin::Right, UiFillMethod::Horizontal, 0.5));
    assert!(
        close(
            r,
            egui::Rect::from_min_max(pos2(50.0, 0.0), pos2(100.0, 50.0))
        ),
        "{r:?}"
    );
    let (r, t) = one(bar(UiFillOrigin::Bottom, UiFillMethod::Vertical, 0.2));
    assert!(
        close(
            r,
            egui::Rect::from_min_max(pos2(0.0, 40.0), pos2(100.0, 50.0))
        ),
        "{r:?}"
    );
    assert!(close(
        t,
        egui::Rect::from_min_max(pos2(0.0, 0.8), pos2(1.0, 1.0))
    ));
    // A quarter, clockwise from the top: from the top's middle round the corner to the right's.
    let pieces = image_pieces(
        rect,
        uv,
        None,
        &bar(UiFillOrigin::Top, UiFillMethod::Radial, 0.25),
        1.0,
    );
    let fan: Vec<Pos2> = pieces[0].iter().map(|p| p.0).collect();
    assert_eq!(fan.len(), 4, "{fan:?}");
    assert!((fan[0] - pos2(50.0, 25.0)).length() < 1e-3, "the centre");
    assert!(
        (fan[1] - pos2(50.0, 0.0)).length() < 1e-3,
        "the top {fan:?}"
    );
    assert!(
        (fan[2] - pos2(100.0, 0.0)).length() < 1e-3,
        "the corner {fan:?}"
    );
    assert!(
        (fan[3] - pos2(100.0, 25.0)).length() < 1e-3,
        "the right {fan:?}"
    );
    let mut empty = bar(UiFillOrigin::Left, UiFillMethod::Radial, 0.0);
    assert!(image_pieces(rect, uv, None, &empty, 1.0).is_empty());
    // All of it, anticlockwise: round the whole edge (its four corners).
    empty.fill_amount = 1.0;
    empty.clockwise = false;
    assert_eq!(
        image_pieces(rect, uv, None, &empty, 1.0)[0].len(),
        1 + 2 + 4
    );
}

/// Simple images may keep their texture's proportions, centred.
#[test]
fn images_may_keep_their_proportions() {
    let rect = egui::Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(100.0, 100.0));
    let uv = egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    let mut look = ImageLook::default();
    let size = Some(egui::vec2(64.0, 32.0));
    assert!(close(
        bounds(&image_pieces(rect, uv, size, &look, 1.0)[0]).0,
        rect
    ));
    look.preserve_aspect = true;
    let (r, _) = bounds(&image_pieces(rect, uv, size, &look, 1.0)[0]);
    assert!(
        close(
            r,
            egui::Rect::from_min_max(pos2(0.0, 25.0), pos2(100.0, 75.0))
        ),
        "{r:?}"
    );
}

/// An SVG image in the interface is drawn at the size it takes on screen (rounded up to
/// fours), so it's sharp at any; a drawing is kept while its size stays.
#[test]
fn svg_images_are_drawn_at_their_size_on_screen() {
    const ICON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="20"><rect width="10" height="10" fill="#f00"/></svg>"##;
    struct Source;
    impl umbara_assets::AssetSource for Source {
        fn load_model(&self, g: &str) -> Result<umbara_assets::ModelData, String> {
            Err(g.to_owned())
        }
        fn load_image(&self, _: &str) -> Result<umbara_assets::ImageData, String> {
            umbara_assets::svg::decode(ICON.as_bytes())
        }
        fn load_material(&self, g: &str) -> Result<umbara_assets::MaterialData, String> {
            Err(g.to_owned())
        }
        fn texture_import(&self, _: &str) -> umbara_assets::TextureImport {
            umbara_assets::TextureImport::default()
        }
        fn load_render_texture(&self, g: &str) -> Result<umbara_assets::RenderTextureData, String> {
            Err(g.to_owned())
        }
        fn load_probe(&self, g: &str) -> Result<Vec<u8>, String> {
            Err(g.to_owned())
        }
        fn load_text(&self, g: &str) -> Result<String, String> {
            Err(g.to_owned())
        }
        fn load_vector(&self, _: &str) -> Result<Vec<u8>, String> {
            Ok(ICON.as_bytes().to_vec())
        }
    }
    let ctx = egui::Context::default();
    let mut textures = UiTextures::default();
    let mut cache = umbara_assets::AssetCache::default();
    let mut assets = UiAssetsFrom {
        ctx: &ctx,
        textures: &mut textures,
        src: &Source,
        cache: &mut cache,
    };
    assert_eq!(assets.image_size("icon"), Some(egui::vec2(10.0, 20.0)));
    let small = assets.texture_for("icon", egui::vec2(10.0, 20.0));
    let big = assets.texture_for("icon", egui::vec2(300.0, 600.0));
    assert!(small.is_some() && small != big, "a drawing a size");
    assert_eq!(
        assets.texture_for("icon", egui::vec2(298.5, 597.0)),
        big,
        "the same size (rounded up): the same drawing"
    );
    let size = |id: Option<egui::TextureId>| {
        id.and_then(|id| ctx.tex_manager().read().meta(id).map(|m| m.size))
    };
    assert_eq!(size(big), Some([300, 600]));
    assert_eq!(size(small), Some([12, 20]));
}

/// A gradient's ramp gives its colours back where its keys are, mixed between them; an
/// image's pieces are cut where a linear gradient bends, so its middle key's colour is a
/// corner's (mixing only the two ends would miss it).
#[test]
fn gradients_keep_every_key() {
    use umbara_scene::curves::{Gradient, GradientKey};
    let key = |time, r, g, b| GradientKey {
        time,
        color: umbara_scene::components::Color::rgb(r, g, b),
        opacity: 1.0,
    };
    let g = GradientFx {
        ramp: ramp(&Gradient {
            keys: vec![
                key(0.0, 1.0, 0.0, 0.0),
                key(0.5, 0.0, 1.0, 0.0),
                key(1.0, 0.0, 0.0, 1.0),
            ],
        }),
        kind: 1.0,
        dir: [1.0, 0.0],
    };
    let mid = g.color(0.5);
    assert!(mid[1] > 0.97 && mid[0] < 0.03 && mid[2] < 0.03, "{mid:?}");
    assert!(g.color(0.0)[0] > 0.99 && g.color(1.0)[2] > 0.99);
    let r = Rect::from_min_size(pos2(0.0, 0.0), vec2(100.0, 10.0));
    assert!((g.at(pos2(50.0, 3.0), r) - 0.5).abs() < 1e-6);
    let quad: ImagePieces = vec![vec![
        (pos2(0.0, 0.0), pos2(0.0, 0.0)),
        (pos2(100.0, 0.0), pos2(1.0, 0.0)),
        (pos2(100.0, 10.0), pos2(1.0, 1.0)),
        (pos2(0.0, 10.0), pos2(0.0, 1.0)),
    ]];
    let cut = gradient_pieces(&quad, &g, r);
    assert!(cut.len() >= 2, "cut where it bends");
    let corners: Vec<_> = cut.iter().flatten().collect();
    assert!(
        corners
            .iter()
            .any(|(p, uv)| (p.x - 50.0).abs() < 1.0 && (uv.x - p.x / 100.0).abs() < 1e-5),
        "a corner at the middle key, its texture where it was"
    );
    let area: f32 = cut
        .iter()
        .map(|p| {
            (0..p.len())
                .map(|i| {
                    let (a, b) = (p[i].0, p[(i + 1) % p.len()].0);
                    a.x * b.y - b.x * a.y
                })
                .sum::<f32>()
                .abs()
                * 0.5
        })
        .sum();
    assert!((area - 1000.0).abs() < 0.5, "the pieces cover it: {area}");
    // A radial one: a grid.
    let radial = GradientFx { kind: 2.0, ..g };
    assert!(gradient_pieces(&quad, &radial, r).len() >= 64);
}

/// An element's colour carries its opacity, times its groups'.
#[test]
fn colours_carry_their_opacity() {
    let (mut scene, canvas) = canvas();
    let e = scene.spawn("Image", Some(canvas));
    scene.insert(
        e,
        rect(
            Vec2::splat(0.5),
            Vec2::splat(0.5),
            Vec2::splat(0.5),
            Vec2::ZERO,
            Vec2::splat(10.0),
        ),
    );
    scene.insert(
        e,
        UiImage {
            color: Rgba::new(1.0, 0.0, 0.0, 0.5),
            ..Default::default()
        },
    );
    scene.insert(
        e,
        UiGroup {
            alpha: 0.5,
            ..Default::default()
        },
    );
    let items = layout(&scene, SCREEN, &UiState::default());
    let c = items
        .iter()
        .find_map(|i| match &i.kind {
            UiKind::Image { color, .. } => Some(*color),
            _ => None,
        })
        .map(|c| c.to_srgba_unmultiplied());
    assert_eq!(c, Some([255, 0, 0, 64]));
}

/// A mask cuts what's under it to its shape: its children's clip is its rectangle and their
/// mask its rounded corners; they take the pointer only inside; its own image can be left
/// out; a mask with square corners inside keeps the rounding of the one around it.
#[test]
fn masks_cut_their_children_to_their_shape() {
    let (mut scene, canvas) = canvas();
    let panel = scene.spawn("Panel", Some(canvas));
    scene.insert(
        panel,
        UiRect {
            size: Vec2::new(200.0, 100.0),
            ..Default::default()
        },
    );
    scene.insert(
        panel,
        UiImage {
            corner_radius: 50.0,
            ..Default::default()
        },
    );
    scene.insert(
        panel,
        UiMask {
            show_mask_graphic: false,
            ..Default::default()
        },
    );
    let inner = scene.spawn("Inner", Some(panel));
    scene.insert(inner, UiMask::default());
    let button = scene.spawn("Button", Some(inner));
    scene.insert(
        button,
        UiRect {
            size: Vec2::new(400.0, 200.0),
            ..Default::default()
        },
    );
    scene.insert(button, UiButton::default());
    scene.insert(button, UiImage::default());
    let mut state = UiState::default();
    let items = layout(&scene, SCREEN, &state);
    // The panel: 400 × 200 px at the centre, its corners 100 px round.
    let shape = Rect::from_center_size(pos2(960.0, 540.0), vec2(400.0, 200.0));
    assert!(
        !items
            .iter()
            .any(|i| i.entity == panel && matches!(i.kind, UiKind::Image { .. })),
        "the mask's own image isn't drawn"
    );
    let mine: Vec<&UiItem> = items.iter().filter(|i| i.entity == button).collect();
    assert!(!mine.is_empty());
    for i in &mine {
        assert_eq!(i.clip, shape);
        assert_eq!(
            i.mask,
            Some(MaskShape {
                rect: shape,
                radius: 100.0,
                softness: 0.0
            })
        );
    }
    assert_eq!(
        click(&mut scene, &mut state, pos2(960.0, 540.0)).len(),
        1,
        "clicked in its middle"
    );
    for outside in [pos2(770.0, 450.0), pos2(1150.0, 630.0), pos2(960.0, 300.0)] {
        assert!(
            click(&mut scene, &mut state, outside).is_empty(),
            "past its rounded corner, or its rectangle: {outside:?}"
        );
    }
}

/// A soft mask fades its edge in, and what's cut keeps only what it shows: a mesh over a
/// round mask covers the circle, over a soft one as much as its fading shows.
#[test]
fn masked_meshes_keep_what_the_mask_shows() {
    let square = Rect::from_min_size(pos2(0.0, 0.0), vec2(100.0, 100.0));
    let soft = MaskShape {
        rect: square,
        radius: 0.0,
        softness: 20.0,
    };
    assert_eq!(soft.coverage(pos2(50.0, 50.0), 1.0), 1.0);
    assert!((soft.coverage(pos2(10.5, 50.0), 1.0) - 0.5).abs() < 0.03);
    assert_eq!(soft.coverage(pos2(-1.0, 50.0), 1.0), 0.0);
    for mask in [
        MaskShape {
            rect: square,
            radius: 50.0,
            softness: 0.0,
        },
        soft,
        MaskShape {
            rect: square,
            radius: 30.0,
            softness: 8.0,
        },
    ] {
        let mut mesh = egui::Mesh::default();
        let over = Rect::from_min_size(pos2(-20.0, -15.0), vec2(140.0, 130.0));
        mesh.add_colored_rect(over, Color32::WHITE);
        let out = mask_mesh(&mesh, &mask, &mask.edges(), 1.0);
        assert!(
            out.vertices
                .iter()
                .all(|v| mask.distance(v.pos) <= 0.5 + 1e-3 || v.color.a() == 0),
            "nothing shows past its edge: {mask:?}"
        );
        // How much shows: each triangle's area times its opacity, against the mask's own
        // coverage measured on a fine grid.
        let shown: f32 = out
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| {
                let [a, b, c] = [t[0], t[1], t[2]].map(|i| out.vertices[i as usize]);
                let area = ((b.pos - a.pos).x * (c.pos - a.pos).y
                    - (b.pos - a.pos).y * (c.pos - a.pos).x)
                    .abs()
                    * 0.5;
                let alpha = [a, b, c]
                    .iter()
                    .map(|v| f32::from(v.color.a()))
                    .sum::<f32>()
                    / 765.0;
                area * alpha
            })
            .sum();
        let step = 0.25;
        let mut expected = 0.0;
        let mut y = over.top() + step * 0.5;
        while y < over.bottom() {
            let mut x = over.left() + step * 0.5;
            while x < over.right() {
                expected += mask.coverage(pos2(x, y), 1.0) * step * step;
                x += step;
            }
            y += step;
        }
        assert!(
            (shown - expected).abs() / expected < 0.02,
            "{mask:?}: {shown} shown, {expected} expected"
        );
    }
}

/// A font family draws with its regular face; a family without one, or a file that isn't a
/// font, draws with the engine's (egui would stop the program on bytes it can't read).
#[test]
fn families_draw_with_their_regular_face_and_broken_fonts_are_left_out() {
    let ctx = egui::Context::default();
    let mut textures = UiTextures::default();
    let mut cache = umbara_assets::AssetCache::default();
    let mut last = Vec::new();
    for _ in 0..3 {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            last = ["family", "empty-family", "broken"]
                .map(|g| textures.font(ui.ctx(), &FontSource, &mut cache, g))
                .to_vec();
        });
        out.textures_delta.clear();
    }
    assert!(matches!(&last[0], egui::FontFamily::Name(n) if n.starts_with("ui-font:family:")));
    assert_eq!(last[1], egui::FontFamily::Proportional);
    assert_eq!(last[2], egui::FontFamily::Proportional);
}

/// Reacting to the interface as it was laid out and drawn (the last frame's items) is
/// reacting to it laid out again: the same events, the same state after.
#[test]
fn reacting_to_the_drawn_interface_is_reacting_to_it_laid_out() {
    let make = || {
        let (mut scene, canvas) = canvas();
        let button = scene.spawn("Button", Some(canvas));
        scene.insert(button, UiRect::default());
        scene.insert(button, UiImage::default());
        scene.insert(button, UiButton::default());
        let slider = scene.spawn("Slider", Some(canvas));
        scene.insert(
            slider,
            UiRect {
                position: Vec2::new(0.0, 100.0),
                ..Default::default()
            },
        );
        scene.insert(slider, UiSlider::default());
        scene
    };
    let (mut fresh, mut drawn) = (make(), make());
    let (mut fresh_state, mut drawn_state) = (UiState::default(), UiState::default());
    let steps = [
        pointer(pos2(960.0, 540.0), false),
        pointer(pos2(960.0, 540.0), true),
        pointer(pos2(960.0, 540.0), false),
        pointer(pos2(900.0, 740.0), true),
        pointer(pos2(1000.0, 740.0), true),
        pointer(pos2(1000.0, 740.0), false),
    ];
    let mut all = Vec::new();
    for input in &steps {
        let a = interact(&mut fresh, SCREEN, input, &mut fresh_state);
        let items = layout(&drawn, SCREEN, &drawn_state);
        let b = interact_laid(&mut drawn, SCREEN, input, &mut drawn_state, &items);
        assert_eq!(a, b);
        assert_eq!(fresh_state, drawn_state);
        all.extend(a);
    }
    assert!(all.iter().any(|e| e.kind == UiEventKind::Click), "{all:?}");
    assert!(
        all.iter().any(|e| matches!(e.kind, UiEventKind::Value(_))),
        "{all:?}"
    );
}

/// What laying out an interface of 60 buttons (an image and a label each) costs (a timing,
/// run by hand in release: `cargo test --release -p umbara_runtime ui_layout_cost --
/// --ignored --nocapture`).
#[test]
#[ignore = "a timing, run by hand"]
fn ui_layout_cost() {
    let (mut scene, canvas) = canvas();
    for i in 0..60 {
        let b = scene.spawn(&format!("Button {i}"), Some(canvas));
        scene.insert(b, UiRect::default());
        scene.insert(b, UiImage::default());
        scene.insert(b, UiButton::default());
        let label = scene.spawn("Label", Some(b));
        scene.insert(label, UiRect::default());
        scene.insert(
            label,
            UiText {
                text: format!("Option number {i}, chosen by pressing it"),
                ..Default::default()
            },
        );
    }
    let state = UiState::default();
    let n = 2_000;
    let each = (0..5)
        .map(|_| {
            let start = std::time::Instant::now();
            for _ in 0..n {
                std::hint::black_box(layout(&scene, SCREEN, &state));
            }
            start.elapsed() / n
        })
        .min()
        .unwrap_or_default();
    println!("the interface laid out: {each:?}");
}
