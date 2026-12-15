
// Ray-traced shadows of the sun (see rtshadow.rs): from every pixel a ray towards the sun,
// within its disc as seen from the ground (blue noise picks where), through the scene's
// objects on the GPU's ray-tracing hardware. Frames add up where the view moves little, and
// a blur as wide as each pixel's penumbra smooths what's left of the noise.

struct ShadowParams {
    inv_proj: mat4x4<f32>,
    inv_view: mat4x4<f32>,
    // xy: size, zw: 1 / size.
    size: vec4<f32>,
    // xyz: towards the sun (world), w: the tangent of its disc's angular radius (0: hard).
    sun: vec4<f32>,
    // x: the scene's objects, y: the blue noise's frame, z: the frames before are kept (1)
    // or not (0: a cut, a new size), w: orthographic (1).
    p: vec4<f32>,
    // x: pixels a unit spans at unit distance (orthographic: at any), y: the widest blur's
    // step (pixels), z: the most frames added up.
    q: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: ShadowParams;
@group(0) @binding(1) var depth_tex: texture_depth_2d;
// View-space normals.
@group(0) @binding(2) var normal_tex: texture_2d<f32>;
// Where each pixel was last frame: the change in its screen position (uv).
@group(0) @binding(3) var velocity_tex: texture_2d<f32>;
@group(0) @binding(4) var blue_tex: texture_2d<f32>;
// This frame's rays: x lit (0 or 1), y how far the ray went before it met something (a large
// number: nothing).
@group(0) @binding(5) var raw_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(6) var raw_tex: texture_2d<f32>;
// The frames added up: x lit, y the view's depth there, z how many frames, w the penumbra's
// width (pixels).
@group(0) @binding(7) var history_tex: texture_2d<f32>;
@group(0) @binding(8) var history_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(9) var accumulated_tex: texture_2d<f32>;
@group(0) @binding(10) var shadow_out: texture_storage_2d<rgba16float, write>;
// rt.wgsl's lights (no entry point here reads them: its shared code names them).
@group(0) @binding(11) var<storage, read> rt_lights: array<GpuLight>;

const NOTHING: f32 = 60000.0;

fn view_pos(uv: vec2<f32>, d: f32) -> vec3<f32> {
    let ndc = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
    let v = params.inv_proj * ndc;
    return v.xyz / v.w;
}

@compute @workgroup_size(8, 8, 1)
fn cs_trace(@builtin(global_invocation_id) gid: vec3<u32>) {
    let size = vec2<i32>(params.size.xy);
    let p = vec2<i32>(gid.xy);
    if (p.x >= size.x || p.y >= size.y) {
        return;
    }
    let d = textureLoad(depth_tex, p, 0);
    if (d >= 1.0) {
        textureStore(raw_out, p, vec4<f32>(1.0, NOTHING, 0.0, 0.0));
        return;
    }
    let uv = (vec2<f32>(p) + 0.5) * params.size.zw;
    let v = view_pos(uv, d);
    let world = (params.inv_view * vec4<f32>(v, 1.0)).xyz;
    let n = normalize((params.inv_view * vec4<f32>(normalize(textureLoad(normal_tex, p, 0).xyz), 0.0)).xyz);
    // A direction within the sun's disc: a point of the disc picked by blue noise, so that
    // neighbouring pixels' rays cover it evenly.
    let sun = normalize(params.sun.xyz);
    let up = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(sun.y) > 0.9);
    let t = normalize(cross(up, sun));
    let b = cross(sun, t);
    let random = blue_noise(blue_tex, gid.xy, u32(params.p.y), 0u);
    let r = sqrt(random.x) * params.sun.w;
    let a = 6.2831853 * random.y;
    let dir = normalize(sun + t * (r * cos(a)) + b * (r * sin(a)));
    // Off the surface by a little more the further it is (as depth gets coarser), and towards
    // the light: a surface doesn't shadow itself.
    let start = world + n * (0.01 + 0.002 * abs(v.z)) + dir * 0.005;
    let hit = rt_trace(start, dir, 1e5, false, u32(params.p.x));
    var lit = 1.0;
    var far = NOTHING;
    if (hit.found) {
        lit = 0.0;
        far = hit.t;
    }
    textureStore(raw_out, p, vec4<f32>(lit, far, 0.0, 0.0));
}

// The view's depth (positive) at a pixel.
fn eye_depth(p: vec2<i32>) -> f32 {
    let uv = (vec2<f32>(p) + 0.5) * params.size.zw;
    return -view_pos(uv, textureLoad(depth_tex, p, 0)).z;
}

