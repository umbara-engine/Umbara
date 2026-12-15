//! Shaders (`.ushader`): WGSL surface functions with a header that names the shader, says
//! how it's lit and declares its properties, which materials set and the Inspector shows.
//!
//! ```text
//! shader "Custom/Dissolve" {
//!     lighting: lit,          // lit | unlit
//!     surface: cutout,        // what new materials start with
//! }
//!
//! properties {
//!     /// Shown as the property's tooltip.
//!     base_color: Color = (1, 1, 1, 1),
//!     base_map: Texture2D = white,
//!     amount: Range(0, 1) = 0.3,
//!     edge: Color(hdr) = (4, 1.5, 0.2, 1),
//!     use_edge: Toggle = true,
//! }
//!
//! fn surface(in: SurfaceInput) -> Surface { ... }
//! ```
//!
//! What follows the header is WGSL; the engine adds around it the property bindings, the
//! helpers and the passes that call `surface()` (see `umbara_render::custom`). The built-in
//! **Standard** and **Unlit** shaders are declared the same way ([`ShaderDecl::builtin`]), with
//! their code inside the renderer.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::material::SurfaceMode;

/// The references of the built-in shaders.
pub const STANDARD: &str = "builtin:standard";
pub const UNLIT: &str = "builtin:unlit";
/// A far model as a card facing the camera (what the Impostor Generator makes): a shader like a
/// project's, kept in the engine.
pub const IMPOSTOR: &str = "builtin:impostor";
/// 3D text's glyphs, from the text atlas' distance fields (what 3D Text draws with).
pub const TEXT: &str = "builtin:text";

/// The engine's shaders written as a project's are (`.ushader`), by reference: their name and
/// their source. They can be copied into a project to change them.
pub const BUILTIN_SHADERS: [(&str, &str, &str); 7] = [
    (
        "builtin:vegetation",
        "Vegetation",
        include_str!("shaders/vegetation.ushader"),
    ),
    (
        "builtin:triplanar",
        "Triplanar",
        include_str!("shaders/triplanar.ushader"),
    ),
    (
        "builtin:terrain",
        "Terrain",
        include_str!("shaders/terrain.ushader"),
    ),
    ("builtin:toon", "Toon", include_str!("shaders/toon.ushader")),
    (
        "builtin:matcap",
        "Matcap",
        include_str!("shaders/matcap.ushader"),
    ),
    (
        IMPOSTOR,
        "Impostor",
        include_str!("shaders/impostor.ushader"),
    ),
    (TEXT, "Text", include_str!("shaders/text.ushader")),
];

/// At most this many textures per shader: with the view's own (shadows, sky, probes,
/// ambient occlusion, what's behind, reflections, lightmaps), the 16 WebGPU allows a stage.
pub const MAX_TEXTURES: usize = 5;

/// What a property is.
#[derive(Clone, Debug, PartialEq)]
pub enum PropertyKind {
    Float,
    Range(f32, f32),
    Int,
    Toggle,
    /// Its variants, by name.
    Enum(Vec<String>),
    /// sRGB, as colour pickers give it; `hdr`: linear, brighter than white allowed.
    Color {
        hdr: bool,
    },
    Vector,
    Texture(TextureDefault),
}

/// What a texture property samples when the material sets none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextureDefault {
    White,
    Black,
    Gray,
    /// A flat normal map.
    Normal,
}

/// A property's value in a material.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum PropertyValue {
    Float(f32),
    Int(i32),
    Bool(bool),
    /// An enum's variant, by name.
    Choice(String),
    /// RGBA: sRGB for colours (linear for HDR ones), as it is for vectors.
    Color([f32; 4]),
    Vector([f32; 4]),
    /// A texture reference (a texture's GUID, or `GUID#tN` inside a model); empty: none.
    Texture(String),
}

/// A declared property: its name (a WGSL identifier), kind, default and tooltip.
#[derive(Clone, Debug, PartialEq)]
pub struct PropertyDecl {
    pub name: String,
    pub kind: PropertyKind,
    pub default: PropertyValue,
    pub tooltip: String,
    /// `static`: a constant of the pipeline (a WGSL `override`) rather than a uniform: each
    /// value makes its own variant, compiled without the branches it doesn't take. Toggles,
    /// enums and whole numbers.
    pub is_static: bool,
    /// One of Standard's switches the engine gave a lit shader that lacks it: the engine
    /// reads it (as the material's flags), the shader's code doesn't (not in `props`).
    pub engine: bool,
}

impl PropertyDecl {
    /// Whether `v` fits this property (a material's value of another kind is ignored).
    pub fn accepts(&self, v: &PropertyValue) -> bool {
        matches!(
            (&self.kind, v),
            (
                PropertyKind::Float | PropertyKind::Range(..),
                PropertyValue::Float(_)
            ) | (PropertyKind::Int, PropertyValue::Int(_))
                | (PropertyKind::Toggle, PropertyValue::Bool(_))
                | (PropertyKind::Enum(_), PropertyValue::Choice(_))
                | (PropertyKind::Color { .. }, PropertyValue::Color(_))
                | (PropertyKind::Vector, PropertyValue::Vector(_))
                | (PropertyKind::Texture(_), PropertyValue::Texture(_))
        )
    }

    pub fn is_texture(&self) -> bool {
        matches!(self.kind, PropertyKind::Texture(_))
    }

    /// Its WGSL type and default as a pipeline constant (a `static` property).
    pub fn override_decl(&self) -> Option<(&'static str, String)> {
        if !self.is_static {
            return None;
        }
        Some(match (&self.kind, &self.default) {
            (PropertyKind::Toggle, PropertyValue::Bool(b)) => ("bool", b.to_string()),
            (PropertyKind::Int, PropertyValue::Int(i)) => ("i32", format!("{i}i")),
            (PropertyKind::Enum(v), PropertyValue::Choice(c)) => (
                "u32",
                format!("{}u", v.iter().position(|x| x == c).unwrap_or(0)),
            ),
            _ => return None,
        })
    }

    /// Whether it takes a `vec4<f32>` in the properties' uniform (colours and vectors).
    fn is_vec4(&self) -> bool {
        matches!(self.kind, PropertyKind::Color { .. } | PropertyKind::Vector)
    }

