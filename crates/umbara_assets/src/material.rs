//! Materials (`.umat`, RON) and how textures are imported (their `.meta`).
//!
//! The **Standard** material is a metallic/smoothness PBR surface. To stay light on phones it
//! reads at most four textures, with metallic, occlusion and smoothness packed in one *mask
//! map* (R metallic, G occlusion, A smoothness), and has no height (parallax) or detail maps:
//! they cost several texture reads per pixel for a small difference on screen. Its optional
//! layers (clearcoat, sheen, anisotropy, transmission, specular) add one more, the *layers
//! map* (R clearcoat, G clearcoat smoothness, B transmission, A thickness), read only when
//! one of them is on.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::shader::{self, PropertyValue};

/// How a surface covers what's behind it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SurfaceMode {
    #[default]
    Opaque,
    /// Opaque where alpha is above the cutoff, a hole elsewhere (leaves, fences).
    Cutout,
    /// See-through glass and plastics: alpha fades the colour, reflections stay.
    Transparent,
    /// Fades everything, reflections included (things appearing or disappearing).
    Fade,
    /// Added to what's behind it, by its alpha: glows, fire, energy.
    Additive,
}

/// Which way a double-sided surface's back faces are lit as facing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BackFaces {
    /// Away from the front: each side lit as the side it is (a sheet of paper, a sail).
    #[default]
    Flipped,
    /// As the front faces: both sides lit alike, from whichever side the light comes (leaves,
    /// grass and other foliage cards, seen against the light).
    Same,
}

/// A material asset: a shader, how its surface covers what's behind it, and the values of
/// the shader's properties (those it doesn't set take the shader's defaults).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MaterialData {
    /// [`shader::STANDARD`], [`shader::UNLIT`], or a `.ushader`'s GUID. Left empty in a
    /// file: the standard one.
    pub shader: String,
    pub surface: SurfaceMode,
    /// Alpha below which a cutout surface is a hole.
    pub cutoff: f32,
    /// Drawn from both sides (no back-face culling).
    pub double_sided: bool,
    /// Double-sided: which way its back faces are lit as facing.
    pub back_faces: BackFaces,
    /// Every texture's coordinates: scaled, then moved.
    pub tiling: [f32; 2],
    pub offset: [f32; 2],
    pub properties: BTreeMap<String, PropertyValue>,
}

impl Default for MaterialData {
    fn default() -> Self {
        MaterialData {
            shader: shader::STANDARD.to_owned(),
            surface: SurfaceMode::Opaque,
            cutoff: 0.5,
            double_sided: false,
            back_faces: BackFaces::Flipped,
            tiling: [1.0, 1.0],
            offset: [0.0, 0.0],
            properties: BTreeMap::new(),
        }
    }
}

impl MaterialData {
    pub fn from_ron(text: &str) -> Result<MaterialData, String> {
        let mut m: MaterialData = ron::from_str(text).map_err(|e| e.to_string())?;
        if m.shader.trim().is_empty() {
            m.shader = shader::STANDARD.to_owned();
        }
        Ok(m)
    }

    pub fn to_ron(&self) -> Result<String, String> {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .map_err(|e| e.to_string())
    }

    /// The textures it uses, by reference.
    pub fn textures(&self) -> impl Iterator<Item = &str> {
        self.properties.values().filter_map(|v| match v {
            PropertyValue::Texture(t) if !t.is_empty() => Some(t.as_str()),
            _ => None,
        })
    }

    pub fn set(&mut self, name: &str, value: PropertyValue) {
        self.properties.insert(name.to_owned(), value);
    }

    pub fn float(&self, name: &str, default: f32) -> f32 {
        match self.properties.get(name) {
            Some(PropertyValue::Float(f)) => *f,
            _ => default,
        }
    }

    pub fn toggle(&self, name: &str, default: bool) -> bool {
        match self.properties.get(name) {
            Some(PropertyValue::Bool(b)) => *b,
            _ => default,
        }
    }

    /// A colour (sRGB, alpha linear).
    pub fn color(&self, name: &str, default: [f32; 4]) -> [f32; 4] {
        match self.properties.get(name) {
            Some(PropertyValue::Color(c)) => *c,
            _ => default,
        }
    }

    /// A texture reference; empty: none.
    pub fn texture(&self, name: &str) -> &str {
        match self.properties.get(name) {
            Some(PropertyValue::Texture(t)) => t,
            _ => "",
        }
    }

    /// Whether it's drawn by one of the renderer's own shaders.
    pub fn builtin_shader(&self) -> bool {
        self.shader.starts_with("builtin:")
    }
}

/// A render texture asset (`.urt`): the size of the image cameras draw into.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RenderTextureData {
    pub width: u32,
    pub height: u32,
}

impl Default for RenderTextureData {
    fn default() -> Self {
        RenderTextureData {
            width: 512,
            height: 512,
        }
    }
}

