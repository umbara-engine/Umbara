// Ray-traced reflections (see rtr.rs): each shiny pixel traces its reflection through the
// scene's hierarchy (rt.wgsl), not the screen's depth, so what's behind the camera or hidden
// on screen shows too. Rough surfaces turn their ray by the surface's roughness (one sample
// of its highlight's spread a frame), and frames add up (cs_resolve). What a ray meets is lit
// as realtime global illumination lights its rays: its glow, the lights through shadow rays,
// and the grid's light there (without it, the light probes' round what it met, or the sky's).
// A ray meeting nothing leaves the environment's reflection (sky or probe) the surface
// already has.

struct RtrParams {
    inv_proj: mat4x4<f32>,
    inv_view: mat4x4<f32>,
    // The view and projection of the frame before (the camera's own, not jittered).
    prev_view_proj: mat4x4<f32>,
    // xy: size, zw: 1 / size.
    size: vec4<f32>,
    // x: the farthest reflected, y: intensity, z: the roughest surface reflecting, w: this
    // frame's seed.
    p: vec4<f32>,
    // x: lights, y: the hierarchy's nodes, z: the sky's brightness, w: orthographic.
    q: vec4<f32>,
    // x: how much of the frames before a mirror keeps, y: a rough surface, z: whether
    // there are frames before to keep (0 after a cut).
    r: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: RtrParams;
@group(0) @binding(1) var depth_tex: texture_depth_2d;
@group(0) @binding(2) var normal_tex: texture_2d<f32>;
@group(0) @binding(3) var weight_tex: texture_2d<f32>;
@group(0) @binding(4) var env_tex: texture_2d<f32>;
@group(0) @binding(5) var trace_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(6) var<storage, read> rt_lights: array<GpuLight>;
@group(0) @binding(7) var<uniform> ddgi_grid: DdgiGrid;
@group(0) @binding(8) var<storage, read> ddgi_data: array<f32>;
@group(0) @binding(9) var sky_map: texture_cube<f32>;
@group(0) @binding(10) var sky_sampler: sampler;
@group(0) @binding(11) var trace_tex: texture_2d<f32>;
@group(0) @binding(12) var history_tex: texture_2d<f32>;
@group(0) @binding(13) var history_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(14) var color_tex: texture_2d<f32>;
@group(0) @binding(15) var out_tex: texture_storage_2d<rgba16float, write>;
@group(0) @binding(16) var blue_tex: texture_2d<f32>;

fn view_pos(uv: vec2<f32>, d: f32) -> vec3<f32> {
    let ndc = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
    let v = params.inv_proj * ndc;
    return v.xyz / v.w;
}

// Whether pixel `p` reflects: on a surface (not the sky), with some reflection, smooth
// enough.
fn reflects(p: vec2<i32>) -> bool {
    let d = textureLoad(depth_tex, p, 0);
    let w = textureLoad(weight_tex, p, 0);
    return d < 1.0 && w.a <= params.p.z && dot(w.rgb, vec3<f32>(1.0)) > 1e-4;
}

@compute @workgroup_size(8, 8)
fn cs_trace(@builtin(global_invocation_id) gid: vec3<u32>) {
    let size = vec2<i32>(params.size.xy);
    let p = vec2<i32>(gid.xy);
    if (p.x >= size.x || p.y >= size.y) {
        return;
    }
    if (!reflects(p)) {
        textureStore(trace_out, p, vec4<f32>(0.0));
        return;
    }
    let roughness = textureLoad(weight_tex, p, 0).a;
    let uv = (vec2<f32>(p) + 0.5) * params.size.zw;
    let surface_v = view_pos(uv, textureLoad(depth_tex, p, 0));
    let world = (params.inv_view * vec4<f32>(surface_v, 1.0)).xyz;
    let n = normalize((params.inv_view * vec4<f32>(normalize(textureLoad(normal_tex, p, 0).xyz), 0.0)).xyz);
    var to_eye = -normalize(surface_v);
    if (params.q.w > 0.5) {
        to_eye = vec3<f32>(0.0, 0.0, 1.0);
    }
    let v = normalize((params.inv_view * vec4<f32>(to_eye, 0.0)).xyz);
    rt_seed = (u32(p.x) * 1973u + u32(p.y) * 9277u + u32(params.p.w) * 26699u) | 1u;
    // Its highlight's spread: a microfacet normal round `n` (GGX), the view reflected off it.
    let alpha = max(roughness * roughness, 1e-4);
    // Blue noise picks it: neighbouring pixels' rays spread as evenly as they can, which
    // the frames and the neighbours averaged smooth faster than independent ones.
    let random = blue_noise(blue_tex, vec2<u32>(p), u32(params.p.w), 0u);
    let u1 = random.x;
    let u2 = random.y;
    let cos_t = sqrt((1.0 - u1) / (1.0 + (alpha * alpha - 1.0) * u1));
    let sin_t = sqrt(max(0.0, 1.0 - cos_t * cos_t));
    let phi = 6.2831853 * u2;
    let up = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(n.y) > 0.9);
    let t = normalize(cross(up, n));
    let b = cross(n, t);
    let h = normalize(t * (sin_t * cos(phi)) + b * (sin_t * sin(phi)) + n * cos_t);
    var r = reflect(-v, h);
    if (dot(r, n) <= 0.0) {
        r = reflect(-v, n);
    }
    // Off the surface by a little more the further it is.
    let start = world + n * (0.01 + 0.002 * abs(surface_v.z));
    let max_dist = params.p.x;
    let lights = u32(params.q.x);
    let nodes = u32(params.q.y);
    let hit = rt_trace(start, r, max_dist, false, nodes);
    if (!hit.found) {
        textureStore(trace_out, p, vec4<f32>(0.0));
        return;
    }
    let m = rt_material(hit);
    let hn = rt_normal(hit, r);
    let hp = start + r * hit.t;
    var ambient = vec3<f32>(0.0);
    var lit_by_grid = false;
    if (ddgi_grid.counts.w > 0.0) {
        let g = ddgi_irradiance(hp, hn);
        if (g.w > 0.0) {
            ambient = g.rgb * ddgi_grid.counts.w;
            lit_by_grid = true;
        }
    } else if (ddgi_grid.counts.w < 0.0) {
        // Per pixel: its cache's light where the reflection lands.
        let g = gi_cache_light(hp, hn, ddgi_grid.counts.xyz);
        if (g.w > 0.0) {
            ambient = g.rgb * -ddgi_grid.counts.w;
            lit_by_grid = true;
        }
    }
    if (!lit_by_grid) {
        if (m.glow.w >= 0.0) {
            // The light probes round what it met.
            let rg = unpack2x16float(bitcast<u32>(m.color.w));
            ambient = vec3<f32>(rg.x, rg.y, m.glow.w);
        } else {
            let top = f32(textureNumLevels(sky_map) - 1u);
            ambient = textureSampleLevel(sky_map, sky_sampler, hn, top).rgb * params.q.z;
        }
    }
    let radiance = m.glow.rgb + m.color.rgb * (rt_direct_sampled(hp, hn, lights, nodes, 2u) / 3.14159265 + ambient);
    // Fading out towards the farthest it reflects.
    let fade = 1.0 - smoothstep(max_dist * 0.8, max_dist, hit.t);
    textureStore(trace_out, p, vec4<f32>(radiance * fade, fade));
}

