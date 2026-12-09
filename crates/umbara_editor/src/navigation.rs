//! Window > Navigation, a tab beside the Inspector: the agent the scene's navmesh is baked
//! for, how finely, what's in it, the Bake button, and the navmesh shown in the Scene view
//! (see `umbara_runtime::navigation`).

use std::sync::Arc;

use egui::{RichText, Ui, vec2};
use umbara_nav::NavMesh;
use umbara_scene::Scene;
use umbara_scene::navigation::{NavAgent, NavArea, NavLink, NavObstacle};

use crate::inspector;

/// What the tab asks the editor to do.
pub enum Action {
    Bake,
    Clear,
}

pub struct NavigationPanel {
    /// The navmesh drawn over the Scene view while the tab is open.
    pub show: bool,
    /// What the last bake said.
    pub last: Option<Result<String, String>>,
    /// The scene's bake, read (by its GUID and the file's change time).
    pub mesh: Option<(String, Option<std::time::SystemTime>, Arc<NavMesh>)>,
    /// A bake that couldn't be read (said once).
    pub failed: Option<(String, Option<std::time::SystemTime>)>,
}

impl Default for NavigationPanel {
    fn default() -> Self {
        NavigationPanel {
            show: true,
            last: None,
            mesh: None,
            failed: None,
        }
    }
}

/// The scene's navigation components: agents, areas, links, obstacles.
fn counts(scene: &Scene) -> [usize; 4] {
    let mut n = [0; 4];
    for e in scene.walk() {
        n[0] += usize::from(scene.has::<NavAgent>(e));
        n[1] += usize::from(scene.has::<NavArea>(e));
        n[2] += usize::from(scene.has::<NavLink>(e));
        n[3] += usize::from(scene.has::<NavObstacle>(e));
    }
    n
}

fn drag(ui: &mut Ui, v: &mut f32, range: std::ops::RangeInclusive<f32>, speed: f64, suffix: &str) {
    ui.add_sized(
        ui.available_size(),
        egui::DragValue::new(v)
            .range(range)
            .speed(speed)
            .max_decimals(2)
            .suffix(suffix),
    );
}