impl RenderTextureData {
    pub fn from_ron(text: &str) -> Result<RenderTextureData, String> {
        ron::from_str(text).map_err(|e| e.to_string())
    }

    pub fn to_ron(&self) -> Result<String, String> {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .map_err(|e| e.to_string())
    }

    /// The size, kept between 1 and 4096 pixels a side.
    pub fn size(&self) -> [u32; 2] {
        [self.width.clamp(1, 4096), self.height.clamp(1, 4096)]
    }
}

/// What a texture holds, which decides how it's read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextureKind {
    /// Colours (sRGB).
    #[default]
    Color,
    /// A tangent-space normal map (linear; compressed as two channels in builds).
    NormalMap,
    /// Other numbers: masks, heights (linear).
    Data,
    /// A colour lookup table (LUT) for colour grading or tonemapping: its numbers kept as
    /// they are (linear; never compressed, scaled down or mipmapped). `.cube` files are these.
    Lookup,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TextureFilter {
    /// Blocky, for pixel art.
    Point,
    Bilinear,
    /// Smooth between mip levels too.
    #[default]
    Trilinear,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TextureWrap {
    #[default]
    Repeat,
    Clamp,
    Mirror,
}

/// A texture's import settings, kept in its `.meta`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TextureImport {
    pub kind: TextureKind,
    /// Larger images are scaled down to this on their longer side; 0: as they are.
    pub max_size: u32,
    pub filter: TextureFilter,
    pub wrap: TextureWrap,
    /// Anisotropic filtering: 1 (off) to 16.
    pub anisotropy: u8,
    pub mipmaps: bool,
    /// How built games carry it.
    pub compression: TextureCompression,
    /// A sprite sheet: the image cut into a grid of frames, each referred to as `GUID#fN`
    /// (N from the top left, row by row). 1 × 1: one picture.
    pub columns: u16,
    pub rows: u16,
}

/// How a texture is block-compressed in built games (the editor shows it as it is).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextureCompression {
    /// As it is: 4 bytes a pixel (8 for HDR).
    None,
    /// BC1 (opaque, ½ byte a pixel) or BC3 (with alpha, 1 byte); BC5 for normal maps, BC6H
    /// for HDR.
    #[default]
    Normal,
    /// BC7 (1 byte a pixel, much closer to the original); BC5 for normal maps, BC6H for HDR.
    High,
}

impl Default for TextureImport {
    fn default() -> Self {
        TextureImport {
            kind: TextureKind::Color,
            max_size: 4096,
            filter: TextureFilter::Trilinear,
            wrap: TextureWrap::Repeat,
            anisotropy: 8,
            mipmaps: true,
            compression: TextureCompression::Normal,
            columns: 1,
            rows: 1,
        }
    }
}

impl TextureImport {
    /// A new file's settings: a `.cube` file is a lookup table (kept as it is, read smoothly
    /// between its colours, clamped at its edges); other images the defaults.
    pub fn for_path(path: &std::path::Path) -> TextureImport {
        let cube = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("cube"));
        if cube {
            TextureImport::lookup()
        } else {
            TextureImport::default()
        }
    }

    /// A lookup table's settings: kept as it is, read smoothly between its colours, clamped
    /// at its edges.
    pub fn lookup() -> TextureImport {
        TextureImport {
            kind: TextureKind::Lookup,
            max_size: 0,
            filter: TextureFilter::Bilinear,
            wrap: TextureWrap::Clamp,
            anisotropy: 1,
            mipmaps: false,
            compression: TextureCompression::None,
            ..TextureImport::default()
        }
    }

    pub fn srgb(&self) -> bool {
        self.kind == TextureKind::Color
    }

    /// How many frames its sprite sheet has (1: it isn't one).
    pub fn frames(&self) -> u32 {
        u32::from(self.columns.max(1)) * u32::from(self.rows.max(1))
    }

    /// Frame `n`'s part of the image: x, y, width, height from 0 to 1, from the top left.
    pub fn frame_rect(&self, n: u32) -> [f32; 4] {
        let (c, r) = (u32::from(self.columns.max(1)), u32::from(self.rows.max(1)));
        let n = n.min(c * r - 1);
        let (w, h) = (1.0 / c as f32, 1.0 / r as f32);
        [(n % c) as f32 * w, (n / c) as f32 * h, w, h]
    }
}

