// Bloom: bright parts brought down a chain of half-size images and back up, spreading.

struct BloomParams {
    // x: threshold, y: soft knee, z: scatter (upsampling), w: first pass (1).
    p: vec4<f32>,
    // xy: source texel size.
    texel: vec4<f32>,
};

@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var smp: sampler;
@group(0) @binding(2) var<uniform> params: BloomParams;
// Upsampling: the level being added to.
@group(0) @binding(3) var base: texture_2d<f32>;

fn tap(uv: vec2<f32>) -> vec3<f32> {
    return textureSampleLevel(src, smp, uv, 0.0).rgb;
}

// What's brighter than the threshold, with a soft knee; fireflies tamed.
fn prefilter(c: vec3<f32>) -> vec3<f32> {
    let br = max(c.r, max(c.g, c.b));
    let t = params.p.x;
    let k = t * params.p.y + 1e-4;
    var soft = clamp(br - t + k, 0.0, 2.0 * k);
    soft = soft * soft / (4.0 * k);
    let contrib = max(soft, br - t) / max(br, 1e-4);
    return c * contrib / (1.0 + br * 0.05);
}

@fragment
fn fs_down(v: FsOut) -> @location(0) vec4<f32> {
    let t = params.texel.xy;
    let uv = v.uv;
    // The 13-tap filter (two boxes of four and a centre), against aliasing.
    let a = tap(uv + t * vec2<f32>(-2.0, -2.0));
    let b = tap(uv + t * vec2<f32>(0.0, -2.0));
    let c = tap(uv + t * vec2<f32>(2.0, -2.0));
    let d = tap(uv + t * vec2<f32>(-2.0, 0.0));
    let e = tap(uv);
    let f = tap(uv + t * vec2<f32>(2.0, 0.0));
    let g = tap(uv + t * vec2<f32>(-2.0, 2.0));
    let h = tap(uv + t * vec2<f32>(0.0, 2.0));
    let i = tap(uv + t * vec2<f32>(2.0, 2.0));
    let j = tap(uv + t * vec2<f32>(-1.0, -1.0));
    let k = tap(uv + t * vec2<f32>(1.0, -1.0));
    let l = tap(uv + t * vec2<f32>(-1.0, 1.0));
    let m = tap(uv + t * vec2<f32>(1.0, 1.0));
    var o = e * 0.125 + (a + c + g + i) * 0.03125 + (b + d + f + h) * 0.0625 + (j + k + l + m) * 0.125;
    if (params.p.w > 0.5) {
        // From the scene: a pixel that isn't a finite number (none should be) adds nothing,
        // rather than spreading over the whole glow.
        o = select(vec3<f32>(0.0), min(o, vec3<f32>(65504.0)), o > vec3<f32>(0.0));
        o = prefilter(o);
    }
    return vec4<f32>(max(o, vec3<f32>(0.0)), 1.0);
}

@fragment
fn fs_up(v: FsOut) -> @location(0) vec4<f32> {
    let t = params.texel.xy;
    let uv = v.uv;
    // A 3×3 tent of the level below.
    var s = tap(uv) * 4.0;
    s = s + (tap(uv + vec2<f32>(-t.x, 0.0)) + tap(uv + vec2<f32>(t.x, 0.0)) + tap(uv + vec2<f32>(0.0, -t.y)) + tap(uv + vec2<f32>(0.0, t.y))) * 2.0;
    s = s + tap(uv + vec2<f32>(-t.x, -t.y)) + tap(uv + vec2<f32>(t.x, -t.y)) + tap(uv + vec2<f32>(-t.x, t.y)) + tap(uv + vec2<f32>(t.x, t.y));
    s = s / 16.0;
    let here = textureSampleLevel(base, smp, uv, 0.0).rgb;
    return vec4<f32>(mix(here, s, params.p.z), 1.0);
}
