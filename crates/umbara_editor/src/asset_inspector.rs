//! The Inspector for an asset selected in the Project panel: a material's settings, how a
//! texture is imported, a render texture's size. Changes are saved as they are made.

use std::path::Path;

use egui::{RichText, Ui};
use umbara_assets::shader::{self, PropertyDecl, PropertyKind, PropertyValue};
use umbara_assets::{
    AssetKind, MaterialData, ModelImport, NormalsImport, RenderTextureData, SurfaceMode,
    TextureFilter, TextureImport, TextureKind, TextureWrap,
};

use crate::inspector::{self, Action, Context, Kind};
use crate::number::{NumberOpts, number};
use crate::theme::{self, Tokens};
use crate::widgets;

/// What the editor must do for the asset inspector (the rest it does itself).
pub enum AssetAction {
    /// A texture's import settings changed: write its `.meta` and load it again.
    TextureImport(String, TextureImport),
    /// A model's import settings were applied: write its `.meta` and import it again.
    ModelImport(String, ModelImport),
    /// An audio clip's import settings changed: write its `.meta` and load it again.
    AudioImport(String, umbara_assets::AudioImport),
    /// Make an animation clip of a sprite sheet's frames, at this many a second.
    SpriteClip(String, f32),
    /// Copy a built-in shader (its reference) into the project, beside the material (its
    /// path), and have the material use the copy.
    CopyShader(std::path::PathBuf, String),
    Inspector(Action),
}

/// Whether the Inspector has something to show for this asset: settings or a preview.
pub fn inspects(path: &Path) -> bool {
    has_settings(path) || crate::preview::previewable(AssetKind::of(path))
}

/// Whether the asset has settings the Inspector edits.
pub fn has_settings(path: &Path) -> bool {
    matches!(
        AssetKind::of(path),
        AssetKind::Material
            | AssetKind::Shader
            | AssetKind::ShaderGraph
            | AssetKind::Model
            | AssetKind::Texture
            | AssetKind::Audio
            | AssetKind::RenderTexture
            | AssetKind::GraphicsSettings
            | AssetKind::PhysicsSettings
            | AssetKind::PostProfile
            | AssetKind::PhysicsMaterial
            | AssetKind::AnimationClip
            | AssetKind::Animator
            | AssetKind::TextStyle
            | AssetKind::WasmModule
            | AssetKind::TerrainData
    ) || is_font_family(path)
}

/// A terrain's data: how big, how fine, its layers (edited on a Terrain that uses it).
fn terrain_data_ui(ui: &mut Ui, path: &Path) {
    let t = Tokens::get(ui.ctx());
    let data = std::fs::read(path)
        .map_err(|e| e.to_string())
        .and_then(|b| umbara_scene::terrain::TerrainData::from_bytes(&b));
    let d = match data {
        Ok(d) => d,
        Err(e) => {
            ui.label(RichText::new(e).color(t.danger));
            return;
        }
    };
    let line = |ui: &mut Ui, k: &str, v: String| {
        crate::inspector::row(ui, k, false, None, |ui| {
            ui.label(v);
        });
    };
    line(
        ui,
        "Size",
        format!("{} × {} m, {} m high", d.size.x, d.size.z, d.size.y),
    );
    line(ui, "Resolution", format!("{0} × {0} heights", d.resolution));
    line(ui, "Splat Map", format!("{0} × {0}", d.splat_resolution));
    let names: Vec<&str> = d.layers.iter().map(|l| l.name.as_str()).collect();
    line(ui, "Layers", names.join(", "));
    ui.add_space(6.0);
    ui.label(
        RichText::new("Brushes, layers and neighbours are on a Terrain that uses it.")
            .size(11.5)
            .color(t.text_faint),
    );
}

/// A WebAssembly module: whether it loads, the engine's functions it has (start, update…)
/// and what it imports from the engine.
fn wasm_ui(ui: &mut Ui, path: &Path) {
    let t = Tokens::get(ui.ctx());
    let Ok(code) = std::fs::read(path) else {
        ui.label(RichText::new("The file can't be read.").color(t.danger));
        return;
    };
    let name = path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    inspector::row(ui, "Size", false, None, |ui| {
        ui.label(format!("{:.1} KB", code.len() as f64 / 1024.0));
    });
    match umbara_script::wasm::describe(&code) {
        Ok((exports, imports)) => {
            let called: Vec<&str> = ["start", "physics_update", "update", "on_destroy"]
                .into_iter()
                .filter(|f| exports.iter().any(|e| e == f))
                .collect();
            inspector::row(
                ui,
                "Runs",
                false,
                Some("The functions of its the engine calls, as a script's"),
                |ui| {
                    ui.label(if called.is_empty() {
                        "Nothing (it exports none of start, update…)".to_owned()
                    } else {
                        called.join(", ")
                    });
                },
            );
            let engine: Vec<&str> = imports
                .iter()
                .filter_map(|i| i.strip_prefix("umbara."))
                .collect();
            inspector::row(
                ui,
                "Uses",
                false,
                Some("What it imports from the engine"),
                |ui| {
                    ui.add(
                        egui::Label::new(if engine.is_empty() {
                            "Nothing".to_owned()
                        } else {
                            engine.join(", ")
                        })
                        .wrap(),
                    );
                },
            );
            if let Err(e) = umbara_script::wasm::check(&code, &name) {
                ui.label(RichText::new(e).color(t.danger));
            }
        }
        Err(e) => {
            ui.label(RichText::new(format!("It isn't a module that loads: {e}")).color(t.danger));
        }
    }
    ui.add_space(6.0);
    ui.label(
        RichText::new("Add it to an entity like a script: drag it there, or into a Script slot.")
            .size(11.5)
            .color(t.text_faint),
    );
}

/// Whether `path` is a font family (`.ufont`) rather than a font file.
fn is_font_family(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("ufont"))
}

/// The asset at `path`, in the Inspector.
pub fn ui(ui: &mut Ui, path: &Path, ctx: &mut Context) -> Option<AssetAction> {
    let t = Tokens::get(ui.ctx());
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let kind = AssetKind::of(path);
    let what = match kind {
        AssetKind::Material => "Material",
        AssetKind::Shader => "Shader",
        AssetKind::ShaderGraph => "Shader Graph",
        AssetKind::Model => "Model",
        AssetKind::Texture => "Texture",
        AssetKind::RenderTexture => "Render Texture",
        AssetKind::GraphicsSettings => "Graphics Settings",
        AssetKind::PhysicsSettings => "Physics Settings",
        AssetKind::PostProfile => "Post-processing Profile",
        AssetKind::PhysicsMaterial => "Physics Material",
        AssetKind::AnimationClip => "Animation Clip",
        AssetKind::Animator => "Animator Controller",
        AssetKind::Audio if umbara_assets::is_synth(path) => "Synth",
        AssetKind::Audio => "Audio Clip",
        AssetKind::Font if is_font_family(path) => "Font Family",
        AssetKind::Font => "Font",
        AssetKind::TextStyle => "Text Style Sheet",
        AssetKind::Data => "Data File",
        AssetKind::Script if path.extension().is_some_and(|e| e == "uscriptgraph") => {
            "Visual Script"
        }
        AssetKind::Script => "Luau Script",
        AssetKind::WasmModule => "WebAssembly Module",
        AssetKind::TerrainData => "Terrain Data",
        AssetKind::VertexCache => "Vertex Cache",
        AssetKind::Prefab => "Prefab",
        _ => "Asset",
    };
    // The name, and what kind of asset it is under it; right-click: where it is.
    ui.add_space(8.0);
    let header = ui
        .horizontal(|ui| {
            ui.add_space(10.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(RichText::new(name).font(theme::semibold(14.0)));
                ui.label(RichText::new(what).size(11.5).color(t.text_faint));
            });
            ui.allocate_space(egui::vec2(ui.available_width(), 0.0));
        })
        .response;
    ui.add_space(8.0);
    let guid = ctx.db.guid(path).map(str::to_owned)?;
    let mut out = None;
    let mut located = None;
    let header = ui.interact(
        header.rect,
        ui.id().with("asset-header"),
        egui::Sense::click(),
    );
    header.context_menu(|ui| {
        if let Some(a) = locate_menu(ui, &guid, path) {
            located = Some(AssetAction::Inspector(a));
        }
    });
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(10, 4))
        .show(ui, |ui| match kind {
            AssetKind::Material => out = material_ui(ui, path, &guid, ctx),
            AssetKind::Shader | AssetKind::ShaderGraph => out = shader_ui(ui, path, &guid, ctx),
            AssetKind::Texture => out = texture_ui(ui, &guid, ctx),
            AssetKind::Audio if umbara_assets::is_synth(path) => synth_ui(ui, &guid, ctx),
            AssetKind::Audio => out = audio_ui(ui, &guid, ctx),
            AssetKind::Model => out = model_ui(ui, &guid, ctx),
            AssetKind::RenderTexture => render_texture_ui(ui, path, &guid, ctx),
            AssetKind::GraphicsSettings => {
                out = graphics_ui(ui, &guid, ctx).map(|e| AssetAction::Inspector(Action::Error(e)));
            }
            AssetKind::PhysicsSettings => {
                out = physics_ui(ui, &guid, ctx).map(|e| AssetAction::Inspector(Action::Error(e)));
            }
            AssetKind::PostProfile => {
                out = post_profile_ui(ui, &guid, ctx)
                    .map(|e| AssetAction::Inspector(Action::Error(e)));
            }
            AssetKind::PhysicsMaterial => {
                out = physics_material_ui(ui, &guid, ctx)
                    .map(|e| AssetAction::Inspector(Action::Error(e)));
            }
            AssetKind::AnimationClip => {
                out = crate::animation_editor::clip_ui(ui, &guid, ctx)
                    .map(|e| AssetAction::Inspector(Action::Error(e)));
            }
            AssetKind::Animator => {
                out = crate::animation_editor::animator_ui(ui, &guid, ctx)
                    .map(|e| AssetAction::Inspector(Action::Error(e)));
            }
            AssetKind::WasmModule => wasm_ui(ui, path),
            AssetKind::TerrainData => terrain_data_ui(ui, path),
            AssetKind::Font if is_font_family(path) => {
                out = edit_text_asset(
                    ui,
                    &guid,
                    ctx,
                    umbara_scene::text::FontFamily::from_ron,
                    umbara_scene::text::FontFamily::to_ron,
                    |ui, f, ctx| {
                        let id = egui::Id::new(("font-family", guid.clone()));
                        inspector::settings_ui(ui, f, id, ctx)
                    },
                )
                .map(|e| AssetAction::Inspector(Action::Error(e)));
            }
            AssetKind::TextStyle => {
                out = edit_text_asset(
                    ui,
                    &guid,
                    ctx,
                    umbara_scene::text::TextStyleSheet::from_ron,
                    umbara_scene::text::TextStyleSheet::to_ron,
                    |ui, s, ctx| {
                        let id = egui::Id::new(("text-style", guid.clone()));
                        inspector::settings_ui(ui, s, id, ctx)
                    },
                )
                .map(|e| AssetAction::Inspector(Action::Error(e)));
            }
            _ => {}
        });
    out.or(located)
}

pub fn new_font_family_text() -> String {
    umbara_scene::text::FontFamily::default().to_ron()
}

pub fn new_text_style_text() -> String {
    umbara_scene::text::TextStyleSheet::starter().to_ron()
}

