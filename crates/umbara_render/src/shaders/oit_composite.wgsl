// Order-independent transparency's result laid over the scene: the weighted average of the
// transparent surfaces' colours, covering as much as they let no light through.

@group(0) @binding(0) var accum_tex: texture_2d<f32>;
@group(0) @binding(1) var reveal_tex: texture_2d<f32>;

@fragment
fn fs_composite(in: FsOut) -> @location(0) vec4<f32> {
    let p = vec2<i32>(in.pos.xy);
    let reveal = textureLoad(reveal_tex, p, 0).r;
    if (reveal >= 0.9999) {
        discard;
    }
    let a = textureLoad(accum_tex, p, 0);
    let average = a.rgb / clamp(a.a, 1e-4, 5e4);
    return vec4<f32>(average, 1.0 - reveal);
}