@compute @workgroup_size(8, 8, 1)
fn cs_temporal(@builtin(global_invocation_id) gid: vec3<u32>) {
    let size = vec2<i32>(params.size.xy);
    let p = vec2<i32>(gid.xy);
    if (p.x >= size.x || p.y >= size.y) {
        return;
    }
    let d = textureLoad(depth_tex, p, 0);
    if (d >= 1.0) {
        textureStore(history_out, p, vec4<f32>(1.0, 0.0, 0.0, 0.0));
        return;
    }
    let depth = eye_depth(p);
    // The neighbourhood's rays: how lit on average and how much that varies, and how far the
    // rays that met something went (for the penumbra's width).
    var sum = 0.0;
    var sum2 = 0.0;
    var blockers = 0.0;
    var blocked = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let q = clamp(p + vec2<i32>(x, y), vec2<i32>(0), size - 1);
            let s = textureLoad(raw_tex, q, 0);
            sum += s.x;
            sum2 += s.x * s.x;
            if (s.y < NOTHING) {
                blockers += s.y;
                blocked += 1.0;
            }
        }
    }
    let mean = sum / 9.0;
    let spread = sqrt(max(sum2 / 9.0 - mean * mean, 0.0));
    let now = textureLoad(raw_tex, p, 0).x;
    // The penumbra: as wide as the sun's disc seen from the blockers' distance, in pixels.
    var penumbra = 0.0;
    if (blocked > 0.0) {
        let width = 2.0 * (blockers / blocked) * params.sun.w;
        penumbra = width * params.q.x / select(max(depth, 1e-3), 1.0, params.p.w > 0.5);
    }
    // Where this pixel was last frame, its frames kept if they were of this surface (about
    // as deep) and within what its neighbourhood allows now.
    let uv = (vec2<f32>(p) + 0.5) * params.size.zw;
    let before = uv - textureLoad(velocity_tex, p, 0).xy;
    var lit = now;
    var frames = 1.0;
    if (params.p.z > 0.5 && all(before >= vec2<f32>(0.0)) && all(before < vec2<f32>(1.0))) {
        let q = clamp(vec2<i32>(before * params.size.xy), vec2<i32>(0), size - 1);
        let h = textureLoad(history_tex, q, 0);
        if (h.z > 0.0 && abs(h.y - depth) < 0.1 * depth + 0.05) {
            let kept = clamp(h.x, mean - spread - 0.05, mean + spread + 0.05);
            frames = min(h.z + 1.0, params.q.z);
            lit = mix(kept, now, 1.0 / frames);
        }
    }
    textureStore(history_out, p, vec4<f32>(lit, depth, frames, penumbra));
}

@compute @workgroup_size(8, 8, 1)
fn cs_filter(@builtin(global_invocation_id) gid: vec3<u32>) {
    let size = vec2<i32>(params.size.xy);
    let p = vec2<i32>(gid.xy);
    if (p.x >= size.x || p.y >= size.y) {
        return;
    }
    let c = textureLoad(accumulated_tex, p, 0);
    // Hard shadows, and pixels wholly lit or in the umbra with nothing round them varying,
    // are as they are.
    let step = min(c.w * 0.5, params.q.y);
    if (step < 1.0 || c.y <= 0.0) {
        textureStore(shadow_out, p, vec4<f32>(c.x, 1.0, 1.0, 1.0));
        return;
    }
    let n = normalize(textureLoad(normal_tex, p, 0).xyz);
    var sum = c.x;
    var weight = 1.0;
    for (var y = -2; y <= 2; y++) {
        for (var x = -2; x <= 2; x++) {
            if (x == 0 && y == 0) {
                continue;
            }
            let q = p + vec2<i32>(vec2<f32>(f32(x), f32(y)) * step);
            if (any(q < vec2<i32>(0)) || any(q >= size)) {
                continue;
            }
            let s = textureLoad(accumulated_tex, q, 0);
            if (s.y <= 0.0) {
                continue;
            }
            // Of the same surface: about as deep, facing about the same way.
            let wd = exp(-abs(s.y - c.y) / (0.02 * c.y + 0.01));
            let wn = pow(max(dot(n, normalize(textureLoad(normal_tex, q, 0).xyz)), 0.0), 16.0);
            let wg = exp(-f32(x * x + y * y) / 4.5);
            let w = wd * wn * wg;
            sum += s.x * w;
            weight += w;
        }
    }
    textureStore(shadow_out, p, vec4<f32>(sum / weight, 1.0, 1.0, 1.0));
}
