//! Project shaders (`.ushader`): their WGSL `surface()` wrapped in everything the passes need.
//!
//! Around the code of a shader the engine puts, in order: the shared structs and the view
//! (forward passes) or the shadow pass's uniform (shadows), the objects and the engine's
//! material settings (`object.wgsl`), the generated part (the `Props` uniform and its fields,
//! a binding per texture, enum constants, `Surface`, `default_surface()`, `sample()`,
//! `unpack_normal()`), the shader's code, its `material_surface`/`material_alpha` (which call
//! `surface()`), and the passes (`forward.wgsl` or `shadow.wgsl`). The result is checked with
//! naga before the GPU sees it, and errors are pointed at the shader's own lines.
//!
//! Group 2, a material's: binding 0 the engine's settings (tiling, cutoff, flags), binding 1
//! the properties, bindings 2… the textures in their declared order, then the shared sampler
//! (`s_material`: the first texture's), then each texture's own sampler (`<name>_sampler`, as
//! its import settings say), in the same order. `sample(name, …)` and `sample_level(name, …)`
//! of a texture property are made to use its own sampler ([`own_code`]).

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};

use umbara_assets::shader::{Lighting, PropertyKind, Stage, TextureDefault};
use umbara_assets::{ShaderDecl, ShaderError};

use crate::types::Texture;
use crate::util;

/// A material drawn with a project shader: the shader, its properties' uniform and textures.
#[derive(Clone, Debug)]
pub struct CustomMaterial {
    pub shader: Arc<ShaderDecl>,
    /// [`shader_key`] of the shader.
    pub key: u64,
    /// The properties' uniform ([`ShaderDecl::pack`]).
    pub props: Vec<u8>,
    /// One per texture property, in their order (`None`: the property's default).
    pub textures: Vec<Option<Texture>>,
    /// Its static properties' values ([`ShaderDecl::constants`]): its variant.
    pub constants: Vec<(String, f64)>,
    /// The shader and the variant: what its pipelines are kept by.
    pub pipeline: u64,
    /// Its shader sets the surface's subsurface (it may scatter light).
    pub scatters: bool,
}

impl CustomMaterial {
    pub fn new(
        shader: Arc<ShaderDecl>,
        props: Vec<u8>,
        textures: Vec<Option<Texture>>,
        constants: Vec<(String, f64)>,
    ) -> Self {
        let key = shader_key(&shader);
        let mut h = std::collections::hash_map::DefaultHasher::new();
        key.hash(&mut h);
        for (name, v) in &constants {
            name.hash(&mut h);
            v.to_bits().hash(&mut h);
        }
        CustomMaterial {
            scatters: shader.code.contains(".subsurface"),
            shader,
            key,
            props,
            textures,
            constants,
            pipeline: h.finish(),
        }
    }
}

/// What tells one shader's code from another's (the GPU keeps its pipelines by it).
pub fn shader_key(decl: &ShaderDecl) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    decl.code.hash(&mut h);
    format!("{:?}{:?}", decl.lighting, decl.properties).hash(&mut h);
    h.finish()
}

/// Whether a shader's code is unlit (its colour and emission as they are).
pub fn unlit(decl: &ShaderDecl) -> bool {
    decl.lighting == Lighting::Unlit
}

