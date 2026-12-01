// The volumetric fog image laid over the scene, by blending: colour × a + rgb (the pipeline's
// blend does the multiply-add).

@group(0) @binding(0) var fog_tex: texture_2d<f32>;
@group(0) @binding(1) var fog_sampler: sampler;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_composite(@builtin(vertex_index) i: u32) -> VsOut {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var out: VsOut;
    out.clip = vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
    out.uv = vec2<f32>(uv.x, 1.0 - uv.y);
    return out;
}

@fragment
fn fs_composite(in: VsOut) -> @location(0) vec4<f32> {
    return textureSampleLevel(fog_tex, fog_sampler, in.uv, 0.0);
}
