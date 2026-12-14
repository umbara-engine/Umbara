//! Impostors (Window > Impostor Generator, `umbara-cli impostor`): a model or prefab, or an
//! entity of the scene, captured from around it ([`umbara_render::impostor`]) and saved as a
//! prefab that shows it as it is up close and as one card facing the camera far away.
//!
//! What it makes, beside each other (beside an earlier one, as `Tree Impostor 1`; or, with
//! *Replace*, over it, keeping its files' GUIDs so what uses it shows the new one):
//!
//! ```text
//! Tree Impostor.uprefab      LOD Group: LOD 0 the original, LOD 1 the card
//! Tree Impostor/Color.png    the views' colours
//!               Normals.png  their normals (linear)
//!               Impostor.umat
//! ```
//!
//! The card is the built-in `impostor` mesh, placed at the model's centre and scaled to its
//! radius, with a material of the built-in `impostor` shader. Its shadow is the card turned
//! to the light, showing the view from it.

use std::path::{Path, PathBuf};

use glam::Vec3;
use umbara_assets::material::{SurfaceMode, TextureKind, TextureWrap};
use umbara_assets::shader::{PropertyValue, ShaderDecl};
use umbara_assets::{AssetCache, AssetDb, AssetKind, MaterialData, TextureImport};
use umbara_render::impostor::{self, AtlasLayout, ImpostorPart};
use umbara_render::wgpu;
use umbara_scene::components::{
    Camera, EntityId, Light, LightKind, LodGroup, MaterialRef, MeshRef, MeshRenderer, Transform,
};
use umbara_scene::prefab::Prefab;
use umbara_scene::{Entity, Scene};

use crate::viewport::{Assets, Gpu};

/// How an impostor is made.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImpostorSettings {
    /// The atlas' side, in pixels (each of the two).
    pub resolution: u32,
    /// Directions from below to above, and round the vertical.
    pub latitudes: u32,
    pub longitudes: u32,
    /// The share of the screen's height below which the card takes over.
    pub lod: f32,
    /// Below this, neither is drawn.
    pub cull: f32,
    pub normal_strength: f32,
    /// Alpha below this is a hole in the card.
    pub cutoff: f32,
    pub view_smoothing: f32,
    /// Made over the last one of its name (its prefab and folder), keeping their GUIDs.
    pub replace: bool,
}

impl Default for ImpostorSettings {
    fn default() -> Self {
        ImpostorSettings {
            resolution: 2048,
            latitudes: 5,
            longitudes: 8,
            lod: 0.2,
            cull: 0.01,
            normal_strength: 1.0,
            cutoff: 0.5,
            view_smoothing: 0.5,
            replace: false,
        }
    }
}

impl ImpostorSettings {
    pub fn layout(&self) -> AtlasLayout {
        AtlasLayout::new(self.resolution, self.latitudes, self.longitudes)
    }

    /// What's wrong with them, if anything.
    pub fn check(&self) -> Result<(), String> {
        self.layout().check()?;
        if !(self.cull >= 0.0 && self.cull < self.lod && self.lod < 1.0) {
            return Err(
                "the card takes over below a screen height (under 1) above the culling's"
                    .to_owned(),
            );
        }
        Ok(())
    }
}

/// What was made.
#[derive(Clone, Debug)]
pub struct Generated {
    pub prefab: PathBuf,
    pub folder: PathBuf,
    pub layout: AtlasLayout,
    /// The share of the atlas the model covers (0 to 1).
    pub coverage: f32,
    pub radius: f32,
}

/// The source as a prefab: a model's own (its nodes, following its file), or a prefab's.
pub fn source_prefab(
    db: &AssetDb,
    cache: &mut AssetCache,
    guid: &str,
) -> Result<(String, Prefab), String> {
    let path = db.path(guid).ok_or("there's no such asset")?.to_owned();
    let name = path
        .file_stem()
        .map_or_else(|| "Model".to_owned(), |n| n.to_string_lossy().into_owned());
    let prefab = match AssetKind::of(&path) {
        AssetKind::Model => {
            let model = cache.model(db, guid)?;
            crate::preview::model_prefab(guid, &name, &model)
        }
        AssetKind::Prefab => {
            let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
            Prefab::from_ron(guid, &text)?
        }
        _ => {
            return Err(format!(
                "{} is neither a model nor a prefab",
                path.display()
            ));
        }
    };
    Ok((name, prefab))
}

/// What an impostor is captured from: a model or prefab of the project (what it makes holds an
/// instance of it), or a copy of an entity of the scene and what's under it.
pub struct Captured {
    pub name: String,
    prefab: Prefab,
    /// From the project: placed as an instance of it.
    linked: bool,
}

impl Captured {
    /// The project's model or prefab `guid`.
    pub fn asset(db: &AssetDb, cache: &mut AssetCache, guid: &str) -> Result<Captured, String> {
        let (name, prefab) = source_prefab(db, cache, guid)?;
        Ok(Captured {
            name,
            prefab,
            linked: true,
        })
    }

    /// `e` of `scene` and what's under it, as they are (prefab instances inside it stay
    /// instances).
    pub fn entity(scene: &Scene, e: Entity) -> Captured {
        let (data, _) = umbara_scene::prefab::make(scene, e);
        Captured {
            name: scene.name(e),
            prefab: Prefab::new("", data),
            linked: false,
        }
    }

