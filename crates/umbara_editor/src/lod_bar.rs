//! The LOD Group's bar in the Inspector: its levels side by side, from the object filling the
//! screen (left) to culled (right), each as wide as the share of the screen's height it's
//! shown for. The borders between them drag; a right-click adds or removes a level. A camera
//! above it marks how tall the Scene view's camera sees the object now, and so which level
//! shows.

use egui::{Color32, CursorIcon, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};
use glam::Vec3;
use umbara_assets::{AssetCache, AssetDb};
use umbara_scene::components::{LodGroup, MeshRenderer};
use umbara_scene::{Entity, Scene};

use crate::theme::Tokens;

/// Where the Scene view's camera is: its eye, its vertical field of view (radians), and half
/// its view's height when it's orthographic.
#[derive(Clone, Copy, Debug)]
pub struct ViewCamera {
    pub eye: Vec3,
    pub fov: f32,
    pub ortho: Option<f32>,
}

impl ViewCamera {
    pub fn of(c: &crate::viewport::EditorCamera) -> ViewCamera {
        let fov = c.fov.to_radians();
        ViewCamera {
            eye: c.position(),
            fov,
            ortho: (c.orthographic || c.two_d).then(|| c.distance * (fov * 0.5).tan()),
        }
    }
}

/// How tall the camera sees the LOD group on `e` (a share of the screen), as the game
/// measures it: by its LOD 0's biggest mesh.
pub fn seen_height(
    scene: &Scene,
    e: Entity,
    cam: ViewCamera,
    cache: &mut AssetCache,
    db: &AssetDb,
) -> Option<f32> {
    let lod0 = scene.children(e).into_iter().next()?;
    let mut best: Option<(f32, Vec3)> = None;
    for d in scene.subtree(lod0) {
        let Some(mr) = scene.get::<MeshRenderer>(d) else {
            continue;
        };
        let Some(mesh) = cache.mesh(db, &mr.mesh.0) else {
            continue;
        };
        let m = scene.global_matrix(d);
        let scale = m
            .x_axis
            .truncate()
            .length()
            .max(m.y_axis.truncate().length())
            .max(m.z_axis.truncate().length());
        let size = (mesh.max - mesh.min).length() * scale;
        if best.is_none_or(|(s, _)| size > s) {
            best = Some((size, m.transform_point3((mesh.min + mesh.max) * 0.5)));
        }
    }
    let (size, center) = best?;
    Some(LodGroup::screen_height(
        size,
        (center - cam.eye).length(),
        cam.fov,
        cam.ortho,
    ))
}

/// A border between two zones of the bar: where LOD 1, 2 or 3 takes over, or where the object
/// is culled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Border {
    Level(usize),
    Cull,
}

impl Border {
    pub fn get(self, l: &LodGroup) -> f32 {
        match self {
            Border::Level(1) => l.lod1,
            Border::Level(2) => l.lod2,
            Border::Level(3) => l.lod3,
            Border::Level(_) => 0.0,
            Border::Cull => l.cull,
        }
    }

    fn set(self, l: &mut LodGroup, v: f32) {
        match self {
            Border::Level(1) => l.lod1 = v,
            Border::Level(2) => l.lod2 = v,
            Border::Level(3) => l.lod3 = v,
            Border::Level(_) => {}
            Border::Cull => l.cull = v,
        }
    }

    /// What it's called (for screen readers and tests).
    pub fn label(self) -> String {
        match self {
            Border::Level(n) => format!("LOD {n} border"),
            Border::Cull => "Cull border".to_owned(),
        }
    }
}

/// The borders in use, from the left: the levels whose screen height isn't 0, then culling.
pub fn borders(l: &LodGroup) -> Vec<Border> {
    let mut out: Vec<Border> = (1..=3)
        .map(Border::Level)
        .filter(|b| b.get(l) > 0.0)
        .collect();
    out.push(Border::Cull);
    out
}

/// A zone of the bar: what shows there and the screen heights it spans (`from` above `to`).
#[derive(Clone, Debug, PartialEq)]
pub struct Zone {
    pub name: String,
    /// The level, or None where it's culled.
    pub level: Option<usize>,
    pub from: f32,
    pub to: f32,
}

pub fn zones(l: &LodGroup) -> Vec<Zone> {
    let mut out = Vec::new();
    let mut from = 1.0f32;
    let mut level = 0;
    for b in borders(l) {
        let to = b.get(l).clamp(0.0, from);
        out.push(Zone {
            name: format!("LOD {level}"),
            level: Some(level),
            from,
            to,
        });
        from = to;
        if let Border::Level(n) = b {
            level = n;
        }
    }
    out.push(Zone {
        name: "Culled".to_owned(),
        level: None,
        from,
        to: 0.0,
    });
    out
}

/// The smallest share of the screen between two borders.
const GAP: f32 = 0.001;

