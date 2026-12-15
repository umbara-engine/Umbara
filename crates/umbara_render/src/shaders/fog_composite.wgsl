// Volumetric fog's froxels added up along the view, then laid over the scene by blending:
// colour × a + rgb (the pipeline's blend does the multiply-add).

@group(0) @binding(0) var<uniform> fp: FogParams;
@group(0) @binding(1) var depth_tex: texture_depth_2d;
@group(0) @binding(2) var fog_sampler: sampler;
// Integrating: each froxel's fog and light (see volumetric.wgsl). Laying over: the sums.
@group(0) @binding(3) var volume: texture_3d<f32>;
// Per froxel, from the camera to its far side: the light scattered towards the eye (rgb) and
// what still gets through (a).
@group(0) @binding(4) var integrated_out: texture_storage_3d<rgba16float, write>;

// Front to back down each column of froxels: over each, what it scatters, dimmed by what it
// absorbs on the way (energy kept whatever its length), and what gets through.
@compute @workgroup_size(8, 8, 1)
fn cs_integrate(@builtin(global_invocation_id) id: vec3<u32>) {
    let dims = vec3<u32>(fp.grid.xyz);
    if (any(id.xy >= dims.xy)) {
        return;
    }
    let n = vec3<f32>(dims);
    let near = fp.slices.x;
    let far = fp.slices.y;
    // Meters along the view ray for each of view depth (longer towards a perspective view's
    // edges; one for an orthographic one).
    let ray = froxel_ray((vec2<f32>(id.xy) + 0.5) / n.xy);
    let along = ray.b - ray.a;
    let stretch = length(along) / max(abs(along.z), 1e-6);
    var scatter = vec3<f32>(0.0);
    var through = 1.0;
    var d0 = near;
    for (var z = 0u; z < dims.z; z++) {
        let d1 = slice_depth(f32(z + 1u) / n.z, near, far);
        let s = textureLoad(volume, vec3<u32>(id.xy, z), 0);
        let sigma = max(s.a, 1e-6);
        let fade = exp(-sigma * (d1 - d0) * stretch);
        scatter = scatter + through * s.rgb * (1.0 - fade) / sigma;
        through = through * fade;
        textureStore(integrated_out, vec3<u32>(id.xy, z), vec4<f32>(scatter, through));
        d0 = d1;
    }
}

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

// The sums from the camera to this pixel's depth (the sky's: to the fog's distance).
@fragment
fn fs_composite(in: VsOut) -> @location(0) vec4<f32> {
    let d = textureLoad(depth_tex, vec2<i32>(in.clip.xy), 0);
    var depth = fp.slices.y;
    if (d < 1.0) {
        let v = fp.inv_proj * vec4<f32>(in.uv.x * 2.0 - 1.0, 1.0 - in.uv.y * 2.0, d, 1.0);
        depth = -v.z / v.w;
    }
    let n = fp.grid.z;
    let w = min(depth_slice(depth, fp.slices.x, fp.slices.y), 1.0);
    // Each slice's sums are at its far side; within the first, from none at the camera.
    let sums = textureSampleLevel(volume, fog_sampler, vec3<f32>(in.uv, w - 0.5 / n), 0.0);
    return mix(vec4<f32>(0.0, 0.0, 0.0, 1.0), sums, saturate(w * n));
}