/// The part generated from a shader's properties, before its code, its material's bindings
/// in bind group `group` (2 for surfaces, 1 for post-processing).
fn generated(decl: &ShaderDecl, group: u32) -> String {
    let mut s =
        String::from("// ---- Generated from the shader's properties. ----\n\nstruct Props {\n");
    let fields = decl.uniform_fields();
    if fields.is_empty() {
        s.push_str("    _unused: vec4<f32>,\n");
    }
    for p in &fields {
        if let Some(t) = p.wgsl_type() {
            s.push_str(&format!("    {}: {t},\n", p.name));
        }
    }
    // Rounded up to 16 bytes, as the uniform is.
    let used: usize = fields
        .iter()
        .map(|p| {
            if p.wgsl_type() == Some("vec4<f32>") {
                16
            } else {
                4
            }
        })
        .sum();
    let pad = if fields.is_empty() {
        0
    } else {
        (decl.uniform_size() - used) / 4
    };
    for i in 0..pad {
        s.push_str(&format!("    _pad{i}: f32,\n"));
    }
    s.push_str(&format!(
        "}};\n\n@group({group}) @binding(1) var<uniform> props: Props;\n"
    ));
    // Static properties: the pipeline's constants.
    for p in &decl.properties {
        if let Some((ty, default)) = p.override_decl() {
            s.push_str(&format!("override {}: {ty} = {default};\n", p.name));
        }
    }
    let textures: Vec<_> = decl.textures().collect();
    for (i, t) in textures.iter().enumerate() {
        s.push_str(&format!(
            "@group({group}) @binding({}) var {}: texture_2d<f32>;\n",
            2 + i,
            t.name
        ));
    }
    s.push_str(&format!(
        "@group({group}) @binding({}) var s_material: sampler;\n",
        2 + textures.len()
    ));
    for (i, t) in textures.iter().enumerate() {
        s.push_str(&format!(
            "@group({group}) @binding({}) var {}_sampler: sampler;\n",
            3 + textures.len() + i,
            t.name
        ));
    }
    s.push('\n');
    for p in &decl.properties {
        if let PropertyKind::Enum(variants) = &p.kind {
            for (i, v) in variants.iter().enumerate() {
                s.push_str(&format!(
                    "const {}_{}: u32 = {i}u;\n",
                    p.name.to_uppercase(),
                    v.to_uppercase()
                ));
            }
        }
    }
    s.push_str(
        r#"
// What `surface()` returns.
struct Surface {
    // Base colour (linear) and alpha.
    albedo: vec3<f32>,
    alpha: f32,
    // Tangent space: (0, 0, 1) is the mesh's own normal.
    normal: vec3<f32>,
    metallic: f32,
    smoothness: f32,
    occlusion: f32,
    // Light given off (linear; brighter than 1 glows with bloom).
    emission: vec3<f32>,
    // Light that goes in under the surface (skin, wax, leaves): rgb the colour it takes there
    // (linear), w how far it spreads (0 to 1; 0: none, an ordinary surface). Such a surface
    // is lit by the engine's subsurface lighting (not the shader's `light()`).
    subsurface: vec4<f32>,
    // How much light it stops coming through from behind: 0 thin as a leaf, 1 none.
    thickness: f32,
};

// White, opaque, the mesh's normal, not metallic, half smooth, unoccluded, dark; no
// subsurface.
fn default_surface() -> Surface {
    return Surface(vec3<f32>(1.0), 1.0, vec3<f32>(0.0, 0.0, 1.0), 0.0, 0.5, 1.0, vec3<f32>(0.0), vec4<f32>(0.0), 1.0);
}

// A texture at `uv`. A texture property named here is sampled with its own sampler (its
// import settings); one passed in as a parameter, with the first texture's.
fn sample(t: texture_2d<f32>, uv: vec2<f32>) -> vec4<f32> {
    return textureSample(t, s_material, uv);
}

// A normal map's texel as a tangent-space normal: from its red and green (its blue made
// again from them), so two-channel maps (BC5, as normal maps are compressed) read right too.
fn unpack_normal(texel: vec4<f32>) -> vec3<f32> {
    let xy = texel.rg * 2.0 - 1.0;
    return vec3<f32>(xy, sqrt(saturate(1.0 - dot(xy, xy))));
}

// A texture property at `uv` and mip `level`: anywhere, in `light()`, loops and branches too
// (where `sample` can't be).
fn sample_level(t: texture_2d<f32>, uv: vec2<f32>, level: f32) -> vec4<f32> {
    return textureSampleLevel(t, s_material, uv, level);
}

// What `light()` is given: one light reaching the point being shaded.
struct LightInput {
    // Unit vector from the point towards the light.
    direction: vec3<f32>,
    // The light's colour times its intensity, with its falloff (linear).
    color: vec3<f32>,
    // 1 lit, 0 in the light's shadow (soft in between).
    shadow: f32,
    // 0 directional, 1 point, 2 spot.
    kind: u32,
    // The surface: its world normal (as `surface()` bent it), towards the camera, where.
    normal: vec3<f32>,
    view_dir: vec3<f32>,
    world: vec3<f32>,
    // Along the surface, square to the normal: its tangent (along the texture's U) and
    // bitangent (along V), in the world: for light along a grain (brushed metal, satin).
    tangent: vec3<f32>,
    bitangent: vec3<f32>,
    // What `surface()` returned: base colour (linear), metallic, smoothness.
    albedo: vec3<f32>,
    metallic: f32,
    smoothness: f32,
    uv: vec2<f32>,
    screen: vec2<f32>,
};

// What `ambient()` is given: the light from the surroundings.
struct AmbientInput {
    normal: vec3<f32>,
    view_dir: vec3<f32>,
    world: vec3<f32>,
    tangent: vec3<f32>,
    bitangent: vec3<f32>,
    albedo: vec3<f32>,
    metallic: f32,
    smoothness: f32,
    // Ambient occlusion: the surface's times the screen's.
    occlusion: f32,
    // The sky's (or the ambient colour's) light on the normal, linear.
    diffuse: vec3<f32>,
    // The surroundings seen along the reflection (sky, reflection probes), blurred as rough
    // as the surface is.
    reflection: vec3<f32>,
    uv: vec2<f32>,
    screen: vec2<f32>,
};

// ---- The shader. ----
"#,
    );
    s
}

/// After the shader's code: what the passes call.
const ADAPTER: &str = r#"
// ---- The passes' view of the shader. ----

fn material_surface(si: SurfaceInput) -> MatSurface {
    let s = surface(si);
    var m: MatSurface;
    m.color = vec4<f32>(s.albedo, s.alpha) * si.tint;
    m.normal = tangent_to_world(s.normal, si.normal, si.tangent);
    m.metallic = s.metallic;
    m.occlusion = s.occlusion;
    m.smoothness = s.smoothness;
    m.emission = s.emission;
    m.subsurface = s.subsurface;
    m.thickness = s.thickness;
    return m;
}

fn material_alpha(si: SurfaceInput) -> f32 {
    return surface(si).alpha * si.tint.a;
}
"#;

/// The surface's tangent and bitangent for `LightInput` and `AmbientInput`: in a forward
/// module whose shader has `light()` or `ambient()` (either, or both).
const SURFACE_FRAME: &str = r#"
// The surface's tangent square to its (bent) normal `n`, from the mesh's `t` (w: the
// bitangent's sign); any such when the mesh has none.
fn surface_tangent(n: vec3<f32>, t: vec4<f32>) -> vec3<f32> {
    let along = t.xyz - n * dot(n, t.xyz);
    if (dot(along, along) > 1.0e-12) {
        return normalize(along);
    }
    let other = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), abs(n.x) > 0.9);
    return normalize(cross(n, other));
}

fn surface_bitangent(n: vec3<f32>, t: vec4<f32>) -> vec3<f32> {
    return cross(n, surface_tangent(n, t)) * select(1.0, -1.0, t.w < 0.0);
}
"#;