    /// Its WGSL type in the properties' uniform (`None`: a texture, bound on its own).
    pub fn wgsl_type(&self) -> Option<&'static str> {
        Some(match self.kind {
            PropertyKind::Float | PropertyKind::Range(..) => "f32",
            PropertyKind::Int => "i32",
            PropertyKind::Toggle | PropertyKind::Enum(_) => "u32",
            PropertyKind::Color { .. } | PropertyKind::Vector => "vec4<f32>",
            PropertyKind::Texture(_) => return None,
        })
    }
}

/// What a shader draws.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stage {
    /// Surfaces of meshes: `fn surface`.
    #[default]
    Surface,
    /// The camera's whole image, after lighting: `fn post`, in post-processing profiles.
    Post,
}

/// How a shader's surfaces are lit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lighting {
    #[default]
    Lit,
    /// Their colour (albedo plus emission) as it is.
    Unlit,
}

/// A shader: its name, lighting, properties and (for project shaders) its WGSL.
#[derive(Clone, Debug, PartialEq)]
pub struct ShaderDecl {
    pub name: String,
    pub stage: Stage,
    pub lighting: Lighting,
    /// What a material made with it starts as.
    pub surface: SurfaceMode,
    pub properties: Vec<PropertyDecl>,
    /// The WGSL after the header (empty for built-in shaders).
    pub code: String,
    /// The line of the file `code` starts on (1-based), to point errors at the file.
    pub code_line: usize,
    /// Built in: drawn by the renderer's own code.
    pub builtin: bool,
    /// Its code has `fn vertex`: it moves vertices.
    pub has_vertex: bool,
    /// Its code has `fn light`: it lights itself, light by light (a lit shader).
    pub has_light: bool,
    /// Its code has `fn ambient`: it gives its own light from the surroundings.
    pub has_ambient: bool,
    /// Its code reads what's behind it (`scene_color`, `scene_depth`): drawn after a copy of
    /// the opaque scene is taken.
    pub reads_scene: bool,
    /// How far (meters) its vertex function may move things: added to objects' bounds so
    /// they aren't culled while some of them is still in view.
    pub bounds: f32,
}

/// A problem in a shader, at a line of its file (0: no line).
#[derive(Clone, Debug, PartialEq)]
pub struct ShaderError {
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for ShaderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.line > 0 {
            write!(f, "line {}: {}", self.line, self.message)
        } else {
            f.write_str(&self.message)
        }
    }
}

/// Names the engine uses in the code around a shader's: properties can't take them.
const RESERVED: &[&str] = &[
    "in",
    "out",
    "props",
    "material",
    "objects",
    "frame",
    "s_material",
    "surface",
    "sample",
    "default_surface",
    "unpack_normal",
    "Surface",
    "SurfaceInput",
    "PI",
    "time",
    "uv",
    "vertex",
    "vertex_of",
    "Vertex",
    "VertexInput",
    "post",
    "PostInput",
    "scene",
    "scene_depth",
    "post_params",
];

impl ShaderDecl {
    /// A built-in shader by reference ([`STANDARD`], [`UNLIT`]).
    pub fn builtin(r: &str) -> Option<ShaderDecl> {
        match r {
            STANDARD => Some(standard()),
            UNLIT => Some(unlit()),
            _ => BUILTIN_SHADERS
                .iter()
                .find(|(key, _, _)| *key == r)
                .and_then(|(_, _, source)| ShaderDecl::parse(source).ok()),
        }
    }

    pub fn property(&self, name: &str) -> Option<&PropertyDecl> {
        self.properties.iter().find(|p| p.name == name)
    }

    /// Its property for a surface's main colour, for what only knows a surface by its colour,
    /// texture and normal map (an impostor's capture): Standard's `base_color` when it has
    /// one, else its first colour.
    pub fn main_color(&self) -> Option<&str> {
        self.role("base_color", |p| {
            matches!(p.kind, PropertyKind::Color { .. })
        })
    }

    /// Its main texture: `base_map`, else its first texture white by default.
    pub fn main_texture(&self) -> Option<&str> {
        self.role("base_map", |p| {
            p.kind == PropertyKind::Texture(TextureDefault::White)
        })
    }

    /// Its cut-out outline, for what can't run its code (rays traced through the scene): a
    /// texture named `alpha_map` or `opacity_map`, the outline in its red (white where it
    /// shows). Without one, its main texture's alpha is.
    pub fn alpha_texture(&self) -> Option<&str> {
        ["alpha_map", "opacity_map"]
            .into_iter()
            .find_map(|n| self.property(n).filter(|p| !p.engine && p.is_texture()))
            .map(|p| p.name.as_str())
    }

    /// Its normal map: `normal_map`, else its first texture a flat normal by default.
    pub fn normal_texture(&self) -> Option<&str> {
        self.role("normal_map", |p| {
            p.kind == PropertyKind::Texture(TextureDefault::Normal)
        })
    }

    fn role(&self, standard: &str, kind: impl Fn(&PropertyDecl) -> bool) -> Option<&str> {
        let p = self.property(standard).filter(|p| !p.engine && kind(p));
        p.or_else(|| self.properties.iter().find(|p| !p.engine && kind(p)))
            .map(|p| p.name.as_str())
    }

    /// The texture properties, in binding order.
    pub fn textures(&self) -> impl Iterator<Item = &PropertyDecl> {
        self.properties.iter().filter(|p| p.is_texture())
    }

    /// The properties the uniform holds, in its order: `vec4`s first, then the scalars (so
    /// nothing needs padding between them).
    pub fn uniform_fields(&self) -> Vec<&PropertyDecl> {
        let mut out: Vec<&PropertyDecl> = self.properties.iter().filter(|p| p.is_vec4()).collect();
        out.extend(
            self.properties
                .iter()
                .filter(|p| !p.is_vec4() && !p.is_texture() && !p.is_static && !p.engine),
        );
        out
    }