/// A drop-down of `options`; true when another was picked.
fn choice<T: Copy + PartialEq>(
    ui: &mut Ui,
    id: &str,
    value: &mut T,
    options: &[(T, &str)],
) -> bool {
    let current = options
        .iter()
        .find(|(v, _)| v == value)
        .map_or("?", |(_, l)| *l);
    let mut changed = false;
    widgets::combo(id)
        .selected_text(current)
        .width(ui.available_width().max(40.0))
        .show_ui(ui, |ui| {
            for (v, label) in options {
                if ui.selectable_label(v == value, *label).clicked() && v != value {
                    *value = *v;
                    changed = true;
                }
            }
        });
    changed
}

fn slider(ui: &mut Ui, v: &mut f32, range: std::ops::RangeInclusive<f32>) -> bool {
    let decimals = if *range.end() - *range.start() > 20.0 {
        1
    } else {
        2
    };
    widgets::slider(ui, v, range, decimals).changed()
}

fn pair(ui: &mut Ui, v: &mut [f32; 2]) -> bool {
    let w = ((ui.available_width() - 6.0) * 0.5).floor();
    let opts = NumberOpts {
        speed: 0.01,
        width: Some(w),
        ..Default::default()
    };
    let a = number(ui, &mut v[0], opts).changed();
    ui.add_space(6.0);
    let b = number(ui, &mut v[1], opts).changed();
    a || b
}

/// A material as the entity Inspector shows it, under the components: a block with a sphere
/// rendered with it, its name and shader, folding open to its properties. A model's own
/// material (`GUID#matN`) is shown as it is, with a button to extract it to edit it.
pub fn material_block(ui: &mut Ui, r: &str, ctx: &mut Context) -> Option<Action> {
    let t = Tokens::get(ui.ctx());
    let embedded = r.contains('#');
    let asset = r.split('#').next().unwrap_or(r);
    let path = ctx.db.path(asset).map(Path::to_path_buf);
    let data = ctx.cache.material(ctx.db, r);
    let name = match (&path, embedded) {
        (Some(p), false) => p
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default(),
        (Some(p), true) => {
            let i: usize = r
                .rsplit_once("#mat")
                .and_then(|(_, n)| n.parse().ok())
                .unwrap_or(0);
            let mesh = ctx
                .cache
                .model_for_drawing(ctx.db, asset)
                .and_then(|m| m.meshes.get(i).map(|m| m.name.clone()))
                .unwrap_or_else(|| format!("Material {i}"));
            format!(
                "{mesh} ({})",
                p.file_name()
                    .map(|s| s.to_string_lossy())
                    .unwrap_or_default()
            )
        }
        (None, _) => "Missing material".to_owned(),
    };
    let shader = data
        .as_ref()
        .map(|m| shader_label(ctx, &m.shader))
        .unwrap_or_default();
    // The header: fold arrow, the sphere, the name and what it is.
    let id = egui::Id::new(("material-block", r));
    let mut open = ui.data_mut(|d| d.get_persisted::<bool>(id)).unwrap_or(true);
    ui.add_space(6.0);
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 52.0), egui::Sense::click());
    let p = ui.painter();
    p.rect_filled(rect, 0.0, if resp.hovered() { t.hover } else { t.section });
    p.hline(
        rect.x_range(),
        rect.top(),
        egui::Stroke::new(1.0, t.separator),
    );
    let y = rect.center().y;
    crate::icons::paint(
        ui,
        egui::Rect::from_center_size(egui::pos2(rect.left() + 14.0, y), egui::vec2(12.0, 12.0)),
        if open {
            "chevron-down"
        } else {
            "chevron-right"
        },
        12.0,
        t.text_faint,
    );
    let thumb = egui::Rect::from_min_size(
        egui::pos2(rect.left() + 26.0, y - 20.0),
        egui::vec2(40.0, 40.0),
    );
    let px = (40.0 * ui.ctx().pixels_per_point()).round() as u32;
    let version = data.as_ref().map(|m| {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        format!("{m:?}").hash(&mut h);
        // Its textures, once they're imported, and its shader's code (edited, drawn again).
        for map in m.textures() {
            ctx.cache.image(ctx.db, map).is_some().hash(&mut h);
        }
        if let Ok(d) = ctx.cache.shader(ctx.db, &m.shader) {
            d.code.hash(&mut h);
            format!("{:?}", d.properties).hash(&mut h);
        }
        h.finish()
    });
    let mut drawn = false;
    if let (Some(version), Some((gpu, graphics))) = (version, ctx.gpu.as_mut()) {
        let scene = crate::preview::material_scene(r);
        let mut assets = crate::viewport::Assets {
            db: ctx.db,
            cache: ctx.cache,
            graphics,
        };
        if let Some(tex) = gpu.thumbnail(r, version, &scene, &mut assets, [px, px], false) {
            // The sphere alone, without the sky behind it.
            let radius = crate::preview::thumbnail_disc() * thumb.height() * 0.5;
            crate::preview::paint_disc(ui.painter(), tex, thumb, thumb.center(), radius);
            drawn = true;
        }
    }
    if !drawn {
        ui.painter()
            .circle_filled(thumb.center(), thumb.height() * 0.45, t.field);
    }
    let p = ui.painter();
    p.text(
        egui::pos2(thumb.right() + 10.0, y - 8.0),
        egui::Align2::LEFT_CENTER,
        &name,
        theme::semibold(12.5),
        t.text,
    );
    let what = if embedded {
        format!("{shader} · from the model, read only")
    } else {
        format!("{shader} material")
    };
    p.text(
        egui::pos2(thumb.right() + 10.0, y + 9.0),
        egui::Align2::LEFT_CENTER,
        what,
        egui::FontId::proportional(11.0),
        t.text_faint,
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &name));
    if resp.clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_persisted(id, open));
    }
    // Right-click: where it is (a model's, the model).
    let mut action = None;
    if let Some(path) = &path {
        resp.context_menu(|ui| {
            if let Some(a) = locate_menu(ui, asset, path) {
                action = Some(a);
            }
        });
    }
    if !open {
        return action;
    }
    // Its rows' ids its own: several materials show one under another.
    inspector::body(ui, |ui| {
        ui.push_id(("material-section", r), |ui| match (&path, embedded) {
            (Some(p), false) => {
                if let Some(AssetAction::Inspector(a)) = material_ui(ui, p, r, ctx) {
                    action = Some(a);
                }
            }
            (Some(_), true) => {
                ui.label(
                    RichText::new(
                        "This material comes with the model. Extract it to a material asset to \
                     change it: the renderers using it switch to the copy.",
                    )
                    .size(11.5)
                    .color(t.text_faint),
                );
                ui.add_space(4.0);
                if ui.button("Extract Material").clicked() {
                    action = Some(Action::ExtractMaterial(r.to_owned()));
                }
            }
            (None, _) => {
                ui.label(RichText::new("The material can't be found.").color(t.danger));
            }
        });
    });
    action
}

/// What scripts set on one renderer's material while the game runs (`renderer:set_color`…,
/// the scene's [`MaterialOverrides`](umbara_scene::MaterialOverrides)): the values it's drawn
/// with over its material's, which the material's own block below doesn't show. Edited here,
/// they change that renderer alone, until a script sets them again. Nothing when no script set
/// any.
pub fn script_values_block(
    ui: &mut Ui,
    scene: &mut umbara_scene::Scene,
    e: umbara_scene::Entity,
    ctx: &mut Context,
) -> Option<Action> {
    use umbara_scene::{MaterialOverrides, ShaderValue};
    let set = scene.get_ref::<MaterialOverrides>(e).map(|o| o.0.clone())?;
    let material = scene
        .get::<umbara_scene::components::MeshRenderer>(e)?
        .material
        .0;
    if set.is_empty() {
        return None;
    }
    let t = Tokens::get(ui.ctx());
    let decl = ctx
        .cache
        .material(ctx.db, &material)
        .and_then(|m| ctx.cache.shader(ctx.db, &m.shader).ok());
    let id = egui::Id::new(("script-values", e.to_bits()));
    let open_id = ui.id().with(("tab-section", "Set by Scripts"));
    let mut open = ui.data_mut(|d| *d.get_persisted_mut_or(open_id, true));
    inspector::section_header::<0>(
        ui,
        "Set by Scripts",
        "file-code",
        &mut open,
        None,
        false,
        [],
    );
    ui.data_mut(|d| d.insert_persisted(open_id, open));
    if !open {
        return None;
    }
    let mut changed: Vec<(String, ShaderValue)> = Vec::new();
    let mut action = None;
    inspector::body(ui, |ui| {
        ui.label(
            RichText::new(
                "This renderer's own values, over its material's: what scripts set while the                  game runs (the material below shows its own). Changed here, they last until a                  script sets them again.",
            )
            .size(11.5)
            .color(t.text_faint),
        );
        ui.add_space(4.0);
        // In the shader's order, then any it doesn't have (set, but used by nothing).
        let props: Vec<&PropertyDecl> = decl
            .as_ref()
            .map(|d| {
                d.properties
                    .iter()
                    .filter(|p| set.contains_key(&p.name))
                    .collect()
            })
            .unwrap_or_default();
        for p in props {
            let Some(mut v) = set.get(&p.name).and_then(|v| shown_value(&p.kind, v)) else {
                continue;
            };
            let (c, a) = property_ui(ui, id.with(&p.name), p, &mut v, ctx);
            if c && let Some(sv) = script_value(&p.kind, &v) {
                changed.push((p.name.clone(), sv));
            }
            if a.is_some() {
                action = a;
            }
        }
        for (name, v) in &set {
            if decl.as_ref().is_some_and(|d| d.property(name).is_some()) {
                continue;
            }
            inspector::row(
                ui,
                &widgets::field_label(name),
                false,
                Some("Not a property of the material's shader: nothing uses it"),
                |ui| {
                    ui.label(RichText::new(format!("{v:?}")).color(t.text_faint));
                },
            );
        }
    });
    if !changed.is_empty()
        && let Ok(mut o) = scene.world().get::<&mut MaterialOverrides>(e)
    {
        for (name, v) in changed {
            o.0.insert(name, v);
        }
    }
    action
}

/// A value a script set, as the property's row shows it (what the renderer makes of it).
fn shown_value(kind: &PropertyKind, v: &umbara_scene::ShaderValue) -> Option<PropertyValue> {
    use umbara_scene::ShaderValue as V;
    Some(match (kind, v) {
        (PropertyKind::Float | PropertyKind::Range(..), V::Number(n)) => PropertyValue::Float(*n),
        (PropertyKind::Int, V::Number(n)) => PropertyValue::Int(n.round() as i32),
        (PropertyKind::Toggle, V::Number(n)) => PropertyValue::Bool(*n != 0.0),
        (PropertyKind::Enum(names), V::Number(n)) => {
            PropertyValue::Choice(names.get(n.max(0.0) as usize)?.clone())
        }
        (PropertyKind::Color { .. }, V::Color(c) | V::Vector(c)) => PropertyValue::Color(*c),
        (PropertyKind::Vector, V::Vector(c) | V::Color(c)) => PropertyValue::Vector(*c),
        (PropertyKind::Texture(_), V::Texture(t)) => PropertyValue::Texture(t.clone()),
        _ => return None,
    })
}

/// A row's value back as a script would set it.
fn script_value(kind: &PropertyKind, v: &PropertyValue) -> Option<umbara_scene::ShaderValue> {
    use umbara_scene::ShaderValue as V;
    Some(match (kind, v) {
        (_, PropertyValue::Float(f)) => V::Number(*f),
        (_, PropertyValue::Int(i)) => V::Number(*i as f32),
        (_, PropertyValue::Bool(b)) => V::Number(if *b { 1.0 } else { 0.0 }),
        (PropertyKind::Enum(names), PropertyValue::Choice(c)) => {
            V::Number(names.iter().position(|n| n == c)? as f32)
        }
        (_, PropertyValue::Color(c)) => V::Color(*c),
        (_, PropertyValue::Vector(c)) => V::Vector(*c),
        (_, PropertyValue::Texture(t)) => V::Texture(t.clone()),
        _ => return None,
    })
}