/// The forward passes' light by light and ambient, for a shader with `light()` (and maybe
/// `ambient()`), and what such shaders may call: the engine's own (Standard) lighting and
/// what's behind them.
const LIGHT_ADAPTER: &str = r#"
fn material_light(s: Lit, si: SurfaceInput, l_dir: vec3<f32>, radiance: vec3<f32>, shadow: f32, kind: u32, highlights: bool) -> vec3<f32> {
    // A surface light goes under: the engine's subsurface lighting.
    if (s.subsurface.w > 0.0) {
        return subsurface_direct(s, l_dir, radiance, shadow, highlights);
    }
    var li: LightInput;
    li.direction = l_dir;
    li.color = radiance;
    // An area light's (rectangle, disc, tube) comes divided by how square on it is (Standard's own cosine takes it
    // back): a shader's own light() (half Lambert, translucency) lights where that's near
    // nothing, so it's kept within four times, and none where it's behind.
    if (kind >= 3u) {
        let nol = dot(s.n, l_dir);
        li.color = select(vec3<f32>(0.0), radiance * max(nol, 1e-3) / max(nol, 0.25), nol > 0.0);
    }
    li.shadow = shadow;
    li.kind = kind;
    li.normal = s.n;
    li.view_dir = s.v;
    li.world = s.world;
    li.tangent = surface_tangent(s.n, si.tangent);
    li.bitangent = surface_bitangent(s.n, si.tangent);
    li.albedo = s.color;
    li.metallic = s.metallic;
    li.smoothness = s.smoothness;
    li.uv = si.uv;
    li.screen = si.screen;
    return light(li);
}
"#;

const AMBIENT_ADAPTER: &str = r#"
fn material_has_ambient() -> bool {
    return true;
}

fn material_ambient(s: Lit, si: SurfaceInput, occlusion: f32, diffuse: vec3<f32>, reflection: vec3<f32>) -> vec3<f32> {
    var ai: AmbientInput;
    ai.normal = s.n;
    ai.view_dir = s.v;
    ai.world = s.world;
    ai.tangent = surface_tangent(s.n, si.tangent);
    ai.bitangent = surface_bitangent(s.n, si.tangent);
    ai.albedo = s.color;
    ai.metallic = s.metallic;
    ai.smoothness = s.smoothness;
    ai.occlusion = occlusion;
    ai.diffuse = diffuse;
    ai.reflection = reflection;
    ai.uv = si.uv;
    ai.screen = si.screen;
    return ambient(ai);
}
"#;

/// What every forward module has whose shader doesn't light itself: Standard's lighting.
pub(crate) const DEFAULT_LIGHT: &str = r#"
fn material_light(s: Lit, si: SurfaceInput, l_dir: vec3<f32>, radiance: vec3<f32>, shadow: f32, kind: u32, highlights: bool) -> vec3<f32> {
    if (s.subsurface.w > 0.0) {
        return subsurface_direct(s, l_dir, radiance, shadow, highlights);
    }
    return direct(s, l_dir, radiance * shadow, highlights);
}
"#;

pub(crate) const DEFAULT_AMBIENT: &str = r#"
fn material_has_ambient() -> bool {
    return false;
}

fn material_ambient(s: Lit, si: SurfaceInput, occlusion: f32, diffuse: vec3<f32>, reflection: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(0.0);
}
"#;

/// What a project shader may call in the forward passes.
const FORWARD_HELPERS: &str = r#"
// Standard's lighting of one light, for a `light()` that changes only part of it (its
// highlights as the material's Specular Highlights says).
fn standard_light(in: LightInput) -> vec3<f32> {
    var s: Lit;
    s.world = in.world;
    s.n = in.normal;
    s.v = in.view_dir;
    s.albedo = in.albedo * (1.0 - in.metallic);
    s.f0 = mix(vec3<f32>(0.04), in.albedo, in.metallic);
    s.f90 = 1.0;
    s.roughness = clamp(1.0 - in.smoothness, 0.03, 1.0);
    s.alpha = s.roughness * s.roughness;
    return direct(s, in.direction, in.color * in.shadow, has_flag(1u));
}

// Standard's light from the surroundings, for an `ambient()` that changes only part of it
// (its reflections as the material's Reflections says).
fn standard_ambient(in: AmbientInput) -> vec3<f32> {
    let f0 = mix(vec3<f32>(0.04), in.albedo, in.metallic);
    let roughness = clamp(1.0 - in.smoothness, 0.03, 1.0);
    let nov = max(dot(in.normal, in.view_dir), 1e-4);
    let diffuse = in.diffuse * in.albedo * (1.0 - in.metallic) * in.occlusion;
    if (!has_flag(2u)) {
        return diffuse;
    }
    return diffuse + in.reflection * env_brdf(f0, roughness, nov) * in.occlusion;
}