    /// It, placed under `parent` in `scene`: its top entity.
    fn place(&self, scene: &mut Scene, parent: Option<Entity>) -> Option<Entity> {
        if self.linked {
            umbara_scene::prefab::instantiate(scene, &self.prefab, parent, None)
        } else {
            scene
                .paste(&self.prefab.data, parent, None)
                .first()
                .copied()
        }
    }
}

/// What of `root` is captured: its active Mesh Renderers (a LOD Group's first level only),
/// where they are under it, with their materials' colour, maps, cutout and sides (its
/// shader's main colour, texture and normal map: Standard's, or a shader's own).
pub fn parts(
    scene: &Scene,
    root: Entity,
    db: &AssetDb,
    cache: &mut AssetCache,
) -> Vec<ImpostorPart> {
    let to_root = scene.global_matrix(root).inverse();
    // Under a LOD Group, only LOD 0 counts.
    let mut skipped = std::collections::HashSet::new();
    for e in scene.subtree(root) {
        if scene.get::<LodGroup>(e).is_some_and(|l| l.enabled) {
            for c in scene.children(e).into_iter().skip(1) {
                skipped.extend(scene.subtree(c));
            }
        }
    }
    let mut out = Vec::new();
    for e in scene.subtree(root) {
        if skipped.contains(&e) || !scene.active_in_hierarchy(e) {
            continue;
        }
        let Some(r) = scene.get::<MeshRenderer>(e) else {
            continue;
        };
        if !r.enabled || r.mesh.is_none() {
            continue;
        }
        let Some(mesh) = cache.mesh(db, &r.mesh.0) else {
            continue;
        };
        let m = cache.material(db, &r.material.0).unwrap_or_default();
        // Its shader's main colour, texture and normal map (Standard's, or a shader's own).
        let decl = cache.shader(db, &m.shader).ok();
        let role = |f: fn(&ShaderDecl) -> Option<&str>, standard: &str| {
            decl.as_deref().and_then(f).unwrap_or(standard).to_owned()
        };
        let main_color = role(ShaderDecl::main_color, "base_color");
        let main_texture = role(ShaderDecl::main_texture, "base_map");
        let normal_texture = role(ShaderDecl::normal_texture, "normal_map");
        let base = m.color(&main_color, [1.0; 4]);
        let lin = umbara_render::srgb_to_linear;
        let tint = r.color.to_array().map(lin);
        let color = [
            lin(base[0]) * tint[0],
            lin(base[1]) * tint[1],
            lin(base[2]) * tint[2],
            base[3],
        ];
        let image = |cache: &mut AssetCache, name: &str| {
            let t = m.texture(name);
            (!t.is_empty()).then(|| cache.image(db, t)).flatten()
        };
        let base_map = image(cache, &main_texture);
        let normal_map = image(cache, &normal_texture);
        let cutoff = match m.surface {
            SurfaceMode::Cutout => Some(m.cutoff),
            SurfaceMode::Opaque => None,
            // See-through surfaces: what's mostly there.
            _ => Some(0.5),
        };
        out.push(ImpostorPart {
            mesh,
            matrix: to_root * scene.global_matrix(e),
            color,
            base_map,
            normal_map,
            normal_scale: m.float("normal_scale", 1.0),
            cutoff,
            double_sided: m.double_sided,
        });
    }
    out
}

