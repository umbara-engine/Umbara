//! What the Lighting, Occlusion and Navigation tabs say of a scene's bakes: when one was
//! made and how big it is, and whether what it was baked from has changed since (for bakes
//! made since the editor started). And the Occlusion and Navigation tabs' bake buttons, with
//! how far along a bake running on its own thread is.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::SystemTime;

use umbara_scene::Scene;

/// A kind of bake.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BakeKind {
    Lightmaps,
    Occlusion,
    Navigation,
}

/// The bakes made since the editor started: what each was baked from, to tell when the scene
/// has moved on.
#[derive(Default)]
pub struct BakeState {
    /// Each kind's last bake: its file's GUID and what it was baked from.
    baked: HashMap<BakeKind, (String, u64)>,
    /// What each kind is baked from now, worked out at a version of the scene's history.
    now: HashMap<BakeKind, (u64, u64)>,
}

impl BakeState {
    /// A bake of `kind` was just made into `guid`, from `scene` as it is.
    pub fn baked(&mut self, kind: BakeKind, guid: &str, scene: &Scene) {
        self.baked_from(kind, guid, fingerprint(scene, kind));
    }

    /// A bake of `kind` was just made into `guid`, from the scene as it was when its
    /// [`fingerprint`] was `print` (as the bake started: it may have changed while it ran).
    pub fn baked_from(&mut self, kind: BakeKind, guid: &str, print: u64) {
        self.baked.insert(kind, (guid.to_owned(), print));
    }

    /// Whether what the bake `guid` of `kind` was made from has changed: `None` when it
    /// wasn't made since the editor started (no way to tell). `version`: the scene history's
    /// version, so the scene is looked at once per edit.
    pub fn outdated(
        &mut self,
        kind: BakeKind,
        guid: &str,
        scene: &Scene,
        version: u64,
    ) -> Option<bool> {
        let (baked_guid, then) = self.baked.get(&kind)?;
        if baked_guid != guid {
            return None;
        }
        let then = *then;
        let now = match self.now.get(&kind) {
            Some(&(v, print)) if v == version => print,
            _ => {
                let print = fingerprint(scene, kind);
                self.now.insert(kind, (version, print));
                print
            }
        };
        Some(now != then)
    }

    /// Another project or scene: its bakes weren't made here.
    pub fn clear(&mut self) {
        self.baked.clear();
        self.now.clear();
    }
}

/// What a bake of `kind` is made from, hashed: the entities it takes in (where they are, and
/// what about them it reads) and the scene's settings for it.
pub fn fingerprint(scene: &Scene, kind: BakeKind) -> u64 {
    use umbara_scene::components::{Collider, Light, MeshRenderer, RigidBody};
    use umbara_scene::navigation::{NavArea, NavLink, NavObstacle};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let text = |h: &mut std::collections::hash_map::DefaultHasher, v: &dyn std::fmt::Debug| {
        format!("{v:?}").hash(h);
    };
    for e in scene.walk() {
        if !scene.is_active(e) {
            continue;
        }
        let statics = scene.statics(e);
        let taken = match kind {
            BakeKind::Lightmaps => statics.lightmap || scene.has::<Light>(e),
            BakeKind::Occlusion => statics.occluder || statics.occludee,
            BakeKind::Navigation => {
                (scene.has::<Collider>(e) && !scene.has::<RigidBody>(e))
                    || scene.has::<NavArea>(e)
                    || scene.has::<NavLink>(e)
                    || scene.has::<NavObstacle>(e)
            }
        };
        if !taken {
            continue;
        }
        scene.id(e).0.hash(&mut h);
        for v in scene.global_matrix(e).to_cols_array() {
            v.to_bits().hash(&mut h);
        }
        match kind {
            BakeKind::Lightmaps => {
                text(&mut h, &scene.get_ref::<MeshRenderer>(e).as_deref());
                text(&mut h, &scene.get_ref::<Light>(e).as_deref());
            }
            BakeKind::Occlusion => {
                text(&mut h, &statics);
                text(
                    &mut h,
                    &scene.get_ref::<MeshRenderer>(e).map(|m| m.mesh.clone()),
                );
            }
            BakeKind::Navigation => {
                text(&mut h, &scene.get_ref::<Collider>(e).as_deref());
                text(&mut h, &scene.get_ref::<NavArea>(e).as_deref());
                text(&mut h, &scene.get_ref::<NavLink>(e).as_deref());
                text(&mut h, &scene.get_ref::<NavObstacle>(e).as_deref());
            }
        }
    }
    match kind {
        BakeKind::Lightmaps => {
            let mut s = scene.settings.lightmaps.clone();
            s.data = Default::default();
            text(&mut h, &s);
            text(&mut h, &scene.settings.lighting);
        }
        BakeKind::Occlusion => {
            let mut s = scene.settings.occlusion.clone();
            s.data = Default::default();
            text(&mut h, &s);
        }
        BakeKind::Navigation => {
            let mut s = scene.settings.navigation.clone();
            s.data = Default::default();
            text(&mut h, &s);
        }
    }
    h.finish()
}

