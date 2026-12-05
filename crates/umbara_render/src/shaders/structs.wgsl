// The structures every shader shares, and helpers that read no bindings.

struct Frame {
    view: mat4x4<f32>,
    proj: mat4x4<f32>,
    // Jittered (what's drawn) and not (what's reprojected against).
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    clean_view_proj: mat4x4<f32>,
    prev_view_proj: mat4x4<f32>,
    inv_view: mat4x4<f32>,
    inv_proj: mat4x4<f32>,
    // xyz: the eye; w: 1 for an orthographic camera.
    eye: vec4<f32>,
    forward: vec4<f32>,
    // xy: internal size in pixels; zw: 1 / size.
    viewport: vec4<f32>,
    // xy: this frame's jitter (NDC), zw: last frame's.
    jitter: vec4<f32>,
    // x: near, y: far, z: time, w: frame number.
    planes: vec4<f32>,
    // Clusters: xyz counts, w: log2(far/near) slices factor.
    cluster: vec4<f32>,
    // x: directional lights, y: all lights, z: cascades, w: shadow distance.
    counts: vec4<f32>,
    cascade_splits: vec4<f32>,
    // Ambient: x mode (0 sky, 1 gradient, 2 colour), y intensity, z reflection intensity,
    // w: specular mip count.
    ambient: vec4<f32>,
    ambient_color: vec4<f32>,
    // Sky: x mode (0 procedural, 1 gradient, 2 hdri, 3 colour), y atmosphere, z sun size,
    // w: hdri rotation.
    sky: vec4<f32>,
    sky_tint: vec4<f32>,
    sky_ground: vec4<f32>,
    gradient_top: vec4<f32>,
    gradient_horizon: vec4<f32>,
    gradient_bottom: vec4<f32>,
    // xyz: where sunlight goes; w: hdri exposure.
    sun_dir: vec4<f32>,
    sun_color: vec4<f32>,
    // Fog: x mode (0 off, 1 linear, 2 exp, 3 exp2), y density, z start, w end.
    fog: vec4<f32>,
    fog_color: vec4<f32>,
    // x: grid step, y: grid reach, z: grid brightness (0: none), w: AO on.
    grid: vec4<f32>,
    // x: soft shadows' width (0: every shadow hard), y: probes count, z: atlas texel size,
    // w: ssr on.
    misc: vec4<f32>,
    // x: what's shown instead of the lit colour (see `DebugView`: 0 lit, 1 albedo, 2 normals,
    // 3 lighting only, 4 ambient occlusion, 5 roughness, 6 metallic).
    debug: vec4<f32>,
    // What's on this plane's negative side isn't drawn (a mirror's view); zero: nothing.
    clip_plane: vec4<f32>,
};

struct GpuLight {
    // xyz position, w range.
    position: vec4<f32>,
    // xyz direction (where light goes), w kind (0 directional, 1 point, 2 spot, 3 rectangle,
    // 4 disc, 5 tube, 6 pyramid, 7 box).
    direction: vec4<f32>,
    // rgb colour × intensity, w inner cone cosine (an area light: its half width).
    color: vec4<f32>,
    // x outer cone cosine (an area light: its half height), y shadow (first tile index, -1
    // none), z strength, w filter (0 hard, 1 soft, 2 pcss).
    params: vec4<f32>,
    // x bias, y normal bias, z size, w its contact shadows' channel (-1 none).
    shadow: vec4<f32>,
    // x: its light layers, 256 over the mask (0: it lights everything, layers off); yzw its
    // width's direction (across its cookie).
    extra: vec4<f32>,
    // x: its cookie's layer + 1 (0: none), yz: the meters a directional light's covers.
    cookie: vec4<f32>,
};

// Whether light `l` lights a surface on the light layers `layers` (its object's bits 8 to 15).
fn light_layered(l: GpuLight, layers: u32) -> bool {
    let m = u32(l.extra.x);
    return m < 256u || (m & layers) != 0u;
}

struct ShadowTile {
    view_proj: mat4x4<f32>,
    // xy: offset in the atlas (uv), zw: scale.
    rect: vec4<f32>,
    // x: world size of a texel at unit distance (or for cascades, of the cascade), y: near,
    // z: far, w: orthographic (1).
    params: vec4<f32>,
};

struct GpuProbe {
    // xyz centre, w intensity.
    center: vec4<f32>,
    // xyz half size, w box projection.
    half_size: vec4<f32>,
};

// Realtime global illumination's grid (see ddgi.rs, ddgi_sample.wgsl).
struct DdgiGrid {
    // xyz: the first probe's place, w: meters between probes.
    origin: vec4<f32>,
    // xyz: probes along each axis, w: the light's strength (0: off).
    counts: vec4<f32>,
};

struct Object {
    model: mat4x4<f32>,
    normal: mat4x4<f32>,
    prev_model: mat4x4<f32>,
    tint: vec4<f32>,
    // x: probe A (-1 none), y: probe B, z: blend towards B, w: receive shadows.
    probes: vec4<f32>,
    // x: picking id; y: its first bone (skinned meshes), z: how many bones (0: no skin);
    // w: bit 0, decals land on it; bit 1, its back faces are lit as its front (foliage);
    // bits 8 to 15, its light layers.
    extra: vec4<u32>,
    // The light probes round it: nine colours of spherical harmonics (sh[0].w 1: there are).
    // sh[1].w: above 0, it's a mirror reflecting the view's planar reflection, that strong.
    // sh[2..5].w: its lightmap's place (scale xy, offset zw); sh[6].w: 1, it has one.
    sh: array<vec4<f32>, 9>,
    // The wind where it stands: xyz its direction × strength (world space), w how gusty.
    wind: vec4<f32>,
    // Its box in the world (grown a little), for culling: lowest corner, highest.
    box_lo: vec4<f32>,
    box_hi: vec4<f32>,
};

const PI: f32 = 3.14159265359;
const MAX_PER_CLUSTER: u32 = 128u;

fn luminance(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// Octahedral encoding of unit vectors (two numbers in -1..1).
fn oct_encode(n: vec3<f32>) -> vec2<f32> {
    let p = n.xy / (abs(n.x) + abs(n.y) + abs(n.z));
    if (n.z >= 0.0) {
        return p;
    }
    return (1.0 - abs(p.yx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), p >= vec2<f32>(0.0));
}

fn oct_decode(e: vec2<f32>) -> vec3<f32> {
    var v = vec3<f32>(e.xy, 1.0 - abs(e.x) - abs(e.y));
    let t = max(-v.z, 0.0);
    v.x = v.x + select(t, -t, v.x >= 0.0);
    v.y = v.y + select(t, -t, v.y >= 0.0);
    return normalize(v);
}