    /// The `static` properties' values for a material: its pipeline's constants, by name.
    pub fn constants(&self, values: &BTreeMap<String, PropertyValue>) -> Vec<(String, f64)> {
        self.properties
            .iter()
            .filter(|p| p.is_static)
            .map(|p| {
                let v = match (&p.kind, self.value(p, values)) {
                    (_, PropertyValue::Bool(b)) => f64::from(u8::from(*b)),
                    (_, PropertyValue::Int(i)) => f64::from(*i),
                    (PropertyKind::Enum(variants), PropertyValue::Choice(c)) => {
                        variants.iter().position(|x| x == c).unwrap_or(0) as f64
                    }
                    _ => 0.0,
                };
                (p.name.clone(), v)
            })
            .collect()
    }

    /// A colour's or vector's value in a packed uniform ([`ShaderDecl::pack`]): as packed
    /// (a colour linear). `None` for another kind of property, or one it doesn't have.
    pub fn packed_vec4(&self, packed: &[u8], name: &str) -> Option<[f32; 4]> {
        let mut at = 0;
        for p in self.uniform_fields() {
            if p.name == name {
                if !p.is_vec4() {
                    return None;
                }
                let f = |i: usize| {
                    let b = packed.get(at + i * 4..at + i * 4 + 4)?;
                    Some(f32::from_le_bytes(b.try_into().ok()?))
                };
                return Some([f(0)?, f(1)?, f(2)?, f(3)?]);
            }
            at += if p.is_vec4() { 16 } else { 4 };
        }
        None
    }

    /// The uniform's size in bytes: its fields, rounded up to 16 (at least 16).
    pub fn uniform_size(&self) -> usize {
        let bytes: usize = self
            .uniform_fields()
            .iter()
            .map(|p| if p.is_vec4() { 16 } else { 4 })
            .sum();
        bytes.next_multiple_of(16).max(16)
    }

    /// A property's value in `values` if it fits, else its default.
    pub fn value<'a>(
        &'a self,
        p: &'a PropertyDecl,
        values: &'a BTreeMap<String, PropertyValue>,
    ) -> &'a PropertyValue {
        values
            .get(&p.name)
            .filter(|v| p.accepts(v))
            .unwrap_or(&p.default)
    }

    /// The properties' uniform for a material's `values`, as the shader reads it: colours in
    /// linear light, toggles and choices as numbers.
    pub fn pack(&self, values: &BTreeMap<String, PropertyValue>) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.uniform_size());
        for p in self.uniform_fields() {
            match (&p.kind, self.value(p, values)) {
                (PropertyKind::Color { hdr }, PropertyValue::Color(c)) => {
                    let rgb = if *hdr {
                        [c[0], c[1], c[2]]
                    } else {
                        [
                            srgb_to_linear(c[0]),
                            srgb_to_linear(c[1]),
                            srgb_to_linear(c[2]),
                        ]
                    };
                    for v in [rgb[0], rgb[1], rgb[2], c[3]] {
                        out.extend_from_slice(&v.to_le_bytes());
                    }
                }
                (_, PropertyValue::Vector(v)) => {
                    v.iter()
                        .for_each(|x| out.extend_from_slice(&x.to_le_bytes()));
                }
                (PropertyKind::Range(lo, hi), PropertyValue::Float(f)) => {
                    // A range made by hand the wrong way round isn't kept to.
                    let f = if lo <= hi { f.clamp(*lo, *hi) } else { *f };
                    out.extend_from_slice(&f.to_le_bytes());
                }
                (_, PropertyValue::Float(f)) => out.extend_from_slice(&f.to_le_bytes()),
                (_, PropertyValue::Int(i)) => out.extend_from_slice(&i.to_le_bytes()),
                (_, PropertyValue::Bool(b)) => out.extend_from_slice(&u32::from(*b).to_le_bytes()),
                (PropertyKind::Enum(variants), PropertyValue::Choice(c)) => {
                    let i = variants.iter().position(|v| v == c).unwrap_or(0) as u32;
                    out.extend_from_slice(&i.to_le_bytes());
                }
                _ => out.extend_from_slice(&[0; 4]),
            }
        }
        out.resize(self.uniform_size(), 0);
        out
    }

    /// Reads a `.ushader`: its header, then the WGSL.
    pub fn parse(text: &str) -> Result<ShaderDecl, ShaderError> {
        let mut p = Parser::new(text);
        let mut decl = ShaderDecl {
            name: String::new(),
            stage: Stage::Surface,
            lighting: Lighting::Lit,
            surface: SurfaceMode::Opaque,
            properties: Vec::new(),
            code: String::new(),
            code_line: 1,
            builtin: false,
            has_vertex: false,
            has_light: false,
            has_ambient: false,
            reads_scene: false,
            bounds: 0.0,
        };
        let mut seen_shader = false;
        loop {
            let save = p.clone();
            match p.next()? {
                Some(Tok::Ident(w)) if w == "shader" && !seen_shader => {
                    seen_shader = true;
                    decl.name = match p.next()? {
                        Some(Tok::Str(s)) => s,
                        _ => return Err(p.error("the shader's name, in quotes")),
                    };
                    p.expect('{')?;
                    while !p.eat('}')? {
                        let key = p.ident("a setting (lighting, surface, bounds)")?;
                        p.expect(':')?;
                        if key == "bounds" {
                            decl.bounds = p.number()?.max(0.0);
                            p.eat(',')?;
                            continue;
                        }
                        let value = p.ident("a value")?;
                        match (key.as_str(), value.as_str()) {
                            ("stage", "surface") => decl.stage = Stage::Surface,
                            ("stage", "post") => decl.stage = Stage::Post,
                            ("lighting", "lit") => decl.lighting = Lighting::Lit,
                            ("lighting", "unlit") => decl.lighting = Lighting::Unlit,
                            ("surface", "opaque") => decl.surface = SurfaceMode::Opaque,
                            ("surface", "cutout") => decl.surface = SurfaceMode::Cutout,
                            ("surface", "transparent") => {
                                decl.surface = SurfaceMode::Transparent;
                            }
                            ("surface", "fade") => decl.surface = SurfaceMode::Fade,
                            ("surface", "additive") => decl.surface = SurfaceMode::Additive,
                            _ => {
                                return Err(p.error(&format!(
                                    "\"{key}: {value}\" isn't a setting (stage: surface or \
                                     post; lighting: lit or unlit; surface: opaque, cutout, \
                                     transparent, fade or additive; bounds: meters)"
                                )));
                            }
                        }
                        p.eat(',')?;
                    }
                }
                Some(Tok::Ident(w)) if w == "properties" => {
                    p.expect('{')?;
                    p.doc.clear();
                    while !p.eat('}')? {
                        let tooltip = std::mem::take(&mut p.doc);
                        let line = p.line;
                        let name = p.ident("a property's name")?;
                        if RESERVED.contains(&name.as_str()) {
                            return Err(ShaderError {
                                line,
                                message: format!("\"{name}\" is a name the engine uses"),
                            });
                        }
                        if decl.property(&name).is_some() {
                            return Err(ShaderError {
                                line,
                                message: format!("\"{name}\" is declared twice"),
                            });
                        }
                        p.expect(':')?;
                        let is_static = p.peek()? == Some(Tok::Ident("static".to_owned()));
                        if is_static {
                            p.next()?;
                        }
                        let (mut kind, default) = p.property_type()?;
                        if is_static
                            && !matches!(
                                kind,
                                PropertyKind::Toggle | PropertyKind::Enum(_) | PropertyKind::Int
                            )
                        {
                            return Err(ShaderError {
                                line,
                                message: "only toggles, enums and whole numbers can be static"
                                    .to_owned(),
                            });
                        }
                        let default = if p.eat('=')? {
                            if let PropertyKind::Texture(d) = &mut kind {
                                let w = p.ident("white, black, gray or normal")?;
                                *d = texture_default(&w)
                                    .ok_or_else(|| p.error("white, black, gray or normal"))?;
                                default
                            } else {
                                p.value(&kind)?
                            }
                        } else {
                            default
                        };
                        decl.properties.push(PropertyDecl {
                            name,
                            kind,
                            default,
                            tooltip: tooltip.trim().to_owned(),
                            is_static,
                            engine: false,
                        });
                        p.eat(',')?;
                    }
                }
                _ => {
                    p = save;
                    break;
                }
            }
        }
        if !seen_shader {
            return Err(ShaderError {
                line: 1,
                message: "a shader starts with its header: shader \"Name\" { lighting: lit }"
                    .to_owned(),
            });
        }
        if decl.textures().count() > MAX_TEXTURES {
            return Err(ShaderError {
                line: 0,
                message: format!("at most {MAX_TEXTURES} textures per shader"),
            });
        }
        decl.code_line = p.line;
        decl.code = p.rest().to_owned();
        decl.has_vertex = decl.code.contains("fn vertex");
        decl.has_light = decl.code.contains("fn light(");
        decl.has_ambient = decl.code.contains("fn ambient(");
        decl.reads_scene = decl.code.contains("scene_color(") || decl.code.contains("scene_depth(");
        let needs = match decl.stage {
            Stage::Surface => ("fn surface", "fn surface(in: SurfaceInput) -> Surface"),
            Stage::Post => ("fn post", "fn post(in: PostInput) -> vec4<f32>"),
        };
        if !decl.code.contains(needs.0) {
            return Err(ShaderError {
                line: decl.code_line,
                message: format!("the shader needs {}", needs.1),
            });
        }
        // Lit surfaces have Standard's switches, by the same names (a material keeps them
        // switching shaders), unless the shader declares them itself.
        if decl.stage == Stage::Surface && decl.lighting == Lighting::Lit {
            for (name, tooltip) in SWITCHES {
                if decl.property(name).is_none() {
                    decl.properties.push(PropertyDecl {
                        engine: true,
                        ..prop(
                            name,
                            PropertyKind::Toggle,
                            PropertyValue::Bool(true),
                            tooltip,
                        )
                    });
                }
            }
        }
        Ok(decl)
    }
}