// What's behind the surface at `uv` (0 to 1 across the screen, as `in.screen_uv`): the
// opaque scene's colour, linear and HDR. Transparent surfaces see this frame's; others, the
// last frame's.
fn scene_color(uv: vec2<f32>) -> vec3<f32> {
    return textureSampleLevel(scene_color_map, linear_clamp, clamp(uv, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb;
}

// How far what's behind is from the camera at `uv`, in meters along the view (as
// `in.depth`).
fn scene_depth(uv: vec2<f32>) -> f32 {
    let dims = vec2<f32>(textureDimensions(scene_depth_map));
    let p = vec2<i32>(clamp(uv, vec2<f32>(0.0), vec2<f32>(0.9999)) * dims);
    let d = textureLoad(scene_depth_map, p, 0);
    let near = frame.planes.x;
    let far = frame.planes.y;
    if (frame.eye.w > 0.5) {
        return near + d * (far - near);
    }
    return near * far / (far - d * (far - near));
}
"#;

/// The same names in the shadow pass, where there's no view: nothing lit, nothing behind.
const SHADOW_HELPERS: &str = r#"
fn standard_light(in: LightInput) -> vec3<f32> {
    return vec3<f32>(0.0);
}

fn standard_ambient(in: AmbientInput) -> vec3<f32> {
    return vec3<f32>(0.0);
}

fn scene_color(uv: vec2<f32>) -> vec3<f32> {
    return vec3<f32>(0.0);
}

fn scene_depth(uv: vec2<f32>) -> f32 {
    return 1.0e9;
}
"#;

/// The vertex stage's view of the shader: its `vertex()`, or the mesh as it is.
const VERTEX_ADAPTER: &str = r#"
fn material_vertex(v: VertexInput) -> Vertex {
    return vertex(v);
}
"#;

const NO_VERTEX: &str = r#"
fn material_vertex(v: VertexInput) -> Vertex {
    return vertex_of(v);
}
"#;

/// A shader's two modules' sources (forward passes, shadows), and the line of each source the
/// shader's code starts on.
pub struct Sources {
    pub forward: String,
    pub shadow: String,
    forward_line: usize,
    shadow_line: usize,
}

/// A post-processing shader's inputs (group 0) and helpers, before its generated part.
const POST_HEAD: &str = r#"
struct PostParams {
    // xy: the image's size in pixels; zw: one over it.
    size: vec4<f32>,
    // x: time, y: the effect's weight, z: near, w: far.
    misc: vec4<f32>,
    // x: 1 for an orthographic camera.
    flags: vec4<f32>,
};

@group(0) @binding(0) var<uniform> post_params: PostParams;
@group(0) @binding(1) var scene_color: texture_2d<f32>;
@group(0) @binding(2) var scene_depth_map: texture_depth_2d;
@group(0) @binding(3) var s_scene: sampler;

// What a post-processing shader is given at a pixel.
struct PostInput {
    // 0..1 from the top left.
    uv: vec2<f32>,
    // The image there (linear, HDR: brighter than 1 where it glows).
    color: vec4<f32>,
    // How far the surface there is from the camera, in meters (the far plane for the sky).
    depth: f32,
    // Seconds of game time.
    time: f32,
    // The image's size in pixels.
    size: vec2<f32>,
};

// The image at `uv` (for blurs, distortions, edges).
fn scene(uv: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(scene_color, s_scene, uv, 0.0);
}

// The distance from the camera at `uv`, in meters.
fn scene_depth(uv: vec2<f32>) -> f32 {
    let dims = vec2<f32>(textureDimensions(scene_depth_map));
    let p = vec2<i32>(clamp(uv, vec2<f32>(0.0), vec2<f32>(0.9999)) * dims);
    let d = textureLoad(scene_depth_map, p, 0);
    let near = post_params.misc.z;
    let far = post_params.misc.w;
    if (post_params.flags.x > 0.5) {
        return near + d * (far - near);
    }
    return near * far / (far - d * (far - near));
}
"#;

const POST_TAIL: &str = r#"
// ---- The pass. ----

@fragment
fn fs_post(f: FsOut) -> @location(0) vec4<f32> {
    var pi: PostInput;
    pi.uv = f.uv;
    pi.color = scene(f.uv);
    pi.depth = scene_depth(f.uv);
    pi.time = post_params.misc.x;
    pi.size = post_params.size.xy;
    let c = post(pi);
    return mix(pi.color, c, post_params.misc.y);
}
"#;

/// A post-processing shader's module source, and the line its code starts on.
pub fn post_source(decl: &ShaderDecl) -> (String, usize) {
    let mut s = String::new();
    s.push_str(util::FULLSCREEN_VS);
    s.push_str(POST_HEAD);
    s.push_str(&generated(decl, 1));
    let line = s.matches('\n').count() + 1;
    s.push_str(&own_code(decl));
    s.push('\n');
    s.push_str(POST_TAIL);
    (s, line)
}

/// The shader's code with each `sample(t, …)` and `sample_level(t, …)` of one of its texture
/// properties sampling `t` with its own sampler (`t_sampler`), so each texture repeats,
/// clamps and filters as its import settings say. Lines stay where they are.
pub fn own_code(decl: &ShaderDecl) -> String {
    let names: Vec<&str> = decl.textures().map(|t| t.name.as_str()).collect();
    let code = decl.code.as_str();
    if names.is_empty() {
        return code.to_owned();
    }
    let b = code.as_bytes();
    let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let skip_ws = |mut j: usize| {
        while j < b.len() && b[j].is_ascii_whitespace() {
            j += 1;
        }
        j
    };
    let mut out = String::with_capacity(code.len() + 64);
    let (mut i, mut last) = (0, 0);
    while i < b.len() {
        if !ident(b[i]) || (i > 0 && ident(b[i - 1])) {
            i += 1;
            continue;
        }
        let start = i;
        while i < b.len() && ident(b[i]) {
            i += 1;
        }
        let func = match &code[start..i] {
            "sample" => "textureSample",
            "sample_level" => "textureSampleLevel",
            _ => continue,
        };
        let open = skip_ws(i);
        if b.get(open) != Some(&b'(') {
            continue;
        }
        let t0 = skip_ws(open + 1);
        let mut t1 = t0;
        while t1 < b.len() && ident(b[t1]) {
            t1 += 1;
        }
        let texture = &code[t0..t1];
        if !names.contains(&texture) || b.get(skip_ws(t1)) != Some(&b',') {
            continue;
        }
        out.push_str(&code[last..start]);
        out.push_str(func);
        out.push_str(&code[i..t1]);
        out.push_str(&format!(", {texture}_sampler"));
        last = t1;
        i = t1;
    }
    out.push_str(&code[last..]);
    out
}

pub fn sources(decl: &ShaderDecl) -> Sources {
    let generated = generated(decl, 2);
    let code = own_code(decl);
    let build = |head: &[&str], extra: &[&str], tail: &str| {
        let mut s = String::new();
        for h in head {
            s.push_str(h);
            s.push('\n');
        }
        s.push_str(&generated);
        let line = s.matches('\n').count() + 1;
        s.push_str(&code);
        s.push('\n');
        s.push_str(ADAPTER);
        s.push_str(if decl.has_vertex {
            VERTEX_ADAPTER
        } else {
            NO_VERTEX
        });
        for e in extra {
            s.push_str(e);
        }
        s.push_str(tail);
        (s, line)
    };
    // Lit by its own `light()` and `ambient()`, or as Standard is.
    let light = if decl.has_light && !unlit(decl) {
        LIGHT_ADAPTER
    } else {
        DEFAULT_LIGHT
    };
    let ambient = if decl.has_ambient && !unlit(decl) {
        AMBIENT_ADAPTER
    } else {
        DEFAULT_AMBIENT
    };
    // (an `ambient()` without a `light()` needs the tangents too)
    let frame = if (decl.has_light || decl.has_ambient) && !unlit(decl) {
        SURFACE_FRAME
    } else {
        ""
    };
    let (forward, forward_line) = build(
        &[util::STRUCTS, util::VIEW, util::OBJECT],
        &[
            FORWARD_HELPERS,
            frame,
            light,
            ambient,
            include_str!("shaders/ddgi_sample.wgsl"),
        ],
        include_str!("shaders/forward.wgsl"),
    );
    let (shadow, shadow_line) = build(
        &[util::STRUCTS, util::OBJECT],
        &[SHADOW_HELPERS],
        include_str!("shaders/shadow.wgsl"),
    );
    Sources {
        forward,
        shadow,
        forward_line,
        shadow_line,
    }
}

/// Checks a shader's code as the GPU will take it: both its modules parsed and validated.
/// Errors point at the line of the `.ushader` (0 when they're in the engine's part).
pub fn check(decl: &ShaderDecl) -> Result<(), ShaderError> {
    if decl.builtin {
        return Ok(());
    }
    if decl.stage == Stage::Post {
        let (src, line) = post_source(decl);
        return check_one(decl, &src, line, "");
    }
    let s = sources(decl);
    check_one(decl, &s.forward, s.forward_line, "")?;
    check_one(
        decl,
        &s.shadow,
        s.shadow_line,
        " (in the shadow pass, where the view (`frame`) isn't available: use `in`)",
    )
}

/// [`check`], remembered by the shader's key (checking takes a few milliseconds).
pub fn check_cached(decl: &ShaderDecl) -> Result<(), ShaderError> {
    static CHECKED: OnceLock<Mutex<HashMap<u64, Result<(), ShaderError>>>> = OnceLock::new();
    let key = shader_key(decl);
    let map = CHECKED.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(r) = map.lock().ok().and_then(|m| m.get(&key).cloned()) {
        return r;
    }
    let r = check(decl);
    if let Ok(mut m) = map.lock() {
        m.insert(key, r.clone());
    }
    r
}

fn check_one(
    decl: &ShaderDecl,
    source: &str,
    code_line: usize,
    note: &str,
) -> Result<(), ShaderError> {
    let code_lines = decl.code.matches('\n').count() + 1;
    // A line of `source` as a line of the shader's file, if it's in its code.
    let file_line = |line: u32| -> usize {
        let l = line as usize;
        if l >= code_line && l < code_line + code_lines {
            decl.code_line + (l - code_line)
        } else {
            0
        }
    };
    let module = naga::front::wgsl::parse_str(source).map_err(|e| ShaderError {
        line: e.location(source).map_or(0, |l| file_line(l.line_number)),
        message: format!("{}{note}", e.message()),
    })?;
    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::default(),
    );
    validator.validate(&module).map_err(|e| {
        // The innermost reason ("Function 'surface' is invalid: Expression is invalid: …"
        // ends with what's wrong), at the most precise place (the last span).
        let mut message = e.as_inner().to_string();
        let mut source_err = std::error::Error::source(e.as_inner());
        while let Some(s) = source_err {
            message = s.to_string();
            source_err = s.source();
        }
        let line = e
            .spans()
            .filter_map(|(span, _)| span.to_range().map(|_| span.location(source)))
            .map(|l| file_line(l.line_number))
            .filter(|&l| l > 0)
            .last()
            .unwrap_or(0);
        ShaderError {
            line,
            message: format!("{}{note}", friendly(&message)),
        }
    })?;
    Ok(())
}

/// A validation message in a shader writer's words: types as WGSL writes them, without the
/// handles naga numbers expressions by, and the common mismatch said plainly.
fn friendly(message: &str) -> String {
    let mut s = message.to_owned();
    // `Vector { size: Tri, scalar: Scalar { kind: Float, width: 4 } }` → `vec3<f32>`.
    let scalar = |kind: &str, width: &str| -> &'static str {
        match (kind, width) {
            ("Float", "4") => "f32",
            ("Float", "2") => "f16",
            ("Sint", _) => "i32",
            ("Uint", _) => "u32",
            ("Bool", _) => "bool",
            _ => "scalar",
        }
    };
    for (size, n) in [("Bi", 2), ("Tri", 3), ("Quad", 4)] {
        for kind in ["Float", "Sint", "Uint", "Bool"] {
            for width in ["1", "2", "4", "8"] {
                let long = format!(
                    "Vector {{ size: {size}, scalar: Scalar {{ kind: {kind}, width: {width} }} }}"
                );
                s = s.replace(&long, &format!("vec{n}<{}>", scalar(kind, width)));
            }
        }
    }
    for kind in ["Float", "Sint", "Uint", "Bool"] {
        for width in ["1", "2", "4", "8"] {
            let long = format!("Scalar {{ kind: {kind}, width: {width} }}");
            s = s.replace(&long, scalar(kind, width));
        }
    }
    // Handles: `[14] ` and ` [3]`.
    let mut out = String::with_capacity(s.len());
    let mut rest = s.as_str();
    while let Some(i) = rest.find('[') {
        let after = &rest[i + 1..];
        let digits = after.chars().take_while(char::is_ascii_digit).count();
        if digits > 0 && after[digits..].starts_with(']') {
            out.push_str(rest[..i].trim_end_matches(' '));
            rest = after[digits + 1..].trim_start_matches(' ');
            if !rest.is_empty() && !out.is_empty() {
                out.push(' ');
            }
        } else {
            out.push_str(&rest[..=i]);
            rest = after;
        }
    }
    out.push_str(rest);
    if out.contains("doesn't match the type stored in") {
        return "the value's type doesn't match the type of where it's stored".to_owned();
    }
    out
}

