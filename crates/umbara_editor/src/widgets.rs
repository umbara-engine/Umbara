//! Small pieces shared by the panels: panel tab strips and toolbar buttons.

use egui::{Align, FontId, Layout, Rect, Response, Sense, Stroke, Ui, UiBuilder, Vec2, pos2, vec2};

use crate::icons;
use crate::theme::{self, Tokens};

/// Height of a panel's tab strip.
pub const TAB_H: f32 = 30.0;

/// A panel's tab strip: tabs of an icon and a label, the active one in the panel's colour with
/// the accent along its top. `right` lays out buttons at the strip's right end. Returns the
/// tab that was clicked.
pub fn panel_tabs(
    ui: &mut Ui,
    tabs: &[(&str, &str)],
    active: usize,
    right: impl FnOnce(&mut Ui),
) -> Option<usize> {
    let t = Tokens::get(ui.ctx());
    let (strip, _) = ui.allocate_exact_size(vec2(ui.available_width(), TAB_H), Sense::hover());
    ui.painter().rect_filled(strip, 0.0, t.tab_strip);
    let mut clicked = None;
    let mut x = strip.left();
    for (i, (icon, label)) in tabs.iter().enumerate() {
        let on = i == active;
        let font = if on {
            theme::medium(12.0)
        } else {
            FontId::proportional(12.0)
        };
        let color = if on { t.text } else { t.text_dim };
        let galley = ui
            .painter()
            .layout_no_wrap((*label).to_owned(), font, color);
        let w = galley.size().x + 46.0;
        let rect = Rect::from_min_size(pos2(x, strip.top()), vec2(w, TAB_H));
        let resp = ui.interact(rect, ui.id().with(("panel-tab", *label)), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, *label));
        let p = ui.painter();
        if on {
            p.rect_filled(rect, 0.0, t.panel);
            p.line_segment(
                [
                    rect.left_top() + vec2(0.0, 1.0),
                    rect.right_top() + vec2(0.0, 1.0),
                ],
                Stroke::new(2.0, t.accent),
            );
        } else if resp.hovered() {
            p.rect_filled(rect, 0.0, t.hover.gamma_multiply(0.6));
        }
        let y = rect.center().y;
        let icon_rect = Rect::from_center_size(pos2(rect.left() + 17.0, y), vec2(14.0, 14.0));
        icons::paint(
            ui,
            icon_rect,
            icon,
            14.0,
            if on { t.icon } else { t.text_faint },
        );
        ui.painter().galley(
            pos2(rect.left() + 31.0, y - galley.size().y / 2.0),
            galley,
            color,
        );
        if resp.clicked() {
            clicked = Some(i);
        }
        x += w + 1.0;
    }
    let right_rect = Rect::from_min_max(pos2(x + 4.0, strip.top()), strip.max - vec2(6.0, 0.0));
    if right_rect.width() > 0.0 {
        let mut child = ui.new_child(
            UiBuilder::new()
                .max_rect(right_rect)
                .layout(Layout::right_to_left(Align::Center)),
        );
        child.spacing_mut().item_spacing.x = 2.0;
        right(&mut child);
    }
    clicked
}

/// A toolbar button: an icon, highlighted while `on`. `accent` fills it with the accent colour
/// when on (the play button) instead of the pressed grey.
pub fn tool_button(ui: &mut Ui, icon: &str, tooltip: &str, on: bool, accent: bool) -> Response {
    let t = Tokens::get(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(vec2(30.0, 24.0), Sense::click());
    let (fill, tint) = match (on, accent) {
        (true, true) => (Some(t.accent), t.accent_text),
        (true, false) => (Some(t.pressed), t.text),
        (false, _) if resp.hovered() => (Some(t.hover), t.text),
        _ => (None, t.icon),
    };
    if let Some(fill) = fill {
        ui.painter().rect_filled(rect, t.radius, fill);
    }
    icons::paint(ui, rect, icon, 15.0, tint);
    resp.on_hover_text(tooltip)
}

/// A toolbar button with an icon and a short word beside it (the PKG Manager's Import).
pub fn icon_text_button(ui: &mut Ui, icon: &str, text: &str, tooltip: &str) -> Response {
    let t = Tokens::get(ui.ctx());
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), theme::medium(11.5), t.text);
    let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + 36.0, 24.0), Sense::click());
    let hovered = resp.hovered();
    if hovered {
        ui.painter().rect_filled(rect, t.radius, t.hover);
    }
    let icon_rect = Rect::from_center_size(rect.left_center() + vec2(15.0, 0.0), vec2(14.0, 14.0));
    icons::paint(
        ui,
        icon_rect,
        icon,
        14.0,
        if hovered { t.text } else { t.icon },
    );
    let color = if hovered { t.text } else { t.text_dim };
    ui.painter().galley(
        pos2(rect.left() + 28.0, rect.center().y - galley.size().y / 2.0),
        galley,
        color,
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, text));
    resp.on_hover_text(tooltip)
}