/// What a tab says of a bake.
#[derive(Clone, Debug, Default)]
pub struct BakeLine {
    /// When it was made and how big it is (none: not baked, or its file is missing).
    pub text: Option<String>,
    /// What it was baked from has changed since.
    pub outdated: bool,
}

/// A bake's line: when it was made and how big it is, then, in amber, that the scene has
/// changed since.
pub fn line_ui(ui: &mut egui::Ui, line: &BakeLine) {
    let t = crate::theme::Tokens::get(ui.ctx());
    if let Some(text) = &line.text {
        ui.add_space(2.0);
        ui.label(egui::RichText::new(text).size(11.5).color(t.text_faint));
    }
    if line.outdated {
        ui.label(
            egui::RichText::new("⚠ The scene changed since this bake: bake again")
                .size(11.5)
                .color(t.warning),
        )
        .on_hover_text("Something the bake was made from moved or changed (or its settings did)");
    }
}

/// How far along a bake running on a thread of its own is, and whether it's to stop.
#[derive(Default)]
pub struct BakeProgress {
    done: AtomicUsize,
    total: AtomicUsize,
    cancel: AtomicBool,
}

impl BakeProgress {
    /// The bake has done `done` of `total`: whether it goes on.
    pub fn tell(&self, done: usize, total: usize) -> bool {
        self.done.store(done, Ordering::Relaxed);
        self.total.store(total, Ordering::Relaxed);
        !self.cancelled()
    }

    /// How far along it is, from 0 to 1.
    pub fn fraction(&self) -> f32 {
        let total = self.total.load(Ordering::Relaxed);
        if total == 0 {
            return 0.0;
        }
        (self.done.load(Ordering::Relaxed) as f32 / total as f32).min(1.0)
    }

    /// Stops it (as soon as it next tells how far along it is).
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

/// What a tab's bake buttons asked for.
pub enum Pressed {
    Bake,
    Clear,
    Cancel,
}

/// A tab's Bake and Clear buttons (Clear only with a bake made: `baked`), or, while a bake
/// runs (`baking`), how far along it is and Cancel; then what the last bake said.
pub fn buttons_ui(
    ui: &mut egui::Ui,
    baked: bool,
    baking: Option<&BakeProgress>,
    last: Option<&Result<String, String>>,
) -> Option<Pressed> {
    use egui::{RichText, vec2};
    let t = crate::theme::Tokens::get(ui.ctx());
    let mut pressed = None;
    if let Some(b) = baking {
        let fraction = b.fraction();
        ui.add(
            egui::ProgressBar::new(fraction)
                .desired_width(ui.available_width())
                .desired_height(8.0)
                .fill(t.accent),
        );
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let said = if b.cancelled() {
                "Cancelling…".to_owned()
            } else {
                format!("Baking: {:.0} %", fraction * 100.0)
            };
            ui.label(RichText::new(said).size(11.5).color(t.text_faint));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(!b.cancelled(), egui::Button::new("Cancel"))
                    .clicked()
                {
                    pressed = Some(Pressed::Cancel);
                }
            });
        });
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(100));
        return pressed;
    }
    ui.horizontal(|ui| {
        let w = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
        if ui
            .add_sized(vec2(w, 26.0), egui::Button::new("Bake"))
            .clicked()
        {
            pressed = Some(Pressed::Bake);
        }
        let clear = ui.add_enabled_ui(baked, |ui| {
            ui.add_sized(vec2(w, 26.0), egui::Button::new("Clear"))
        });
        if clear.inner.clicked() {
            pressed = Some(Pressed::Clear);
        }
    });
    match last {
        Some(Ok(text)) => {
            ui.add_space(4.0);
            ui.label(RichText::new(text).size(11.5).color(t.text_dim));
        }
        Some(Err(text)) => {
            ui.add_space(4.0);
            ui.label(RichText::new(text).size(11.5).color(t.danger));
        }
        None => {}
    }
    pressed
}