/// Standard's and Unlit's vertex colours switch.
const VERTEX_COLORS: &str =
    "The mesh's vertex colours times the base colour; off where they aren't colours.";

/// Standard's switches, which every lit surface shader has: the lights' highlights and the
/// environment's reflections.
const SWITCHES: [(&str, &str); 2] = [
    (
        "specular_highlights",
        "The lights' shiny spots; off for matte, cheaper surfaces.",
    ),
    ("reflections", "The environment's reflections."),
];

/// The values a material made with `decl` starts with: none set, every property at its
/// default.
pub fn defaults(decl: &ShaderDecl) -> BTreeMap<String, PropertyValue> {
    decl.properties
        .iter()
        .map(|p| (p.name.clone(), p.default.clone()))
        .collect()
}

pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn prop(name: &str, kind: PropertyKind, default: PropertyValue, tooltip: &str) -> PropertyDecl {
    PropertyDecl {
        name: name.to_owned(),
        kind,
        default,
        tooltip: tooltip.to_owned(),
        is_static: false,
        engine: false,
    }
}

/// Standard: physically based, metallic/smoothness; at most five textures.
fn standard() -> ShaderDecl {
    use PropertyKind as K;
    use PropertyValue as V;
    ShaderDecl {
        name: "Standard".to_owned(),
        stage: Stage::Surface,
        lighting: Lighting::Lit,
        surface: SurfaceMode::Opaque,
        properties: vec![
            prop(
                "base_color",
                K::Color { hdr: false },
                V::Color([1.0; 4]),
                "",
            ),
            prop(
                "base_map",
                K::Texture(TextureDefault::White),
                V::Texture(String::new()),
                "Its colour (and alpha), times Base Color.",
            ),
            prop("metallic", K::Range(0.0, 1.0), V::Float(0.0), ""),
            prop("smoothness", K::Range(0.0, 1.0), V::Float(0.5), ""),
            prop(
                "mask_map",
                K::Texture(TextureDefault::White),
                V::Texture(String::new()),
                "R metallic, G occlusion, A smoothness.",
            ),
            prop(
                "occlusion",
                K::Range(0.0, 1.0),
                V::Float(1.0),
                "How much the mask map's occlusion darkens ambient light.",
            ),
            prop(
                "normal_map",
                K::Texture(TextureDefault::Normal),
                V::Texture(String::new()),
                "",
            ),
            prop("normal_scale", K::Range(0.0, 4.0), V::Float(1.0), ""),
            prop(
                "emission",
                K::Color { hdr: false },
                V::Color([0.0, 0.0, 0.0, 1.0]),
                "",
            ),
            prop(
                "emission_intensity",
                K::Range(0.0, 100.0),
                V::Float(1.0),
                "",
            ),
            prop(
                "emission_map",
                K::Texture(TextureDefault::Black),
                V::Texture(String::new()),
                "",
            ),
            prop(
                "subsurface",
                K::Toggle,
                V::Bool(false),
                "Light goes in under the surface and comes out softened and tinted, and \
                 through where it's thin: skin, wax, marble, leaves. A little dearer to light.",
            ),
            prop(
                "subsurface_color",
                K::Color { hdr: false },
                V::Color([0.9, 0.35, 0.25, 1.0]),
                "The colour light takes under the surface (skin: red).",
            ),
            prop(
                "subsurface_spread",
                K::Range(0.0, 1.0),
                V::Float(0.5),
                "How far light spreads under the surface: how softly it turns to shadow.",
            ),
            prop(
                "thickness",
                K::Range(0.0, 1.0),
                V::Float(0.8),
                "How much light it stops from coming through from behind: 0, thin as a leaf \
                 or an ear's edge; 1, none through.",
            ),
            prop(
                "clearcoat",
                K::Toggle,
                V::Bool(false),
                "A clear varnish over the surface, with its own sharp highlight and \
                 reflection: car paint, lacquered wood, carbon fibre.",
            ),
            prop(
                "clearcoat_strength",
                K::Range(0.0, 1.0),
                V::Float(1.0),
                "How much varnish there is.",
            ),
            prop(
                "clearcoat_smoothness",
                K::Range(0.0, 1.0),
                V::Float(0.9),
                "How smooth the varnish is (the surface under it keeps its own smoothness).",
            ),
            prop(
                "sheen",
                K::Toggle,
                V::Bool(false),
                "A soft glow where the surface turns away from the view, from fibres standing \
                 out of it: velvet, cloth, felt, dust.",
            ),
            prop(
                "sheen_color",
                K::Color { hdr: false },
                V::Color([0.8, 0.8, 0.8, 1.0]),
                "The glow's colour.",
            ),
            prop(
                "sheen_roughness",
                K::Range(0.0, 1.0),
                V::Float(0.5),
                "Low: a thin glow at the very edges (satin); high: spread wider (velvet).",
            ),
            prop(
                "anisotropy",
                K::Toggle,
                V::Bool(false),
                "Highlights stretched along a direction, the mesh's tangent turned by \
                 Anisotropy Rotation: brushed metal, hair, satin.",
            ),
            prop(
                "anisotropy_strength",
                K::Range(0.0, 1.0),
                V::Float(0.5),
                "How stretched highlights are.",
            ),
            prop(
                "anisotropy_rotation",
                K::Range(0.0, 180.0),
                V::Float(0.0),
                "Degrees the direction turns from the mesh's tangent (its texture's U) \
                 towards its bitangent (V).",
            ),
            prop(
                "transmission",
                K::Toggle,
                V::Bool(false),
                "Light goes through the surface: glass, water, clear plastic. It shows the \
                 opaque scene behind it, bent through its thickness and blurred as rough as \
                 it is. Drawn after opaque surfaces, back to front.",
            ),
            prop(
                "transmission_amount",
                K::Range(0.0, 1.0),
                V::Float(1.0),
                "How much light goes through instead of being scattered by the surface.",
            ),
            prop(
                "transmission_thickness",
                K::Float,
                V::Float(0.0),
                "How thick the object is under the surface, in meters (scaled with it): 0 a \
                 thin sheet (a window: straight through); more, a solid that bends what's \
                 behind it.",
            ),
            prop(
                "attenuation_color",
                K::Color { hdr: false },
                V::Color([1.0; 4]),
                "The colour white light takes after going Attenuation Distance through it \
                 (thick tinted glass, water); white: none.",
            ),
            prop(
                "attenuation_distance",
                K::Float,
                V::Float(1.0),
                "In meters.",
            ),
            prop(
                "specular",
                K::Toggle,
                V::Bool(false),
                "The non-metal part's reflections and highlights: dimmed, tinted or set by \
                 an index of refraction.",
            ),
            prop(
                "specular_strength",
                K::Range(0.0, 1.0),
                V::Float(1.0),
                "Scales them: 0, none.",
            ),
            prop(
                "specular_color",
                K::Color { hdr: false },
                V::Color([1.0; 4]),
                "Tints them where the surface faces the view.",
            ),
            prop(
                "ior",
                K::Range(1.0, 3.0),
                V::Float(1.5),
                "Index of refraction: how strongly the non-metal part reflects (1.33 water, \
                 1.5 glass and most plastics, 2.4 diamond) and how much transmission bends \
                 light.",
            ),
            prop(
                "layers_map",
                K::Texture(TextureDefault::White),
                V::Texture(String::new()),
                "R clearcoat, G clearcoat smoothness, B transmission, A thickness: each \
                 times its setting. A Data texture.",
            ),
            prop("vertex_colors", K::Toggle, V::Bool(true), VERTEX_COLORS),
            prop(SWITCHES[0].0, K::Toggle, V::Bool(true), SWITCHES[0].1),
            prop(SWITCHES[1].0, K::Toggle, V::Bool(true), SWITCHES[1].1),
        ],
        code: String::new(),
        code_line: 0,
        builtin: true,
        has_vertex: false,
        has_light: false,
        has_ambient: false,
        reads_scene: false,
        bounds: 0.0,
    }
}