/// What the GPU keeps for a project shader: its modules (a surface shader's forward and
/// shadow ones, or a post-processing shader's) and its material layout.
pub(crate) struct CustomGpu {
    pub forward: Option<wgpu::ShaderModule>,
    pub shadow: Option<wgpu::ShaderModule>,
    pub post: Option<wgpu::ShaderModule>,
    pub layout: wgpu::BindGroupLayout,
}

impl CustomGpu {
    /// The modules and layout of `decl`, which [`check`] passed.
    pub fn new(device: &wgpu::Device, decl: &ShaderDecl) -> CustomGpu {
        let module = |label: &str, src: String| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(src.into()),
            })
        };
        let uniform = |binding: u32, size: u64| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: wgpu::BufferSize::new(size),
            },
            count: None,
        };
        let mut entries = vec![
            uniform(0, crate::cache::PARAMS_SIZE as u64),
            uniform(1, decl.uniform_size() as u64),
        ];
        let textures = decl.textures().count() as u32;
        for i in 0..textures {
            entries.push(wgpu::BindGroupLayoutEntry {
                binding: 2 + i,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            });
        }
        // The shared sampler, then each texture's own.
        for i in 0..=textures {
            entries.push(wgpu::BindGroupLayoutEntry {
                binding: 2 + textures + i,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            });
        }
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("custom material"),
            entries: &entries,
        });
        if decl.stage == Stage::Post {
            return CustomGpu {
                forward: None,
                shadow: None,
                post: Some(module(&decl.name, post_source(decl).0)),
                layout,
            };
        }
        let s = sources(decl);
        CustomGpu {
            forward: Some(module(&format!("{} (forward)", decl.name), s.forward)),
            shadow: Some(module(&format!("{} (shadows)", decl.name), s.shadow)),
            post: None,
            layout,
        }
    }
}