/// The entries of a right-click on an asset's header: it shown in the Project panel, or in the
/// system's file manager.
fn locate_menu(ui: &mut Ui, guid: &str, path: &Path) -> Option<Action> {
    let mut out = None;
    if ui.button("Show in Project").clicked() {
        out = Some(Action::Ping(guid.to_owned()));
        ui.close();
    }
    if ui.button(crate::project_browser::reveal_label()).clicked() {
        out = Some(Action::Reveal(path.to_owned()));
        ui.close();
    }
    out
}

/// The shaders a material can use: the built-in ones, then the project's (by name).
fn shader_choices(ctx: &mut Context) -> Vec<(String, String)> {
    let mut out = vec![
        (shader::STANDARD.to_owned(), "Standard".to_owned()),
        (shader::UNLIT.to_owned(), "Unlit".to_owned()),
    ];
    out.extend(
        shader::BUILTIN_SHADERS
            .iter()
            .map(|(key, name, _)| ((*key).to_owned(), (*name).to_owned())),
    );
    let mut project: Vec<(String, String)> = ctx
        .db
        .all()
        .iter()
        .filter(|a| matches!(a.kind, AssetKind::Shader | AssetKind::ShaderGraph))
        .map(|a| (a.guid.clone(), a.name()))
        .collect();
    for (guid, name) in &mut project {
        if let Ok(d) = ctx.cache.shader(ctx.db, guid)
            && !d.name.is_empty()
        {
            *name = d.name.clone();
        }
    }
    project.sort_by(|a, b| a.1.cmp(&b.1));
    out.extend(project);
    out
}

/// A shader's name for a material's header: its declared name, or why it can't be used.
pub fn shader_label(ctx: &mut Context, r: &str) -> String {
    match ctx.cache.shader(ctx.db, r) {
        Ok(d) if d.builtin || umbara_render::custom::check_cached(&d).is_ok() => d.name.clone(),
        Ok(d) => format!("{} (doesn't compile)", d.name),
        Err(_) => "Missing shader".to_owned(),
    }
}

/// A material's settings: its shader, how its surface covers what's behind, and the shader's
/// properties as it declares them. Saved as they change.
fn material_ui(ui: &mut Ui, path: &Path, guid: &str, ctx: &mut Context) -> Option<AssetAction> {
    let t = Tokens::get(ui.ctx());
    let Some(current) = ctx.cache.material(ctx.db, guid) else {
        ui.label("This material can't be read.");
        return None;
    };
    let mut m: MaterialData = (*current).clone();
    let mut changed = false;
    let mut action = None;
    let id = egui::Id::new(("material", guid));
    let choices = shader_choices(ctx);
    inspector::row(
        ui,
        "Shader",
        false,
        Some(
            "Standard: lit, physically based. Unlit: its colour as it is. Vegetation, \
              Triplanar, Terrain, Toon, Matcap and Impostor: the engine's, written as a \
              project's are. Or one of the project's shaders (.ushader).",
        ),
        |ui| {
            let current = choices
                .iter()
                .find(|(r, _)| *r == m.shader)
                .map_or_else(|| "Missing shader".to_owned(), |(_, n)| n.clone());
            widgets::combo(id.with("shader"))
                .selected_text(current)
                .width(ui.available_width().max(40.0))
                .show_ui(ui, |ui| {
                    let built_in = 2 + shader::BUILTIN_SHADERS.len();
                    for (i, (r, name)) in choices.iter().enumerate() {
                        if i == 2 || i == built_in {
                            ui.separator();
                        }
                        if ui.selectable_label(*r == m.shader, name).clicked() && *r != m.shader {
                            m.shader.clone_from(r);
                            changed = true;
                        }
                    }
                });
        },
    );
    // The engine's shaders written as a project's: copied, they can be changed.
    if shader::BUILTIN_SHADERS
        .iter()
        .any(|(r, _, _)| *r == m.shader)
    {
        inspector::row(ui, "", false, None, |ui| {
            if ui
                .small_button("Copy to Project")
                .on_hover_text(
                    "Copies the shader's code into a .ushader beside the material, to change \
                     it; the material uses the copy",
                )
                .clicked()
            {
                action = Some(AssetAction::CopyShader(path.to_owned(), m.shader.clone()));
            }
        });
    }
    inspector::row(ui, "Surface", false, None, |ui| {
        changed |= choice(
            ui,
            "mat-surface",
            &mut m.surface,
            &[
                (SurfaceMode::Opaque, "Opaque"),
                (SurfaceMode::Cutout, "Cutout"),
                (SurfaceMode::Transparent, "Transparent"),
                (SurfaceMode::Fade, "Fade"),
                (SurfaceMode::Additive, "Additive"),
            ],
        );
    });
    if m.surface == SurfaceMode::Cutout {
        inspector::row(ui, "Alpha Cutoff", false, None, |ui| {
            changed |= slider(ui, &mut m.cutoff, 0.0..=1.0)
        });
    }
    inspector::row(ui, "Double Sided", false, None, |ui| {
        changed |= widgets::checkbox(ui, &mut m.double_sided, 20.0).changed()
    });
    if m.double_sided {
        inspector::row(
            ui,
            "Back Faces",
            false,
            Some(
                "Flipped: each side lit as the side it is. Same: lit as the front faces, from \
                 whichever side the light comes: foliage seen against the light.",
            ),
            |ui| {
                changed |= choice(
                    ui,
                    "material-back-faces",
                    &mut m.back_faces,
                    &[
                        (umbara_assets::BackFaces::Flipped, "Flipped"),
                        (umbara_assets::BackFaces::Same, "Same as Front"),
                    ],
                );
            },
        );
    }
    ui.add_space(4.0);
    match ctx.cache.shader(ctx.db, &m.shader) {
        Err(e) => {
            ui.label(RichText::new(format!("The shader can't be read: {e}")).color(t.danger));
        }
        Ok(decl) => {
            if let Err(e) = umbara_render::custom::check_cached(&decl) {
                ui.label(
                    RichText::new(format!("The shader doesn't compile ({e}): drawn magenta"))
                        .size(11.5)
                        .color(t.danger),
                );
                ui.add_space(4.0);
            }
            // Standard's optional parts that are on (their settings shown under them).
            let on: Vec<&str> = STANDARD_SECTIONS
                .iter()
                .map(|(toggle, _, _)| *toggle)
                .filter(|t| {
                    decl.builtin
                        && matches!(
                            decl.property(t).map(|p| decl.value(p, &m.properties)),
                            Some(umbara_assets::PropertyValue::Bool(true))
                        )
                })
                .collect();
            let mut show = |ui: &mut Ui, p: &PropertyDecl, m: &mut MaterialData| {
                let mut v = decl.value(p, &m.properties).clone();
                let (c, a) = property_ui(ui, id.with(&p.name), p, &mut v, ctx);
                if c {
                    m.set(&p.name, v);
                    changed = true;
                }
                if let Some(a) = a {
                    action = Some(AssetAction::Inspector(a));
                }
            };
            for p in &decl.properties {
                if decl.builtin && !standard_row(&p.name, &m, &on) {
                    continue;
                }
                show(ui, p, &mut m);
                let section = STANDARD_SECTIONS.iter().find(|(t, _, _)| *t == p.name);
                if let Some((toggle, title, _)) = section
                    && on.contains(toggle)
                {
                    egui::CollapsingHeader::new(*title)
                        .id_salt(id.with(("section", *toggle)))
                        .default_open(true)
                        .show(ui, |ui| {
                            for name in section_settings(toggle, &on) {
                                if let Some(sp) = decl.property(name) {
                                    show(ui, sp, &mut m);
                                }
                            }
                        });
                }
            }
        }
    }
    ui.add_space(4.0);
    inspector::row(ui, "Tiling", false, None, |ui| {
        changed |= pair(ui, &mut m.tiling)
    });
    inspector::row(ui, "Offset", false, None, |ui| {
        changed |= pair(ui, &mut m.offset)
    });
    if changed {
        match m.to_ron() {
            Ok(text) => {
                if let Err(e) = ctx.write_asset(path, &text) {
                    action = Some(AssetAction::Inspector(Action::Error(format!(
                        "{}: {e}",
                        path.display()
                    ))));
                }
                ctx.cache.invalidate(&[guid.to_owned()]);
            }
            Err(e) => action = Some(AssetAction::Inspector(Action::Error(e))),
        }
    }
    action
}

/// Standard's optional parts: a toggle, the title of the section (folding) it opens while
/// it's on, and the settings in it.
const STANDARD_SECTIONS: [(&str, &str, &[&str]); 6] = [
    (
        "subsurface",
        "Subsurface",
        &["subsurface_color", "subsurface_spread", "thickness"],
    ),
    (
        "clearcoat",
        "Clearcoat",
        &["clearcoat_strength", "clearcoat_smoothness"],
    ),
    ("sheen", "Sheen", &["sheen_color", "sheen_roughness"]),
    (
        "anisotropy",
        "Anisotropy",
        &["anisotropy_strength", "anisotropy_rotation"],
    ),
    (
        "transmission",
        "Transmission",
        &[
            "transmission_amount",
            "transmission_thickness",
            "attenuation_color",
            "attenuation_distance",
            "ior",
        ],
    ),
    (
        "specular",
        "Specular",
        &["specular_strength", "specular_color", "ior"],
    ),
];

/// Whether Standard's property `name` has a row of its own in material `m`, with the parts
/// `on`: strengths only once their map is set, a part's settings only in its section, the
/// layers map only while a part that reads it (Clearcoat, Transmission) is on.
fn standard_row(name: &str, m: &MaterialData, on: &[&str]) -> bool {
    match name {
        "occlusion" => !m.texture("mask_map").is_empty(),
        "normal_scale" => !m.texture("normal_map").is_empty(),
        "layers_map" => on.contains(&"clearcoat") || on.contains(&"transmission"),
        _ => !STANDARD_SECTIONS
            .iter()
            .any(|(_, _, settings)| settings.contains(&name)),
    }
}

/// The settings in the section of the part `toggle`: IOR in Specular's, or in Transmission's
/// while Specular is off (once, when both are on).
fn section_settings(toggle: &str, on: &[&str]) -> Vec<&'static str> {
    STANDARD_SECTIONS
        .iter()
        .find(|(t, _, _)| *t == toggle)
        .map(|(_, _, settings)| {
            settings
                .iter()
                .copied()
                .filter(|&s| !(s == "ior" && toggle == "transmission" && on.contains(&"specular")))
                .collect()
        })
        .unwrap_or_default()
}