/// Makes the impostor of `source` into `dir` (the project's): its atlases, material and
/// prefab.
pub fn generate(
    db: &mut AssetDb,
    cache: &mut AssetCache,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    source: &Captured,
    dir: &Path,
    settings: &ImpostorSettings,
) -> Result<Generated, String> {
    settings.check()?;
    let name = &source.name;
    // The source alone, where it is in its own space.
    let mut scratch = Scene::new("impostor");
    let root = source
        .place(&mut scratch, None)
        .ok_or("there's nothing in it")?;
    scratch.set_transform(root, Transform::default());
    let parts = parts(&scratch, root, db, cache);
    let baked = impostor::bake(device, queue, &parts, settings.layout())?;
    // The files, beside each other: the folder and the prefab of one name, over the last ones
    // or beside them.
    let base = format!("{name} Impostor");
    let stem = if settings.replace {
        base.clone()
    } else {
        (0..)
            .map(|n| {
                if n == 0 {
                    base.clone()
                } else {
                    format!("{base} {n}")
                }
            })
            .find(|s| !dir.join(s).exists() && !dir.join(format!("{s}.uprefab")).exists())
            .unwrap_or_else(|| base.clone())
    };
    let folder = dir.join(&stem);
    std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let write = |file: &str, bytes: Vec<u8>| -> Result<PathBuf, String> {
        let p = folder.join(file);
        umbara_assets::write_atomic(&p, bytes).map_err(|e| format!("{}: {e}", p.display()))?;
        Ok(p)
    };
    let color = write("Color.png", umbara_assets::pak::encode_png(&baked.color)?)?;
    let normals = write(
        "Normals.png",
        umbara_assets::pak::encode_png(&baked.normals)?,
    )?;
    db.refresh();
    let guid_of = |db: &AssetDb, p: &Path| {
        db.guid(p)
            .map(str::to_owned)
            .ok_or_else(|| format!("{} isn't an asset", p.display()))
    };
    let (color_guid, normal_guid) = (guid_of(db, &color)?, guid_of(db, &normals)?);
    // No mipmaps (they'd mix neighbouring views), never repeated; the normals are numbers.
    let atlas = |kind| TextureImport {
        kind,
        mipmaps: false,
        wrap: TextureWrap::Clamp,
        max_size: 0,
        ..TextureImport::default()
    };
    db.set_texture_import(&color_guid, atlas(TextureKind::Color))?;
    db.set_texture_import(&normal_guid, atlas(TextureKind::Data))?;
    let layout = baked.layout;
    let mut material = MaterialData {
        shader: umbara_assets::shader::IMPOSTOR.to_owned(),
        surface: SurfaceMode::Cutout,
        cutoff: settings.cutoff,
        ..MaterialData::default()
    };
    let p = &mut material.properties;
    p.insert("color_atlas".into(), PropertyValue::Texture(color_guid));
    p.insert("normal_atlas".into(), PropertyValue::Texture(normal_guid));
    p.insert(
        "atlas".into(),
        PropertyValue::Vector([
            layout.columns as f32,
            layout.tile as f32 / layout.resolution as f32,
            layout.latitudes as f32,
            layout.longitudes as f32,
        ]),
    );
    p.insert(
        "texel".into(),
        PropertyValue::Float(1.0 / layout.resolution as f32),
    );
    p.insert(
        "normal_strength".into(),
        PropertyValue::Float(settings.normal_strength),
    );
    p.insert(
        "view_smoothing".into(),
        PropertyValue::Float(settings.view_smoothing),
    );
    let mat_path = write("Impostor.umat", material.to_ron()?.into_bytes())?;
    db.refresh();
    let mat_guid = guid_of(db, &mat_path)?;
    // The prefab: the original as LOD 0, the card as LOD 1.
    let mut s = Scene::new("impostor");
    let top = s.spawn(&base, None);
    s.insert(
        top,
        LodGroup {
            enabled: true,
            lod1: settings.lod,
            lod2: 0.0,
            lod3: 0.0,
            cull: settings.cull,
        },
    );
    let original = source
        .place(&mut s, Some(top))
        .ok_or("there's nothing in it")?;
    s.set_name(original, "Original");
    s.set_transform(original, Transform::default());
    let card = s.spawn("Impostor", Some(top));
    s.set_transform(
        card,
        Transform {
            position: baked.center,
            scale: Vec3::splat(baked.radius),
            ..Transform::default()
        },
    );
    s.insert(
        card,
        MeshRenderer {
            mesh: MeshRef::new("builtin:impostor"),
            material: MaterialRef::new(mat_guid),
            ..MeshRenderer::default()
        },
    );
    let (data, _) = umbara_scene::prefab::make(&s, top);
    let prefab = dir.join(format!("{stem}.uprefab"));
    let text = umbara_scene::data_to_ron(&data)?;
    umbara_assets::write_atomic(&prefab, text).map_err(|e| format!("{}: {e}", prefab.display()))?;
    db.refresh();
    Ok(Generated {
        prefab,
        folder,
        layout,
        coverage: baked.coverage,
        radius: baked.radius,
    })
}

/// What the Impostor Generator captures.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum Source {
    #[default]
    None,
    /// A model or prefab of the project (its GUID).
    Asset(String),
    /// An entity of the open scene, and what's under it.
    Entity(EntityId),
}

/// Window > Impostor Generator: a model, prefab or entity (picked, or dragged in from the
/// Project panel or the Hierarchy), how to capture it, and Generate.
#[derive(Default)]
pub struct ImpostorWindow {
    pub open: bool,
    pub source: Source,
    pub settings: ImpostorSettings,
    choosing: bool,
    /// What the last Generate said, and the atlas it made (shown).
    last: Option<Result<Generated, String>>,
    atlas: Option<egui::TextureHandle>,
}

/// What the window asks the editor to do.
pub enum WindowAction {
    /// Generate with the GPU (the editor has it).
    Generate,
    /// Show the made prefab in the Project panel.
    Reveal(PathBuf),
}

/// What the window draws with: the project's assets, the GPU (for the preview), and the open
/// scene with its version (what an entity source is, and when it changed).
pub struct WindowContext<'a, 'b> {
    pub assets: &'a mut Assets<'b>,
    pub gpu: Option<&'a mut Gpu>,
    pub scene: &'a Scene,
    pub scene_version: u64,
}

impl ImpostorWindow {
    /// Opens it on `guid`.
    pub fn open_on(&mut self, guid: &str) {
        self.open = true;
        self.source = Source::Asset(guid.to_owned());
        self.last = None;
        self.atlas = None;
    }

    /// The result of a Generate, to show.
    pub fn finished(&mut self, ctx: &egui::Context, result: Result<Generated, String>) {
        self.atlas = result
            .as_ref()
            .ok()
            .and_then(|g| std::fs::read(g.folder.join("Color.png")).ok())
            .and_then(|bytes| umbara_assets::pak::decode_image(&bytes).ok())
            .map(|img| {
                let small = umbara_assets::import::fit_size(img, 512);
                let image = egui::ColorImage::from_rgba_unmultiplied(
                    [small.width as usize, small.height as usize],
                    &small.rgba,
                );
                ctx.load_texture("impostor-atlas", image, egui::TextureOptions::LINEAR)
            });
        self.last = Some(result);
    }

