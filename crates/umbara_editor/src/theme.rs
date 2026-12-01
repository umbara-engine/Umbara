//! Design tokens: flat grey panels, a darker tab strip, a purple accent (the icon's), Inter for
//! the UI and JetBrains Mono for code.
//!
//! Widgets read [`Tokens::get`] instead of hard-coding colours, so every theme applies
//! everywhere.

use std::sync::Arc;

use egui::{
    Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle,
    Visuals,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeKind {
    /// Charcoal panels.
    #[default]
    Dark,
    /// Mid-grey panels.
    MediumGray,
    /// Light panels.
    Light,
}

impl ThemeKind {
    pub const ALL: [ThemeKind; 3] = [ThemeKind::Dark, ThemeKind::MediumGray, ThemeKind::Light];

    pub fn label(self) -> &'static str {
        match self {
            ThemeKind::Dark => "Dark",
            ThemeKind::MediumGray => "Medium Gray",
            ThemeKind::Light => "Light",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tokens {
    pub kind: ThemeKind,
    /// Toolbars, menus' bar and the active panel tab.
    pub chrome: Color32,
    /// Behind panels.
    pub dock: Color32,
    /// Dialogs and menus.
    pub card: Color32,
    /// Inputs.
    pub field: Color32,
    pub field_border: Color32,
    pub hover: Color32,
    pub pressed: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    pub text_faint: Color32,
    pub icon: Color32,
    pub accent: Color32,
    pub accent_text: Color32,
    pub separator: Color32,
    pub shadow: Color32,
    pub danger: Color32,
    pub warning: Color32,
    pub success: Color32,
    /// Panel tab strips.
    pub tab_strip: Color32,
    pub row_selected: Color32,
    /// The panels' background (hierarchy, inspector, project).
    pub panel: Color32,
    /// Component headers in the inspector.
    pub section: Color32,
    pub status_bar: Color32,
    /// The editor tints its chrome with this while the game plays.
    pub play_tint: Color32,
    pub radius_sm: f32,
    pub radius: f32,
    pub radius_lg: f32,
}

impl Tokens {
    pub fn for_kind(kind: ThemeKind) -> Self {
        match kind {
            ThemeKind::Dark => Tokens {
                kind,
                chrome: Color32::from_rgb(50, 50, 50),
                dock: Color32::from_rgb(30, 30, 30),
                card: Color32::from_rgb(50, 50, 50),
                field: Color32::from_rgb(36, 36, 36),
                field_border: Color32::from_rgb(74, 74, 74),
                hover: Color32::from_rgb(66, 66, 66),
                pressed: Color32::from_rgb(78, 78, 78),
                text: Color32::from_rgb(222, 222, 222),
                text_dim: Color32::from_rgb(178, 178, 178),
                text_faint: Color32::from_rgb(128, 128, 128),
                icon: Color32::from_rgb(200, 200, 200),
                accent: Color32::from_rgb(136, 108, 228),
                accent_text: Color32::WHITE,
                separator: Color32::from_rgb(30, 30, 30),
                shadow: Color32::from_black_alpha(150),
                danger: Color32::from_rgb(236, 91, 98),
                warning: Color32::from_rgb(232, 176, 70),
                success: Color32::from_rgb(92, 196, 122),
                tab_strip: Color32::from_rgb(38, 38, 38),
                row_selected: Color32::from_rgb(70, 56, 118),
                panel: Color32::from_rgb(44, 44, 44),
                section: Color32::from_rgb(52, 52, 52),
                status_bar: Color32::from_rgb(38, 38, 38),
                play_tint: Color32::from_rgb(58, 52, 74),
                radius_sm: 3.0,
                radius: 4.0,
                radius_lg: 6.0,
            },
            ThemeKind::MediumGray => Tokens {
                kind,
                chrome: Color32::from_rgb(83, 83, 83),
                dock: Color32::from_rgb(56, 56, 56),
                card: Color32::from_rgb(83, 83, 83),
                field: Color32::from_rgb(69, 69, 69),
                field_border: Color32::from_rgb(104, 104, 104),
                hover: Color32::from_rgb(98, 98, 98),
                pressed: Color32::from_rgb(112, 112, 112),
                text: Color32::from_rgb(238, 238, 238),
                text_dim: Color32::from_rgb(212, 212, 212),
                text_faint: Color32::from_rgb(160, 160, 160),
                icon: Color32::from_rgb(226, 226, 226),
                separator: Color32::from_rgb(62, 62, 62),
                tab_strip: Color32::from_rgb(74, 74, 74),
                row_selected: Color32::from_rgb(98, 82, 150),
                panel: Color32::from_rgb(76, 76, 76),
                section: Color32::from_rgb(84, 84, 84),
                status_bar: Color32::from_rgb(74, 74, 74),
                play_tint: Color32::from_rgb(88, 80, 108),
                ..Tokens::for_kind(ThemeKind::Dark)
            },
            ThemeKind::Light => Tokens {
                kind,
                chrome: Color32::from_rgb(240, 240, 240),
                dock: Color32::from_rgb(210, 210, 210),
                card: Color32::from_rgb(240, 240, 240),
                field: Color32::WHITE,
                field_border: Color32::from_rgb(186, 186, 186),
                hover: Color32::from_rgb(226, 226, 226),
                pressed: Color32::from_rgb(206, 206, 206),
                text: Color32::from_rgb(20, 20, 20),
                text_dim: Color32::from_rgb(64, 64, 64),
                text_faint: Color32::from_rgb(120, 120, 120),
                icon: Color32::from_rgb(46, 46, 46),
                accent: Color32::from_rgb(112, 76, 212),
                accent_text: Color32::WHITE,
                separator: Color32::from_rgb(200, 200, 200),
                shadow: Color32::from_black_alpha(50),
                danger: Color32::from_rgb(200, 50, 60),
                warning: Color32::from_rgb(180, 120, 10),
                success: Color32::from_rgb(30, 140, 70),
                tab_strip: Color32::from_rgb(222, 222, 222),
                row_selected: Color32::from_rgb(222, 212, 248),
                panel: Color32::from_rgb(246, 246, 246),
                section: Color32::from_rgb(234, 234, 234),
                status_bar: Color32::from_rgb(226, 226, 226),
                play_tint: Color32::from_rgb(222, 214, 240),
                ..Tokens::for_kind(ThemeKind::Dark)
            },
        }
    }

    pub fn dark(&self) -> bool {
        self.kind != ThemeKind::Light
    }

    pub fn get(ctx: &egui::Context) -> Tokens {
        ctx.data(|d| d.get_temp::<Tokens>(tokens_id()))
            .unwrap_or_else(|| Tokens::for_kind(ThemeKind::default()))
    }
}

fn tokens_id() -> egui::Id {
    egui::Id::new("umbara-theme")
}

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

pub fn medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("medium".into()))
}

/// The editor's interface font (Preferences > General).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum UiFont {
    #[default]
    Inter,
    Roboto,
    OpenSans,
    NotoSans,
    IbmPlexSans,
    SourceSans3,
    Geist,
    DmSans,
}