/// A property's row, as its kind asks: a number, a slider, a checkbox, a choice, a colour,
/// four numbers or a texture. Whether it changed, and what the editor must do (a texture
/// picker's ping).
fn property_ui(
    ui: &mut Ui,
    id: egui::Id,
    p: &PropertyDecl,
    v: &mut PropertyValue,
    ctx: &mut Context,
) -> (bool, Option<Action>) {
    let label = widgets::field_label(&p.name);
    let tip = (!p.tooltip.is_empty()).then_some(p.tooltip.as_str());
    let mut changed = false;
    let mut action = None;
    let menu = inspector::RowMenu {
        copy: true,
        paste: crate::clipboard::can_paste_property(v),
        reset: *v != p.default,
    };
    let picked = inspector::row_with_menu(ui, &label, false, tip, menu, |ui| {
        match (&p.kind, &mut *v) {
            (PropertyKind::Range(lo, hi), PropertyValue::Float(f)) => {
                changed = slider(ui, f, *lo..=*hi);
            }
            (_, PropertyValue::Float(f)) => {
                changed = number(
                    ui,
                    f,
                    NumberOpts {
                        speed: 0.01,
                        ..Default::default()
                    },
                )
                .changed();
            }
            (_, PropertyValue::Int(i)) => {
                changed = number(
                    ui,
                    i,
                    NumberOpts {
                        speed: 0.1,
                        decimals: 0,
                        ..Default::default()
                    },
                )
                .changed();
            }
            (_, PropertyValue::Bool(b)) => {
                changed = widgets::checkbox(ui, b, 20.0).changed();
            }
            (PropertyKind::Enum(variants), PropertyValue::Choice(c)) => {
                widgets::combo(id)
                    .selected_text(widgets::field_label(c))
                    .width(ui.available_width().max(40.0))
                    .show_ui(ui, |ui| {
                        for variant in variants {
                            if ui
                                .selectable_label(variant == c, widgets::field_label(variant))
                                .clicked()
                                && variant != c
                            {
                                c.clone_from(variant);
                                changed = true;
                            }
                        }
                    });
            }
            (PropertyKind::Color { hdr: false }, PropertyValue::Color(c)) => {
                changed = color_button(ui, c);
            }
            (PropertyKind::Color { hdr: true }, PropertyValue::Color(c)) => {
                // A colour and how bright: linear values above 1 split into an sRGB colour and an
                // intensity.
                let peak = c[0].max(c[1]).max(c[2]);
                let mut intensity = peak.max(1.0);
                let mut srgb = [
                    linear_to_srgb(c[0] / intensity),
                    linear_to_srgb(c[1] / intensity),
                    linear_to_srgb(c[2] / intensity),
                    c[3],
                ];
                let mut ch = color_button(ui, &mut srgb);
                ui.add_space(6.0);
                ch |= number(
                    ui,
                    &mut intensity,
                    NumberOpts {
                        speed: 0.05,
                        range: Some((0.0, 1000.0)),
                        suffix: "×",
                        ..Default::default()
                    },
                )
                .changed();
                if ch {
                    *c = [
                        shader::srgb_to_linear(srgb[0]) * intensity,
                        shader::srgb_to_linear(srgb[1]) * intensity,
                        shader::srgb_to_linear(srgb[2]) * intensity,
                        srgb[3],
                    ];
                    changed = true;
                }
            }
            (_, PropertyValue::Vector(vec)) => {
                let w = ((ui.available_width() - 18.0) / 4.0).floor();
                for (i, x) in vec.iter_mut().enumerate() {
                    if i > 0 {
                        ui.add_space(6.0);
                    }
                    changed |= number(
                        ui,
                        x,
                        NumberOpts {
                            speed: 0.01,
                            width: Some(w),
                            ..Default::default()
                        },
                    )
                    .changed();
                }
            }
            (_, PropertyValue::Texture(r)) => {
                let (c, a) = inspector::asset_picker(ui, id, r, Kind::Texture, ctx);
                changed = c;
                action = a;
            }
            _ => {}
        }
    });
    match picked {
        Some(inspector::RowAction::Copy) => crate::clipboard::copy_property(ui, v),
        Some(inspector::RowAction::Paste) => changed |= crate::clipboard::paste_property(v),
        Some(inspector::RowAction::Reset) => {
            *v = p.default.clone();
            changed = true;
        }
        _ => {}
    }
    (changed, action)
}

/// A colour picker for an sRGB colour (alpha linear).
fn color_button(ui: &mut Ui, c: &mut [f32; 4]) -> bool {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let mut srgba =
        egui::Color32::from_rgba_unmultiplied(byte(c[0]), byte(c[1]), byte(c[2]), byte(c[3]));
    if crate::color_field::srgba(ui, &mut srgba, true) {
        let [r, g, b, a] = srgba.to_srgba_unmultiplied();
        *c = [r, g, b, a].map(|v| f32::from(v) / 255.0);
        return true;
    }
    false
}

fn linear_to_srgb(c: f32) -> f32 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.max(0.0).powf(1.0 / 2.4) - 0.055
    }
}

/// A shader asset: its name, lighting and surface, whether it compiles (and where it doesn't),
/// its properties, and a button to edit it.
fn shader_ui(ui: &mut Ui, path: &Path, guid: &str, ctx: &mut Context) -> Option<AssetAction> {
    let t = Tokens::get(ui.ctx());
    let mut action = None;
    match ctx.cache.shader(ctx.db, guid) {
        Err(e) => {
            ui.label(RichText::new(format!("Can't be read: {e}")).color(t.danger));
        }
        Ok(decl) => {
            let info = |ui: &mut Ui, label: &str, value: &str| {
                inspector::row(ui, label, false, None, |ui| {
                    ui.label(value);
                });
            };
            info(ui, "Name", &decl.name);
            info(
                ui,
                "Lighting",
                match decl.lighting {
                    shader::Lighting::Lit => "Lit",
                    shader::Lighting::Unlit => "Unlit",
                },
            );
            info(
                ui,
                "Surface",
                match decl.surface {
                    SurfaceMode::Opaque => "Opaque",
                    SurfaceMode::Cutout => "Cutout",
                    SurfaceMode::Transparent => "Transparent",
                    SurfaceMode::Fade => "Fade",
                    SurfaceMode::Additive => "Additive",
                },
            );
            ui.add_space(6.0);
            match umbara_render::custom::check_cached(&decl) {
                Ok(()) => {
                    ui.label(RichText::new("Compiles").size(11.5).color(t.success));
                }
                Err(e) => {
                    ui.label(RichText::new(e.to_string()).size(11.5).color(t.danger));
                }
            }
            ui.add_space(8.0);
            ui.label(RichText::new("Properties").font(theme::semibold(12.5)));
            if decl.properties.is_empty() {
                ui.label(RichText::new("None").size(11.5).color(t.text_faint));
            }
            for p in &decl.properties {
                let kind = match &p.kind {
                    PropertyKind::Float => "Float".to_owned(),
                    PropertyKind::Range(a, b) => format!("Range({a}, {b})"),
                    PropertyKind::Int => "Int".to_owned(),
                    PropertyKind::Toggle => "Toggle".to_owned(),
                    PropertyKind::Enum(v) => format!("Enum({})", v.join(", ")),
                    PropertyKind::Color { hdr: false } => "Color".to_owned(),
                    PropertyKind::Color { hdr: true } => "Color (HDR)".to_owned(),
                    PropertyKind::Vector => "Vector".to_owned(),
                    PropertyKind::Texture(d) => format!("Texture2D ({d:?})"),
                };
                let tip = (!p.tooltip.is_empty()).then_some(p.tooltip.as_str());
                inspector::row(ui, &widgets::field_label(&p.name), false, tip, |ui| {
                    ui.label(RichText::new(kind).size(11.5).color(t.text_dim));
                });
            }
        }
    }
    ui.add_space(8.0);
    if AssetKind::of(path) == AssetKind::ShaderGraph {
        if ui.button("Edit Graph").clicked() {
            action = Some(AssetAction::Inspector(Action::OpenShaderGraph(
                path.to_owned(),
            )));
        }
    } else if ui.button("Edit Shader").clicked() {
        action = Some(AssetAction::Inspector(Action::OpenScript(path.to_owned())));
    }
    action
}

/// How an audio clip is imported: kept as its file, or Ogg Vorbis; mixed to mono or not.
fn audio_ui(ui: &mut Ui, guid: &str, ctx: &mut Context) -> Option<AssetAction> {
    use umbara_assets::AudioCompression;
    let info = ctx.db.get(guid)?;
    let mut s = info.audio;
    let mut changed = false;
    inspector::row(
        ui,
        "Compression",
        false,
        Some(
            "Keep: the file as it is. Vorbis: Ogg Vorbis, a tenth of a WAV's size or less. \
             Converted once, kept in Library/; the editor plays what builds carry.",
        ),
        |ui| {
            changed |= choice(
                ui,
                "audio-compression",
                &mut s.compression,
                &[
                    (AudioCompression::Keep, "Keep"),
                    (AudioCompression::Vorbis, "Vorbis"),
                ],
            );
        },
    );
    if s.compression == AudioCompression::Vorbis {
        inspector::row(
            ui,
            "Quality",
            false,
            Some("0: the smallest. 1: the best. 0.5 sounds like the original to most ears."),
            |ui| {
                changed |=
                    dragged_then_set(ui, ("audio-quality", guid), &mut s.quality, |ui, q| {
                        widgets::slider(ui, q, 0.0..=1.0, 2)
                    });
            },
        );
    }
    inspector::row(
        ui,
        "Force To Mono",
        false,
        Some("Both channels mixed into one: half the size, and what positional (3D) sounds want."),
        |ui| {
            changed |= widgets::checkbox(ui, &mut s.mono, 20.0).changed();
        },
    );
    let t = Tokens::get(ui.ctx());
    ui.add_space(6.0);
    let size = std::fs::metadata(&info.path).map_or(0, |m| m.len());
    ui.label(
        RichText::new(format!("File: {}", umbara_runtime::export::size_text(size)))
            .size(11.5)
            .color(t.text_faint),
    );
    changed.then(|| AssetAction::AudioImport(guid.to_owned(), s))
}

/// A value set by dragging (`widget` draws it), taken once let go: while it's dragged, what
/// it shows is kept aside under `key`. Setting an asset's import as it's dragged imported it
/// again every frame (a whole clip encoded each, on the interface's thread). True when it's
/// set.
fn dragged_then_set(
    ui: &mut Ui,
    key: impl std::hash::Hash + std::fmt::Debug,
    v: &mut f32,
    widget: impl FnOnce(&mut Ui, &mut f32) -> egui::Response,
) -> bool {
    let id = egui::Id::new(key);
    let held = ui.data(|d| d.get_temp::<f32>(id));
    let mut shown = held.unwrap_or(*v);
    let r = widget(ui, &mut shown);
    if r.dragged() {
        ui.data_mut(|d| d.insert_temp(id, shown));
        return false;
    }
    ui.data_mut(|d| d.remove::<f32>(id));
    let set = (held.is_some() || r.changed()) && shown != *v;
    *v = shown;
    set
}

/// A synth: what scripts can move and fire in it (its parameters and events), how long it
/// plays, and its nodes; or what's wrong with its file.
fn synth_ui(ui: &mut Ui, guid: &str, ctx: &mut Context) {
    let t = Tokens::get(ui.ctx());
    let (db, cache) = (ctx.db, &mut *ctx.cache);
    let read = match cache.audio(db, guid) {
        Some(bytes) => umbara_audio::read_synth(&bytes, &mut |g| cache.audio(db, g)),
        None => Err("its file can't be read".to_owned()),
    };
    let faint = |s: String| RichText::new(s).size(11.5).color(t.text_faint);
    let p = match read {
        Ok(p) => p,
        Err(e) => {
            ui.label(RichText::new(e).size(11.5).color(t.danger));
            return;
        }
    };
    let params: Vec<String> = p
        .params()
        .iter()
        .map(|p| {
            format!(
                "{}: {} ({} to {}, glides over {} s)",
                p.name,
                crate::number::shown(f64::from(p.value), 3),
                crate::number::shown(f64::from(p.min), 3),
                crate::number::shown(f64::from(p.max), 3),
                crate::number::shown(f64::from(p.smooth), 3),
            )
        })
        .collect();
    inspector::row(
        ui,
        "Parameters",
        false,
        Some("What scripts move as it plays: self.audio:set(name, value)."),
        |ui| {
            ui.vertical(|ui| {
                if params.is_empty() {
                    ui.label(faint("None".to_owned()));
                }
                for line in &params {
                    ui.label(RichText::new(line).size(12.0));
                }
            });
        },
    );
    inspector::row(
        ui,
        "Events",
        false,
        Some("What scripts fire: self.audio:trigger(name). \"start\" fires as it begins."),
        |ui| {
            ui.label(RichText::new(p.events().join(", ")).size(12.0));
        },
    );
    inspector::row(ui, "Length", false, None, |ui| {
        ui.label(
            RichText::new(match p.length() {
                Some(l) => format!("{} s", crate::number::shown(f64::from(l), 3)),
                None => "Until it's stopped".to_owned(),
            })
            .size(12.0),
        );
    });
    inspector::row(ui, "Nodes", false, None, |ui| {
        ui.label(RichText::new(p.nodes().join(", ")).size(12.0));
    });
    ui.add_space(6.0);
    ui.label(faint(
        "A synth is a text file: edit it, and what plays it starts again from it as it's saved."
            .to_owned(),
    ));
}