/// The texture a property samples when its material sets none.
pub(crate) fn default_texture(decl: &ShaderDecl, i: usize) -> TextureDefault {
    match decl.textures().nth(i).map(|p| &p.kind) {
        Some(PropertyKind::Texture(d)) => *d,
        _ => TextureDefault::White,
    }
}

#[cfg(test)]
mod tests {
    /// A shader's textures and the view's together fit the 16 a stage may sample (as WebGPU
    /// guarantees): a texture added to the view takes one from the shaders.
    #[test]
    fn shader_textures_and_the_views_fit_a_stage() {
        let view = include_str!("shaders/view.wgsl");
        let own = view
            .lines()
            .filter(|l| l.trim_start().starts_with("@group(0)") && l.contains(": texture_"))
            .count();
        assert_eq!(own, 11, "the view's textures");
        assert!(own + umbara_assets::shader::MAX_TEXTURES <= 16);
        // And their samplers: the view's, the shared one and each texture's (16 too).
        let samplers = view
            .lines()
            .filter(|l| l.trim_start().starts_with("@group(0)") && l.contains(": sampler"))
            .count();
        assert_eq!(samplers, 2, "the view's samplers");
        assert!(samplers + 1 + umbara_assets::shader::MAX_TEXTURES <= 16);
    }

    use super::*;

    /// A shader graph with every node: per pixel feeding the surface, and per vertex its
    /// Vertex Offset; the shader it makes is valid WGSL in every pass.
    #[test]
    fn every_graph_node_compiles() {
        use std::collections::BTreeMap;
        use umbara_assets::graph::{CATEGORIES, CompareOp, GraphNode, NodeKind, ShaderGraph};
        let mut g = ShaderGraph::default();
        let pixel_only = ["View Direction", "Fresnel", "Scene Color", "Scene Depth"];
        let mut id = 10;
        let mut add = |g: &mut ShaderGraph, kind: NodeKind| {
            id += 1;
            g.nodes.push(GraphNode {
                id,
                kind,
                pos: [0.0, 0.0],
                values: BTreeMap::new(),
            });
            id
        };
        // A chain of Adds per context, each node's first output into the next Add.
        let mut pixel_sum = add(&mut g, NodeKind::Add);
        let mut vertex_sum = add(&mut g, NodeKind::Add);
        for (_, titles) in CATEGORIES {
            for title in *titles {
                let Some(kind) = NodeKind::from_title(title) else {
                    unreachable!("{title} makes a node");
                };
                if matches!(title, &"Scene Color" | &"Scene Depth") {
                    continue;
                }
                let n = add(&mut g, kind.clone());
                let next = add(&mut g, NodeKind::Add);
                assert!(g.connect(pixel_sum, 0, next, 0));
                assert!(g.connect(n, 0, next, 1));
                pixel_sum = next;
                if !pixel_only.contains(title) {
                    let n = add(&mut g, kind);
                    let next = add(&mut g, NodeKind::Add);
                    assert!(g.connect(vertex_sum, 0, next, 0));
                    assert!(g.connect(n, 0, next, 1));
                    vertex_sum = next;
                }
            }
        }
        let compare = add(&mut g, NodeKind::Compare(CompareOp::Equal));
        let next = add(&mut g, NodeKind::Add);
        assert!(g.connect(pixel_sum, 0, next, 0));
        assert!(g.connect(compare, 0, next, 1));
        let custom = add(
            &mut g,
            NodeKind::Custom {
                code: "let k = a + b;\n    return k * 0.5;".to_owned(),
            },
        );
        assert!(g.connect(next, 0, custom, 0));
        assert!(g.connect(custom, 0, 1, 6), "into the emission");
        assert!(g.connect(vertex_sum, 0, 1, 7), "into the vertex offset");
        g.bounds = 0.5;
        let text = g.to_shader();
        let Ok(text) = text else {
            unreachable!("{text:?}");
        };
        assert!(
            text.contains("fn vertex(in: VertexInput) -> Vertex"),
            "{text}"
        );
        assert!(text.contains("bounds: 0.5"), "{text}");
        let decl = ShaderDecl::parse(&text);
        let Ok(decl) = decl else {
            unreachable!("{decl:?}");
        };
        assert!(decl.has_vertex);
        let checked = check(&decl);
        assert!(checked.is_ok(), "{checked:?}\n{text}");
        // A pixel-only node per vertex: said.
        let mut bad = ShaderGraph::default();
        bad.nodes.push(GraphNode {
            id: 3,
            kind: NodeKind::Fresnel,
            pos: [0.0, 0.0],
            values: BTreeMap::new(),
        });
        assert!(bad.connect(3, 0, 1, 7));
        assert!(bad.to_shader().is_err_and(|e| e.contains("vertices")));
    }

