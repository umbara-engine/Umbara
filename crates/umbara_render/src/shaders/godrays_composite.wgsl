// God rays laid over the image (see `godrays.wgsl`): added, by the pipeline's blend.

struct Composite {
    // rgb: the shafts' colour × their intensity.
    tint: vec4<f32>,
};

@group(0) @binding(0) var<uniform> composite: Composite;
@group(0) @binding(1) var rays_tex: texture_2d<f32>;
@group(0) @binding(2) var rays_sampler: sampler;

@fragment
fn fs_composite(in: FsOut) -> @location(0) vec4<f32> {
    let rays = textureSampleLevel(rays_tex, rays_sampler, in.uv, 0.0).rgb;
    return vec4<f32>(rays * composite.tint.rgb, 0.0);
}