fn texture_ui(ui: &mut Ui, guid: &str, ctx: &mut Context) -> Option<AssetAction> {
    let info = ctx.db.get(guid)?;
    // Edits wait for Apply, as a model's do (importing again takes a moment).
    let saved = info.texture;
    let pending_id = egui::Id::new(("texture-import", guid));
    let mut s: TextureImport = ui.data(|d| d.get_temp(pending_id)).unwrap_or(saved);
    // HDR images (HDRI skies) keep their values as they are: no type, no mipmaps.
    let hdr = is_hdr_file(&info.path);
    let mut changed = false;
    if !hdr {
        inspector::row(
            ui,
            "Texture Type",
            false,
            Some("Colours are read as sRGB; normal maps and data as they are."),
            |ui| {
                changed |= choice(
                    ui,
                    "tex-kind",
                    &mut s.kind,
                    &[
                        (TextureKind::Color, "Color"),
                        (TextureKind::NormalMap, "Normal Map"),
                        (TextureKind::Data, "Data (masks)"),
                        (TextureKind::Lookup, "Lookup Table (LUT)"),
                    ],
                );
            },
        );
    }
    inspector::row(
        ui,
        "Max Size",
        false,
        Some("Larger images are scaled down to this on their longer side."),
        |ui| {
            changed |= choice(
                ui,
                "tex-max",
                &mut s.max_size,
                &[
                    (256, "256"),
                    (512, "512"),
                    (1024, "1024"),
                    (2048, "2048"),
                    (4096, "4096"),
                    (8192, "8192"),
                    (0, "As it is"),
                ],
            );
        },
    );
    inspector::row(ui, "Filter", false, None, |ui| {
        changed |= choice(
            ui,
            "tex-filter",
            &mut s.filter,
            &[
                (TextureFilter::Point, "Point (pixel art)"),
                (TextureFilter::Bilinear, "Bilinear"),
                (TextureFilter::Trilinear, "Trilinear"),
            ],
        );
    });
    inspector::row(ui, "Wrap", false, None, |ui| {
        changed |= choice(
            ui,
            "tex-wrap",
            &mut s.wrap,
            &[
                (TextureWrap::Repeat, "Repeat"),
                (TextureWrap::Clamp, "Clamp"),
                (TextureWrap::Mirror, "Mirror"),
            ],
        );
    });
    inspector::row(
        ui,
        "Anisotropy",
        false,
        Some("Sharper textures seen at a slant: 1 is off."),
        |ui| {
            changed |= choice(
                ui,
                "tex-aniso",
                &mut s.anisotropy,
                &[(1, "1 (off)"), (2, "2"), (4, "4"), (8, "8"), (16, "16")],
            );
        },
    );
    if !hdr {
        inspector::row(
            ui,
            "Mipmaps",
            false,
            Some("Smaller copies for far away: smoother and faster."),
            |ui| {
                changed |= widgets::checkbox(ui, &mut s.mipmaps, 20.0).changed();
            },
        );
    }
    inspector::row(
        ui,
        "Compression",
        false,
        Some(
            "How built games carry it. Normal: BC1, or BC3 with alpha (½ or 1 byte a pixel). \
             High: BC7 (1 byte a pixel), much closer to the original. Normal maps use BC5 \
             and HDR images BC6H either way.",
        ),
        |ui| {
            changed |= choice(
                ui,
                "tex-compression",
                &mut s.compression,
                &[
                    (umbara_assets::TextureCompression::None, "None"),
                    (umbara_assets::TextureCompression::Normal, "Normal Quality"),
                    (umbara_assets::TextureCompression::High, "High Quality"),
                ],
            );
        },
    );
    let mut clip = None;
    if !hdr {
        inspector::row(
            ui,
            "Sprite Sheet",
            false,
            Some("Columns × rows of frames, each GUID#fN (N from the top left, row by row)"),
            |ui| {
                let grid = |ui: &mut Ui, v: &mut u16, changed: &mut bool| {
                    let mut n = f32::from(*v);
                    let r = number(
                        ui,
                        &mut n,
                        NumberOpts {
                            speed: 0.1,
                            range: Some((1.0, 256.0)),
                            decimals: 0,
                            width: Some(44.0),
                            ..Default::default()
                        },
                    );
                    let new = n.round().clamp(1.0, 256.0) as u16;
                    if new != *v {
                        *v = new;
                        *changed = true;
                    }
                    r
                };
                grid(ui, &mut s.columns, &mut changed);
                ui.label("×");
                grid(ui, &mut s.rows, &mut changed);
            },
        );
        if s.frames() > 1 {
            let id = egui::Id::new(("sprite-fps", guid));
            let mut fps: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(12.0);
            inspector::row(
                ui,
                "Animation",
                false,
                Some("A clip showing the frames in turn, for a Mesh Renderer or a UI Image"),
                |ui| {
                    number(
                        ui,
                        &mut fps,
                        NumberOpts {
                            speed: 0.1,
                            range: Some((1.0, 120.0)),
                            decimals: 0,
                            width: Some(44.0),
                            ..Default::default()
                        },
                    );
                    ui.label("frames a second");
                    if ui.button("Create Clip").clicked() {
                        clip = Some(fps);
                    }
                },
            );
            ui.data_mut(|d| d.insert_temp(id, fps));
        }
    }
    let _ = changed;
    let mut out = None;
    let edited = s != saved;
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        if edited {
            let t = Tokens::get(ui.ctx());
            ui.label(
                RichText::new("Changed: Apply imports it again")
                    .size(11.5)
                    .color(t.text_faint),
            );
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add_enabled(edited, egui::Button::new("Apply")).clicked() {
                out = Some(AssetAction::TextureImport(guid.to_owned(), s));
            }
            if ui
                .add_enabled(edited, egui::Button::new("Revert"))
                .clicked()
            {
                s = saved;
            }
        });
    });
    ui.data_mut(|d| {
        if s == saved || out.is_some() {
            d.remove::<TextureImport>(pending_id);
        } else {
            d.insert_temp(pending_id, s);
        }
    });
    if let Some(fps) = clip {
        return Some(AssetAction::SpriteClip(guid.to_owned(), fps));
    }
    if let Some(img) = ctx.cache.image(ctx.db, guid) {
        let t = Tokens::get(ui.ctx());
        ui.add_space(6.0);
        let what = if img.is_hdr() {
            " · high dynamic range, for HDRI skies (Window > Lighting)"
        } else {
            ""
        };
        ui.label(
            RichText::new(format!("{} × {} pixels{what}", img.width, img.height))
                .size(11.5)
                .color(t.text_faint),
        );
        // Whether any pixel is see-through (BC3 then, not BC1): looked at once per import.
        let modified = ctx.db.get(guid).and_then(|a| a.modified);
        let alpha_id = egui::Id::new(("texture-alpha", guid));
        let alpha = match ui.data(|d| d.get_temp::<(Option<std::time::SystemTime>, bool)>(alpha_id))
        {
            Some((when, a)) if when == modified => a,
            _ => {
                let a = !img.is_hdr() && img.rgba.as_chunks::<4>().0.iter().any(|p| p[3] != 255);
                ui.data_mut(|d| d.insert_temp(alpha_id, (modified, a)));
                a
            }
        };
        let (format, size) = built_texture(&saved, [img.width, img.height], img.is_hdr(), alpha);
        ui.label(
            RichText::new(format!("In a build: {format} · {}", byte_size(size)))
                .size(11.5)
                .color(t.text_faint),
        )
        .on_hover_text(
            "The format built games carry it in and its size on the graphics card (with its \
                             mipmaps), at full Texture Quality",
        );
    }
    out
}

/// The format a texture is built in, and its size on the graphics card (bytes, mipmaps and
/// all), for `settings` and an image of `size` (`hdr`: high dynamic range; `alpha`: not all
/// opaque).
fn built_texture(
    settings: &TextureImport,
    size: [u32; 2],
    hdr: bool,
    alpha: bool,
) -> (&'static str, u64) {
    use umbara_assets::TextureCompression as C;
    let longest = size[0].max(size[1]).max(1);
    let scale = if settings.max_size > 0 && longest > settings.max_size {
        f64::from(settings.max_size) / f64::from(longest)
    } else {
        1.0
    };
    let (w, h) = (
        (f64::from(size[0]) * scale).round().max(1.0),
        (f64::from(size[1]) * scale).round().max(1.0),
    );
    let compressed = settings.compression != C::None && settings.kind != TextureKind::Lookup;
    let (format, bytes_per_pixel) = match (hdr, compressed) {
        (true, false) => ("RGBA16F", 8.0),
        (true, true) => ("BC6H", 1.0),
        (false, false) => ("RGBA8", 4.0),
        (false, true) if settings.kind == TextureKind::NormalMap => ("BC5", 1.0),
        (false, true) if settings.compression == C::High => ("BC7", 1.0),
        (false, true) if alpha => ("BC3", 1.0),
        (false, true) => ("BC1", 0.5),
    };
    let mips = if settings.mipmaps && !hdr {
        4.0 / 3.0
    } else {
        1.0
    };
    (format, (w * h * bytes_per_pixel * mips) as u64)
}

/// Bytes as people read them: "640 KB", "1.3 MB".
fn byte_size(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1024.0 * 1024.0 {
        format!("{:.1} MB", b / (1024.0 * 1024.0))
    } else if b >= 1024.0 {
        format!("{:.0} KB", b / 1024.0)
    } else {
        format!("{bytes} bytes")
    }
}

/// How a model is imported. Edits wait for Apply (importing again can take a while), and
/// what the model holds.
/// A file material's replacement: "From the file", or one of the project's materials
/// (`options`: GUID and name). A material dragged from the Project panel can be dropped on it.
/// Returns the new choice (`Some(None)`: back to the file's).
fn remap_picker(
    ui: &mut Ui,
    current: Option<&String>,
    options: &[(String, String)],
    ctx: &Context,
) -> Option<Option<String>> {
    let t = Tokens::get(ui.ctx());
    let label = match current {
        None => "From the file".to_owned(),
        Some(g) => options
            .iter()
            .find(|(o, _)| o == g)
            .map_or_else(|| "Missing".to_owned(), |(_, n)| n.clone()),
    };
    let mut picked = None;
    let resp = widgets::combo(ui.id().with("remap-pick"))
        .selected_text(RichText::new(label).color(match current {
            None => t.text_dim,
            Some(_) => t.text,
        }))
        .width(ui.available_width().max(40.0))
        .show_ui(ui, |ui| {
            ui.set_min_width(220.0);
            if ui
                .selectable_label(current.is_none(), "From the file")
                .clicked()
            {
                picked = Some(None);
            }
            for (g, n) in options {
                if ui.selectable_label(current == Some(g), n).clicked() {
                    picked = Some(Some(g.clone()));
                }
            }
        })
        .response;
    if let Some(p) = resp.dnd_hover_payload::<crate::project_browser::AssetDrag>()
        && umbara_assets::AssetKind::of(&p.0) == umbara_assets::AssetKind::Material
    {
        ui.painter().rect_stroke(
            resp.rect.expand(1.0),
            4.0,
            egui::Stroke::new(1.5, t.accent),
            egui::StrokeKind::Outside,
        );
        if crate::widgets::dropped::<crate::project_browser::AssetDrag>(&resp).is_some()
            && let Some(g) = ctx.db.guid(&p.0)
        {
            picked = Some(Some(g.to_owned()));
        }
    }
    picked.filter(|p| p.as_ref() != current)
}

