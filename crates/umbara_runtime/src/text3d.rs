//! 3D Text: each text laid out as the interface's is, made into a mesh of glyph quads over
//! the text atlas (`gen:text-atlas`) with a material of the built-in Text shader, under the
//! entity's name (`gen:text3d:<id>`); made again only when the text, its look or the atlas
//! change. Drawn as a mesh renderer would draw it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use umbara_assets::shader::PropertyValue;
use umbara_assets::{
    AssetCache, AssetSource, MaterialData, MeshData, SurfaceMode, TextureFilter, TextureImport,
    TextureKind, generated,
};
use umbara_scene::Scene;
use umbara_scene::components::{EntityId, MaterialRef, MeshRef, MeshRenderer, Text3D, TextAlign};

use crate::text::rich::Align;
use crate::text::{TextEngine, TextSettings, VAlign, atlas, layout};

/// The atlas 3D text draws from.
pub const ATLAS: &str = "gen:text-atlas";
/// Points a meter (text is laid out in points).
const POINTS: f32 = 100.0;

fn engine() -> &'static Arc<Mutex<TextEngine>> {
    static ENGINE: OnceLock<Arc<Mutex<TextEngine>>> = OnceLock::new();
    ENGINE.get_or_init(Arc::default)
}

/// The shared atlas's version (it changes as glyphs are added to it).
#[cfg(test)]
pub(crate) fn atlas_version() -> u64 {
    engine().lock().map_or(0, |e| e.atlas.version)
}

pub fn mesh_name(id: EntityId) -> String {
    format!("gen:text3d:{}", id.0)
}

pub fn material_name(id: EntityId) -> String {
    format!("gen:text3d-mat:{}", id.0)
}

/// How `e` is drawn if it's a 3D text without a mesh renderer of its own: its mesh and
/// material, as a renderer.
pub fn renderer(scene: &Scene, e: umbara_scene::Entity) -> Option<MeshRenderer> {
    let t = scene.get_ref::<Text3D>(e).filter(|t| t.enabled)?;
    if t.text.is_empty() {
        return None;
    }
    let id = scene.id(e);
    Some(MeshRenderer {
        mesh: MeshRef::new(mesh_name(id)),
        material: MaterialRef::new(material_name(id)),
        cast_shadows: false,
        receive_shadows: false,
        receive_decals: false,
        ..MeshRenderer::default()
    })
}

/// What each entity's text was last made from.
#[derive(Default)]
pub struct Texts3D {
    /// Each text as it was made, and the glyph atlas's version then.
    made: HashMap<EntityId, (Text3D, u64)>,
    atlas: u64,
}

impl Drop for Texts3D {
    fn drop(&mut self) {
        // Let go of (another view may still hold them).
        for id in self.made.keys() {
            generated::release(&mesh_name(*id));
            generated::release(&material_name(*id));
        }
    }
}