    /// What the source is called, and its icon (`None`: there's none, or it's gone).
    fn source_label(&self, db: &AssetDb, scene: &Scene) -> Option<(String, &'static str)> {
        match &self.source {
            Source::None => None,
            Source::Asset(guid) => {
                let path = db.path(guid)?;
                let icon = if AssetKind::of(path) == AssetKind::Prefab {
                    "package"
                } else {
                    "box"
                };
                Some((path.file_name()?.to_string_lossy().into_owned(), icon))
            }
            Source::Entity(id) => Some((scene.name(scene.entity(*id)?), "list-tree")),
        }
    }

    pub fn ui(&mut self, ctx: &egui::Context, w: WindowContext) -> Option<WindowAction> {
        use crate::theme::Tokens;
        use egui::{RichText, vec2};
        if !self.open {
            return None;
        }
        let t = Tokens::get(ctx);
        let mut open = true;
        let mut action = None;
        let WindowContext {
            assets,
            gpu,
            scene,
            scene_version,
        } = w;
        let shown = self.source_label(assets.db, scene);
        // In the middle, clear of the Hierarchy and the Project panel (what's dragged onto it
        // comes from there).
        egui::Window::new("Impostor Generator")
            .open(&mut open)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .default_width(460.0)
            .resizable(false)
            .collapsible(false)
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(
                        "Captures a model, a prefab or an entity of the scene from around it and \
                         makes a prefab that shows it as it is up close and as one card facing \
                         the camera far away.",
                    )
                    .size(11.5)
                    .color(t.text_faint),
                );
                ui.add_space(6.0);
                let s = &mut self.settings;
                egui::Grid::new("impostor-grid")
                    .num_columns(2)
                    .spacing(vec2(12.0, 6.0))
                    .show(ui, |ui| {
                        ui.label("Source").on_hover_text(
                            "A model or prefab of the project, or an entity of the scene (and \
                             what's under it): picked here, or dragged in from the Project \
                             panel or the Hierarchy",
                        );
                        let (text, icon) =
                            shown.clone().unwrap_or_else(|| ("None".to_owned(), "box"));
                        let resp = ui.add(
                            egui::Button::image_and_text(
                                crate::icons::image(icon, 13.0, t.icon),
                                text,
                            )
                            .min_size(vec2(220.0, 0.0)),
                        );
                        if resp.clicked() {
                            self.choosing = true;
                        }
                        if let Some(dropped) = dropped_source(ui, &resp, assets.db) {
                            self.source = dropped;
                            self.last = None;
                            self.atlas = None;
                        }
                        ui.end_row();

                        ui.label("Atlas size");
                        crate::widgets::combo("impostor-resolution")
                            .selected_text(format!("{0} × {0}", s.resolution))
                            .show_ui(ui, |ui| {
                                for r in [512, 1024, 2048, 4096, 8192] {
                                    ui.selectable_value(&mut s.resolution, r, format!("{r} × {r}"));
                                }
                            });
                        ui.end_row();

                        let mut lats = s.latitudes as f32;
                        ui.label("Latitudes").on_hover_text(
                            "Directions from straight below to straight above. 1: round the \
                             horizon only, the card upright (for what's seen from the ground: \
                             each view gets more of the atlas)",
                        );
                        crate::widgets::slider(ui, &mut lats, 1.0..=32.0, 0);
                        s.latitudes = lats.round() as u32;
                        ui.end_row();

                        let mut lons = s.longitudes as f32;
                        ui.label("Longitudes")
                            .on_hover_text("Directions round the vertical");
                        crate::widgets::slider(ui, &mut lons, 2.0..=64.0, 0);
                        s.longitudes = lons.round() as u32;
                        ui.end_row();

                        ui.label("Card below").on_hover_text(
                            "The share of the screen's height below which the card takes over",
                        );
                        crate::widgets::slider(ui, &mut s.lod, 0.02..=0.9, 2);
                        ui.end_row();

                        ui.label("Culled below");
                        let top = (s.lod - 0.001).max(0.0);
                        crate::widgets::slider(ui, &mut s.cull, 0.0..=top, 3);
                        ui.end_row();

                        ui.label("Normal strength")
                            .on_hover_text("0: the card's flat normal; 1: the captured normals");
                        crate::widgets::slider(ui, &mut s.normal_strength, 0.0..=2.0, 2);
                        ui.end_row();

                        ui.label("Cutout");
                        crate::widgets::slider(ui, &mut s.cutoff, 0.0..=1.0, 2);
                        ui.end_row();

                        ui.label("View smoothing").on_hover_text(
                            "0: the nearest view; 1: the four nearest blended across their whole \
                             interval",
                        );
                        crate::widgets::slider(ui, &mut s.view_smoothing, 0.0..=1.0, 2);
                        ui.end_row();

                        ui.label("Replace").on_hover_text(
                            "Made over the last impostor of this name, keeping its GUIDs: what \
                             uses it shows the new one. Off: made beside it",
                        );
                        ui.checkbox(&mut s.replace, "");
                        ui.end_row();
                    });
                // What the atlas will be.
                let l = s.layout();
                let summary = match s.check() {
                    Ok(()) => RichText::new(format!(
                        "{} views of {} pixels · {:.0}% of the atlas used · about {} MB of video \
                         memory",
                        l.views(),
                        l.tile.saturating_sub(4),
                        l.occupancy() * 100.0,
                        (u64::from(l.resolution).pow(2) * 8) >> 20
                    ))
                    .color(t.text_faint),
                    Err(e) => RichText::new(e).color(t.warning),
                };
                ui.add_space(4.0);
                ui.label(summary.size(11.5));
                // The source inside the directions it's captured from.
                let (latitudes, longitudes) = (s.latitudes, s.longitudes);
                let sphere = directions_area(ui);
                let preview = gpu.and_then(|g| {
                    let key = (&self.source, scene_version, assets.cache.generation());
                    preview(ui, &sphere, g, assets, scene, &self.source, key)
                });
                directions(ui, &sphere, latitudes, longitudes, preview);
                ui.add_space(6.0);
                let can = shown.is_some() && self.settings.check().is_ok();
                let generate = ui.add_enabled_ui(can, |ui| {
                    ui.add_sized(
                        vec2(ui.available_width(), 30.0),
                        egui::Button::new(RichText::new("Generate").size(13.0)),
                    )
                });
                if generate.inner.clicked() {
                    action = Some(WindowAction::Generate);
                }
                match &self.last {
                    Some(Ok(g)) => {
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            let name = g
                                .prefab
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            ui.label(
                                RichText::new(format!(
                                    "Made {name} ({:.0}% of the atlas covered)",
                                    g.coverage * 100.0
                                ))
                                .color(t.success),
                            );
                            if ui.small_button("Show").clicked() {
                                action = Some(WindowAction::Reveal(g.prefab.clone()));
                            }
                        });
                        if let Some(tex) = &self.atlas {
                            ui.add(egui::Image::new(tex).max_size(vec2(300.0, 300.0)));
                        }
                    }
                    Some(Err(e)) => {
                        ui.label(RichText::new(e).color(t.danger));
                    }
                    None => {}
                }
            });
        self.open = open;
        if self.choosing {
            let choices: Vec<crate::asset_chooser::Choice> = assets
                .db
                .all()
                .iter()
                .filter(|a| matches!(a.kind, AssetKind::Model | AssetKind::Prefab))
                .map(|a| crate::asset_chooser::Choice {
                    value: a.guid.clone(),
                    name: a.name(),
                    path: Some(a.path.clone()),
                    icon: None,
                })
                .collect();
            let current = match &self.source {
                Source::Asset(g) => g.clone(),
                _ => String::new(),
            };
            let picked = egui::Area::new(egui::Id::new("impostor-chooser-host"))
                .show(ctx, |ui| {
                    crate::asset_chooser::show_list(
                        ui,
                        egui::Id::new("impostor-source"),
                        "Model or prefab",
                        "box",
                        &current,
                        &choices,
                        &mut self.choosing,
                    )
                })
                .inner;
            if let Some(g) = picked {
                self.source = Source::Asset(g);
                self.last = None;
                self.atlas = None;
            }
        }
        action
    }
}

