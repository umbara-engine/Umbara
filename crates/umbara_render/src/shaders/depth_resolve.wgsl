// A multisampled depth image down to one sample a pixel: the nearest of its samples (what
// screen-space effects, which read one depth a pixel, take as the pixel's surface).

@group(0) @binding(0) var depth_ms: texture_depth_multisampled_2d;

@vertex
fn vs_resolve(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_resolve(@builtin(position) p: vec4<f32>) -> @builtin(frag_depth) f32 {
    let c = vec2<i32>(p.xy);
    var d = textureLoad(depth_ms, c, 0);
    let n = i32(textureNumSamples(depth_ms));
    for (var s = 1; s < n; s++) {
        d = min(d, textureLoad(depth_ms, c, s));
    }
    return d;
}
