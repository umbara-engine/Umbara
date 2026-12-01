// Baking lightmaps (see lightmap.rs): each object's triangles drawn where its lightmap
// coordinates put them in the image, keeping each texel's place and normal in the world; then
// from every texel paths go out over its hemisphere, through the scene's hierarchy
// (rt.wgsl), and what they bring back (light that bounced, the sky's) is averaged.

struct LmObject {
    model: mat4x4<f32>,
    normal: mat4x4<f32>,
    // xy: scale, zw: offset of its lightmap coordinates in the image.
    rect: vec4<f32>,
};

@group(0) @binding(0) var<uniform> lm_object: LmObject;

struct LmIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(5) uv1: vec2<f32>,
};

struct LmOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) n: vec3<f32>,
};

@vertex
fn vs_texels(in: LmIn) -> LmOut {
    let at = in.uv1 * lm_object.rect.xy + lm_object.rect.zw;
    var out: LmOut;
    out.clip = vec4<f32>(at.x * 2.0 - 1.0, 1.0 - at.y * 2.0, 0.5, 1.0);
    out.world = (lm_object.model * vec4<f32>(in.pos, 1.0)).xyz;
    out.n = (lm_object.normal * vec4<f32>(in.normal, 0.0)).xyz;
    return out;
}

struct LmTexel {
    @location(0) world: vec4<f32>,
    @location(1) normal: vec4<f32>,
};

@fragment
fn fs_texels(in: LmOut) -> LmTexel {
    var out: LmTexel;
    out.world = vec4<f32>(in.world, 1.0);
    out.normal = vec4<f32>(normalize(in.n), 1.0);
    return out;
}

struct LmParams {
    // x, y: the image's size, z: lights, w: the hierarchy's nodes.
    size: vec4<f32>,
    // x: seed, y: paths this pass, z: paths before, w: bounces.
    pass_: vec4<f32>,
    // x: the sky's brightness.
    sky: vec4<f32>,
};

@group(0) @binding(1) var<uniform> lm: LmParams;
@group(0) @binding(2) var texel_world: texture_2d<f32>;
@group(0) @binding(3) var texel_normal: texture_2d<f32>;
@group(0) @binding(4) var<storage, read_write> lm_accum: array<vec4<f32>>;
@group(0) @binding(5) var<storage, read> rt_lights: array<GpuLight>;
@group(0) @binding(6) var sky_map: texture_cube<f32>;
@group(0) @binding(7) var sky_sampler: sampler;

@compute @workgroup_size(8, 8)
fn cs_bake(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = vec2<u32>(lm.size.xy);
    if (id.x >= size.x || id.y >= size.y) {
        return;
    }
    let w = textureLoad(texel_world, vec2<i32>(id.xy), 0);
    if (w.w < 0.5) {
        return;
    }
    let n = normalize(textureLoad(texel_normal, vec2<i32>(id.xy), 0).xyz);
    let nodes = u32(lm.size.w);
    let lights = u32(lm.size.z);
    let bounces = u32(lm.pass_.w);
    rt_seed = (id.x * 1973u + id.y * 9277u + u32(lm.pass_.x) * 26699u) | 1u;
    let paths = u32(lm.pass_.y);
    var sum = vec3<f32>(0.0);
    for (var s = 0u; s < paths; s++) {
        var o = w.xyz + n * 0.01;
        var d = rt_cosine(n);
        var through = vec3<f32>(1.0);
        var c = vec3<f32>(0.0);
        for (var b = 0u; b <= bounces; b++) {
            let h = rt_trace(o, d, 1e6, false, nodes);
            if (!h.found) {
                c = c + through * textureSampleLevel(sky_map, sky_sampler, d, 0.0).rgb * lm.sky.x;
                break;
            }
            let m = rt_material(h.tri);
            let hn = rt_normal(h.tri, d);
            let p = o + d * h.t;
            c = c + through * (m.glow.rgb + m.color.rgb / 3.14159265 * rt_direct(p, hn, lights, nodes));
            through = through * m.color.rgb;
            if (b >= 1u) {
                let keep = max(max(through.x, through.y), through.z);
                if (rt_random() > keep) {
                    break;
                }
                through = through / max(keep, 1e-4);
            }
            o = p + hn * 2e-3;
            d = rt_cosine(hn);
        }
        if (all(c == c) && all(abs(c) < vec3<f32>(1e5))) {
            sum = sum + c;
        }
    }
    let i = id.y * size.x + id.x;
    let before = lm.pass_.z;
    lm_accum[i] = vec4<f32>((lm_accum[i].rgb * before + sum) / (before + f32(paths)), 1.0);
}