/// A source dragged onto `resp`: an entity from the Hierarchy, or a model or prefab from the
/// Project panel (outlined while it's held over it).
fn dropped_source(ui: &egui::Ui, resp: &egui::Response, db: &AssetDb) -> Option<Source> {
    use crate::hierarchy::EntityDrag;
    use crate::project_browser::AssetDrag;
    let t = crate::theme::Tokens::get(ui.ctx());
    let entity = resp
        .dnd_hover_payload::<EntityDrag>()
        .and_then(|p| p.0.first().copied())
        .map(Source::Entity);
    let asset = resp.dnd_hover_payload::<AssetDrag>().map(|p| {
        let fits = matches!(AssetKind::of(&p.0), AssetKind::Model | AssetKind::Prefab);
        db.guid(&p.0)
            .filter(|_| fits)
            .map(|g| Source::Asset(g.to_owned()))
    });
    let (held, fits) = match (entity, asset) {
        (Some(e), _) => (Some(e), true),
        (None, Some(a)) => {
            let fits = a.is_some();
            (a, fits)
        }
        (None, None) => return None,
    };
    ui.painter().rect_stroke(
        resp.rect.expand(1.0),
        4.0,
        egui::Stroke::new(1.5, if fits { t.accent } else { t.danger }),
        egui::StrokeKind::Outside,
    );
    let released = crate::widgets::dropped::<EntityDrag>(resp).is_some()
        || crate::widgets::dropped::<AssetDrag>(resp).is_some();
    held.filter(|_| released)
}

/// Where the capture directions are drawn: the row, and the sphere's centre and radius.
struct Sphere {
    rect: egui::Rect,
    center: egui::Pos2,
    radius: f32,
}

/// How far down the directions (and the preview) are seen from, in radians.
const TILT: f32 = 0.35;

fn directions_area(ui: &mut egui::Ui) -> Sphere {
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), 200.0),
        egui::Sense::hover(),
    );
    Sphere {
        rect,
        center: rect.center(),
        radius: rect.height() * 0.45,
    }
}