/// A toolbar button with a word instead of an icon (Pivot, Global, 2D), highlighted while
/// `on`.
pub fn text_button(ui: &mut Ui, text: &str, tooltip: &str, on: bool) -> Response {
    let t = Tokens::get(ui.ctx());
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), theme::medium(11.5), t.text);
    let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + 16.0, 24.0), Sense::click());
    let fill = if on {
        Some(t.pressed)
    } else if resp.hovered() {
        Some(t.hover)
    } else {
        None
    };
    if let Some(fill) = fill {
        ui.painter().rect_filled(rect, t.radius, fill);
    }
    let color = if on || resp.hovered() {
        t.text
    } else {
        t.text_dim
    };
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, color);
    resp.on_hover_text(tooltip)
}

/// Height of a [`tool_group`]: the buttons, a 2 point margin and the border.
pub const TOOL_GROUP_H: f32 = 24.0 + 2.0 * 2.0 + 2.0;

/// A rounded box behind a group of toolbar buttons laid out by `add`, as tall as the buttons
/// need (and centred in the bar), whatever the bar's height.
pub fn tool_group<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let t = Tokens::get(ui.ctx());
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), TOOL_GROUP_H),
        Layout::left_to_right(Align::Center),
        |ui| {
            egui::Frame::new()
                .fill(t.field)
                .stroke(Stroke::new(1.0, t.separator))
                .corner_radius(t.radius_lg)
                .inner_margin(egui::Margin::same(2))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    add(ui)
                })
                .inner
        },
    )
    .inner
}

/// A one-line text field with the editor's padding.
/// The wide button under a list that adds to it (Add Component, Add Effect): an icon and its
/// text, centred together. In the Inspector, centred on it, however deep its section is.
pub fn add_button(ui: &mut Ui, enabled: bool, icon: &str, text: &str) -> Response {
    let t = Tokens::get(ui.ctx());
    let size = vec2(220.0, 26.0);
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), size.y), Sense::hover());
    let column = ui.data(|d| d.get_temp::<Rect>(crate::inspector::value_column_id()));
    let x = column
        .filter(|c| c.x_range().contains(row.center().x))
        .map_or(row.center().x, |c| c.center().x);
    let mut child = ui.new_child(
        UiBuilder::new().max_rect(Rect::from_center_size(pos2(x, row.center().y), size)),
    );
    let resp = child.add_enabled(enabled, egui::Button::new("").min_size(size));
    let color = if enabled { t.text } else { t.text_faint };
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), theme::medium(12.5), color);
    let (size, gap) = (14.0, 7.0);
    let left = resp.rect.center().x - (size + gap + galley.size().x) / 2.0;
    let y = resp.rect.center().y;
    icons::paint(
        ui,
        Rect::from_center_size(pos2(left + size / 2.0, y), Vec2::splat(size)),
        icon,
        size,
        if enabled { t.icon } else { t.text_faint },
    );
    ui.painter().galley(
        pos2(left + size + gap, y - galley.size().y / 2.0),
        galley,
        color,
    );
    // Read by its text (screen readers, tests).
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, text));
    resp
}

/// Where a button's menu opens: under it and centred on it (above, if there's no room).
pub fn centered_menu(resp: &Response) -> egui::Popup<'_> {
    egui::Popup::menu(resp)
        .style(theme::menu_style)
        .align(egui::RectAlign::BOTTOM)
        .align_alternatives(&[egui::RectAlign::TOP])
}

pub fn text_field(text: &mut dyn egui::TextBuffer) -> egui::TextEdit<'_> {
    egui::TextEdit::singleline(text).margin(theme::FIELD_MARGIN)
}