impl UiFont {
    pub const ALL: [UiFont; 8] = [
        UiFont::Inter,
        UiFont::Roboto,
        UiFont::OpenSans,
        UiFont::NotoSans,
        UiFont::IbmPlexSans,
        UiFont::SourceSans3,
        UiFont::Geist,
        UiFont::DmSans,
    ];

    pub fn label(self) -> &'static str {
        match self {
            UiFont::Inter => "Inter",
            UiFont::Roboto => "Roboto",
            UiFont::OpenSans => "Open Sans",
            UiFont::NotoSans => "Noto Sans",
            UiFont::IbmPlexSans => "IBM Plex Sans",
            UiFont::SourceSans3 => "Source Sans 3",
            UiFont::Geist => "Geist",
            UiFont::DmSans => "DM Sans",
        }
    }

    /// A variable font's file (its weights from its `wght` axis); Inter is in three files.
    fn variable(self) -> Option<&'static [u8]> {
        Some(match self {
            UiFont::Inter => return None,
            UiFont::Roboto => include_bytes!("../assets/fonts/Roboto.ttf"),
            UiFont::OpenSans => include_bytes!("../assets/fonts/OpenSans.ttf"),
            UiFont::NotoSans => include_bytes!("../assets/fonts/NotoSans.ttf"),
            UiFont::IbmPlexSans => include_bytes!("../assets/fonts/IBMPlexSans.ttf"),
            UiFont::SourceSans3 => include_bytes!("../assets/fonts/SourceSans3.ttf"),
            UiFont::Geist => include_bytes!("../assets/fonts/Geist.ttf"),
            UiFont::DmSans => include_bytes!("../assets/fonts/DMSans.ttf"),
        })
    }
}