/// The source rendered as the directions are seen (from a little above, in front), inside the
/// sphere, without a background: its texture, once drawn (again only when what it shows
/// changes: `key`).
fn preview(
    ui: &egui::Ui,
    sphere: &Sphere,
    gpu: &mut Gpu,
    assets: &mut Assets,
    scene: &Scene,
    source: &Source,
    key: impl std::hash::Hash,
) -> Option<egui::TextureId> {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut h);
    let version = h.finish();
    let side = (sphere.radius * 2.0 * ui.ctx().pixels_per_point()).round() as u32;
    let px = [side.max(8); 2];
    const KEY: &str = "impostor-preview";
    if let Some(tex) = gpu.thumbnail_ready(KEY, version, px) {
        return Some(tex);
    }
    let mut s = Scene::new("Impostor Preview");
    let captured = match source {
        Source::None => return None,
        Source::Asset(guid) => Captured::asset(assets.db, assets.cache, guid).ok()?,
        Source::Entity(id) => Captured::entity(scene, scene.entity(*id)?),
    };
    let root = captured.place(&mut s, None)?;
    // Where it is in its own space, as it's captured.
    s.set_transform(root, Transform::default());
    let (center, radius) = crate::preview::bounds(&s, assets).done()?;
    let sun = s.spawn("Sun", None);
    s.insert(
        sun,
        Light {
            kind: LightKind::Directional,
            intensity: 1.2,
            ..Default::default()
        },
    );
    s.set_transform(
        sun,
        Transform {
            rotation: glam::Quat::from_rotation_x(-TILT)
                * glam::Quat::from_euler(glam::EulerRot::YXZ, 0.6, -0.7, 0.0),
            ..Default::default()
        },
    );
    // The bounding sphere's outline a little inside the picture's edge.
    let fov = 30.0f32;
    let distance = radius / (fov.to_radians() * 0.5).sin() * 1.12;
    let cam = s.spawn("Camera", None);
    s.insert(
        cam,
        Camera {
            field_of_view: fov,
            near: (distance - radius * 1.5).max(distance * 0.001),
            far: distance + radius * 2.0,
            ..Default::default()
        },
    );
    s.set_transform(
        cam,
        Transform {
            position: center + Vec3::new(0.0, TILT.sin(), TILT.cos()) * distance,
            rotation: glam::Quat::from_rotation_x(-TILT),
            ..Default::default()
        },
    );
    gpu.thumbnail(KEY, version, &s, assets, px, true)
}