    const WAVES: &str = r#"shader "Test/Waves" {
    lighting: lit,
}

properties {
    tint: Color = (0.2, 0.5, 1),
    base_map: Texture2D = white,
    ripples: Texture2D = normal,
    speed: Range(0, 4) = 1,
    glow: Toggle = false,
    mode: Enum(Calm, Storm),
    foam: static Toggle = true,
}

fn surface(in: SurfaceInput) -> Surface {
    var s = default_surface();
    let uv = in.uv + vec2<f32>(in.time * props.speed, 0.0);
    s.albedo = sample(base_map, uv).rgb * props.tint.rgb;
    s.normal = unpack_normal(sample(ripples, uv));
    if (props.glow != 0u && props.mode == MODE_STORM) {
        s.emission = vec3<f32>(1.0);
    }
    if (foam) {
        s.albedo = s.albedo + vec3<f32>(0.1);
    }
    return s;
}
"#;

    /// Each texture property is sampled with its own sampler (its import settings): a splat
    /// map clamped and its layers repeating. A texture passed to a function samples with the
    /// shared one; its sampler can be passed with it. Lines stay where they were.
    #[test]
    fn each_texture_samples_with_its_own_sampler() -> Result<(), ShaderError> {
        let decl = ShaderDecl::parse(
            r#"shader "Test/Layers" { lighting: lit }
properties { mask: Texture2D = black, grass: Texture2D = white, }
fn tiled(t: texture_2d<f32>, uv: vec2<f32>) -> vec4<f32> { return sample(t, uv * 8.0); }
fn surface(in: SurfaceInput) -> Surface {
    var s = default_surface();
    let m = sample( mask ,
        in.uv).r;
    let g = textureSample(grass, grass_sampler, in.uv * 4.0) + sample_level(grass, in.uv, 0.0);
    // resample(grass, …) and a sample of a parameter are left as they are.
    s.albedo = mix(g.rgb, tiled(grass, in.uv).rgb, m);
    return s;
}
"#,
        )?;
        let code = own_code(&decl);
        assert_eq!(code.lines().count(), decl.code.lines().count());
        assert!(
            code.contains(
                "textureSample( mask, mask_sampler ,
"
            ),
            "{code}"
        );
        assert!(
            code.contains("textureSampleLevel(grass, grass_sampler, in.uv, 0.0)"),
            "{code}"
        );
        assert!(code.contains("return sample(t, uv * 8.0)"), "{code}");
        assert!(code.contains("resample(grass"), "{code}");
        check(&decl)?;
        let s = sources(&decl);
        assert!(
            s.forward
                .contains("@group(2) @binding(4) var s_material: sampler;")
        );
        assert!(
            s.forward
                .contains("@group(2) @binding(6) var grass_sampler: sampler;")
        );
        // The built-in terrain's layers each have theirs.
        let Some(terrain) = ShaderDecl::builtin("builtin:terrain") else {
            unreachable!("the terrain is built in")
        };
        let code = own_code(&terrain);
        assert!(code.contains("layer4_map_sampler"), "{code}");
        assert!(
            code.contains("textureSample(splat_map, splat_map_sampler"),
            "{code}"
        );
        check(&terrain)
    }

    /// A vertex function moves vertices in every pass; the header widens the bounds.
    #[test]
    fn vertex_functions_compile_into_every_pass() -> Result<(), ShaderError> {
        let decl = ShaderDecl::parse(
            r#"shader "Test/Wind" { lighting: lit, bounds: 0.5 }
properties { strength: Range(0, 1) = 0.2, }
fn vertex(in: VertexInput) -> Vertex {
    var v = vertex_of(in);
    v.position.x = v.position.x + sin(in.time + in.world.z) * props.strength * in.position.y;
    return v;
}
fn surface(in: SurfaceInput) -> Surface { return default_surface(); }
"#,
        )?;
        assert!(decl.has_vertex);
        assert_eq!(decl.bounds, 0.5);
        check(&decl)
    }

    /// A post-processing shader compiles against the image, its depth and its properties.
    #[test]
    fn post_shaders_compile() -> Result<(), ShaderError> {
        let decl = ShaderDecl::parse(
            r#"shader "Test/Fog Tint" { stage: post }
properties { tint: Color = (1, 0.8, 0.6), reach: Float = 30, }
fn post(in: PostInput) -> vec4<f32> {
    let f = saturate(in.depth / props.reach);
    let edge = scene(in.uv + vec2<f32>(1.0 / in.size.x, 0.0)).rgb;
    return vec4<f32>(mix(in.color.rgb, props.tint.rgb, f) + edge * 0.0, 1.0);
}
"#,
        )?;
        check(&decl)?;
        let bad = ShaderDecl::parse(
            "shader \"T\" { stage: post }\nfn post(in: PostInput) -> vec4<f32> {\n    return in.colour;\n}\n",
        )?;
        assert!(check(&bad).is_err_and(|e| e.line == 3));
        Ok(())
    }

    #[test]
    fn validation_messages_read_as_wgsl() {
        assert_eq!(
            friendly(
                "Operation Multiply can't work with [14] (of type Vector { size: Quad, scalar: \
                 Scalar { kind: Float, width: 4 } }) and [18] (of type Vector { size: Tri, \
                 scalar: Scalar { kind: Float, width: 4 } })"
            ),
            "Operation Multiply can't work with (of type vec4<f32>) and (of type vec3<f32>)"
        );
        assert_eq!(
            friendly("The type of [6] doesn't match the type stored in [3]"),
            "the value's type doesn't match the type of where it's stored"
        );
    }

    #[test]
    fn surface_shaders_are_wrapped_into_valid_modules() -> Result<(), ShaderError> {
        let decl = ShaderDecl::parse(WAVES)?;
        check(&decl)
    }

    /// The documentation's examples of lighting and of reading what's behind compile.
    #[test]
    fn the_documented_hooks_compile() -> Result<(), ShaderError> {
        let water = ShaderDecl::parse(WATER)?;
        assert!(water.reads_scene && !water.has_light);
        check(&water)?;
        let lit = ShaderDecl::parse(&format!(
            "shader \"Custom/Lit\" {{ lighting: lit }}
fn surface(in: SurfaceInput) -> Surface {{ return default_surface(); }}
{LIGHT}"
        ))?;
        assert!(lit.has_light && lit.has_ambient);
        check(&lit)
    }

    /// A shader that changes only the light from its surroundings (`ambient()` without
    /// `light()`) compiles: the tangents it's given are there without a `light()`'s.
    #[test]
    fn ambient_alone_compiles() -> Result<(), ShaderError> {
        let decl = ShaderDecl::parse(
            "shader \"Custom/Coat\" { lighting: lit }
fn surface(in: SurfaceInput) -> Surface { return default_surface(); }
fn ambient(in: AmbientInput) -> vec3<f32> {
    return standard_ambient(in) + in.reflection * 0.1;
}",
        )?;
        assert!(decl.has_ambient && !decl.has_light);
        check(&decl)
    }

    /// WGSL's own `saturate` takes vectors as well as numbers in a shader's functions: the
    /// prelude doesn't hide it with one of its own for numbers only.
    #[test]
    fn saturate_takes_vectors() -> Result<(), ShaderError> {
        let decl = ShaderDecl::parse(
            "shader \"Custom/Saturated\" { lighting: lit }
fn surface(in: SurfaceInput) -> Surface {
    var s = default_surface();
    s.albedo = saturate(vec3<f32>(in.uv * 2.0, 1.5)) * saturate(in.time);
    return s;
}
fn light(in: LightInput) -> vec3<f32> {
    return in.albedo * in.color * saturate(vec3<f32>(dot(in.normal, in.direction)));
}",
        )?;
        check(&decl)
    }

    const WATER: &str = r#"shader "Custom/Water" {
    lighting: lit,
    surface: transparent,
}