/// A list opened from a button (a toolbar icon, a small arrow), looking as a dropdown's
/// does: rows to pick ([`dropdown_item`]) or tick ([`dropdown_check`]).
pub fn dropdown(resp: &Response) -> egui::Popup<'_> {
    egui::Popup::menu(resp).style(theme::menu_style)
}

/// A row of a [`dropdown`] to pick, highlighted while `selected` (as a dropdown's choice).
pub fn dropdown_item(ui: &mut Ui, selected: bool, text: &str) -> Response {
    ui.add(egui::Button::selectable(selected, text).min_size(vec2(ui.available_width(), 0.0)))
}

/// A row of a [`dropdown`] that's ticked or not: its check on the left, its text after it.
pub fn dropdown_check(ui: &mut Ui, on: &mut bool, text: &str) -> Response {
    let t = Tokens::get(ui.ctx());
    let h = ui.spacing().interact_size.y + 6.0;
    let w = ui.available_width().max(160.0);
    let (rect, mut resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let ticked = *on;
    let enabled = ui.is_enabled();
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, ticked, text)
    });
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        if resp.hovered() && enabled {
            p.rect_filled(rect, 0.0, t.hover);
        }
        let color = if enabled { t.text } else { t.text_faint };
        if ticked {
            let c = pos2(rect.left() + 18.0, rect.center().y);
            p.add(egui::Shape::line(
                vec![
                    pos2(c.x - 4.5, c.y),
                    pos2(c.x - 1.5, c.y + 3.5),
                    pos2(c.x + 4.5, c.y - 3.5),
                ],
                Stroke::new(1.6, color),
            ));
        }
        p.text(
            pos2(rect.left() + 34.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            text,
            FontId::proportional(13.0),
            color,
        );
    }
    resp
}

/// A search box `width` wide (`f32::INFINITY`: all there is), with a cross at its right end
/// while it has text, which clears it (keeping the focus in it).
pub fn search_field(ui: &mut Ui, text: &mut String, hint: &str, width: f32) -> Response {
    let mut margin = theme::FIELD_MARGIN;
    margin.right += 18;
    let mut resp = ui.add(
        egui::TextEdit::singleline(text)
            .margin(margin)
            .hint_text(hint)
            .desired_width(width),
    );
    if !text.is_empty() {
        let t = Tokens::get(ui.ctx());
        let r = resp.rect;
        let rect = Rect::from_center_size(pos2(r.right() - 13.0, r.center().y), vec2(16.0, 16.0));
        let x = ui.interact(rect, resp.id.with("clear"), Sense::click());
        x.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Clear search"));
        if x.hovered() {
            ui.painter().rect_filled(rect, t.radius, t.hover);
        }
        icons::paint(
            ui,
            rect,
            "x",
            11.0,
            if x.hovered() { t.text } else { t.text_faint },
        );
        if x.on_hover_text("Clear").clicked() {
            text.clear();
            resp.request_focus();
            resp.mark_changed();
        }
    }
    resp
}

/// A checkbox without a label, its box centred on `height` (the row it sits in), so it lines
/// up with the text and fields beside it whatever their height.
pub fn checkbox(ui: &mut Ui, on: &mut bool, height: f32) -> Response {
    let size = ui.spacing().icon_width;
    let (rect, _) = ui.allocate_exact_size(vec2(size + 2.0, height), Sense::hover());
    checkbox_at(ui, rect, on)
}

/// A checkbox centred in `rect`, wherever that is.
pub fn checkbox_at(ui: &mut Ui, rect: Rect, on: &mut bool) -> Response {
    let mut resp = ui.interact(rect, ui.next_auto_id(), Sense::click());
    ui.skip_ahead_auto_ids(1);
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    // A checkbox to screen readers (and the tests), ticked or not.
    let ticked = *on;
    resp.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), ticked, "")
    });
    if ui.is_rect_visible(rect) {
        let v = ui.style().interact(&resp);
        let b = Rect::from_center_size(rect.center(), egui::Vec2::splat(ui.spacing().icon_width));
        ui.painter().rect(
            b.expand(v.expansion),
            v.corner_radius,
            v.bg_fill,
            v.bg_stroke,
            egui::StrokeKind::Inside,
        );
        if *on {
            let i = b.shrink(3.0);
            ui.painter().add(egui::Shape::line(
                vec![
                    pos2(i.left(), i.center().y),
                    pos2(i.center().x - 1.0, i.bottom()),
                    pos2(i.right(), i.top()),
                ],
                v.fg_stroke,
            ));
        }
    }
    resp
}