impl Texts3D {
    /// Makes again the meshes of the scene's 3D texts that changed; forgets those gone.
    pub fn update(&mut self, scene: &Scene, src: &dyn AssetSource, cache: &mut AssetCache) {
        let texts: Vec<_> = scene
            .active_with::<Text3D>()
            .into_iter()
            .filter_map(|e| Some((e, scene.get_ref::<Text3D>(e).filter(|t| t.enabled)?)))
            .collect();
        let mut seen = Vec::new();
        if !texts.is_empty() {
            let Ok(mut eng) = engine().lock() else {
                return;
            };
            for (e, t) in &texts {
                let id = scene.id(*e);
                seen.push(id);
                let version = eng.atlas.version;
                if self
                    .made
                    .get(&id)
                    .is_some_and(|(made, v)| *v == version && *made == **t)
                {
                    continue;
                }
                let (mesh, material) = make(&mut eng, t, src, cache);
                generated::set_mesh(&mesh_name(id), mesh);
                generated::set_material(&material_name(id), material);
                // Its glyphs may have been made just now: kept with the atlas as it is.
                if self
                    .made
                    .insert(id, ((**t).clone(), eng.atlas.version))
                    .is_none()
                {
                    generated::hold(&mesh_name(id));
                    generated::hold(&material_name(id));
                }
            }
            if eng.atlas.version != self.atlas {
                self.atlas = eng.atlas.version;
                let size = atlas::SIZE;
                let img = image::RgbaImage::from_raw(size, size, eng.atlas.pixels.clone())
                    .map(image::DynamicImage::ImageRgba8);
                if let Some(img) = img {
                    generated::set_image(
                        ATLAS,
                        umbara_assets::import::from_dynamic(img),
                        TextureImport {
                            kind: TextureKind::Data,
                            filter: TextureFilter::Bilinear,
                            mipmaps: false,
                            max_size: 0,
                            compression: umbara_assets::TextureCompression::None,
                            ..Default::default()
                        },
                    );
                }
            }
        }
        self.made.retain(|id, _| {
            let keep = seen.contains(id);
            if !keep {
                generated::release(&mesh_name(*id));
                generated::release(&material_name(*id));
            }
            keep
        });
    }
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// `t` as a mesh (meters, centred on its entity, facing +Z) and its material.
fn make(
    eng: &mut TextEngine,
    t: &Text3D,
    src: &dyn AssetSource,
    cache: &mut AssetCache,
) -> (MeshData, MaterialData) {
    let sheet = (!t.style_sheet.is_none())
        .then(|| cache.text(src, &t.style_sheet.0))
        .flatten()
        .and_then(|s| umbara_scene::text::TextStyleSheet::from_ron(&s).ok());
    let TextEngine { fonts, atlas, .. } = eng;
    let family = fonts
        .family(src, cache, &t.font.0)
        .unwrap_or_else(|| fonts.engine_family());
    let size = t.font_size.max(0.001) * POINTS;
    let width = t.max_width.max(0.0) * POINTS;
    let c = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let settings = TextSettings {
        text: &t.text,
        rich: t.rich_text,
        size,
        color: [c(t.color.r), c(t.color.g), c(t.color.b), c(t.color.a)],
        family,
        styles: match &sheet {
            Some(s) => s,
            None => &(),
        },
        align: match t.align {
            TextAlign::Left => Align::Left,
            TextAlign::Center => Align::Center,
            TextAlign::Right => Align::Right,
            TextAlign::Justify => Align::Justify,
        },
        valign: VAlign::Top,
        wrap: width > 0.0,
        line_spacing: t.line_spacing * 0.01,
        width,
        ..Default::default()
    };
    let laid = layout(&settings, fonts, &mut |_| None);
    // Centred on its box when it has a width; without one, lines are already placed about
    // 0 by their alignment.
    let shift_x = if width > 0.0 { -width * 0.5 } else { 0.0 };
    let shift_y = laid.size[1] * 0.5;
    let to_m = |x: f32, y: f32| [(x + shift_x) / POINTS, (shift_y - y) / POINTS, 0.0];
    let side = atlas::SIZE as f32;
    let mut positions = Vec::new();
    let mut uvs = Vec::new();
    let mut colors = Vec::new();
    let mut indices = Vec::new();
    for g in &laid.glyphs {
        let Some(e) = atlas.glyph(fonts, g.face, g.glyph) else {
            continue;
        };
        let [l, tp, r, b] = e.plane;
        let [tx, ty, tw, th] = e.texels;
        let (x0, x1) = (g.origin[0] + l * g.size, g.origin[0] + r * g.size);
        let (y0, y1) = (g.origin[1] - tp * g.size, g.origin[1] - b * g.size);
        // A fake italic: the top leans right.
        let lean = |y: f32| {
            if g.fake_italic {
                (g.origin[1] - y) * 0.2
            } else {
                0.0
            }
        };
        let (u0, v0, u1, v1) = (
            tx as f32 / side,
            ty as f32 / side,
            (tx + tw) as f32 / side,
            (ty + th) as f32 / side,
        );
        let first = positions.len() as u32;
        positions.push(to_m(x0 + lean(y0), y0));
        positions.push(to_m(x1 + lean(y0), y0));
        positions.push(to_m(x1 + lean(y1), y1));
        positions.push(to_m(x0 + lean(y1), y1));
        uvs.extend_from_slice(&[[u0, v0], [u1, v0], [u1, v1], [u0, v1]]);
        let k = g.color.map(|v| f32::from(v) / 255.0);
        let lin = [
            srgb_to_linear(k[0]),
            srgb_to_linear(k[1]),
            srgb_to_linear(k[2]),
            k[3],
        ];
        colors.extend_from_slice(&[lin; 4]);
        // Counter-clockwise seen from +Z.
        indices.extend_from_slice(&[first, first + 3, first + 2, first, first + 2, first + 1]);
    }
    let normals = vec![[0.0, 0.0, 1.0]; positions.len()];
    let mut mesh = MeshData::new(positions, Some(normals), Some(uvs), indices);
    mesh.colors = colors;
    let oc = t.outline_color;
    let mut properties = std::collections::BTreeMap::new();
    properties.insert("atlas".to_owned(), PropertyValue::Texture(ATLAS.to_owned()));
    properties.insert(
        "outline_color".to_owned(),
        PropertyValue::Color([oc.r, oc.g, oc.b, oc.a]),
    );
    properties.insert(
        "outline_width".to_owned(),
        PropertyValue::Float(if t.outline {
            t.outline_width.clamp(0.0, 1.0)
        } else {
            0.0
        }),
    );
    properties.insert(
        "face_camera".to_owned(),
        PropertyValue::Float(if t.face_camera { 1.0 } else { 0.0 }),
    );
    let material = MaterialData {
        shader: umbara_assets::shader::TEXT.to_owned(),
        surface: SurfaceMode::Transparent,
        double_sided: t.double_sided,
        properties,
        ..Default::default()
    };
    (mesh, material)
}