/// Unlit: its colour as it is, no light, no shadows on it.
fn unlit() -> ShaderDecl {
    use PropertyKind as K;
    use PropertyValue as V;
    ShaderDecl {
        name: "Unlit".to_owned(),
        stage: Stage::Surface,
        lighting: Lighting::Unlit,
        surface: SurfaceMode::Opaque,
        properties: vec![
            prop(
                "base_color",
                K::Color { hdr: false },
                V::Color([1.0; 4]),
                "",
            ),
            prop(
                "base_map",
                K::Texture(TextureDefault::White),
                V::Texture(String::new()),
                "",
            ),
            prop("vertex_colors", K::Toggle, V::Bool(true), VERTEX_COLORS),
        ],
        code: String::new(),
        code_line: 0,
        builtin: true,
        has_vertex: false,
        has_light: false,
        has_ambient: false,
        reads_scene: false,
        bounds: 0.0,
    }
}

// ---- The header's reader. ----

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Ident(String),
    Str(String),
    Num(f32),
    Punct(char),
}

#[derive(Clone)]
struct Parser<'a> {
    text: &'a str,
    pos: usize,
    line: usize,
    /// `///` comments since the last token: the next property's tooltip.
    doc: String,
}

impl<'a> Parser<'a> {
    fn new(text: &'a str) -> Self {
        Parser {
            text,
            pos: 0,
            line: 1,
            doc: String::new(),
        }
    }