fn model_ui(ui: &mut Ui, guid: &str, ctx: &mut Context) -> Option<AssetAction> {
    let saved = ctx.db.get(guid)?.model.clone();
    let id = egui::Id::new(("model-import", guid));
    let mut s: ModelImport = ui.data(|d| d.get_temp(id)).unwrap_or_else(|| saved.clone());
    // What the model holds as imported now: its parts, animations and materials, to pick
    // from.
    let mut materials: Vec<String> = Vec::new();
    let (parts, animations) = match ctx.cache.model_for_drawing(ctx.db, guid) {
        Some(m) => {
            for mesh in &m.meshes {
                let name = &mesh.material.name;
                if !name.is_empty() && !materials.contains(name) {
                    materials.push(name.clone());
                }
            }
            let parts: Vec<String> = (0..m.nodes.len())
                .filter(|&n| !m.nodes[n].meshes.is_empty())
                .map(|n| m.node_path(n))
                .collect();
            let cut: Vec<&str> = saved.clips.iter().map(|c| c.name.as_str()).collect();
            let animations: Vec<(String, f32)> = m
                .animations
                .iter()
                .filter(|a| !cut.contains(&a.name.as_str()))
                .map(|a| (a.name.clone(), a.length()))
                .collect();
            (parts, animations)
        }
        None => (Vec::new(), Vec::new()),
    };
    inspector::row(
        ui,
        "Scale Factor",
        false,
        Some("Multiplies the model's size, once converted to meters."),
        |ui| {
            number(
                ui,
                &mut s.scale,
                NumberOpts {
                    speed: 0.01,
                    range: Some((0.0001, 10000.0)),
                    decimals: 4,
                    ..Default::default()
                },
            );
        },
    );
    inspector::row(
        ui,
        "Forward",
        false,
        Some(
            "Which way the model looks in its file: it's turned to look along -Z, the engine's forward.",
        ),
        |ui| {
            widgets::combo("model-forward")
                .selected_text(s.forward.label())
                .width(ui.available_width().max(40.0))
                .show_ui(ui, |ui| {
                    for f in umbara_assets::ModelForward::ALL {
                        ui.selectable_value(&mut s.forward, f, f.label());
                    }
                });
        },
    );
    inspector::row(
        ui,
        "Normals",
        false,
        Some("As the file has them, or calculated: smooth, or flat (faceted)."),
        |ui| {
            choice(
                ui,
                "model-normals",
                &mut s.normals,
                &[
                    (NormalsImport::Import, "Import"),
                    (NormalsImport::Smooth, "Calculate Smooth"),
                    (NormalsImport::Flat, "Calculate Flat"),
                ],
            );
        },
    );
    inspector::row(
        ui,
        "Bake Scale",
        false,
        Some(
            "Its parts' scales put into their meshes, the parts at 1: meshes of their real size to use on their own (a file from Blender scales its parts by 100). Not for skinned or animated models.",
        ),
        |ui| {
            widgets::checkbox(ui, &mut s.bake_scale, 20.0);
        },
    );
    inspector::row(
        ui,
        "Root At Origin",
        false,
        Some(
            "Its top parts moved (with their animation) to the model's origin: a kit's piece saved away from it sits where it's placed.",
        ),
        |ui| {
            widgets::checkbox(ui, &mut s.root_at_origin, 20.0);
        },
    );
    inspector::row(
        ui,
        "Import Materials",
        false,
        Some("The model's own materials and textures; off, the default material."),
        |ui| {
            widgets::checkbox(ui, &mut s.materials, 20.0);
        },
    );
    // Materials: each of the file's, or a material of the project in its place.
    if !materials.is_empty() {
        let remapped = materials
            .iter()
            .filter(|n| s.remap.contains_key(*n))
            .count();
        egui::CollapsingHeader::new(if remapped == 0 {
            format!("Materials ({})", materials.len())
        } else {
            format!("Materials ({}, {remapped} remapped)", materials.len())
        })
        .id_salt(("model-materials", guid))
        .default_open(remapped > 0)
        .show(ui, |ui| {
            ui.label(
                RichText::new(
                    "A material of the project in place of the file's: where the file's lacks \
                     its textures, or to share one. Drop one on a row, or pick it.",
                )
                .size(11.5)
                .color(Tokens::get(ui.ctx()).text_faint),
            );
            let options: Vec<(String, String)> = ctx
                .db
                .of_kind(umbara_assets::AssetKind::Material)
                .map(|a| (a.guid.clone(), a.name()))
                .collect();
            for (i, name) in materials.iter().enumerate() {
                ui.push_id(("remap", i), |ui| {
                    inspector::row(ui, name, false, None, |ui| {
                        if let Some(to) = remap_picker(ui, s.remap.get(name), &options, ctx) {
                            match to {
                                Some(g) => {
                                    s.remap.insert(name.clone(), g);
                                }
                                None => {
                                    s.remap.remove(name);
                                }
                            }
                        }
                    });
                });
            }
        });
    }
    // Parts: the nodes with meshes, each shown or placed switched off.
    if !parts.is_empty() {
        let hidden = s.hidden.len();
        egui::CollapsingHeader::new(if hidden == 0 {
            format!("Parts ({})", parts.len())
        } else {
            format!("Parts ({}, {hidden} hidden)", parts.len())
        })
        .id_salt(("model-parts", guid))
        .show(ui, |ui| {
            ui.label(
                RichText::new("Unticked parts are placed switched off.")
                    .size(11.5)
                    .color(Tokens::get(ui.ctx()).text_faint),
            );
            egui::ScrollArea::vertical()
                .max_height(220.0)
                .id_salt(("model-parts-list", guid))
                .show(ui, |ui| {
                    for path in &parts {
                        let mut shown = !s.hidden.contains(path);
                        let name = path.rsplit('/').next().unwrap_or(path);
                        let resp = ui.checkbox(&mut shown, name).on_hover_text(path);
                        if resp.changed() {
                            if shown {
                                s.hidden.retain(|h| h != path);
                            } else {
                                s.hidden.push(path.clone());
                            }
                        }
                    }
                });
        });
    }
    // Clips cut from its animations.
    if !animations.is_empty() {
        egui::CollapsingHeader::new(format!("Clips ({})", s.clips.len()))
            .id_salt(("model-clips", guid))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(
                        "Parts of an animation as clips of their own (after the file's: \
                         theirs keep their numbers).",
                    )
                    .size(11.5)
                    .color(Tokens::get(ui.ctx()).text_faint),
                );
                let mut remove = None;
                for (i, c) in s.clips.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut c.name).desired_width(110.0));
                        widgets::combo(("model-clip-source", guid, i))
                            .selected_text(c.source.clone())
                            .width(110.0)
                            .show_ui(ui, |ui| {
                                for (a, len) in &animations {
                                    if ui.selectable_label(c.source == *a, a).clicked() {
                                        c.source = a.clone();
                                        c.start = 0.0;
                                        c.end = *len;
                                    }
                                }
                            });
                        for v in [&mut c.start, &mut c.end] {
                            number(
                                ui,
                                v,
                                NumberOpts {
                                    speed: 0.01,
                                    range: Some((0.0, 10000.0)),
                                    decimals: 2,
                                    width: Some(50.0),
                                    ..Default::default()
                                },
                            );
                        }
                        if ui.small_button("✕").on_hover_text("Remove").clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = remove {
                    s.clips.remove(i);
                }
                if ui.small_button("Add Clip").clicked()
                    && let Some((a, len)) = animations.first()
                {
                    s.clips.push(umbara_assets::ModelClip {
                        name: format!("{a} part"),
                        source: a.clone(),
                        start: 0.0,
                        end: *len,
                    });
                }
            });
    }
    let mut out = None;
    let edited = s != saved;
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add_enabled(edited, egui::Button::new("Apply")).clicked() {
                out = Some(AssetAction::ModelImport(guid.to_owned(), s.clone()));
            }
            if ui
                .add_enabled(edited, egui::Button::new("Revert"))
                .clicked()
            {
                s = saved.clone();
            }
        });
    });
    ui.data_mut(|d| {
        if s == saved || out.is_some() {
            d.remove::<ModelImport>(id);
        } else {
            d.insert_temp(id, s);
        }
    });
    let t = Tokens::get(ui.ctx());
    ui.add_space(8.0);
    match ctx.cache.model_for_drawing(ctx.db, guid) {
        Some(m) => {
            let vertices: usize = m.meshes.iter().map(|m| m.data.positions.len()).sum();
            let triangles: usize = m.meshes.iter().map(|m| m.data.indices.len() / 3).sum();
            let (lo, hi) = m.meshes.iter().fold(
                (glam::Vec3::splat(f32::MAX), glam::Vec3::splat(f32::MIN)),
                |(lo, hi), m| (lo.min(m.data.min), hi.max(m.data.max)),
            );
            let size = if m.meshes.is_empty() {
                glam::Vec3::ZERO
            } else {
                hi - lo
            };
            let n = |count: usize, one: &str, many: &str| {
                format!("{count} {}", if count == 1 { one } else { many })
            };
            for line in [
                format!(
                    "{} · {} · {}",
                    n(m.meshes.len(), "mesh", "meshes"),
                    n(m.nodes.len(), "node", "nodes"),
                    n(m.images.len(), "texture", "textures")
                ),
                format!(
                    "{} · {}",
                    n(vertices, "vertex", "vertices"),
                    n(triangles, "triangle", "triangles")
                ),
                format!(
                    "Meshes span {:.2} × {:.2} × {:.2} m (before their nodes)",
                    size.x, size.y, size.z
                ),
            ] {
                ui.label(RichText::new(line).size(11.5).color(t.text_faint));
            }
        }
        None => {
            ui.label(RichText::new("Importing…").size(11.5).color(t.text_faint));
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(100));
        }
    }
    out
}

/// Whether a file is a high dynamic range image (`.hdr`, `.exr`).
fn is_hdr_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("hdr") || e.eq_ignore_ascii_case("exr"))
}

fn render_texture_ui(ui: &mut Ui, path: &Path, guid: &str, ctx: &mut Context) {
    let Some(mut rt) = ctx.cache.render_texture(ctx.db, guid) else {
        ui.label("This render texture can't be read.");
        return;
    };
    let mut changed = false;
    let sizes = [
        (128, "128"),
        (256, "256"),
        (512, "512"),
        (1024, "1024"),
        (2048, "2048"),
    ];
    inspector::row(ui, "Width", false, None, |ui| {
        changed |= choice(ui, "rt-w", &mut rt.width, &sizes)
    });
    inspector::row(ui, "Height", false, None, |ui| {
        changed |= choice(ui, "rt-h", &mut rt.height, &sizes)
    });
    let t = Tokens::get(ui.ctx());
    ui.add_space(6.0);
    ui.label(
        RichText::new(
            "A camera draws into it when its Camera Target names it; materials and mesh \
             renderers show it as a texture.",
        )
        .size(11.5)
        .color(t.text_faint),
    );
    if changed && let Ok(text) = rt.to_ron() {
        let _ = ctx.write_asset(path, &text);
        ctx.cache.invalidate(&[guid.to_owned()]);
    }
}

