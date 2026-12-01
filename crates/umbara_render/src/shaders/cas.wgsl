// Contrast adaptive sharpening (after AMD's FidelityFX CAS, its sharpen-only form): each
// pixel pulled away from its four neighbours, by less where the neighbourhood already has
// contrast (so edges don't ring and noise doesn't grow), by more where it's soft. On the
// final, gamma-encoded image.

@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var smp: sampler;
// xy: texel size; z: sharpness (0 to 1).
@group(0) @binding(2) var<uniform> params: vec4<f32>;

fn tap(uv: vec2<f32>, dx: f32, dy: f32) -> vec3<f32> {
    return textureSampleLevel(src, smp, uv + vec2<f32>(dx, dy) * params.xy, 0.0).rgb;
}

@fragment
fn fs_cas(v: FsOut) -> @location(0) vec4<f32> {
    let uv = v.uv;
    // a b c
    // d e f
    // g h i
    let a = tap(uv, -1.0, -1.0);
    let b = tap(uv, 0.0, -1.0);
    let c = tap(uv, 1.0, -1.0);
    let d = tap(uv, -1.0, 0.0);
    let e4 = textureSampleLevel(src, smp, uv, 0.0);
    let e = e4.rgb;
    let f = tap(uv, 1.0, 0.0);
    let g = tap(uv, -1.0, 1.0);
    let h = tap(uv, 0.0, 1.0);
    let i = tap(uv, 1.0, 1.0);
    // The neighbourhood's soft minimum and maximum (the cross, plus the whole 3 × 3).
    var mn = min(min(min(d, e), min(f, b)), h);
    let mn2 = min(min(min(mn, a), min(c, g)), i);
    mn = mn + mn2;
    var mx = max(max(max(d, e), max(f, b)), h);
    let mx2 = max(max(max(mx, a), max(c, g)), i);
    mx = mx + mx2;
    // How much room there is to sharpen without going past black or white.
    let amp = sqrt(clamp(min(mn, vec3<f32>(2.0) - mx) / max(mx, vec3<f32>(1e-4)), vec3<f32>(0.0), vec3<f32>(1.0)));
    let peak = -1.0 / mix(8.0, 5.0, clamp(params.z, 0.0, 1.0));
    let w = amp * peak;
    let out = (b * w + d * w + f * w + h * w + e) / (vec3<f32>(1.0) + 4.0 * w);
    return vec4<f32>(clamp(out, vec3<f32>(0.0), vec3<f32>(1.0)), e4.a);
}