/// When a bake's file was made and how big it is: "baked 3 hours ago · 2.1 MB".
pub fn describe(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    let when = meta
        .modified()
        .ok()
        .map(|m| ago(m, SystemTime::now()))
        .unwrap_or_default();
    Some(format!("baked {when} · {}", size(meta.len())))
}

/// How long ago `then` was, from `now`, as people say it.
pub fn ago(then: SystemTime, now: SystemTime) -> String {
    let s = now.duration_since(then).map(|d| d.as_secs()).unwrap_or(0);
    let plural = |n: u64, unit: &str| format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" });
    match s {
        0..60 => "just now".to_owned(),
        60..3600 => plural(s / 60, "minute"),
        3600..86_400 => plural(s / 3600, "hour"),
        _ => plural(s / 86_400, "day"),
    }
}

/// Bytes as people read them.
pub fn size(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1024.0 * 1024.0 {
        format!("{:.1} MB", b / (1024.0 * 1024.0))
    } else if b >= 1024.0 {
        format!("{:.0} KB", b / 1024.0)
    } else {
        format!("{bytes} bytes")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn ages_read_as_words() {
        let now = SystemTime::now();
        assert_eq!(ago(now, now), "just now");
        assert_eq!(ago(now - Duration::from_secs(61), now), "1 minute ago");
        assert_eq!(ago(now - Duration::from_secs(3 * 3600), now), "3 hours ago");
        assert_eq!(
            ago(now - Duration::from_secs(2 * 86_400), now),
            "2 days ago"
        );
        assert_eq!(size(2_202_009), "2.1 MB");
    }

    #[test]
    fn moving_what_was_baked_outdates_the_bake() {
        use umbara_scene::components::{StaticFlags, Transform};
        let mut scene = Scene::default_3d("t");
        let wall = scene.spawn("Wall", None);
        scene.set_statics(
            wall,
            StaticFlags {
                occluder: true,
                ..Default::default()
            },
        );
        let mut state = BakeState::default();
        state.baked(BakeKind::Occlusion, "g", &scene);
        assert_eq!(
            state.outdated(BakeKind::Occlusion, "g", &scene, 1),
            Some(false)
        );
        assert_eq!(
            state.outdated(BakeKind::Occlusion, "other", &scene, 1),
            None
        );
        scene.set_transform(wall, Transform::from_position(glam::Vec3::X));
        assert_eq!(
            state.outdated(BakeKind::Occlusion, "g", &scene, 2),
            Some(true)
        );
        // Something the bake doesn't read: no change.
        let other = scene.spawn("Prop", None);
        scene.set_transform(other, Transform::from_position(glam::Vec3::Y));
        state.baked(BakeKind::Occlusion, "g", &scene);
        scene.set_transform(other, Transform::from_position(glam::Vec3::Z));
        assert_eq!(
            state.outdated(BakeKind::Occlusion, "g", &scene, 3),
            Some(false)
        );
    }
}