/// A dropdown whose list looks like the editor's menus, with a small chevron near its right
/// edge.
pub fn combo(id: impl egui::AsIdSalt) -> egui::ComboBox {
    egui::ComboBox::from_id_salt(id)
        // A long choice is cut short, not widening the dropdown past the width it's given.
        .truncate()
        .popup_style(egui::style::StyleModifier::from(
            theme::menu_style as fn(&mut egui::Style),
        ))
        .icon(chevron)
}

/// A dropdown's arrow: a small filled triangle pointing down, centred on the button's height
/// and 8 px from its right edge.
fn chevron(ui: &Ui, rect: Rect, visuals: &egui::style::WidgetVisuals, _open: bool) {
    // The icon's place sits inside the button's padding: move it out towards the edge.
    let shift = (ui.spacing().button_padding.x - 8.0).max(0.0);
    let c = pos2(rect.right() + shift - 4.0, rect.center().y);
    let (w, h) = (4.0, 2.5);
    ui.painter().add(egui::Shape::convex_polygon(
        vec![
            pos2(c.x - w, c.y - h),
            pos2(c.x + w, c.y - h),
            pos2(c.x, c.y + h),
        ],
        visuals.fg_stroke.color,
        Stroke::NONE,
    ));
}

/// Makes a panel keep its size whatever its contents: egui panels otherwise shrink to what
/// they hold, and remember that size.
pub fn fill(ui: &mut Ui) {
    let size = ui.max_rect().size();
    ui.set_min_size(size);
}

/// An enum variant as the inspector shows it: its words apart ("RayTraced" → "Ray Traced"),
/// as [`field_label`] spells them, with the version of what's built in where it has one
/// ("DittoSR (0.7.1)").
pub fn variant_label(name: &str) -> String {
    match name {
        "DittoSr" => format!("DittoSR ({})", umbara_render::DITTOSR_VERSION),
        "X2" => "2x".to_owned(),
        "X3" => "3x".to_owned(),
        "X4" => "4x".to_owned(),
        "X8" => "8x".to_owned(),
        _ => {
            // A capital after a small letter starts a word.
            let mut words = String::with_capacity(name.len() + 4);
            let mut last_small = false;
            for c in name.chars() {
                if c.is_uppercase() && last_small {
                    words.push('_');
                }
                last_small = c.is_lowercase();
                words.push(c);
            }
            field_label(&words)
        }
    }
}