/// The font data under the names the families use: `font`'s regular, medium and semibold
/// weights first, then Inter's (for what `font` lacks), and JetBrains Mono for code.
fn font_data(font: UiFont) -> Vec<(String, FontData)> {
    let mut out = vec![
        (
            "Inter".to_owned(),
            FontData::from_static(include_bytes!("../assets/fonts/Inter-Regular.ttf")),
        ),
        (
            "Inter-Medium".to_owned(),
            FontData::from_static(include_bytes!("../assets/fonts/Inter-Medium.ttf")),
        ),
        (
            "Inter-SemiBold".to_owned(),
            FontData::from_static(include_bytes!("../assets/fonts/Inter-SemiBold.ttf")),
        ),
        (
            "JetBrainsMono".to_owned(),
            FontData::from_static(include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf")),
        ),
    ];
    if let Some(bytes) = font.variable() {
        for (name, weight) in [("ui", 400.0), ("ui-medium", 500.0), ("ui-semibold", 600.0)] {
            let mut data = FontData::from_static(bytes);
            data.tweak.coords = egui::epaint::text::VariationCoords::new([(b"wght", weight)]);
            out.push((name.to_owned(), data));
        }
    }
    out
}

/// `font` (Inter if not given) and JetBrains Mono first; egui's default fonts stay last for
/// symbols they lack.
pub fn install_fonts(ctx: &egui::Context, font: UiFont) {
    let mut fonts = FontDefinitions::default();
    for (name, data) in font_data(font) {
        fonts.font_data.insert(name, Arc::new(data));
    }
    let variable = font.variable().is_some();
    let proportional = fonts.families.entry(FontFamily::Proportional).or_default();
    proportional.insert(0, "Inter".to_owned());
    if variable {
        proportional.insert(0, "ui".to_owned());
    }
    let fallback: Vec<String> = proportional
        .iter()
        .filter(|n| *n != "ui")
        .cloned()
        .collect();
    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .insert(0, "JetBrainsMono".to_owned());
    for (family, inter, own) in [
        ("medium", "Inter-Medium", "ui-medium"),
        ("semibold", "Inter-SemiBold", "ui-semibold"),
    ] {
        let mut stack = Vec::new();
        if variable {
            stack.push(own.to_owned());
        }
        stack.push(inter.to_owned());
        stack.extend(fallback.iter().cloned());
        fonts
            .families
            .insert(FontFamily::Name(family.into()), stack);
    }
    ctx.set_fonts(fonts);
}

/// Menus and context menus: no border, rows highlighted from edge to edge with room for the
/// text, a margin only above and below (where the menu's corners are rounded).
pub fn menu_style(s: &mut egui::Style) {
    s.spacing.menu_margin = egui::Margin::symmetric(0, 6);
    s.spacing.button_padding = egui::vec2(16.0, 6.0);
    s.spacing.item_spacing.y = 0.0;
    s.visuals.window_stroke = Stroke::NONE;
    // A shade darker than cards on dark themes, with lighter separators.
    let fill = s.visuals.window_fill;
    let (fill, line) = if s.visuals.dark_mode {
        let fill = fill.lerp_to_gamma(Color32::BLACK, 0.3);
        (fill, fill.lerp_to_gamma(Color32::WHITE, 0.2))
    } else {
        (fill, fill.lerp_to_gamma(Color32::BLACK, 0.15))
    };
    s.visuals.window_fill = fill;
    s.visuals.popup_shadow.color = s.visuals.popup_shadow.color.gamma_multiply(0.6);
    s.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, line);
    let w = &mut s.visuals.widgets;
    w.inactive.weak_bg_fill = Color32::TRANSPARENT;
    for wv in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        wv.bg_stroke = Stroke::NONE;
        wv.corner_radius = CornerRadius::ZERO;
    }
}

/// The menu bar's height: its entries are highlighted over all of it.
pub const MENU_BAR_H: f32 = 26.0;

/// The menu bar's entries (File, Edit…): square, as tall as the bar, side by side, with room
/// on either side of the text.
pub fn menu_bar_style(s: &mut egui::Style) {
    s.spacing.button_padding = egui::vec2(11.0, 0.0);
    s.spacing.interact_size.y = MENU_BAR_H;
    s.spacing.item_spacing.x = 0.0;
    let w = &mut s.visuals.widgets;
    w.inactive.weak_bg_fill = Color32::TRANSPARENT;
    for wv in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        wv.bg_stroke = Stroke::NONE;
        wv.corner_radius = CornerRadius::ZERO;
        wv.expansion = 0.0;
    }
}

/// Text fields' room around their text (egui's default is tight).
pub const FIELD_MARGIN: egui::Margin = egui::Margin::symmetric(8, 4);

