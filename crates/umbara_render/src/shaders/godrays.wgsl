// God rays: shafts of the sun's light across the screen. Each pixel of a half-size image
// gathers, along the way towards the sun on screen, the bright sky it passes (what's in front
// of the sky blocks it): around something in front of the sun, light streams out between its
// edges. Then laid over the image, adding light.

struct GodRaysParams {
    // xy: the sun on screen (0..1 from the top left), z: how much its shafts show (fading as it
    // leaves the screen), w: samples along the way.
    sun: vec4<f32>,
    // x: brightness above which the sky lights shafts, y: share of the way to the sun walked,
    // z: how much each step back counts less, w: frame (for the jitter).
    p: vec4<f32>,
    // xy: this image's size, zw: the scene's.
    size: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: GodRaysParams;
@group(0) @binding(1) var color_tex: texture_2d<f32>;
@group(0) @binding(2) var depth_tex: texture_depth_2d;
@group(0) @binding(3) var out_tex: texture_storage_2d<rgba16float, write>;

// The bright sky at `uv` (nothing where something is in front of it).
fn source(uv: vec2<f32>) -> vec3<f32> {
    let full = vec2<i32>(params.size.zw);
    let p = clamp(vec2<i32>(uv * params.size.zw), vec2<i32>(0), full - 1);
    if (textureLoad(depth_tex, p, 0) < 1.0) {
        return vec3<f32>(0.0);
    }
    let c = textureLoad(color_tex, p, 0).rgb;
    let l = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
    return c * (max(l - params.p.x, 0.0) / max(l, 1e-4));
}

@compute @workgroup_size(8, 8, 1)
fn cs_rays(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = vec2<i32>(params.size.xy);
    let p = vec2<i32>(id.xy);
    if (p.x >= size.x || p.y >= size.y) {
        return;
    }
    let uv = (vec2<f32>(p) + 0.5) / params.size.xy;
    let samples = max(u32(params.sun.w), 1u);
    let step = (params.sun.xy - uv) * params.p.y / f32(samples);
    // Each pixel starts a little further along than its neighbours: no bands.
    let noise = fract(52.9829189 * fract(dot(vec2<f32>(p) + params.p.w, vec2<f32>(0.06711056, 0.00583715))));
    var at = uv + step * noise;
    var weight = 1.0;
    var sum = vec3<f32>(0.0);
    for (var i = 0u; i < samples; i++) {
        sum += source(at) * weight;
        weight *= params.p.z;
        at += step;
    }
    textureStore(out_tex, p, vec4<f32>(sum / f32(samples) * params.sun.z, 1.0));
}