/// A sprite frame's reference split: the image's GUID and the frame (`GUID#f3` → 3).
pub fn sprite_frame(r: &str) -> Option<(&str, u32)> {
    let (guid, part) = r.split_once('#')?;
    Some((guid, part.strip_prefix('f')?.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sprite sheet's frames are its grid's cells, row by row from the top left.
    #[test]
    fn sprite_sheet_frames_are_cells_of_the_grid() {
        let sheet = TextureImport {
            columns: 4,
            rows: 2,
            ..Default::default()
        };
        assert_eq!(sheet.frames(), 8);
        assert_eq!(sheet.frame_rect(0), [0.0, 0.0, 0.25, 0.5]);
        assert_eq!(sheet.frame_rect(5), [0.25, 0.5, 0.25, 0.5]);
        assert_eq!(
            sheet.frame_rect(99),
            [0.75, 0.5, 0.25, 0.5],
            "past the end: the last"
        );
        assert_eq!(sprite_frame("abc#f12"), Some(("abc", 12)));
        assert_eq!(sprite_frame("abc#t1"), None);
        assert_eq!(TextureImport::default().frames(), 1);
        // Kept in the .meta; one without them is a single picture.
        let text = toml::to_string(&sheet).unwrap_or_default();
        assert_eq!(toml::from_str::<TextureImport>(&text).ok(), Some(sheet));
        let old = toml::from_str::<TextureImport>("max_size = 512").ok();
        assert_eq!(old.map(|t| t.frames()), Some(1));
    }

    #[test]
    fn materials_read_back_with_their_properties() {
        let mut m = MaterialData {
            surface: SurfaceMode::Cutout,
            ..Default::default()
        };
        m.set("base_color", PropertyValue::Color([1.0, 0.2, 0.1, 1.0]));
        m.set("base_map", PropertyValue::Texture("abc".into()));
        m.set("metallic", PropertyValue::Float(1.0));
        let text = m.to_ron().unwrap_or_default();
        assert_eq!(MaterialData::from_ron(&text), Ok(m.clone()));
        assert_eq!(m.textures().collect::<Vec<_>>(), vec!["abc"]);
        assert_eq!(m.float("metallic", 0.0), 1.0);
        assert_eq!(m.float("smoothness", 0.5), 0.5, "unset: the default");
        let short = MaterialData::from_ron("(shader: \"builtin:unlit\")");
        assert!(short.is_ok_and(|o| o.shader == shader::UNLIT && o.properties.is_empty()));
        // An empty shader is the standard one (lit, its emission shown), not none.
        let empty = MaterialData::from_ron("(shader: \"\", properties: {})");
        assert!(empty.is_ok_and(|o| o.shader == shader::STANDARD));
        assert!(TextureImport::default().srgb());
    }

    /// Standard's layers are properties like the others: kept in the file as set, and a file
    /// written before they were (none set) reads as it was, every layer off.
    #[test]
    fn standard_layers_read_back_and_old_files_load_unchanged() {
        let Some(standard) = shader::ShaderDecl::builtin(shader::STANDARD) else {
            unreachable!("Standard")
        };
        let mut m = MaterialData::default();
        m.set("clearcoat", PropertyValue::Bool(true));
        m.set("clearcoat_smoothness", PropertyValue::Float(0.95));
        m.set("sheen_color", PropertyValue::Color([0.2, 0.3, 0.4, 1.0]));
        m.set("transmission", PropertyValue::Bool(true));
        m.set(
            "attenuation_color",
            PropertyValue::Color([0.9, 0.5, 0.1, 1.0]),
        );
        m.set("ior", PropertyValue::Float(1.33));
        m.set("layers_map", PropertyValue::Texture("abc".into()));
        let text = m.to_ron().unwrap_or_default();
        assert_eq!(MaterialData::from_ron(&text), Ok(m.clone()));
        assert_eq!(m.textures().collect::<Vec<_>>(), vec!["abc"]);
        for p in ["clearcoat", "ior", "layers_map"] {
            let Some(decl) = standard.property(p) else {
                unreachable!("Standard has {p}")
            };
            assert!(decl.accepts(&m.properties[p]), "{p} fits its declaration");
        }
        // As a material saved before the layers.
        let old = r#"(
    shader: "builtin:standard",
    surface: Opaque,
    cutoff: 0.5,
    double_sided: false,
    back_faces: Flipped,
    tiling: (1.0, 1.0),
    offset: (0.0, 0.0),
    properties: {
        "base_color": Color((0.8, 0.1, 0.1, 1.0)),
        "metallic": Float(1.0),
        "smoothness": Float(0.7),
        "subsurface": Bool(false),
    },
)"#;
        let Ok(read) = MaterialData::from_ron(old) else {
            unreachable!("an old material reads")
        };
        assert_eq!(read.properties.len(), 4, "nothing added");
        assert_eq!(read.float("smoothness", 0.5), 0.7);
        for toggle in [
            "clearcoat",
            "sheen",
            "anisotropy",
            "transmission",
            "specular",
        ] {
            let Some(p) = standard.property(toggle) else {
                unreachable!("Standard has {toggle}")
            };
            assert_eq!(
                standard.value(p, &read.properties),
                &PropertyValue::Bool(false),
                "{toggle} is off"
            );
        }
        let again = read.to_ron().unwrap_or_default();
        assert_eq!(MaterialData::from_ron(&again), Ok(read));
    }
}