/// Makes `t` the theme of the whole UI.
pub fn apply(ctx: &egui::Context, t: Tokens) {
    ctx.data_mut(|d| d.insert_temp(tokens_id(), t));
    let mut v = if t.dark() {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    v.panel_fill = t.panel;
    v.window_fill = t.card;
    v.window_stroke = Stroke::new(1.0, t.field_border);
    v.extreme_bg_color = t.field;
    v.faint_bg_color = t.card;
    v.code_bg_color = t.field;
    v.override_text_color = Some(t.text);
    v.hyperlink_color = t.accent;
    v.warn_fg_color = t.warning;
    v.error_fg_color = t.danger;
    v.window_corner_radius = CornerRadius::same(t.radius_lg as u8);
    v.menu_corner_radius = CornerRadius::same(t.radius_lg as u8);
    v.window_shadow = egui::Shadow {
        offset: [0, 10],
        blur: 32,
        spread: 0,
        color: t.shadow,
    };
    v.popup_shadow = egui::Shadow {
        offset: [0, 6],
        blur: 20,
        spread: 0,
        color: t.shadow,
    };
    v.selection.bg_fill = t.accent;
    v.selection.stroke = Stroke::new(1.0, t.accent_text);
    v.text_cursor.stroke = Stroke::new(2.0, t.accent);
    v.striped = false;
    let r = CornerRadius::same(t.radius_sm as u8);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = t.card;
    w.noninteractive.weak_bg_fill = t.card;
    w.noninteractive.bg_stroke = Stroke::new(1.0, t.separator);
    w.noninteractive.fg_stroke = Stroke::new(1.0, t.text_dim);
    w.noninteractive.corner_radius = r;
    for (wv, bg, stroke) in [
        (&mut w.inactive, t.field, t.field_border),
        (&mut w.hovered, t.hover, t.field_border),
        (&mut w.active, t.pressed, t.accent),
        (&mut w.open, t.hover, t.field_border),
    ] {
        wv.bg_fill = bg;
        wv.weak_bg_fill = bg;
        wv.bg_stroke = Stroke::new(1.0, stroke);
        wv.fg_stroke = Stroke::new(1.0, t.text);
        wv.corner_radius = r;
        wv.expansion = 0.0;
    }
    ctx.set_visuals(v);
    ctx.global_style_mut(|s| {
        s.text_styles = [
            (TextStyle::Small, FontId::proportional(10.5)),
            (TextStyle::Body, FontId::proportional(12.5)),
            (TextStyle::Button, FontId::proportional(12.5)),
            (TextStyle::Heading, semibold(15.0)),
            (TextStyle::Monospace, FontId::monospace(12.0)),
        ]
        .into();
        s.spacing.item_spacing = egui::vec2(8.0, 4.0);
        s.spacing.button_padding = egui::vec2(10.0, 3.0);
        s.spacing.interact_size = egui::vec2(24.0, 20.0);
        // Tooltips and other popups (menus set their own, see `menu_style`).
        s.spacing.menu_margin = egui::Margin::symmetric(12, 7);
        s.spacing.window_margin = egui::Margin::same(16);
        s.spacing.icon_width = 14.0;
        s.visuals.indent_has_left_vline = false;
        // Thin bars, always there while there's something to scroll (none when there isn't),
        // wider under the pointer. In the text's colour: the inactive widgets' fill they'd
        // take is see-through.
        let mut scroll = egui::style::ScrollStyle::thin();
        scroll.foreground_color = true;
        scroll.dormant_handle_opacity = 0.3;
        scroll.active_handle_opacity = 0.45;
        scroll.interact_handle_opacity = 0.6;
        scroll.dormant_background_opacity = 0.0;
        scroll.active_background_opacity = 0.0;
        scroll.interact_background_opacity = 0.1;
        scroll.floating_width = 4.0;
        s.spacing.scroll = scroll;
        s.spacing.tooltip_width = 320.0;
    });
    // egui picks its style branch from the OS appearance; both branches get our palette.
    let style = ctx.global_style();
    ctx.set_style_of(egui::Theme::Light, Arc::clone(&style));
    ctx.set_style_of(egui::Theme::Dark, style);
}

/// The frame of a dialog in the middle of the window (the loading window, "Save changes?"):
/// a popup's, with room on all four sides.
pub fn dialog_frame(ctx: &egui::Context) -> egui::Frame {
    egui::Frame::popup(&ctx.global_style()).inner_margin(egui::Margin::same(16))
}

#[cfg(test)]
mod font_tests {
    use super::*;

    /// Every interface font loads, and the variable ones reach the weights the editor uses.
    #[test]
    fn every_font_has_its_three_weights() {
        for font in UiFont::ALL {
            let data = font_data(font);
            assert!(
                data.iter().any(|(n, _)| n == "Inter"),
                "Inter backs {font:?}"
            );
            let Some(bytes) = font.variable() else {
                continue;
            };
            let axes = FontData::from_static(bytes).variation_axes();
            let wght = axes.iter().find(|a| a.tag == *b"wght");
            assert!(wght.is_some(), "{font:?} has a weight axis");
            let Some(wght) = wght else { continue };
            assert!(
                wght.range.min <= 400.0 && wght.range.max >= 600.0,
                "{font:?}: {:?}",
                wght.range
            );
            assert_eq!(
                data.len(),
                7,
                "{font:?}: Inter's three, the mono, its own three"
            );
        }
        let labels: std::collections::HashSet<_> = UiFont::ALL.iter().map(|f| f.label()).collect();
        assert_eq!(labels.len(), 8);
    }
}
