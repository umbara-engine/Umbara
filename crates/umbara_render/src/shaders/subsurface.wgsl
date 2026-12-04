// Screen-space subsurface scattering: the diffuse light of surfaces light goes under (skin,
// wax, marble), spread across the screen as far as it would under them, each channel as far
// as its scatter colour says (skin's red furthest), in two passes (across, then down: a
// separable Gaussian per channel), weighted by depth so it doesn't spread from one surface
// to another. The second pass adds what it spread onto the lit scene.

struct Params {
    inv_proj: mat4x4<f32>,
    // Width, height, 1/width, 1/height.
    size: vec4<f32>,
    // xy: the pass's direction (in pixels); z: pixels a meter at a meter away (the projection's
    // scale); w: 1 for an orthographic camera (as many at any distance).
    dir: vec4<f32>,
    // x: a full spread's radius (meters); y: how sharply depth stops it.
    opts: vec4<f32>,
};

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var depth_tex: texture_depth_2d;
// rgb: the light to spread; a: how far it spreads (0: an ordinary surface).
@group(0) @binding(2) var light_tex: texture_2d<f32>;
// rgb: the colour light takes under the surface.
@group(0) @binding(3) var profile_tex: texture_2d<f32>;

// How far from the eye the pixel `q` is (meters).
fn distance_at(q: vec2<i32>) -> f32 {
    let uv = (vec2<f32>(q) + 0.5) * p.size.zw;
    let ndc = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, textureLoad(depth_tex, q, 0), 1.0);
    let v = p.inv_proj * ndc;
    return -v.z / v.w;
}

const TAPS: i32 = 6;

fn spread(pos: vec4<f32>) -> vec4<f32> {
    let size = vec2<i32>(p.size.xy);
    let q = vec2<i32>(pos.xy);
    let own = textureLoad(light_tex, q, 0);
    if (own.a <= 0.0) {
        return vec4<f32>(0.0);
    }
    let colour = max(textureLoad(profile_tex, q, 0).rgb, vec3<f32>(1e-3));
    let z = distance_at(q);
    // Each channel's reach (a Gaussian's width), in meters and in pixels.
    let sigma = own.a * p.opts.x * colour;
    let per_meter = p.dir.z / select(max(z, 1e-3), 1.0, p.dir.w > 0.5);
    let widest = max(sigma.r, max(sigma.g, sigma.b)) * per_meter;
    if (widest < 0.5) {
        return vec4<f32>(own.rgb, own.a);
    }
    // Taps out to 2.5 widths each side.
    let step = widest * 2.5 / f32(TAPS);
    var sum = own.rgb;
    var weights = vec3<f32>(1.0);
    for (var k = -TAPS; k <= TAPS; k++) {
        if (k == 0) {
            continue;
        }
        let at = clamp(q + vec2<i32>(round(p.dir.xy * step * f32(k))), vec2<i32>(0), size - 1);
        let s = textureLoad(light_tex, at, 0);
        if (s.a <= 0.0) {
            continue;
        }
        // Meters along the surface, and how far it is in depth from this one.
        let x = step * f32(k) / per_meter;
        let dz = abs(distance_at(at) - z);
        let w = exp(-x * x / (2.0 * sigma * sigma)) * exp(-dz * p.opts.y);
        sum += s.rgb * w;
        weights += w;
    }
    return vec4<f32>(sum / weights, own.a);
}

// Across: into an image of its own.
@fragment
fn fs_across(in: FsOut) -> @location(0) vec4<f32> {
    return spread(in.pos);
}

// Down: added onto the scene.
@fragment
fn fs_down(in: FsOut) -> @location(0) vec4<f32> {
    return vec4<f32>(spread(in.pos).rgb, 0.0);
}