/// "field_of_view" → "Field Of View", as fields (and enum variants) are labelled in the
/// inspector; acronyms and names keep their spelling ("SMAA", "DittoSR").
pub fn field_label(name: &str) -> String {
    name.split('_')
        .filter(|w| !w.is_empty())
        .map(|w| match w.to_lowercase().as_str() {
            "fxaa" => "FXAA".to_owned(),
            "smaa" => "SMAA".to_owned(),
            "taa" => "TAA".to_owned(),
            "msaa" => "MSAA".to_owned(),
            "gtao" => "GTAO".to_owned(),
            "cortao" => "CORTAO".to_owned(),
            "dittosr" => "DittoSR".to_owned(),
            "hdri" => "HDRI".to_owned(),
            "hdr" => "HDR".to_owned(),
            "pcss" => "PCSS".to_owned(),
            "hrtf" => "HRTF".to_owned(),
            "agx" => "AgX".to_owned(),
            "ik" => "IK".to_owned(),
            "aces" => "ACES".to_owned(),
            "ev" => "EV".to_owned(),
            "ior" => "IOR".to_owned(),
            "lod1" => "LOD 1".to_owned(),
            "lod2" => "LOD 2".to_owned(),
            "lod3" => "LOD 3".to_owned(),
            _ => {
                let mut c = w.chars();
                c.next().map_or_else(String::new, |f| {
                    f.to_uppercase().collect::<String>() + c.as_str()
                })
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// How a [`slider_with`] looks and moves.
#[derive(Clone, Copy, Debug)]
pub struct SliderOpts {
    /// Decimals shown (and the step the track snaps to).
    pub decimals: usize,
    /// The whole width (track and number); `None`: what's left in the row.
    pub width: Option<f32>,
    /// The track moves along the logarithm (for ranges spanning magnitudes; `lo` > 0).
    pub logarithmic: bool,
}

impl Default for SliderOpts {
    fn default() -> Self {
        Self {
            decimals: 2,
            width: None,
            logarithmic: false,
        }
    }
}

/// A value within `range`: a track to drag along (or click into) and, beside it, the number
/// to drag or type exactly, as every slider in the editor looks.
pub fn slider(
    ui: &mut Ui,
    v: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    decimals: usize,
) -> Response {
    slider_with(
        ui,
        v,
        range,
        SliderOpts {
            decimals,
            ..Default::default()
        },
    )
}

/// Where `v` sits along a slider over `lo..=hi`, 0 to 1.
pub fn slider_fraction(v: f32, lo: f32, hi: f32, logarithmic: bool) -> f32 {
    if hi <= lo {
        return 0.0;
    }
    let f = if logarithmic && lo > 0.0 {
        (v.max(lo).ln() - lo.ln()) / (hi.ln() - lo.ln())
    } else {
        (v - lo) / (hi - lo)
    };
    f.clamp(0.0, 1.0)
}

/// The value at `f` (0 to 1) along a slider over `lo..=hi`, rounded to `decimals`.
pub fn slider_value(f: f32, lo: f32, hi: f32, logarithmic: bool, decimals: usize) -> f32 {
    let f = f.clamp(0.0, 1.0);
    let v = if logarithmic && lo > 0.0 {
        (lo.ln() + f * (hi.ln() - lo.ln())).exp()
    } else {
        lo + f * (hi - lo)
    };
    let scale = 10f32.powi(decimals as i32);
    ((v * scale).round() / scale).clamp(lo, hi)
}

/// [`slider`], with [`SliderOpts`].
pub fn slider_with(
    ui: &mut Ui,
    v: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    opts: SliderOpts,
) -> Response {
    let width = opts.width.unwrap_or_else(|| ui.available_width());
    ui.allocate_ui_with_layout(
        vec2(width, crate::number::HEIGHT),
        Layout::left_to_right(Align::Center),
        |ui| slider_row(ui, v, range, opts, width),
    )
    .inner
}

fn slider_row(
    ui: &mut Ui,
    v: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    opts: SliderOpts,
    width: f32,
) -> Response {
    ui.spacing_mut().item_spacing.x = 0.0;
    let t = Tokens::get(ui.ctx());
    let (lo, hi) = (*range.start(), range.end().max(*range.start()));
    const FIELD_W: f32 = 54.0;
    const GAP: f32 = 8.0;
    // The knob's centre runs between the track's ends, a radius in.
    const KNOB: f32 = 6.0;
    let track_w = (width - FIELD_W - GAP).max(40.0);
    let (rect, mut resp) = ui.allocate_exact_size(
        vec2(track_w, crate::number::HEIGHT),
        Sense::click_and_drag(),
    );
    let (x0, x1) = (rect.left() + KNOB, rect.right() - KNOB);
    if (resp.dragged() || resp.clicked() || resp.drag_started())
        && let Some(p) = resp.interact_pointer_pos()
    {
        let f = (p.x - x0) / (x1 - x0).max(1.0);
        let nv = slider_value(f, lo, hi, opts.logarithmic, opts.decimals);
        if nv != *v {
            *v = nv;
            resp.mark_changed();
        }
    }
    let (enabled, now) = (ui.is_enabled(), f64::from(*v));
    resp.widget_info(|| egui::WidgetInfo::slider(enabled, now, "Slider"));
    let f = slider_fraction(*v, lo, hi, opts.logarithmic);
    let y = rect.center().y;
    let x = x0 + f * (x1 - x0);
    let p = ui.painter();
    let track = Rect::from_min_max(pos2(x0, y - 2.0), pos2(x1, y + 2.0));
    p.rect_filled(track, 2.0, t.field_border);
    let fill = if ui.is_enabled() {
        t.accent
    } else {
        t.text_faint
    };
    p.rect_filled(
        Rect::from_min_max(track.min, pos2(x, track.max.y)),
        2.0,
        fill,
    );
    let active = resp.hovered() || resp.dragged();
    p.circle(
        pos2(x, y),
        if active { KNOB + 1.0 } else { KNOB },
        t.text,
        Stroke::new(if active { 2.0 } else { 1.5 }, fill),
    );
    if active && ui.is_enabled() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    ui.add_space(GAP);
    let field = crate::number::number(
        ui,
        v,
        crate::number::NumberOpts {
            speed: f64::from((hi - lo) / 300.0).max(1e-4),
            range: Some((f64::from(lo), f64::from(hi))),
            decimals: opts.decimals,
            width: Some(FIELD_W),
            ..Default::default()
        },
    );
    resp.union(field)
}

/// How long a press held still is a long press (seconds).
pub const LONG_PRESS: f64 = 0.5;

/// Whether `resp` was just long-pressed: held still for [`LONG_PRESS`] and released. True on
/// the release, once (so the release's click doesn't undo what the long press starts, such as
/// a rename field taking the focus). Moving the pointer while pressing (a drag) cancels it.
pub fn long_press(ui: &Ui, resp: &Response) -> bool {
    let id = resp.id.with("long-press");
    let now = ui.input(|i| i.time);
    if resp.is_pointer_button_down_on() {
        let moved = ui.input(|i| {
            i.pointer
                .press_origin()
                .zip(i.pointer.latest_pos())
                .is_some_and(|(a, b)| a.distance(b) > 6.0)
        });
        let start = ui.data(|d| d.get_temp::<f64>(id));
        if moved {
            ui.data_mut(|d| d.insert_temp(id, f64::NAN));
        } else if start.is_none() {
            ui.data_mut(|d| d.insert_temp(id, now));
        }
        // To see the moment it's long enough.
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(100));
        return false;
    }
    let Some(start) = ui.data(|d| d.get_temp::<f64>(id)) else {
        return false;
    };
    ui.data_mut(|d| d.remove::<f64>(id));
    !start.is_nan() && now - start >= LONG_PRESS
}

/// The id egui gives a window made with `Window::new(title)` (and no `.id`).
pub fn window_id(title: &str) -> egui::Id {
    egui::Id::new(Some(std::borrow::Cow::Borrowed(title)))
}

/// A hover for the close button (✕) of the window `id` ([`window_id`], or the id it was given):
/// a rounded background under the pointer, the cross drawn again over it. Call it after the
/// window is shown; it finds the button where egui's title bar puts it.
pub fn close_hover(ctx: &egui::Context, id: egui::Id) {
    let Some(window) = ctx.memory(|m| m.area_rect(id)) else {
        return;
    };
    let Some(pointer) = ctx.pointer_hover_pos() else {
        return;
    };
    let layer = egui::LayerId::new(egui::Order::Middle, id);
    if ctx.layer_id_at(pointer) != Some(layer) {
        return;
    }
    let style = ctx.global_style();
    let frame = egui::Frame::window(&style);
    let (m, stroke) = (frame.inner_margin, frame.stroke.width);
    let heading = ctx.fonts_mut(|f| f.row_height(&egui::TextStyle::Heading.resolve(&style)));
    let slot = Rect::from_min_size(
        pos2(
            window.right() - stroke - f32::from(m.right) - heading,
            window.top() + stroke + f32::from(m.top),
        ),
        vec2(heading, heading),
    );
    if !slot.contains(pointer) {
        return;
    }
    let t = Tokens::get(ctx);
    let painter = ctx.layer_painter(layer);
    let down = ctx.input(|i| i.pointer.primary_down());
    // The text's colour, faint: lighter on dark themes, darker on light ones, whatever the
    // title bar's fill.
    let fill = t.text.gamma_multiply(if down { 0.22 } else { 0.13 });
    painter.rect_filled(slot, t.radius_sm, fill);
    let cross =
        Rect::from_center_size(slot.center(), Vec2::splat(style.spacing.icon_width)).shrink(2.0);
    let line = Stroke::new(1.5, t.text);
    painter.line_segment([cross.left_top(), cross.right_bottom()], line);
    painter.line_segment([cross.right_top(), cross.left_bottom()], line);
    ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
}

/// What of type `T` was let go over `resp` this frame. egui's own `dnd_release_payload`
/// takes whatever is being carried and loses it when it's another type, so a widget asking
/// for one kind of payload (an entity) would swallow another (a file) meant for a widget
/// under it; this leaves other kinds alone.
pub fn dropped<T: std::any::Any + Send + Sync>(resp: &Response) -> Option<std::sync::Arc<T>> {
    if egui::DragAndDrop::has_payload_of_type::<T>(&resp.ctx) {
        resp.dnd_release_payload::<T>()
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A widget asking for one kind of payload leaves another kind for the widget it's
    /// meant for (egui's own call would lose it).
    #[test]
    fn drops_of_another_kind_are_left_alone() {
        #[derive(Debug)]
        struct File;
        #[derive(Debug)]
        struct Entity;
        let ctx = egui::Context::default();
        let mut taken = (false, false);
        let frame = |ctx: &egui::Context, release: bool, taken: &mut (bool, bool)| {
            let mut input = egui::RawInput::default();
            let pos = egui::pos2(20.0, 20.0);
            input.events.push(egui::Event::PointerMoved(pos));
            if release {
                input.events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            let mut out = ctx.run_ui(input, |ui| {
                let (_, outer) = ui.allocate_exact_size(vec2(100.0, 100.0), Sense::hover());
                let inner = ui.interact(outer.rect, ui.id().with("inner"), Sense::hover());
                // The outer one asks first, for entities; the inner one wants files.
                taken.0 |= dropped::<Entity>(&outer).is_some();
                taken.1 |= dropped::<File>(&inner).is_some();
            });
            out.textures_delta.clear();
        };
        frame(&ctx, false, &mut taken);
        egui::DragAndDrop::set_payload(&ctx, File);
        frame(&ctx, true, &mut taken);
        assert_eq!(taken, (false, true));
    }

    #[test]
    fn sliders_map_values_along_the_track() {
        assert_eq!(slider_fraction(0.25, 0.0, 1.0, false), 0.25);
        assert_eq!(slider_fraction(5.0, 0.0, 1.0, false), 1.0, "clamped");
        assert_eq!(slider_value(0.5, -1.0, 1.0, false, 2), 0.0);
        assert_eq!(
            slider_value(0.333, 0.0, 1.0, false, 2),
            0.33,
            "to the decimals shown"
        );
        // Logarithmic: the middle of 0.01..=10 is the geometric mean.
        let mid = slider_value(0.5, 0.01, 10.0, true, 2);
        assert!((mid - 0.32).abs() < 0.011, "{mid}");
        assert!((slider_fraction(mid, 0.01, 10.0, true) - 0.5).abs() < 0.01);
        assert_eq!(slider_value(1.0, 0.01, 10.0, true, 2), 10.0);
    }

    #[test]
    fn clicking_a_slider_s_track_sets_its_value() {
        use egui_kittest::Harness;
        use egui_kittest::kittest::Queryable;
        let mut h = Harness::builder()
            .with_size(egui::vec2(300.0, 40.0))
            .build_ui_state(
                |ui, v: &mut f32| {
                    slider_with(
                        ui,
                        v,
                        0.0..=1.0,
                        SliderOpts {
                            width: Some(262.0),
                            ..Default::default()
                        },
                    );
                },
                0.0,
            );
        h.run();
        // The track is 200 wide from x = 0 (the number field after it): its middle is 0.5.
        h.get_by_role(egui::accesskit::Role::Slider).click();
        h.run();
        assert!((*h.state() - 0.5).abs() < 0.02, "{}", h.state());
    }

    #[test]
    fn field_labels_read_as_words() {
        assert_eq!(field_label("field_of_view"), "Field Of View");
        assert_eq!(field_label("position"), "Position");
        assert_eq!(field_label("cast_shadows"), "Cast Shadows");
        assert_eq!(field_label("DittoSr"), "DittoSR");
        assert_eq!(field_label("hdr_output"), "HDR Output");
        assert_eq!(variant_label("DittoSr"), "DittoSR (0.7.1)");
        assert_eq!(variant_label("Bilinear"), "Bilinear");
        assert_eq!(variant_label("X3"), "3x");
        // Variants' words apart, acronyms and numbers kept.
        assert_eq!(variant_label("RayTraced"), "Ray Traced");
        assert_eq!(variant_label("ScreenSpace"), "Screen Space");
        assert_eq!(
            variant_label("ScaleWithScreenSize"),
            "Scale With Screen Size"
        );
        assert_eq!(variant_label("TwoBoneIk"), "Two Bone IK");
        assert_eq!(variant_label("Pcss"), "PCSS");
        assert_eq!(variant_label("Text3D"), "Text3D");
        assert_eq!(variant_label("NegX"), "Neg X");
        assert_eq!(field_label("dittosr_sharpness"), "DittoSR Sharpness");
        assert_eq!(field_label("Smaa"), "SMAA");
    }
}