// This frame's rays and the frames' before, kept where the surface was (the camera's move
// undone) and held to what's round it this frame (no ghosts as things move); rough surfaces
// averaged with their neighbours too. Then into the picture as screen-space reflections are:
// the reflection replacing the environment's, by the surface's reflection weight.
@compute @workgroup_size(8, 8)
fn cs_resolve(@builtin(global_invocation_id) gid: vec3<u32>) {
    let size = vec2<i32>(params.size.xy);
    let p = vec2<i32>(gid.xy);
    if (p.x >= size.x || p.y >= size.y) {
        return;
    }
    let color = textureLoad(color_tex, p, 0);
    if (!reflects(p)) {
        textureStore(history_out, p, vec4<f32>(0.0));
        textureStore(out_tex, p, color);
        return;
    }
    let weight = textureLoad(weight_tex, p, 0);
    let roughness = weight.a;
    let d = textureLoad(depth_tex, p, 0);
    let surface_v = view_pos((vec2<f32>(p) + 0.5) * params.size.zw, d);
    let cur = textureLoad(trace_tex, p, 0);
    // Round it: the range this frame's rays give (to hold the frames' before to), and their
    // mean among those as deep (a rough surface's spread).
    var lo = cur;
    var hi = cur;
    var sum = vec4<f32>(0.0);
    var count = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let q = clamp(p + vec2<i32>(x, y), vec2<i32>(0), size - 1);
            if (!reflects(q)) {
                continue;
            }
            let c = textureLoad(trace_tex, q, 0);
            lo = min(lo, c);
            hi = max(hi, c);
            let qz = view_pos((vec2<f32>(q) + 0.5) * params.size.zw, textureLoad(depth_tex, q, 0)).z;
            let near = 1.0 - smoothstep(0.02, 0.1, abs(qz - surface_v.z) / max(abs(surface_v.z), 0.1));
            sum += c * near;
            count += near;
        }
    }
    let rough = smoothstep(0.05, 0.4, roughness);
    var now = mix(cur, sum / max(count, 1e-4), rough);
    // Where it was a frame ago.
    var res = now;
    if (params.r.z > 0.5) {
        let world = params.inv_view * vec4<f32>(surface_v, 1.0);
        let prev = params.prev_view_proj * world;
        // Behind the eye last frame: nothing of it on last frame's screen.
        let pw = max(prev.w, 1e-5);
        let prev_uv = vec2<f32>(prev.x / pw * 0.5 + 0.5, 0.5 - prev.y / pw * 0.5);
        if (prev.w > 1e-5 && all(prev_uv >= vec2<f32>(0.0)) && all(prev_uv <= vec2<f32>(1.0))) {
            let pp = clamp(vec2<i32>(prev_uv * params.size.xy), vec2<i32>(0), size - 1);
            let before = clamp(textureLoad(history_tex, pp, 0), lo, hi);
            let keep = mix(params.r.x, params.r.y, rough);
            res = mix(now, before, keep);
        }
    }
    textureStore(history_out, p, res);
    let env = textureLoad(env_tex, p, 0).rgb;
    let out = color.rgb + weight.rgb * (res.rgb - env * res.a) * params.p.y;
    textureStore(out_tex, p, vec4<f32>(max(out, vec3<f32>(0.0)), color.a));
}