/// Moves a border to `v`, kept between its neighbours (and within 0 to 1).
pub fn drag_to(l: &mut LodGroup, b: Border, v: f32) {
    let all = borders(l);
    let Some(i) = all.iter().position(|&x| x == b) else {
        return;
    };
    let above = if i == 0 { 1.0 } else { all[i - 1].get(l) };
    let below = all.get(i + 1).map_or(0.0, |n| n.get(l));
    let lo = (below + GAP).min(above);
    let hi = (above - GAP).max(lo);
    b.set(l, v.clamp(lo, hi));
}

/// Adds a level at the end (halfway between the last level's border and culling's), when
/// one of the three is unused. Whether it did.
pub fn add_level(l: &mut LodGroup) -> bool {
    let used = borders(l).len() - 1;
    if used >= 3 {
        return false;
    }
    let last = if used == 0 {
        1.0
    } else {
        Border::Level(used).get(l)
    };
    // The levels in use come first: pack them so the new one is the next.
    pack(l);
    let v = (last + l.cull) * 0.5;
    Border::Level(used + 1).set(l, v.max(l.cull + GAP));
    true
}

/// Removes level `n` (1 to 3): the levels after it move up one.
pub fn remove_level(l: &mut LodGroup, n: usize) {
    if !(1..=3).contains(&n) {
        return;
    }
    Border::Level(n).set(l, 0.0);
    pack(l);
}

/// The levels in use as LOD 1, 2… in order, the rest unused.
fn pack(l: &mut LodGroup) {
    let used: Vec<f32> = [l.lod1, l.lod2, l.lod3]
        .into_iter()
        .filter(|&v| v > 0.0)
        .collect();
    for n in 1..=3 {
        Border::Level(n).set(l, used.get(n - 1).copied().unwrap_or(0.0));
    }
}

/// The colour of a level's zone (culled: a dull red).
fn zone_color(level: Option<usize>) -> Color32 {
    match level {
        Some(0) => Color32::from_rgb(0x4e, 0x7a, 0x3c),
        Some(1) => Color32::from_rgb(0x3b, 0x66, 0x86),
        Some(2) => Color32::from_rgb(0x5f, 0x52, 0x8a),
        Some(_) => Color32::from_rgb(0x86, 0x66, 0x3b),
        None => Color32::from_rgb(0x6b, 0x34, 0x34),
    }
}

/// How the bar's screen heights map across it: 1 at its left, 0 at its right.
fn x_of(r: Rect, v: f32) -> f32 {
    r.left() + (1.0 - v.clamp(0.0, 1.0)) * r.width()
}

fn value_at(r: Rect, x: f32) -> f32 {
    1.0 - ((x - r.left()) / r.width().max(1.0)).clamp(0.0, 1.0)
}

fn percent(v: f32) -> String {
    let p = v * 100.0;
    if p >= 10.0 || p == 0.0 {
        format!("{p:.0}%")
    } else {
        format!("{p:.1}%")
    }
}

