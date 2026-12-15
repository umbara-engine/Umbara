// Screen-space reflections: each shiny pixel marches its reflected ray through the depth
// buffer; where it hits something on screen, that colour replaces what the environment
// (sky or probe) gave, by the surface's reflection weight. Rough surfaces, rays leaving the
// screen and far hits fade back to the environment. A ray starts a little off its surface,
// and a hit must be another surface facing it (not the one it left, nor a back face): on
// curved shiny surfaces those made a speckle of false hits.
//
// The ray is marched in even steps across the screen (its depth interpolated as perspective
// does), and a step hits where the stretch of ray it covers passes behind the depth buffer
// (within the thickness). Steps even in the view's meters instead grew to meters each far
// off, and neighbouring pixels' rays hit and missed by turns: a shiny floor's reflections
// came out in stripes.

struct SsrParams {
    proj: mat4x4<f32>,
    inv_proj: mat4x4<f32>,
    // xy: size, zw: 1 / size.
    size: vec4<f32>,
    // x: max distance, y: thickness, z: intensity, w: steps.
    p: vec4<f32>,
    // x: the blue noise's frame, y: orthographic, z: temporal anti-aliasing (it blends a jitter away).
    q: vec4<f32>,
    // x: the roughest surface reflecting, y: blur taps, z: the widest blur (pixels).
    r: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: SsrParams;
@group(0) @binding(1) var depth_tex: texture_depth_2d;
@group(0) @binding(2) var normal_tex: texture_2d<f32>;
@group(0) @binding(3) var color_tex: texture_2d<f32>;
@group(0) @binding(4) var weight_tex: texture_2d<f32>;
@group(0) @binding(5) var env_tex: texture_2d<f32>;
@group(0) @binding(6) var out_tex: texture_storage_2d<rgba16float, write>;
@group(0) @binding(7) var blue_tex: texture_2d<f32>;

fn view_pos(uv: vec2<f32>, d: f32) -> vec3<f32> {
    let ndc = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
    let v = params.inv_proj * ndc;
    return v.xyz / v.w;
}

fn depth_at(uv: vec2<f32>) -> f32 {
    let size = vec2<i32>(params.size.xy);
    let p = clamp(vec2<i32>(uv * params.size.xy), vec2<i32>(0), size - 1);
    return textureLoad(depth_tex, p, 0);
}

// Where clip-space `h` lands on screen, in pixels.
fn to_pixels(h: vec4<f32>) -> vec2<f32> {
    let n = h.xy / h.w;
    return vec2<f32>(n.x * 0.5 + 0.5, 0.5 - n.y * 0.5) * params.size.xy;
}

// The view-space depth of the scene at a pixel.
fn scene_z_at(px: vec2<f32>) -> f32 {
    let size = vec2<i32>(params.size.xy);
    let p = clamp(vec2<i32>(floor(px)), vec2<i32>(0), size - 1);
    return view_pos((vec2<f32>(p) + 0.5) * params.size.zw, textureLoad(depth_tex, p, 0)).z;
}

// How far a stretch of the screen line `s0` to `s1` (pixels) may go before it leaves the
// screen: 1 if it stays on it.
fn on_screen(s0: vec2<f32>, s1: vec2<f32>) -> f32 {
    let d = s1 - s0;
    let hi = params.size.xy - 0.5;
    var a = 1.0;
    if (s1.x > hi.x) { a = min(a, (hi.x - s0.x) / d.x); }
    if (s1.x < 0.5) { a = min(a, (0.5 - s0.x) / d.x); }
    if (s1.y > hi.y) { a = min(a, (hi.y - s0.y) / d.y); }
    if (s1.y < 0.5) { a = min(a, (0.5 - s0.y) / d.y); }
    return clamp(a, 0.0, 1.0);
}

@compute @workgroup_size(8, 8, 1)
fn cs_ssr(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = vec2<i32>(params.size.xy);
    let p = vec2<i32>(id.xy);
    if (p.x >= size.x || p.y >= size.y) {
        return;
    }
    let color = textureLoad(color_tex, p, 0);
    let weight = textureLoad(weight_tex, p, 0);
    let d = textureLoad(depth_tex, p, 0);
    let roughness = weight.a;
    let max_rough = params.r.x;
    if (d >= 1.0 || roughness > max_rough || dot(weight.rgb, vec3<f32>(1.0)) < 1e-4) {
        textureStore(out_tex, p, color);
        return;
    }
    let uv = (vec2<f32>(p) + 0.5) * params.size.zw;
    let surface = view_pos(uv, d);
    let n = normalize(textureLoad(normal_tex, p, 0).xyz);
    // Off the surface by a little more the further it is (depth gets coarser).
    let origin = surface + n * (0.01 + 0.002 * abs(surface.z));
    var v = normalize(surface);
    if (params.q.y > 0.5) {
        v = vec3<f32>(0.0, 0.0, -1.0);
    }
    let r = normalize(reflect(v, n));
    // Rays towards the camera find little on screen.
    if (r.z > 0.3 && params.q.y < 0.5) {
        textureStore(out_tex, p, color);
        return;
    }
    let steps = u32(params.p.w);
    let max_dist = params.p.x;
    // Steps jittered per pixel only where frames are blended: alone, the jitter is a dither.
    var noise = 0.5;
    let random = blue_noise(blue_tex, vec2<u32>(p), u32(params.q.x), 0u);
    if (params.q.z > 0.5) {
        noise = random.x;
    }
    // The ray's far end: as far as it reflects, short of the near plane (a ray coming back
    // towards the camera), then cut where it leaves the screen.
    var len = max_dist;
    let near_z = view_pos(vec2<f32>(0.5), 0.0).z;
    if (r.z > 1e-4) {
        len = min(len, (near_z - 0.01 - origin.z) / r.z);
    }
    let h0 = params.proj * vec4<f32>(origin, 1.0);
    let h1 = params.proj * vec4<f32>(origin + r * len, 1.0);
    // What's interpolated evenly across the screen: the position over w, and 1 / w.
    let k0 = 1.0 / h0.w;
    let q0 = origin * k0;
    let s0 = to_pixels(h0);
    var k1 = 1.0 / h1.w;
    var q1 = (origin + r * len) * k1;
    var s1 = to_pixels(h1);
    let cut = on_screen(s0, s1);
    s1 = mix(s0, s1, cut);
    q1 = mix(q0, q1, cut);
    k1 = mix(k0, k1, cut);
    // A step a pixel at the least.
    let count = max(min(steps, u32(ceil(distance(s0, s1)))), 1u);
    var hit = false;
    var hit_uv = vec2<f32>(0.0);
    var hit_t = 0.0;
    var a_last = 0.0;
    var z_last = origin.z;
    for (var i = 1u; i <= count; i++) {
        let a = min((f32(i) - 0.5 + noise) / f32(count), 1.0);
        let z = mix(q0.z, q1.z, a) / mix(k0, k1, a);
        let sp = mix(s0, s1, a);
        let scene_z = scene_z_at(sp);
        // The stretch of ray this step covers, nearest and farthest: a hit where some of it is
        // behind what's there and some within the thickness of it.
        let thick = params.p.y * (1.0 + 0.05 * max(-scene_z, 0.0));
        let ray_near = max(z_last, z);
        let ray_far = min(z_last, z);
        if (ray_far < scene_z && ray_near > scene_z - thick) {
            // Where it went behind, between the last step and this one.
            var lo = a_last;
            var hi = a;
            for (var k = 0; k < 6; k++) {
                let m = (lo + hi) * 0.5;
                let zm = mix(q0.z, q1.z, m) / mix(k0, k1, m);
                if (zm < scene_z_at(mix(s0, s1, m))) {
                    hi = m;
                } else {
                    lo = m;
                }
            }
            let at_px = mix(s0, s1, hi);
            let hp = clamp(vec2<i32>(floor(at_px)), vec2<i32>(0), size - 1);
            let facing = dot(normalize(textureLoad(normal_tex, hp, 0).xyz), r);
            let moved = vec2<f32>(hp - p);
            if (facing < -0.05 && dot(moved, moved) > 4.0) {
                hit_t = distance(mix(q0, q1, hi) / mix(k0, k1, hi), origin);
                hit_uv = at_px * params.size.zw;
                hit = true;
                break;
            }
        }
        a_last = a;
        z_last = z;
    }
    if (!hit) {
        textureStore(out_tex, p, color);
        return;
    }
    let edge = min(min(hit_uv.x, 1.0 - hit_uv.x), min(hit_uv.y, 1.0 - hit_uv.y));
    var confidence = smoothstep(0.0, 0.08, edge);
    confidence = confidence * (1.0 - smoothstep(max_rough * 0.6, max_rough, roughness));
    confidence = confidence * (1.0 - smoothstep(max_dist * 0.6, max_dist, hit_t));
    confidence = confidence * params.p.z;
    let hp = clamp(vec2<i32>(hit_uv * params.size.xy), vec2<i32>(0), size - 1);
    var reflected = textureLoad(color_tex, hp, 0).rgb;
    // Rough surfaces blur what they reflect: a disc of taps around the hit, wider the
    // rougher the surface and the farther the hit is beyond it (a glossy cone's spread).
    let spread = clamp(2.0 * hit_t / max(-surface.z, 0.5), 0.25, 1.0);
    let radius = params.r.z * clamp(roughness / max_rough, 0.0, 1.0) * spread;
    if (radius > 1.0) {
        let taps = i32(params.r.y);
        let turn = select(noise, random.y, params.q.z > 0.5) * 6.2831853;
        let hit_z = view_pos(hit_uv, depth_at(hit_uv)).z;
        var sum = reflected;
        var count = 1.0;
        for (var k = 1; k <= taps; k++) {
            let rr = sqrt(f32(k) / f32(taps)) * radius;
            let a = f32(k) * 2.39996 + turn;
            let tp = clamp(vec2<i32>(hit_uv * params.size.xy + vec2<f32>(cos(a), sin(a)) * rr), vec2<i32>(0), size - 1);
            // Not what's in front of the hit (it doesn't show in the reflection): what's
            // behind its edges does, blurred with it.
            let tz = view_pos((vec2<f32>(tp) + 0.5) * params.size.zw, textureLoad(depth_tex, tp, 0)).z;
            let w = 1.0 - smoothstep(0.5, 2.0, (tz - hit_z) / max(abs(hit_z) * 0.05, 0.1));
            sum += textureLoad(color_tex, tp, 0).rgb * w;
            count += w;
        }
        reflected = sum / count;
    }
    let env = textureLoad(env_tex, p, 0).rgb;
    let out = color.rgb + weight.rgb * (reflected - env) * clamp(confidence, 0.0, 1.0);
    textureStore(out_tex, p, vec4<f32>(max(out, vec3<f32>(0.0)), color.a));
}