fn surface(in: SurfaceInput) -> Surface {
    // How much water there is between the surface and the bottom.
    let water = scene_depth(in.screen_uv) - in.depth;
    // What's under it, bent a little by the waves.
    let wobble = vec2<f32>(sin(in.world.x * 3.0 + in.time), cos(in.world.z * 3.0 + in.time)) * 0.004;
    let under = scene_color(in.screen_uv + wobble);
    var s = default_surface();
    s.albedo = mix(under, vec3<f32>(0.02, 0.12, 0.15), saturate(water / 4.0));
    s.smoothness = 0.95;
    return s;
}
"#;

    const LIGHT: &str = r#"// Each light reaching the point: its share of the colour.
fn light(in: LightInput) -> vec3<f32> {
    let lit = step(0.0, dot(in.normal, in.direction)) * in.shadow;   // lit or not
    return in.albedo * in.color * lit;
}

// The light from the surroundings (sky, ambient colour, reflections).
fn ambient(in: AmbientInput) -> vec3<f32> {
    return in.albedo * in.diffuse * in.occlusion;
}
"#;

    /// Every built-in shader written as a project's is valid in every pass, and says what it
    /// does with the lighting and the scene.
    #[test]
    fn the_built_in_shaders_are_valid() -> Result<(), ShaderError> {
        for (key, name, _) in umbara_assets::shader::BUILTIN_SHADERS {
            let Some(decl) = ShaderDecl::builtin(key) else {
                unreachable!("{name} parses");
            };
            assert_eq!(decl.name, name);
            check(&decl).map_err(|e| ShaderError {
                line: e.line,
                message: format!("{name}: {}", e.message),
            })?;
        }
        let toon = ShaderDecl::builtin("builtin:toon");
        assert!(toon.is_some_and(|d| d.has_light && d.has_ambient && !d.reads_scene));
        let veg = ShaderDecl::builtin("builtin:vegetation");
        assert!(veg.is_some_and(|d| d.has_light && !d.has_ambient && d.has_vertex));
        Ok(())
    }

    /// The engine's impostor shader is one like a project's, and valid in every pass.
    #[test]
    fn the_impostor_shader_is_valid() -> Result<(), ShaderError> {
        let Some(decl) = ShaderDecl::builtin(umbara_assets::shader::IMPOSTOR) else {
            unreachable!("it parses");
        };
        assert!(decl.has_vertex && !decl.builtin);
        assert_eq!(decl.surface, umbara_assets::material::SurfaceMode::Cutout);
        check(&decl)
    }

    #[test]
    fn errors_point_at_the_shaders_own_lines() -> Result<(), ShaderError> {
        // Line 17 uses a property that isn't declared.
        let bad = WAVES.replace("props.speed", "props.sped");
        let decl = ShaderDecl::parse(&bad)?;
        let Err(e) = check(&decl) else {
            unreachable!("an unknown field is an error");
        };
        assert_eq!(e.line, 17, "{e}");
        assert!(e.message.contains("sped"), "{e}");
        // A type mistake, found by validation rather than parsing.
        let bad = WAVES.replace(
            "s.albedo = sample(base_map, uv).rgb",
            "s.albedo = sample(base_map, uv)",
        );
        let decl = ShaderDecl::parse(&bad)?;
        let Err(e) = check(&decl) else {
            unreachable!("a vec4 isn't a vec3");
        };
        assert_eq!(e.line, 18, "{e}");
        // `frame` exists in the forward passes but not in shadows: said so.
        let bad = WAVES.replace("in.time", "frame.planes.z");
        let decl = ShaderDecl::parse(&bad)?;
        let Err(e) = check(&decl) else {
            unreachable!("frame isn't in the shadow pass");
        };
        assert!(e.message.contains("shadow pass"), "{e}");
        Ok(())
    }
}
