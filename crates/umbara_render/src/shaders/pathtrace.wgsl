// The path traced reference view (see pathtrace.rs): from each pixel a path bounces round the
// scene (its hierarchy, rt.wgsl), every surface lit by every light through a shadow ray and
// by what the next bounce finds, the sky where it leaves; one path a pixel a frame, averaged
// with those before while nothing changes.

struct PtParams {
    inv_view_proj: mat4x4<f32>,
    // w: paths averaged so far.
    eye: vec4<f32>,
    // xy: size, z: lights, w: the hierarchy's nodes.
    size: vec4<f32>,
    // x: the sky's brightness, y: this frame's seed, z: bounces.
    sky: vec4<f32>,
};

@group(0) @binding(0) var<uniform> pt: PtParams;
@group(0) @binding(1) var<storage, read_write> accum: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read> rt_lights: array<GpuLight>;
@group(0) @binding(3) var sky_map: texture_cube<f32>;
@group(0) @binding(4) var sky_sampler: sampler;

@compute @workgroup_size(8, 8)
fn cs_trace(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = vec2<u32>(pt.size.xy);
    if (id.x >= size.x || id.y >= size.y) {
        return;
    }
    let nodes = u32(pt.size.w);
    let lights = u32(pt.size.z);
    // Each pixel's and each frame's numbers apart from its neighbours' (hashed, not summed:
    // a sum's seeds repeat across pixels and frames, and their noise with them).
    rt_seed = rt_hash(id.x ^ rt_hash(id.y ^ rt_hash(u32(pt.sky.y))));
    let uv = (vec2<f32>(id.xy) + vec2<f32>(rt_random(), rt_random())) / vec2<f32>(size);
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let near = pt.inv_view_proj * vec4<f32>(ndc, 0.0, 1.0);
    let far = pt.inv_view_proj * vec4<f32>(ndc, 1.0, 1.0);
    var o = near.xyz / near.w;
    var d = normalize(far.xyz / far.w - o);
    var through = vec3<f32>(1.0);
    var color = vec3<f32>(0.0);
    let bounces = u32(pt.sky.z);
    for (var b = 0u; b <= bounces; b++) {
        let h = rt_trace(o, d, 1e6, false, nodes);
        if (!h.found) {
            color = color + through * textureSampleLevel(sky_map, sky_sampler, d, 0.0).rgb * pt.sky.x;
            break;
        }
        let m = rt_material(h.tri);
        let n = rt_normal(h.tri, d);
        let p = o + d * h.t;
        color = color + through * (m.glow.rgb + m.color.rgb / 3.14159265 * rt_direct(p, n, lights, nodes));
        through = through * m.color.rgb;
        // Paths that carry little light end early, the rest carry more.
        if (b >= 2u) {
            let keep = max(max(through.x, through.y), through.z);
            if (rt_random() > keep) {
                break;
            }
            through = through / max(keep, 1e-4);
        }
        o = p + n * 2e-3;
        d = rt_cosine(n);
    }
    if (any(color != color) || any(abs(color) > vec3<f32>(1e5))) {
        color = vec3<f32>(0.0);
    }
    let i = id.y * size.x + id.x;
    let n = pt.eye.w;
    accum[i] = vec4<f32>((accum[i].rgb * n + color) / (n + 1.0), 1.0);
}

@group(0) @binding(5) var<storage, read> resolved: array<vec4<f32>>;
@group(0) @binding(6) var<uniform> resolve_size: vec4<f32>;

@fragment
fn fs_resolve(in: FsOut) -> @location(0) vec4<f32> {
    let p = vec2<u32>(in.pos.xy);
    return vec4<f32>(resolved[p.y * u32(resolve_size.x) + p.x].rgb, 1.0);
}
