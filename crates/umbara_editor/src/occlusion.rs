//! Window > Occlusion Culling, a tab beside the Inspector: how the scene's occlusion culling
//! is baked, what it holds, and the Bake button (see `umbara_runtime::occlusion`). The editor
//! does the baking.

use egui::{RichText, Ui, vec2};
use umbara_scene::Scene;
use umbara_scene::components::{MeshRenderer, OcclusionArea};

use crate::inspector;

/// What the tab asks the editor to do.
pub enum Action {
    Bake,
    Clear,
}

pub struct OcclusionPanel {
    /// The Scene view culled as a camera would be while the tab is open: the selected camera,
    /// or one where the Scene view is. On from the start (opening the tab is asking for it).
    pub visualize: bool,
    /// What the last bake said.
    pub last: Option<Result<String, String>>,
}

impl Default for OcclusionPanel {
    fn default() -> Self {
        OcclusionPanel {
            visualize: true,
            last: None,
        }
    }
}

/// What a scene has for occlusion culling: occluders, occludees and Occlusion Areas.
fn counts(scene: &Scene) -> (usize, usize, usize) {
    let (mut occluders, mut occludees, mut areas) = (0, 0, 0);
    for e in scene.walk() {
        if scene.has::<OcclusionArea>(e) {
            areas += 1;
        }
        if !scene.has::<MeshRenderer>(e) {
            continue;
        }
        let f = scene.statics(e);
        occluders += usize::from(f.occluder);
        occludees += usize::from(f.occludee);
    }
    (occluders, occludees, areas)
}

impl OcclusionPanel {
    /// The tab beside the Inspector, editing `scene`'s settings (`baked`: the bake's file, if
    /// any).
    /// `culled`: what the Scene view leaves out now (while it shows it).
    pub fn ui(
        &mut self,
        ui: &mut Ui,
        scene: &mut Scene,
        baked: Option<&str>,
        line: &crate::bake_state::BakeLine,
        culled: Option<usize>,
        camera: Option<&str>,
    ) -> Option<Action> {
        let t = crate::theme::Tokens::get(ui.ctx());
        let mut action = None;
        let (occluders, occludees, areas) = counts(scene);
        let o = &mut scene.settings.occlusion;
        inspector::tab_page(
            ui,
            "occlusion-tab",
            "Leaves out what can't be seen from where the camera is: from each cell of the \
             space cameras move in (the Occlusion Areas, or round everything static), what's \
             marked Static (Occludee) seen past what's marked Static (Occluder). Bake it again \
             after the scene changes.",
            |ui| {
                inspector::tab_section(ui, "Bake Settings", "settings", |ui| {
                    inspector::row(
                        ui,
                        "Cell Size",
                        false,
                        Some(
                            "Each cell's side, in meters: smaller, closer to what's really seen \
                             (more cells, a longer bake, a bigger file)",
                        ),
                        |ui| {
                            ui.add_sized(
                                ui.available_size(),
                                egui::DragValue::new(&mut o.cell_size)
                                    .range(1.0..=256.0)
                                    .speed(0.25)
                                    .suffix(" m"),
                            );
                        },
                    );
                    inspector::row(
                        ui,
                        "Resolution",
                        false,
                        Some(
                            "What each cell's corners see in each direction, in pixels: \
                             occluders thinner than a pixel there don't hide anything",
                        ),
                        |ui| {
                            crate::widgets::combo("occlusion-resolution")
                                .selected_text(format!("{0} × {0}", o.resolution))
                                .width(ui.available_width())
                                .show_ui(ui, |ui| {
                                    for r in [64, 128, 256, 512] {
                                        ui.selectable_value(
                                            &mut o.resolution,
                                            r,
                                            format!("{r} × {r}"),
                                        );
                                    }
                                });
                        },
                    );
                });
                inspector::tab_section(ui, "Bake", "eye-off", |ui| {
                    let text = |ui: &mut Ui, s: String| {
                        ui.label(RichText::new(s).color(t.text));
                    };
                    inspector::row(ui, "Occluders", false, None, |ui| {
                        text(ui, occluders.to_string());
                    });
                    inspector::row(ui, "Occludees", false, None, |ui| {
                        text(ui, occludees.to_string());
                    });
                    inspector::row(
                        ui,
                        "Occlusion Areas",
                        false,
                        Some("Where cameras move; none: round everything static"),
                        |ui| {
                            text(
                                ui,
                                if areas == 0 {
                                    "None".to_owned()
                                } else {
                                    areas.to_string()
                                },
                            );
                        },
                    );
                    inspector::row(ui, "Baked", false, baked, |ui| {
                        let shown = baked.map_or("Not yet: nothing is culled", |b| {
                            b.rsplit(['/', '\\']).next().unwrap_or(b)
                        });
                        ui.add(egui::Label::new(RichText::new(shown).color(t.text)).truncate());
                    });
                    crate::bake_state::line_ui(ui, line);
                    ui.add_space(6.0);
                    ui.checkbox(&mut self.visualize, "Visualize in the Scene view")
                        .on_hover_text(
                            "The Scene view leaves out what the selected camera wouldn't draw \
                             (outside its view, or hidden from its cell), or, with no camera \
                             selected, what a camera where the Scene view is wouldn't see",
                        );
                    if self.visualize
                        && let Some(n) = culled
                    {
                        let from = camera.map_or_else(
                            || "from where the Scene view is".to_owned(),
                            |c| format!("as {c} sees it"),
                        );
                        ui.label(
                            RichText::new(format!(
                                "Left out {from}: {n} object{}",
                                if n == 1 { "" } else { "s" }
                            ))
                            .size(11.5)
                            .color(t.text_dim),
                        );
                        ui.ctx()
                            .request_repaint_after(std::time::Duration::from_millis(250));
                    }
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
    use umbara_scene::components::StaticFlags;

    /// The tab counts the renderers marked occluders and occludees, and the areas.
    #[test]
    fn the_tab_counts_what_occlusion_culling_uses() {
        let mut scene = Scene::default_3d("t");
        assert_eq!(counts(&scene), (0, 0, 0));
        if let Some(cube) = scene.find("Cube") {
            scene.set_statics(cube, StaticFlags::ALL);
        }
        if let Some(ground) = scene.find("Ground") {
            scene.set_statics(
                ground,
                StaticFlags {
                    occludee: true,
                    ..StaticFlags::default()
                },
            );
        }
        let area = scene.spawn("Area", None);
        scene.insert(area, OcclusionArea::default());
        // Marked without a renderer: not counted.
        scene.set_statics(area, StaticFlags::ALL);
        assert_eq!(counts(&scene), (1, 2, 1));
    }
}