/// A new render texture's file.
pub fn new_render_texture_text() -> String {
    RenderTextureData::default().to_ron().unwrap_or_default()
}

/// A new material's file.
pub fn new_material_text() -> String {
    MaterialData::default().to_ron().unwrap_or_default()
}

/// A new shader's file: a lit surface shader with a colour, a texture and a smoothness, and
/// comments saying what's there.
pub fn new_shader_text() -> String {
    NEW_SHADER.to_owned()
}

/// A new post-processing shader's file: a vignette with a tint, commented.
pub fn new_post_shader_text() -> String {
    NEW_POST_SHADER.to_owned()
}

const NEW_POST_SHADER: &str = r#"// A post-processing shader: it changes the camera's image after lighting (in HDR, before
// bloom and tonemapping). Make a material with it and add the material to a post-processing
// profile's Custom Effects. See docs/concepts/shaders.md.
shader "Custom/New Effect" {
    stage: post,
}

properties {
    /// The colour the edges of the image go towards.
    tint: Color = (0.1, 0.05, 0.2, 1),
    strength: Range(0, 1) = 0.5,
}

// `in`: uv, color (the image there), depth (meters), time, size (pixels).
// Helpers: scene(uv) reads the image elsewhere, scene_depth(uv) its depth.
fn post(in: PostInput) -> vec4<f32> {
    let d = distance(in.uv, vec2<f32>(0.5));
    let edge = smoothstep(0.3, 0.8, d) * props.strength;
    return vec4<f32>(mix(in.color.rgb, props.tint.rgb, edge), in.color.a);
}
"#;

const NEW_SHADER: &str = r#"// A surface shader: it says what the surface is, the engine lights it (every light, shadows,
// reflections, fog, ambient occlusion). See docs/concepts/shaders.md.
shader "Custom/New Shader" {
    lighting: lit,      // lit, or unlit: albedo + emission as they are
    surface: opaque,    // what new materials start as: opaque, cutout, transparent, fade, additive
}

// Each property shows in its materials' Inspector. Types: Float, Range(a, b), Int, Toggle,
// Enum(A, B), Color, Color(hdr), Vector, Texture2D = white | black | gray | normal.
properties {
    /// The surface's colour, times the base map.
    base_color: Color = (1, 1, 1, 1),
    base_map: Texture2D = white,
    smoothness: Range(0, 1) = 0.5,
}

// `in`: world, normal, tangent, uv, view_dir, screen, time, tint.
// Returns albedo, alpha, normal (tangent space), metallic, smoothness, occlusion, emission.
fn surface(in: SurfaceInput) -> Surface {
    var s = default_surface();
    let c = sample(base_map, in.uv) * props.base_color;
    s.albedo = c.rgb;
    s.alpha = c.a;
    s.smoothness = props.smoothness;
    return s;
}
"#;

/// A settings asset's text, parsed; written back (and read again) after `edit` changed it.
/// Returns an error for the console.
pub(crate) fn edit_text_asset<T: Clone + PartialEq>(
    ui: &mut Ui,
    guid: &str,
    ctx: &mut Context,
    parse: fn(&str) -> Result<T, String>,
    write: fn(&T) -> String,
    edit: impl FnOnce(&mut Ui, &mut T, &mut Context) -> bool,
) -> Option<String> {
    let t = Tokens::get(ui.ctx());
    let Some(text) = ctx.cache.text(ctx.db, guid) else {
        ui.label(RichText::new("No settings asset chosen.").color(t.text_faint));
        return None;
    };
    let mut value = match parse(&text) {
        Ok(v) => v,
        Err(e) => {
            ui.label(RichText::new(format!("This file can't be read: {e}")).color(t.danger));
            return None;
        }
    };
    if !edit(ui, &mut value, ctx) {
        return None;
    }
    let path = ctx.db.path(guid)?.to_owned();
    ctx.cache.invalidate(&[guid.to_owned()]);
    ctx.write_asset(&path, &write(&value))
        .err()
        .map(|e| format!("{}: {e}", path.display()))
}

/// A graphics settings asset's fields (also Project Settings > Graphics).
pub fn graphics_ui(ui: &mut Ui, guid: &str, ctx: &mut Context) -> Option<String> {
    edit_text_asset(
        ui,
        guid,
        ctx,
        umbara_scene::settings::GraphicsSettings::from_ron,
        umbara_scene::settings::GraphicsSettings::to_ron,
        |ui, g, ctx| {
            let id = egui::Id::new(("graphics", guid.to_owned()));
            inspector::sectioned_settings_ui(ui, g, id, GRAPHICS_SECTIONS, ctx)
        },
    )
}

/// The graphics settings' sections, each field in one (a test checks none is missing).
const GRAPHICS_SECTIONS: &[inspector::Section] = &[
    (
        "Resolution",
        "scan",
        &[
            "render_scale",
            "upscaler",
            "dittosr_sharpness",
            "vsync",
            "frame_generation",
        ],
    ),
    (
        "Shadows",
        "sun",
        &[
            "shadows",
            "shadow_distance",
            "shadow_cascades",
            "cascade_split",
            "shadow_filtering",
            "shadow_softness",
            "ray_traced_shadows",
        ],
    ),
    (
        "Lighting",
        "lightbulb",
        &[
            "ray_tracing",
            "reflection_probes",
            "subsurface_scattering",
            "light_layers",
            "light_layer_names",
        ],
    ),
    (
        "Rendering",
        "box",
        &[
            "texture_quality",
            "occlusion_culling",
            "order_independent_transparency",
        ],
    ),
    (
        "Display",
        "monitor",
        &["hdr_output", "paper_white", "peak_brightness"],
    ),
    ("Post-processing", "image", &["post_profile"]),
];

/// A physics settings asset's fields and layer matrix (also Project Settings > Physics).
pub fn physics_ui(ui: &mut Ui, guid: &str, ctx: &mut Context) -> Option<String> {
    edit_text_asset(
        ui,
        guid,
        ctx,
        umbara_scene::settings::PhysicsSettings::from_ron,
        umbara_scene::settings::PhysicsSettings::to_ron,
        crate::app::physics_settings_ui,
    )
}

/// A physics material's fields: friction, bounciness and how they combine.
fn physics_material_ui(ui: &mut Ui, guid: &str, ctx: &mut Context) -> Option<String> {
    edit_text_asset(
        ui,
        guid,
        ctx,
        umbara_scene::components::PhysicsMaterial::from_ron,
        umbara_scene::components::PhysicsMaterial::to_ron,
        |ui, m, ctx| {
            let id = egui::Id::new(("physics-material", guid.to_owned()));
            inspector::settings_ui(ui, m, id, ctx)
        },
    )
}

/// A post-processing profile's fields.
pub(crate) fn post_profile_ui(ui: &mut Ui, guid: &str, ctx: &mut Context) -> Option<String> {
    edit_text_asset(
        ui,
        guid,
        ctx,
        umbara_scene::components::PostProfile::from_ron,
        umbara_scene::components::PostProfile::to_ron,
        |ui, p, ctx| effects_ui(ui, p, guid, ctx),
    )
}

/// Which settings asset of a kind the project uses: a picker in a row. True when changed.
pub fn settings_asset_row(
    ui: &mut Ui,
    label: &str,
    guid: &mut String,
    kind: Kind,
    ctx: &mut Context,
) -> bool {
    let mut changed = false;
    inspector::row(ui, label, false, None, |ui| {
        changed = inspector::asset_picker(
            ui,
            egui::Id::new(("settings-asset", label)),
            guid,
            kind,
            ctx,
        )
        .0;
    });
    changed
}

/// New settings assets' and profiles' files.
pub fn new_graphics_text() -> String {
    umbara_scene::settings::GraphicsSettings::default().to_ron()
}

pub fn new_physics_text() -> String {
    umbara_scene::settings::PhysicsSettings::default().to_ron()
}

pub fn new_animator_text() -> String {
    umbara_scene::animator::AnimatorController::default().to_ron()
}

pub fn new_animation_text() -> String {
    umbara_scene::animation::AnimationClip::default().to_ron()
}

pub fn new_physics_material_text() -> String {
    umbara_scene::components::PhysicsMaterial::default().to_ron()
}

pub fn new_post_profile_text() -> String {
    umbara_scene::components::PostProfile::default().to_ron()
}

/// Every effect a post-processing profile has, in the order the Inspector lists them: its
/// title, icon and field. `$m!(title, icon, field)` for each (a test checks none is missing).
macro_rules! post_effects {
    ($m:ident) => {
        $m!("Tonemapping", "sun", tonemapping);
        $m!("Exposure", "lightbulb", exposure);
        $m!("Local Exposure", "lightbulb", local_exposure);
        $m!("Bloom", "sun", bloom);
        $m!("Color Adjustments", "palette", color_adjustments);
        $m!("Color Grading", "palette", color_grading);
        $m!("Vignette", "scan", vignette);
        $m!("Chromatic Aberration", "scan", chromatic_aberration);
        $m!("Ambient Occlusion", "box", ambient_occlusion);
        $m!("Global Illumination", "sun", global_illumination);
        $m!("Reflections", "image", reflections);
        $m!("Depth of Field", "scan", depth_of_field);
        $m!("Motion Blur", "move", motion_blur);
        $m!("Sharpening (CAS)", "scan", sharpening);
        $m!("Volumetric Fog", "sun", volumetric_fog);
        $m!("God Rays", "sun", god_rays);
    };
}

/// A post-processing profile as sections, one per effect it has: its title bar folds it and
/// its checkbox turns it on or off (off: a volume using the profile turns it off; an effect
/// that's off shows its values dimmed); Remove Effect takes it out of the profile (a volume
/// then leaves it as it is).
fn effects_ui(
    ui: &mut Ui,
    p: &mut umbara_scene::components::PostProfile,
    guid: &str,
    ctx: &mut Context,
) -> bool {
    let before = p.clone();
    let id = egui::Id::new(("post-effects", guid.to_owned()));
    // The effects listed: those the profile has, on or off. The rest: offered by Add Effect.
    // (The custom effects' section shows while it's been added, even empty.)
    let listed_id = id.with("listed");
    let mut listed: Vec<String> = ui.data(|d| d.get_temp(listed_id)).unwrap_or_default();
    let mut offered: Vec<(&'static str, &'static str)> = Vec::new();
    // The Inspector's margin: sections reach its edges, as components do.
    ui.add_space(4.0);
    macro_rules! effect {
        ($title:expr, $icon:expr, $field:ident) => {{
            let key = stringify!($field);
            if !p.has_effect(key) {
                offered.push(($title, key));
            } else {
                // Each in its own id space: their rows share names (Intensity, Tint…).
                ui.push_id(key, |ui| {
                    let open_id = id.with(key);
                    let mut open = ui
                        .data_mut(|d| d.get_persisted::<bool>(open_id))
                        .unwrap_or(true);
                    let mut on = p.$field.enabled;
                    let picked = inspector::section_header::<1>(
                        ui,
                        $title,
                        $icon,
                        &mut open,
                        Some(&mut on),
                        false,
                        [(inspector::SectionAction::Remove, "Remove Effect", true)],
                    );
                    if on != p.$field.enabled {
                        p.set_effect(key, on);
                    }
                    if picked.is_some() {
                        p.remove_effect(key);
                    }
                    ui.data_mut(|d| d.insert_persisted(open_id, open));
                    if open && picked.is_none() {
                        inspector::body(ui, |ui| {
                            ui.add_enabled_ui(on, |ui| {
                                inspector::settings_ui(
                                    ui,
                                    &mut p.$field,
                                    open_id.with("fields"),
                                    ctx,
                                );
                            });
                        });
                    }
                });
            }
        }};
    }
    post_effects!(effect);
    let mut custom_listed = !p.custom.is_empty() || listed.iter().any(|l| l == "custom");
    if custom_listed && custom_effects_ui(ui, p, id.with("custom"), ctx) {
        // Removed: every one of them goes, and the section with them.
        p.custom.clear();
        listed.retain(|l| l != "custom");
        custom_listed = false;
    }
    // Add Effect: what isn't listed.
    ui.add_space(10.0);
    ui.vertical_centered(|ui| {
        let resp = widgets::add_button(
            ui,
            !offered.is_empty() || !custom_listed,
            "sparkles",
            "Add Effect",
        );
        widgets::centered_menu(&resp).show(|ui| {
            ui.set_width(220.0);
            for (title, key) in &offered {
                if ui.button(*title).clicked() {
                    p.set_effect(key, true);
                }
            }
            if !custom_listed && ui.button("Custom Effect").clicked() {
                listed.push("custom".to_owned());
                p.custom.push(Default::default());
            }
        });
    });
    ui.data_mut(|d| d.insert_temp(listed_id, listed));
    *p != before
}