/// The bar, editing `l`; `camera` is how tall the Scene view's camera sees the object (a share
/// of the screen), when it's known. Whether it changed anything.
pub fn bar(ui: &mut Ui, l: &mut LodGroup, camera: Option<f32>, id: egui::Id) -> bool {
    let t = Tokens::get(ui.ctx());
    let before = *l;
    ui.add_space(4.0);
    // Above the bar: the camera's marker.
    let marker_h = 18.0;
    let bar_h = 34.0;
    let (outer, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), marker_h + bar_h), Sense::hover());
    let r = Rect::from_min_max(pos2(outer.left(), outer.top() + marker_h), outer.max);
    let painter = ui.painter_at(outer.expand(2.0));
    // The zones.
    let zs = zones(l);
    for z in &zs {
        let zr = Rect::from_x_y_ranges(x_of(r, z.from)..=x_of(r, z.to), r.y_range());
        if zr.width() <= 0.0 {
            continue;
        }
        painter.rect_filled(zr, 0.0, zone_color(z.level));
        let resp = ui.interact(zr, id.with(("zone", z.name.as_str())), Sense::click());
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Label, true, z.name.clone())
        });
        if zr.width() > 34.0 {
            let clip = painter.with_clip_rect(zr.shrink(2.0));
            clip.text(
                pos2(zr.left() + 5.0, zr.top() + 4.0),
                egui::Align2::LEFT_TOP,
                &z.name,
                egui::FontId::proportional(11.5),
                Color32::WHITE,
            );
            clip.text(
                pos2(zr.left() + 5.0, zr.bottom() - 4.0),
                egui::Align2::LEFT_BOTTOM,
                percent(z.from),
                egui::FontId::proportional(10.5),
                Color32::from_white_alpha(190),
            );
        }
        // A right-click: add a level, or remove this one.
        resp.context_menu(|ui| {
            if ui
                .add_enabled(borders(l).len() < 4, egui::Button::new("Add Level"))
                .clicked()
            {
                add_level(l);
                ui.close();
            }
            if let Some(n) = z.level.filter(|&n| n > 0)
                && ui.button(format!("Remove LOD {n}")).clicked()
            {
                remove_level(l, n);
                ui.close();
            }
        });
    }
    painter.rect_stroke(
        r,
        2.0,
        Stroke::new(1.0, t.separator),
        egui::StrokeKind::Inside,
    );
    // The borders, dragged.
    for b in borders(l) {
        let x = x_of(r, b.get(l));
        let hit = Rect::from_center_size(pos2(x, r.center().y), vec2(8.0, r.height()));
        let resp = ui
            .interact(hit, id.with(("border", b.label())), Sense::drag())
            .on_hover_cursor(CursorIcon::ResizeHorizontal);
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Slider, true, b.label()));
        if resp.dragged()
            && let Some(p) = resp.interact_pointer_pos()
        {
            drag_to(l, b, value_at(r, p.x));
        }
        let active = resp.hovered() || resp.dragged();
        painter.vline(
            x,
            r.y_range(),
            Stroke::new(if active { 3.0 } else { 2.0 }, t.text),
        );
    }
    // The camera: where it sees the object now.
    if let Some(h) = camera {
        let x = x_of(r, h);
        let c = t.accent;
        let top = outer.top() + 2.0;
        // A little camera: a body and a lens, over a line down through the bar.
        painter.rect_filled(
            Rect::from_min_size(pos2(x - 7.0, top), vec2(10.0, 8.0)),
            1.5,
            c,
        );
        painter.add(egui::Shape::convex_polygon(
            vec![
                pos2(x + 3.0, top + 4.0),
                pos2(x + 7.0, top + 1.0),
                pos2(x + 7.0, top + 7.0),
            ],
            c,
            Stroke::NONE,
        ));
        painter.vline(x, (top + 10.0)..=r.bottom(), Stroke::new(1.5, c));
        let label = format!("Camera {}", percent(h));
        let right = x < r.center().x;
        painter.text(
            pos2(if right { x + 11.0 } else { x - 11.0 }, top + 4.0),
            if right {
                egui::Align2::LEFT_CENTER
            } else {
                egui::Align2::RIGHT_CENTER
            },
            &label,
            egui::FontId::proportional(10.5),
            t.text_dim,
        );
        let mark = Rect::from_center_size(pos2(x, top + 4.0), vec2(14.0, 10.0));
        ui.interact(mark, id.with("camera"), Sense::click())
            .on_hover_text("How tall the Scene view's camera sees the object now")
            .widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Other,
                    true,
                    format!("Scene view camera: {}", percent(h)),
                )
            });
    }
    ui.add_space(2.0);
    ui.label(
        RichText::new("Drag the borders; right-click to add or remove a level.")
            .size(11.0)
            .color(t.text_dim),
    );
    *l != before
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zones_follow_the_borders_in_use() {
        let l = LodGroup::default();
        let names: Vec<String> = zones(&l).iter().map(|z| z.name.clone()).collect();
        assert_eq!(names, ["LOD 0", "LOD 1", "LOD 2", "LOD 3", "Culled"]);
        let z = zones(&l);
        assert_eq!((z[0].from, z[0].to), (1.0, 0.5));
        assert_eq!((z[4].from, z[4].to), (0.01, 0.0));
        let two = LodGroup {
            lod2: 0.0,
            lod3: 0.0,
            ..l
        };
        assert_eq!(zones(&two).len(), 3, "LOD 0, LOD 1, culled");
    }

    #[test]
    fn borders_stay_between_their_neighbours() {
        let mut l = LodGroup::default();
        drag_to(&mut l, Border::Level(2), 0.9);
        assert!(
            (l.lod2 - (0.5 - GAP)).abs() < 1e-6,
            "below LOD 1's: {}",
            l.lod2
        );
        drag_to(&mut l, Border::Level(2), -1.0);
        assert!(
            (l.lod2 - (0.1 + GAP)).abs() < 1e-6,
            "above LOD 3's: {}",
            l.lod2
        );
        drag_to(&mut l, Border::Cull, 0.0);
        assert!((l.cull - GAP).abs() < 1e-6, "above 0: {}", l.cull);
        drag_to(&mut l, Border::Level(1), 2.0);
        assert!((l.lod1 - (1.0 - GAP)).abs() < 1e-6, "below 1: {}", l.lod1);
        assert_eq!(l.level(0.3), Some(1), "what shows follows");
    }

    #[test]
    fn levels_are_added_and_removed() {
        let mut l = LodGroup::default();
        assert!(!add_level(&mut l), "three already");
        remove_level(&mut l, 2);
        assert_eq!(
            (l.lod1, l.lod2, l.lod3),
            (0.5, 0.1, 0.0),
            "LOD 3 became LOD 2"
        );
        assert!(add_level(&mut l));
        assert!(
            l.lod3 > l.cull && l.lod3 < l.lod2,
            "the new one last: {}",
            l.lod3
        );
    }
}