impl NavigationPanel {
    /// The tab beside the Inspector, editing `scene`'s settings (`baked`: the bake's file, if
    /// any).
    pub fn ui(
        &mut self,
        ui: &mut Ui,
        scene: &mut Scene,
        baked: Option<&str>,
        line: &crate::bake_state::BakeLine,
        tags: &umbara_scene::tags::TagsAndLayers,
    ) -> Option<Action> {
        let t = crate::theme::Tokens::get(ui.ctx());
        let mut action = None;
        let [agents, areas, links, obstacles] = counts(scene);
        let polys = self.mesh.as_ref().map(|(.., m)| m.poly_count());
        let n = &mut scene.settings.navigation;
        inspector::tab_page(
            ui,
            "navigation-tab",
            "Where Nav Agents can walk: baked from the colliders that don't move (no Rigid \
             Body, or a static one), kept the agent's radius from walls, up steps and slopes \
             it can climb, under room it fits in. Nav Areas make ground cost more or unwalkable, \
             Nav Links join what can't be walked between, Nav Obstacles that carve cut it as \
             the game plays. Bake it again after the scene changes.",
            |ui| {
                inspector::tab_section(ui, "Agent", "route", |ui| {
                    inspector::row(
                        ui,
                        "Radius",
                        false,
                        Some("How far agents keep from walls"),
                        |ui| {
                            drag(ui, &mut n.agent_radius, 0.0..=10.0, 0.01, " m");
                        },
                    );
                    inspector::row(
                        ui,
                        "Height",
                        false,
                        Some("The room agents need above the ground"),
                        |ui| {
                            drag(ui, &mut n.agent_height, 0.1..=20.0, 0.01, " m");
                        },
                    );
                    inspector::row(
                        ui,
                        "Step Height",
                        false,
                        Some("The highest step agents climb"),
                        |ui| {
                            drag(ui, &mut n.max_climb, 0.0..=5.0, 0.01, " m");
                        },
                    );
                    inspector::row(
                        ui,
                        "Max Slope",
                        false,
                        Some("The steepest ground they walk"),
                        |ui| {
                            drag(ui, &mut n.max_slope, 0.0..=89.0, 0.5, "°");
                        },
                    );
                });
                inspector::tab_section(ui, "Bake Settings", "settings", |ui| {
                    inspector::row(
                        ui,
                        "Cell Size",
                        false,
                        Some(
                            "The ground is sampled in cells this wide: smaller follows walls \
                             more closely (a longer bake); about half the radius is a good start",
                        ),
                        |ui| drag(ui, &mut n.cell_size, 0.02..=2.0, 0.005, " m"),
                    );
                    inspector::row(ui, "Cell Height", false, Some("And this tall"), |ui| {
                        drag(ui, &mut n.cell_height, 0.02..=1.0, 0.005, " m");
                    });
                    inspector::row(
                        ui,
                        "Tile Size",
                        false,
                        Some(
                            "Cells along a tile's side: an obstacle that moves bakes its tiles again",
                        ),
                        |ui| {
                            ui.add_sized(
                                ui.available_size(),
                                egui::DragValue::new(&mut n.tile_size)
                                    .range(16..=512)
                                    .speed(1.0),
                            );
                        },
                    );
                    inspector::row(
                        ui,
                        "Min Region Area",
                        false,
                        Some("Islands smaller than this are left out"),
                        |ui| drag(ui, &mut n.min_region_area, 0.0..=100.0, 0.05, " m²"),
                    );
                    inspector::row(
                        ui,
                        "Layers",
                        false,
                        Some("The collider layers walked on (and in the way)"),
                        |ui| {
                            inspector::layer_mask_combo(
                                ui,
                                &mut n.layers,
                                egui::Id::new("navigation-layers"),
                                tags,
                            );
                        },
                    );
                });
                inspector::tab_section(ui, "Bake", "route", |ui| {
                    let text = |ui: &mut Ui, s: String| {
                        ui.label(RichText::new(s).color(t.text));
                    };
                    inspector::row(ui, "In the Scene", false, None, |ui| {
                        text(
                            ui,
                            format!(
                                "{agents} agents, {areas} areas, {links} links, {obstacles} obstacles"
                            ),
                        );
                    });
                    inspector::row(ui, "Baked", false, baked, |ui| {
                        let shown =
                            baked.map_or("Not yet: agents have nowhere to walk".to_owned(), |b| {
                                let name = b.rsplit(['/', '\\']).next().unwrap_or(b);
                                match polys {
                                    Some(p) => format!("{name} ({p} polygons)"),
                                    None => name.to_owned(),
                                }
                            });
                        ui.add(egui::Label::new(RichText::new(shown).color(t.text)).truncate());
                    });
                    crate::bake_state::line_ui(ui, line);
                    ui.add_space(6.0);
                    ui.checkbox(&mut self.show, "Show the navmesh in the Scene view")
                        .on_hover_text(
                            "Where agents can walk, drawn over the ground (its edges against \
                             walls brighter), the links and agents' paths as the game plays",
                        );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let w = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
                        if ui
                            .add_sized(vec2(w, 26.0), egui::Button::new("Bake"))
                            .clicked()
                        {
                            action = Some(Action::Bake);
                        }
                        let clear = ui.add_enabled_ui(baked.is_some(), |ui| {
                            ui.add_sized(vec2(w, 26.0), egui::Button::new("Clear"))
                        });
                        if clear.inner.clicked() {
                            action = Some(Action::Clear);
                        }
                    });
                    match &self.last {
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
                });
            },
        );
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tab_counts_the_navigation_components() {
        let mut scene = Scene::default_3d("t");
        assert_eq!(counts(&scene), [0; 4]);
        let a = scene.spawn("Agent", None);
        scene.insert(a, NavAgent::default());
        let b = scene.spawn("Mud", None);
        scene.insert(b, NavArea::default());
        scene.insert(b, NavObstacle::default());
        assert_eq!(counts(&scene), [1, 1, 0, 1]);
    }
}