/// The capture directions, seen from a little above: front ones bright, back ones faint,
/// round the source's `preview` (back ones behind it).
fn directions(
    ui: &mut egui::Ui,
    sphere: &Sphere,
    latitudes: u32,
    longitudes: u32,
    preview: Option<egui::TextureId>,
) {
    let t = crate::theme::Tokens::get(ui.ctx());
    let painter = ui.painter_at(sphere.rect);
    let (c, r) = (sphere.center, sphere.radius);
    let mut front = Vec::new();
    for lat in 0..latitudes.clamp(1, 32) {
        for lon in 0..longitudes.clamp(2, 64) {
            let d = impostor::capture_direction(lat, lon, latitudes, longitudes);
            // Turned towards the viewer a little, about the horizontal.
            let y = d.y * TILT.cos() - d.z * TILT.sin();
            let z = d.y * TILT.sin() + d.z * TILT.cos();
            let p = c + egui::vec2(d.x * r, -y * r);
            if z >= 0.0 {
                front.push(p);
            } else {
                painter.circle_filled(p, 1.8, t.text_faint.gamma_multiply(0.5));
            }
        }
    }
    if let Some(tex) = preview {
        let rect = egui::Rect::from_center_size(c, egui::Vec2::splat(r * 2.0));
        painter.image(
            tex,
            rect,
            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
    }
    painter.circle_stroke(
        c,
        r,
        egui::Stroke::new(1.0, t.text_faint.gamma_multiply(0.4)),
    );
    for p in front {
        painter.circle_filled(p, 2.5, t.accent);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use umbara_scene::components::MaterialRef;

    /// A prefab of a red cube with a material, in a fresh project's assets.
    fn project(tag: &str) -> (PathBuf, AssetDb, String) {
        let dir =
            std::env::temp_dir().join(format!("umbara-impostor-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let assets = dir.join("Assets");
        let _ = std::fs::create_dir_all(&assets);
        let mat = MaterialData {
            properties: [(
                "base_color".to_owned(),
                PropertyValue::Color([1.0, 0.0, 0.0, 1.0]),
            )]
            .into(),
            ..MaterialData::default()
        };
        let _ = std::fs::write(assets.join("Red.umat"), mat.to_ron().unwrap_or_default());
        let (mut db, _) = AssetDb::open(&dir);
        let red = db
            .guid(&assets.join("Red.umat"))
            .unwrap_or_default()
            .to_owned();
        let mut s = Scene::new("p");
        let root = s.spawn("Crate", None);
        let cube = s.spawn("Cube", Some(root));
        s.insert(
            cube,
            MeshRenderer {
                mesh: MeshRef::new("builtin:cube"),
                material: MaterialRef::new(red),
                color: umbara_scene::components::Color::WHITE,
                ..MeshRenderer::default()
            },
        );
        let (data, _) = umbara_scene::prefab::make(&s, root);
        let path = assets.join("Crate.uprefab");
        let _ = std::fs::write(&path, umbara_scene::data_to_ron(&data).unwrap_or_default());
        db.refresh();
        let guid = db.guid(&path).unwrap_or_default().to_owned();
        (dir, db, guid)
    }

    /// An entity is captured as it is: a copy, not linked to anything, whose prefab instances
    /// stay instances.
    #[test]
    fn an_entity_is_captured_as_it_is() {
        use umbara_scene::components::PrefabLink;
        let (dir, db, guid) = project("entity");
        let mut cache = AssetCache::default();
        let Ok(crate_) = Captured::asset(&db, &mut cache, &guid) else {
            unreachable!("the prefab reads");
        };
        let mut scene = Scene::new("s");
        let stall = scene.spawn("Stall", None);
        let roof = scene.spawn("Roof", Some(stall));
        scene.insert(
            roof,
            MeshRenderer {
                mesh: MeshRef::new("builtin:cube"),
                ..MeshRenderer::default()
            },
        );
        let Some(inner) = crate_.place(&mut scene, Some(stall)) else {
            unreachable!("the crate is placed");
        };
        scene.set_transform(
            stall,
            Transform {
                position: Vec3::new(5.0, 0.0, 0.0),
                ..Transform::default()
            },
        );
        assert!(scene.get::<PrefabLink>(inner).is_some());
        let captured = Captured::entity(&scene, stall);
        assert_eq!(captured.name, "Stall");
        let mut s = Scene::new("t");
        let Some(top) = captured.place(&mut s, None) else {
            unreachable!("it's placed");
        };
        assert_eq!(s.name(top), "Stall");
        assert!(
            s.get::<PrefabLink>(top).is_none(),
            "a copy, not an instance"
        );
        let kids = s.children(top);
        assert_eq!(kids.len(), 2);
        assert!(s.get::<MeshRenderer>(kids[0]).is_some());
        let link = s.get::<PrefabLink>(kids[1]);
        assert!(
            link.is_some_and(|l| l.prefab.0 == guid && l.root),
            "the crate is still its prefab's instance"
        );
        // Both meshes are captured, where they are under it.
        let p = parts(&s, top, &db, &mut cache);
        assert_eq!(p.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_say_what_is_wrong() {
        let mut s = ImpostorSettings::default();
        assert!(s.check().is_ok());
        assert_eq!(s.layout().views(), 40);
        s.cull = s.lod;
        assert!(s.check().is_err(), "culled where the card should show");
        s = ImpostorSettings {
            resolution: 512,
            latitudes: 32,
            longitudes: 64,
            ..ImpostorSettings::default()
        };
        assert!(s.check().is_err(), "views too small");
    }

    /// What a prefab's parts are: its meshes where they are, in their material's colour.
    #[test]
    fn a_prefabs_meshes_are_its_parts() {
        let (dir, db, guid) = project("parts");
        let mut cache = AssetCache::default();
        let Ok((name, prefab)) = source_prefab(&db, &mut cache, &guid) else {
            unreachable!("the prefab reads");
        };
        assert_eq!(name, "Crate");
        let mut s = Scene::new("t");
        let Some(root) = umbara_scene::prefab::instantiate(&mut s, &prefab, None, None) else {
            unreachable!("it instantiates");
        };
        let p = parts(&s, root, &db, &mut cache);
        assert_eq!(p.len(), 1);
        assert!(
            (p[0].color[0] - 1.0).abs() < 1e-5 && p[0].color[1] < 1e-5,
            "{:?}",
            p[0].color
        );
        assert_eq!(p[0].cutoff, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A material of a shader of the project's own is captured by its shader's main colour,
    /// texture and normal map, whatever they're called.
    #[test]
    fn a_shaders_own_maps_are_captured() {
        let (dir, mut db, _) = project("own-shader");
        let assets = dir.join("Assets");
        let shader = "shader \"Own\" {}\nproperties {\n  tint: Color = (1, 1, 1, 1),\n  \
                      albedo: Texture2D = white,\n  bump: Texture2D = normal,\n}\n\
                      fn surface(in: SurfaceInput) -> Surface {\n    return default_surface();\n}\n";
        let _ = std::fs::write(assets.join("Own.ushader"), shader);
        let pixel = umbara_assets::ImageData {
            width: 1,
            height: 1,
            rgba: vec![255, 255, 255, 255],
            ..umbara_assets::ImageData::default()
        };
        let png = umbara_assets::pak::encode_png(&pixel).unwrap_or_default();
        let _ = std::fs::write(assets.join("Skin.png"), &png);
        let _ = std::fs::write(assets.join("Bumps.png"), &png);
        db.refresh();
        let guid = |db: &AssetDb, f: &str| db.guid(&assets.join(f)).unwrap_or_default().to_owned();
        let mat = MaterialData {
            shader: guid(&db, "Own.ushader"),
            properties: [
                (
                    "tint".to_owned(),
                    PropertyValue::Color([0.0, 1.0, 0.0, 1.0]),
                ),
                (
                    "albedo".to_owned(),
                    PropertyValue::Texture(guid(&db, "Skin.png")),
                ),
                (
                    "bump".to_owned(),
                    PropertyValue::Texture(guid(&db, "Bumps.png")),
                ),
            ]
            .into(),
            ..MaterialData::default()
        };
        let _ = std::fs::write(assets.join("Own.umat"), mat.to_ron().unwrap_or_default());
        db.refresh();
        let mut s = Scene::new("t");
        let e = s.spawn("Thing", None);
        s.insert(
            e,
            MeshRenderer {
                mesh: MeshRef::new("builtin:cube"),
                material: MaterialRef::new(guid(&db, "Own.umat")),
                color: umbara_scene::components::Color::WHITE,
                ..MeshRenderer::default()
            },
        );
        let mut cache = AssetCache::default();
        let p = parts(&s, e, &db, &mut cache);
        assert_eq!(p.len(), 1);
        assert!(
            p[0].color[0] < 1e-5 && (p[0].color[1] - 1.0).abs() < 1e-5,
            "the tint: {:?}",
            p[0].color
        );
        assert!(p[0].base_map.is_some(), "the albedo");
        assert!(p[0].normal_map.is_some(), "the bumps");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Generated: atlases imported without mipmaps (the normals as numbers), a material of
    /// the impostor shader, and a prefab with the original as LOD 0 and the card as LOD 1.
    #[test]
    fn an_impostor_is_generated_beside_its_source() {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
            return;
        };
        let Ok((device, queue)) = pollster::block_on(adapter.request_device(&Default::default()))
        else {
            return;
        };
        let (dir, mut db, guid) = project("generate");
        let mut cache = AssetCache::default();
        let settings = ImpostorSettings {
            resolution: 256,
            latitudes: 3,
            longitudes: 4,
            ..ImpostorSettings::default()
        };
        let assets = dir.join("Assets");
        let Ok(source) = Captured::asset(&db, &mut cache, &guid) else {
            unreachable!("the prefab reads");
        };
        let made = generate(
            &mut db, &mut cache, &device, &queue, &source, &assets, &settings,
        );
        let Ok(g) = made else {
            unreachable!("{:?}", made.err());
        };
        assert_eq!(g.prefab, assets.join("Crate Impostor.uprefab"));
        assert!(g.coverage > 0.05, "{}", g.coverage);
        for f in ["Color.png", "Normals.png", "Impostor.umat"] {
            assert!(g.folder.join(f).is_file(), "{f}");
        }
        let import = |f: &str| {
            db.get(db.guid(&g.folder.join(f)).unwrap_or_default())
                .map(|a| a.texture)
        };
        let (Some(color), Some(normals)) = (import("Color.png"), import("Normals.png")) else {
            unreachable!("the atlases are assets");
        };
        assert!(!color.mipmaps && !normals.mipmaps);
        assert_eq!(
            (color.kind, normals.kind),
            (TextureKind::Color, TextureKind::Data)
        );
        let text = std::fs::read_to_string(g.folder.join("Impostor.umat")).unwrap_or_default();
        let Ok(mat) = MaterialData::from_ron(&text) else {
            unreachable!("{text}");
        };
        assert_eq!(mat.shader, umbara_assets::shader::IMPOSTOR);
        assert_eq!(mat.surface, SurfaceMode::Cutout);
        // The prefab, placed: a LOD Group of the original and the card.
        let text = std::fs::read_to_string(&g.prefab).unwrap_or_default();
        let Ok(prefab) = Prefab::from_ron("x", &text) else {
            unreachable!("{text}");
        };
        let mut s = Scene::new("t");
        let Some(root) = umbara_scene::prefab::instantiate(&mut s, &prefab, None, None) else {
            unreachable!("it instantiates");
        };
        let lod = s.get::<LodGroup>(root);
        assert!(lod.is_some_and(|l| l.lod1 == settings.lod && l.cull == settings.cull));
        let kids = s.children(root);
        assert_eq!(kids.len(), 2);
        assert_eq!(s.name(kids[0]), "Original");
        assert!(
            s.subtree(kids[0])
                .iter()
                .any(|&e| s.get::<MeshRenderer>(e).is_some())
        );
        let card = s.get::<MeshRenderer>(kids[1]);
        assert!(card.is_some_and(|r| r.mesh.0 == "builtin:impostor" && r.cast_shadows));
        let t = s.transform(kids[1]);
        assert!((t.scale.x - g.radius).abs() < 1e-4);
        // Made again: beside the first, nothing overwritten.
        let again = generate(
            &mut db, &mut cache, &device, &queue, &source, &assets, &settings,
        );
        let Ok(again) = again else {
            unreachable!("made again");
        };
        assert_eq!(again.prefab, assets.join("Crate Impostor 1.uprefab"));
        assert_eq!(again.folder, assets.join("Crate Impostor 1"));
        // Replacing: over the first, its prefab's and material's GUIDs kept.
        let guid_of = |db: &AssetDb, p: &Path| db.guid(p).map(str::to_owned);
        let prefab_guid = guid_of(&db, &g.prefab);
        let mat_guid = guid_of(&db, &g.folder.join("Impostor.umat"));
        let replaced = generate(
            &mut db,
            &mut cache,
            &device,
            &queue,
            &source,
            &assets,
            &ImpostorSettings {
                replace: true,
                ..settings
            },
        );
        assert!(replaced.is_ok_and(|r| r.prefab == g.prefab && r.folder == g.folder));
        assert!(prefab_guid.is_some() && mat_guid.is_some());
        assert_eq!(guid_of(&db, &g.prefab), prefab_guid);
        assert_eq!(guid_of(&db, &g.folder.join("Impostor.umat")), mat_guid);
        assert!(!assets.join("Crate Impostor 2").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
