// The game's picture behind the interface, copied as it is, then blurred into a chain of
// smaller images (each from the one before with a 13-tap filter): wider blurs read smaller
// ones.

@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var smp: sampler;

struct FsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_blur(@builtin(vertex_index) i: u32) -> FsOut {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var o: FsOut;
    o.pos = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    o.uv = uv;
    return o;
}

fn tap(uv: vec2<f32>, o: vec2<f32>, t: vec2<f32>) -> vec3<f32> {
    return textureSampleLevel(src, smp, uv + o * t, 0.0).rgb;
}

@fragment
fn fs_down(in: FsOut) -> @location(0) vec4<f32> {
    let t = 1.0 / vec2<f32>(textureDimensions(src));
    let uv = in.uv;
    let a = tap(uv, vec2<f32>(-2.0, -2.0), t);
    let b = tap(uv, vec2<f32>(0.0, -2.0), t);
    let c = tap(uv, vec2<f32>(2.0, -2.0), t);
    let d = tap(uv, vec2<f32>(-2.0, 0.0), t);
    let e = tap(uv, vec2<f32>(0.0, 0.0), t);
    let f = tap(uv, vec2<f32>(2.0, 0.0), t);
    let g = tap(uv, vec2<f32>(-2.0, 2.0), t);
    let h = tap(uv, vec2<f32>(0.0, 2.0), t);
    let i = tap(uv, vec2<f32>(2.0, 2.0), t);
    let j = tap(uv, vec2<f32>(-1.0, -1.0), t);
    let k = tap(uv, vec2<f32>(1.0, -1.0), t);
    let l = tap(uv, vec2<f32>(-1.0, 1.0), t);
    let m = tap(uv, vec2<f32>(1.0, 1.0), t);
    let c0 = (j + k + l + m) * 0.5 * 0.25;
    let c1 = (a + b + d + e + b + c + e + f + d + e + g + h + e + f + h + i) * 0.125 * 0.25;
    return vec4<f32>(c0 + c1, 1.0);
}

@fragment
fn fs_copy(in: FsOut) -> @location(0) vec4<f32> {
    return vec4<f32>(textureSampleLevel(src, smp, in.uv, 0.0).rgb, 1.0);
}

// A picture of sRGB numbers in a plain 8-bit texture (the game's, as a screen shows it):
// made linear, as the chain is.
@fragment
fn fs_copy_srgb(in: FsOut) -> @location(0) vec4<f32> {
    let c = textureSampleLevel(src, smp, in.uv, 0.0).rgb;
    let lin = select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
    return vec4<f32>(lin, 1.0);
}