    fn error(&self, what: &str) -> ShaderError {
        ShaderError {
            line: self.line,
            message: format!("expected {what}"),
        }
    }

    /// What's left after the header, from the start of its line's next content.
    fn rest(&self) -> &'a str {
        &self.text[self.pos..]
    }

    /// Skips spaces and comments (keeping `///` ones as documentation).
    fn skip(&mut self) {
        loop {
            let rest = &self.text[self.pos..];
            let Some(c) = rest.chars().next() else {
                return;
            };
            if c == '\n' {
                self.line += 1;
                self.pos += 1;
            } else if c.is_whitespace() {
                self.pos += c.len_utf8();
            } else if rest.starts_with("//") {
                let end = rest.find('\n').unwrap_or(rest.len());
                if let Some(doc) = rest[..end].strip_prefix("///") {
                    self.doc.push_str(doc.trim());
                    self.doc.push(' ');
                }
                self.pos += end;
            } else {
                return;
            }
        }
    }

    fn next(&mut self) -> Result<Option<Tok>, ShaderError> {
        self.skip();
        let rest = &self.text[self.pos..];
        let Some(c) = rest.chars().next() else {
            return Ok(None);
        };
        if c.is_alphabetic() || c == '_' {
            let end = rest
                .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            self.pos += end;
            return Ok(Some(Tok::Ident(rest[..end].to_owned())));
        }
        if c == '"' {
            let Some(end) = rest[1..].find('"') else {
                return Err(self.error("a closing quote"));
            };
            self.pos += end + 2;
            return Ok(Some(Tok::Str(rest[1..=end].to_owned())));
        }
        if c.is_ascii_digit() || c == '-' || c == '.' {
            let end = rest[1..]
                .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == 'e'))
                .map_or(rest.len(), |e| e + 1);
            let n = rest[..end]
                .parse::<f32>()
                .map_err(|_| self.error("a number"))?;
            self.pos += end;
            return Ok(Some(Tok::Num(n)));
        }
        self.pos += c.len_utf8();
        Ok(Some(Tok::Punct(c)))
    }

    fn peek(&mut self) -> Result<Option<Tok>, ShaderError> {
        let save = self.clone();
        let t = self.next();
        *self = Parser {
            doc: self.doc.clone(),
            ..save
        };
        t
    }

    fn eat(&mut self, c: char) -> Result<bool, ShaderError> {
        if self.peek()? == Some(Tok::Punct(c)) {
            self.next()?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn expect(&mut self, c: char) -> Result<(), ShaderError> {
        if self.eat(c)? {
            Ok(())
        } else {
            Err(self.error(&format!("\"{c}\"")))
        }
    }

    fn ident(&mut self, what: &str) -> Result<String, ShaderError> {
        match self.next()? {
            Some(Tok::Ident(s)) => Ok(s),
            _ => Err(self.error(what)),
        }
    }

    fn number(&mut self) -> Result<f32, ShaderError> {
        match self.next()? {
            Some(Tok::Num(n)) => Ok(n),
            _ => Err(self.error("a number")),
        }
    }

    /// `(a, b, c, d)`, with fewer numbers allowed (the rest 0, or 1 for alpha).
    fn tuple(&mut self) -> Result<[f32; 4], ShaderError> {
        self.expect('(')?;
        let mut v = [0.0, 0.0, 0.0, 1.0];
        let mut i = 0;
        while !self.eat(')')? {
            if i >= 4 {
                return Err(self.error("at most four numbers"));
            }
            v[i] = self.number()?;
            i += 1;
            self.eat(',')?;
        }
        Ok(v)
    }

    /// A property's type, and its default when none is given.
    fn property_type(&mut self) -> Result<(PropertyKind, PropertyValue), ShaderError> {
        use PropertyKind as K;
        use PropertyValue as V;
        let line = self.line;
        let t = self.ident("a type (Float, Range, Int, Toggle, Enum, Color, Vector, Texture2D)")?;
        Ok(match t.as_str() {
            "Float" => (K::Float, V::Float(0.0)),
            "Range" => {
                self.expect('(')?;
                let lo = self.number()?;
                self.expect(',')?;
                let hi = self.number()?;
                self.expect(')')?;
                if lo > hi {
                    return Err(ShaderError {
                        line,
                        message: format!("Range({lo}, {hi}): the lowest first (Range({hi}, {lo}))"),
                    });
                }
                (K::Range(lo, hi), V::Float(lo))
            }
            "Int" => (K::Int, V::Int(0)),
            "Toggle" => (K::Toggle, V::Bool(false)),
            "Enum" => {
                self.expect('(')?;
                let mut variants = Vec::new();
                while !self.eat(')')? {
                    variants.push(self.ident("a variant's name")?);
                    self.eat(',')?;
                }
                if variants.is_empty() {
                    return Err(self.error("at least one variant"));
                }
                let first = variants[0].clone();
                (K::Enum(variants), V::Choice(first))
            }
            "Color" => {
                let hdr = if self.eat('(')? {
                    let w = self.ident("hdr")?;
                    self.expect(')')?;
                    if w != "hdr" {
                        return Err(self.error("Color(hdr)"));
                    }
                    true
                } else {
                    false
                };
                (K::Color { hdr }, V::Color([1.0; 4]))
            }
            "Vector" => (K::Vector, V::Vector([0.0; 4])),
            "Texture2D" => (K::Texture(TextureDefault::White), V::Texture(String::new())),
            other => {
                return Err(ShaderError {
                    line,
                    message: format!(
                        "\"{other}\" isn't a property type (Float, Range(a, b), Int, Toggle, \
                         Enum(A, B), Color, Color(hdr), Vector, Texture2D)"
                    ),
                });
            }
        })
    }

    /// A default value for `kind` (a texture's: white, black, gray or normal).
    fn value(&mut self, kind: &PropertyKind) -> Result<PropertyValue, ShaderError> {
        use PropertyValue as V;
        Ok(match kind {
            PropertyKind::Float | PropertyKind::Range(..) => V::Float(self.number()?),
            PropertyKind::Int => V::Int(self.number()? as i32),
            PropertyKind::Toggle => match self.ident("true or false")?.as_str() {
                "true" => V::Bool(true),
                "false" => V::Bool(false),
                _ => return Err(self.error("true or false")),
            },
            PropertyKind::Enum(variants) => {
                let v = self.ident("a variant")?;
                if !variants.contains(&v) {
                    return Err(self.error(&format!("one of {}", variants.join(", "))));
                }
                V::Choice(v)
            }
            PropertyKind::Color { .. } => V::Color(self.tuple()?),
            PropertyKind::Vector => {
                let mut v = self.tuple()?;
                if v[3] == 1.0 {
                    // Vectors leave unwritten numbers at 0, alpha included.
                    v[3] = 0.0;
                }
                V::Vector(v)
            }
            PropertyKind::Texture(_) => {
                return Err(self.error("a texture's default after its type: Texture2D = white"));
            }
        })
    }
}

/// Reads `Texture2D = white` (the parser takes it apart from other defaults).
fn texture_default(word: &str) -> Option<TextureDefault> {
    Some(match word {
        "white" => TextureDefault::White,
        "black" => TextureDefault::Black,
        "gray" | "grey" => TextureDefault::Gray,
        "normal" | "bump" => TextureDefault::Normal,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DISSOLVE: &str = r#"// A dissolve.
shader "Custom/Dissolve" {
    lighting: lit,
    surface: cutout,
}

properties {
    /// The colour, times the base map.
    base_color: Color = (1, 0.5, 0.25),
    base_map: Texture2D,
    noise: Texture2D = gray,
    amount: Range(0, 1) = 0.3,
    edge: Color(hdr) = (4, 1.5, 0.2, 1),
    steps: Int = 3,
    use_edge: Toggle = true,
    mode: Enum(Add, Multiply) = Multiply,
    wind: Vector = (1, 0, 0.5),
}

fn surface(in: SurfaceInput) -> Surface {
    var s = default_surface();
    return s;
}
"#;

    /// A surface's main colour, texture and normal map: Standard's own names, else the first
    /// of each kind (a texture white or a flat normal by default); none in a shader without.
    #[test]
    fn shaders_name_their_main_surface_properties() -> Result<(), ShaderError> {
        let own = ShaderDecl::parse(
            "shader \"Own\" {}\nproperties {\n  speed: Float = 1,\n  mask: Texture2D = black,\n  \
             tint: Color = (1, 1, 1, 1),\n  albedo: Texture2D = white,\n  bump: Texture2D = normal,\n  \
             detail: Texture2D = white,\n}\nfn surface() {}",
        )?;
        assert_eq!(own.main_color(), Some("tint"));
        assert_eq!(own.main_texture(), Some("albedo"));
        assert_eq!(own.normal_texture(), Some("bump"));
        let standard = ShaderDecl::builtin(STANDARD).ok_or(ShaderError {
            line: 0,
            message: "no Standard".into(),
        })?;
        assert_eq!(standard.main_color(), Some("base_color"));
        assert_eq!(standard.main_texture(), Some("base_map"));
        assert_eq!(standard.normal_texture(), Some("normal_map"));
        let dissolve = ShaderDecl::parse(DISSOLVE)?;
        assert_eq!(
            dissolve.main_texture(),
            Some("base_map"),
            "before its noise"
        );
        let bare = ShaderDecl::parse(
            "shader \"Bare\" {}\nproperties {\n  speed: Float = 1,\n}\nfn surface() {}",
        )?;
        assert_eq!(
            (
                bare.main_color(),
                bare.main_texture(),
                bare.normal_texture()
            ),
            (None, None, None)
        );
        Ok(())
    }

    #[test]
    fn shaders_declare_their_lighting_and_properties() -> Result<(), ShaderError> {
        let d = ShaderDecl::parse(DISSOLVE)?;
        assert_eq!(d.name, "Custom/Dissolve");
        assert_eq!(d.surface, SurfaceMode::Cutout);
        assert_eq!(d.lighting, Lighting::Lit);
        let names: Vec<&str> = d.properties.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "base_color",
                "base_map",
                "noise",
                "amount",
                "edge",
                "steps",
                "use_edge",
                "mode",
                "wind",
                "specular_highlights",
                "reflections"
            ]
        );
        let p = |n: &str| {
            d.property(n).cloned().ok_or_else(|| ShaderError {
                line: 0,
                message: n.into(),
            })
        };
        assert_eq!(p("base_color")?.tooltip, "The colour, times the base map.");
        assert_eq!(
            p("base_color")?.default,
            PropertyValue::Color([1.0, 0.5, 0.25, 1.0])
        );
        assert_eq!(
            p("noise")?.kind,
            PropertyKind::Texture(TextureDefault::Gray)
        );
        assert_eq!(p("amount")?.kind, PropertyKind::Range(0.0, 1.0));
        assert_eq!(p("edge")?.kind, PropertyKind::Color { hdr: true });
        assert_eq!(p("mode")?.default, PropertyValue::Choice("Multiply".into()));
        assert_eq!(
            p("wind")?.default,
            PropertyValue::Vector([1.0, 0.0, 0.5, 0.0])
        );
        assert_eq!(d.textures().count(), 2);
        // The code, from the line it's on in the file.
        assert!(d.code.trim_start().starts_with("fn surface"));
        let first = d.code_line
            + d.code[..d.code.find("fn surface").unwrap_or(0)]
                .matches('\n')
                .count();
        assert_eq!(first, 20);
        Ok(())
    }

    /// Lit surface shaders have Standard's two switches, read by the engine and not in
    /// `props`; unlit and post-processing ones don't, and one a shader declares is its own.
    #[test]
    fn lit_shaders_have_standards_switches() -> Result<(), ShaderError> {
        let lit = ShaderDecl::parse(
            "shader \"A\" {}
fn surface() {}",
        )?;
        let switches: Vec<(&str, bool)> = lit
            .properties
            .iter()
            .map(|p| (p.name.as_str(), p.engine))
            .collect();
        assert_eq!(
            switches,
            [("specular_highlights", true), ("reflections", true)]
        );
        assert_eq!(
            lit.property("reflections").map(|p| &p.default),
            Some(&PropertyValue::Bool(true))
        );
        assert!(lit.uniform_fields().is_empty(), "not in the uniform");
        let unlit = ShaderDecl::parse(
            "shader \"U\" { lighting: unlit }
fn surface() {}",
        )?;
        assert!(unlit.properties.is_empty());
        let post = ShaderDecl::parse(
            "shader \"P\" { stage: post }
fn post() {}",
        )?;
        assert!(post.properties.is_empty());
        let own = ShaderDecl::parse(
            "shader \"O\" {}
properties { specular_highlights: Toggle = false, }
             fn surface() {}",
        )?;
        let p = own.property("specular_highlights");
        assert!(p.is_some_and(|p| !p.engine && p.default == PropertyValue::Bool(false)));
        assert_eq!(own.properties.len(), 2, "not twice");
        assert_eq!(own.uniform_fields().len(), 1, "its own is in the uniform");
        Ok(())
    }

    #[test]
    fn properties_pack_into_a_uniform_as_wgsl_lays_it_out() -> Result<(), ShaderError> {
        let d = ShaderDecl::parse(DISSOLVE)?;
        // vec4s first (base_color, edge, wind), then amount, steps, use_edge, mode: 64 bytes.
        let order: Vec<&str> = d.uniform_fields().iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            order,
            [
                "base_color",
                "edge",
                "wind",
                "amount",
                "steps",
                "use_edge",
                "mode"
            ]
        );
        assert_eq!(d.uniform_size(), 64);
        let mut values = BTreeMap::new();
        values.insert("amount".to_owned(), PropertyValue::Float(2.0));
        values.insert("steps".to_owned(), PropertyValue::Float(9.0)); // the wrong kind: ignored
        let bytes = d.pack(&values);
        assert_eq!(bytes.len(), 64);
        let f = |at: usize| {
            f32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        };
        let u = |at: usize| {
            u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        };
        assert!(
            (f(4) - srgb_to_linear(0.5)).abs() < 1e-6,
            "colours in linear light"
        );
        assert_eq!(f(16), 4.0, "HDR colours as they are");
        assert_eq!(f(48), 1.0, "kept within its range");
        assert_eq!(u(52), 3, "the default for a value of the wrong kind");
        assert_eq!(u(56), 1);
        assert_eq!(u(60), 1, "Multiply is the second variant");
        Ok(())
    }

    #[test]
    fn static_properties_are_pipeline_constants() -> Result<(), ShaderError> {
        let d = ShaderDecl::parse(
            "shader \"A\" {}\nproperties {\n  glow: static Toggle = true,\n  \
             mode: static Enum(A, B, C) = B,\n  speed: Float = 2,\n}\nfn surface() {}",
        )?;
        assert_eq!(d.uniform_fields().len(), 1, "only speed is in the uniform");
        let mut values = BTreeMap::new();
        values.insert("mode".to_owned(), PropertyValue::Choice("C".into()));
        assert_eq!(
            d.constants(&values),
            [("glow".to_owned(), 1.0), ("mode".to_owned(), 2.0)]
        );
        assert_eq!(
            d.property("mode").and_then(PropertyDecl::override_decl),
            Some(("u32", "1u".to_owned()))
        );
        let bad =
            ShaderDecl::parse("shader \"A\" {}\nproperties { c: static Color }\nfn surface() {}");
        assert!(bad.is_err_and(|e| e.line == 2));
        Ok(())
    }

    #[test]
    fn mistakes_say_where_they_are() {
        let err = |text: &str| ShaderDecl::parse(text).err().map(|e| (e.line, e.message));
        let bad_type = "shader \"A\" {}\nproperties {\n  x: Matrix,\n}\nfn surface() {}";
        assert!(err(bad_type).is_some_and(|(l, m)| l == 3 && m.contains("Matrix")));
        let reserved = "shader \"A\" {}\nproperties { props: Float }\nfn surface() {}";
        assert!(err(reserved).is_some_and(|(l, _)| l == 2));
        assert!(err("fn surface() {}").is_some_and(|(_, m)| m.contains("header")));
        assert!(
            err("shader \"A\" {}\nfn other() {}").is_some_and(|(_, m)| m.contains("fn surface"))
        );
        assert!(
            ShaderDecl::builtin(STANDARD).is_some_and(|s| s.builtin && s.textures().count() == 5)
        );
    }

    /// A range the wrong way round is a mistake, said where it is; one made by hand that way
    /// still packs (unclamped) rather than panicking.
    #[test]
    fn ranges_the_wrong_way_round_are_refused() -> Result<(), ShaderError> {
        let backwards = "shader \"A\" {}
properties {
  x: Range(1, 0),
}
fn surface() {}";
        let err = ShaderDecl::parse(backwards).err();
        assert!(
            err.as_ref()
                .is_some_and(|e| e.line == 3 && e.message.contains("Range(0, 1)")),
            "{err:?}"
        );
        let mut d = ShaderDecl::parse(
            "shader \"A\" { lighting: unlit }
properties {
  x: Range(0, 1) = 0.5,
}
fn surface() {}",
        )?;
        d.properties[0].kind = PropertyKind::Range(1.0, 0.0);
        let mut values = BTreeMap::new();
        values.insert("x".to_owned(), PropertyValue::Float(3.0));
        assert_eq!(&d.pack(&values)[..4], &3.0f32.to_le_bytes());
        Ok(())
    }
}