/// The profile's own effects: materials made with post-processing shaders, in the order
/// they're applied, each with its strength. True when the section was removed (its menu's
/// Remove Effect: all of them).
fn custom_effects_ui(
    ui: &mut Ui,
    p: &mut umbara_scene::components::PostProfile,
    id: egui::Id,
    ctx: &mut Context,
) -> bool {
    let t = Tokens::get(ui.ctx());
    ui.push_id("custom-effects", |ui| {
        let mut open = ui.data_mut(|d| d.get_persisted::<bool>(id)).unwrap_or(true);
        let picked = inspector::section_header::<1>(
            ui,
            "Custom Effects",
            "sliders-horizontal",
            &mut open,
            None,
            false,
            [(inspector::SectionAction::Remove, "Remove Effect", true)],
        );
        ui.data_mut(|d| d.insert_persisted(id, open));
        if picked.is_some() {
            return true;
        }
        if !open {
            return false;
        }
        inspector::body(ui, |ui| {
            if p.custom.is_empty() {
                ui.label(
                    RichText::new(
                        "Materials made with post-processing shaders (stage: post), applied \
                         in order after depth of field and before bloom.",
                    )
                    .size(11.5)
                    .color(t.text_faint),
                );
            }
            let mut remove = None;
            for (i, e) in p.custom.iter_mut().enumerate() {
                ui.push_id(i, |ui| {
                    inspector::row(ui, &format!("Effect {}", i + 1), false, None, |ui| {
                        widgets::checkbox(ui, &mut e.enabled, 20.0);
                        ui.add_space(4.0);
                        let w = ui.available_width() - 28.0;
                        ui.allocate_ui(egui::vec2(w, 20.0), |ui| {
                            let _ = inspector::asset_picker(
                                ui,
                                ui.id().with("material"),
                                &mut e.material.0,
                                Kind::Material,
                                ctx,
                            );
                        });
                        if crate::icons::remove_button(ui, "Remove the effect").clicked() {
                            remove = Some(i);
                        }
                    });
                    ui.add_enabled_ui(e.enabled, |ui| {
                        inspector::row(ui, "Intensity", false, None, |ui| {
                            slider(ui, &mut e.intensity, 0.0..=1.0);
                        });
                    });
                    // A material whose shader isn't a post-processing one does nothing here.
                    let wrong = !e.material.0.is_empty()
                        && ctx
                            .cache
                            .material(ctx.db, &e.material.0)
                            .and_then(|m| ctx.cache.shader(ctx.db, &m.shader).ok())
                            .is_none_or(|d| d.stage != shader::Stage::Post);
                    if wrong {
                        ui.label(
                            RichText::new(
                                "Its shader isn't a post-processing shader (stage: post)",
                            )
                            .size(11.5)
                            .color(t.danger),
                        );
                    }
                    ui.add_space(4.0);
                });
            }
            if let Some(i) = remove {
                p.custom.remove(i);
            }
            if ui.button("Add Effect").clicked() {
                p.custom.push(Default::default());
            }
        });
        false
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Standard's optional parts: their settings in their section, shown only while they're
    /// on; every setting of the shader in exactly one place.
    #[test]
    fn standard_parts_show_their_settings_in_sections() {
        let Some(standard) = shader::ShaderDecl::builtin(shader::STANDARD) else {
            unreachable!("Standard")
        };
        let m = MaterialData::default();
        let rows = |on: &[&str]| -> Vec<String> {
            standard
                .properties
                .iter()
                .filter(|p| standard_row(&p.name, &m, on))
                .map(|p| p.name.clone())
                .collect()
        };
        let off = rows(&[]);
        for toggle in [
            "clearcoat",
            "sheen",
            "anisotropy",
            "transmission",
            "specular",
        ] {
            assert!(
                off.iter().any(|r| r == toggle),
                "{toggle}'s toggle has a row"
            );
        }
        for hidden in ["clearcoat_strength", "ior", "sheen_color", "layers_map"] {
            assert!(!off.iter().any(|r| r == hidden), "{hidden} is in a section");
        }
        assert!(rows(&["clearcoat"]).iter().any(|r| r == "layers_map"));
        // IOR once: in Specular's section when both are on.
        assert!(section_settings("transmission", &["transmission"]).contains(&"ior"));
        let both = ["transmission", "specular"];
        assert!(!section_settings("transmission", &both).contains(&"ior"));
        assert!(section_settings("specular", &both).contains(&"ior"));
        // Each of Standard's settings is somewhere: a row, or a section.
        for p in &standard.properties {
            let in_section = STANDARD_SECTIONS
                .iter()
                .any(|(_, _, s)| s.contains(&p.name.as_str()));
            let all_on: Vec<&str> = STANDARD_SECTIONS.iter().map(|(t, _, _)| *t).collect();
            let row = standard_row(&p.name, &m, &all_on)
                || matches!(p.name.as_str(), "occlusion" | "normal_scale");
            assert!(row != in_section, "{} in one place", p.name);
        }
    }

    /// A slider dragged sets its value once, when let go (shown as it moves meanwhile).
    #[test]
    fn dragged_values_are_set_when_let_go() {
        use egui_kittest::Harness;
        let mut h = Harness::builder()
            .with_size(egui::vec2(300.0, 40.0))
            .build_ui_state(
                |ui, (v, sets): &mut (f32, u32)| {
                    if dragged_then_set(ui, "q", v, |ui, q| {
                        widgets::slider_with(
                            ui,
                            q,
                            0.0..=1.0,
                            widgets::SliderOpts {
                                width: Some(262.0),
                                ..Default::default()
                            },
                        )
                    }) {
                        *sets += 1;
                    }
                },
                (0.0, 0),
            );
        h.run();
        let button = |pressed: bool, x: f32| egui::Event::PointerButton {
            pos: egui::pos2(x, 20.0),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        h.event(egui::Event::PointerMoved(egui::pos2(20.0, 20.0)));
        h.event(button(true, 20.0));
        h.run();
        for x in [60.0, 100.0, 140.0] {
            h.event(egui::Event::PointerMoved(egui::pos2(x, 20.0)));
            h.run();
        }
        assert_eq!(*h.state(), (0.0, 0), "dragged: not set yet");
        h.event(button(false, 140.0));
        h.run();
        let (v, sets) = *h.state();
        assert_eq!(sets, 1, "set once");
        assert!(v > 0.5, "where it was let go: {v}");
    }

    /// The Inspector lists every effect a profile has (Add Effect offers the rest): a new
    /// effect left out of `post_effects!` could never be added.
    #[test]
    fn every_post_effect_can_be_added() {
        use bevy_reflect::structs::Struct;
        let mut listed: Vec<&str> = Vec::new();
        macro_rules! key {
            ($title:expr, $icon:expr, $field:ident) => {
                listed.push(stringify!($field));
            };
        }
        post_effects!(key);
        let p = umbara_scene::components::PostProfile::default();
        let effects: Vec<&str> = (0..p.field_len())
            .filter_map(|i| p.name_at(i))
            .filter(|name| {
                p.has_effect(name) || {
                    let mut q = p.clone();
                    q.set_effect_enabled(name, true);
                    q.has_effect(name)
                }
            })
            .collect();
        assert!(effects.contains(&"local_exposure"), "{effects:?}");
        assert_eq!(listed, effects);
    }

    /// Every graphics setting is in one of the Inspector's sections, once (one left out
    /// couldn't be set there).
    #[test]
    fn every_graphics_setting_has_a_section() {
        use bevy_reflect::structs::Struct;
        let g = umbara_scene::settings::GraphicsSettings::default();
        let mut fields: Vec<&str> = (0..g.field_len()).filter_map(|i| g.name_at(i)).collect();
        let mut sectioned: Vec<&str> = GRAPHICS_SECTIONS
            .iter()
            .flat_map(|s| s.2.iter().copied())
            .collect();
        fields.sort_unstable();
        sectioned.sort_unstable();
        assert_eq!(sectioned, fields);
    }

    /// What a script set shows in its property's row and goes back as it was set, for every
    /// kind a script can set (a choice by its index, a toggle as 0 or 1).
    #[test]
    fn script_values_round_trip() {
        use umbara_scene::ShaderValue as V;
        let cases = [
            (PropertyKind::Float, V::Number(1.5)),
            (PropertyKind::Range(0.0, 1.0), V::Number(0.35)),
            (PropertyKind::Int, V::Number(3.0)),
            (PropertyKind::Toggle, V::Number(1.0)),
            (
                PropertyKind::Enum(vec!["a".into(), "b".into()]),
                V::Number(1.0),
            ),
            (
                PropertyKind::Color { hdr: false },
                V::Color([1.0, 0.2, 0.1, 1.0]),
            ),
            (PropertyKind::Vector, V::Vector([1.0, 2.0, 3.0, 4.0])),
        ];
        for (kind, v) in cases {
            let shown = shown_value(&kind, &v);
            assert!(shown.is_some(), "{kind:?}");
            assert_eq!(shown.and_then(|s| script_value(&kind, &s)), Some(v));
        }
        // A number set on a colour is nothing the renderer uses: not shown as one.
        assert_eq!(
            shown_value(&PropertyKind::Color { hdr: false }, &V::Number(1.0)),
            None
        );
    }

    /// Create > Shader's template reads and compiles, and new materials use Standard.
    #[test]
    fn the_shader_template_compiles() {
        let decl = umbara_assets::ShaderDecl::parse(&new_shader_text());
        let Ok(decl) = decl else {
            unreachable!("{:?}", decl.err());
        };
        assert_eq!(decl.name, "Custom/New Shader");
        assert_eq!(decl.textures().count(), 1);
        assert_eq!(umbara_render::custom::check(&decl), Ok(()));
        let m = MaterialData::from_ron(&new_material_text());
        assert!(m.is_ok_and(|m| m.shader == shader::STANDARD));
        let post = umbara_assets::ShaderDecl::parse(&new_post_shader_text());
        let Ok(post) = post else {
            unreachable!("{:?}", post.err());
        };
        assert_eq!(post.stage, shader::Stage::Post);
        assert_eq!(umbara_render::custom::check(&post), Ok(()));
    }
}
