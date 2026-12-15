// Contact shadows: from each pixel, a short march towards each of up to four lights over the
// depth image; a surface in front of the ray (by less than its thickness) shadows the pixel
// from that light. Each light's result goes in a channel (r, g, b, a). They catch what the
// shadow maps are too coarse for: where objects touch the ground, small details, folds.
//
// A surface doesn't shadow itself: each pixel's normal is worked out from the depth around
// it; one facing away from a light isn't marched (its lighting darkens it already), the ray
// starts a little off the surface, and what's on the surface's own plane is no occluder. (Rays
// starting on the surface, and what was found read where the ray was rather than where its
// depth was taken, made a floor at a grazing angle shadow itself in bands and arcs.)

struct Params {
    proj: mat4x4<f32>,
    inv_proj: mat4x4<f32>,
    // Each light: towards it (directional) or where it is (point, spot), in view space; w the
    // ray's length (view units).
    lights: array<vec4<f32>, 4>,
    // Each light's kind: 0 none, 1 directional, 2 point or spot.
    kinds: vec4<f32>,
    // Each light's range (point, spot): pixels farther from it aren't marched.
    ranges: vec4<f32>,
    // Each light's strength.
    strengths: vec4<f32>,
    // Steps, -, -, the frame (for the jitter).
    opts: vec4<f32>,
    // Width, height, 1/width, 1/height.
    size: vec4<f32>,
    // Jitter on (temporal anti-aliasing smooths its noise), the channel of the sun whose
    // shadows are traced plus one (0: none).
    extra: vec4<f32>,
}

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var depth_tex: texture_depth_2d;
@group(0) @binding(2) var out_tex: texture_storage_2d<rgba16float, write>;
@group(0) @binding(3) var blue_tex: texture_2d<f32>;
// The traced sun's visibility (rtshadow.wgsl), in red.
@group(0) @binding(4) var sun_tex: texture_2d<f32>;

fn view_pos(uv: vec2<f32>, d: f32) -> vec3<f32> {
    let ndc = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
    let v = p.inv_proj * ndc;
    return v.xyz / v.w;
}

// The view-space point at pixel `q` (clamped to the image).
fn pos_at(q: vec2<i32>, size: vec2<u32>) -> vec3<f32> {
    let c = clamp(q, vec2<i32>(0), vec2<i32>(size) - vec2<i32>(1));
    let uv = (vec2<f32>(c) + 0.5) * p.size.zw;
    return view_pos(uv, textureLoad(depth_tex, c, 0));
}

// The surface's normal at pixel `px` (at `pos`), facing the camera, from its neighbours: on
// each axis the nearer one in depth (not across an object's edge).
fn normal_at(px: vec2<i32>, pos: vec3<f32>, size: vec2<u32>) -> vec3<f32> {
    let r = pos_at(px + vec2<i32>(1, 0), size) - pos;
    let l = pos - pos_at(px - vec2<i32>(1, 0), size);
    let d = pos_at(px + vec2<i32>(0, 1), size) - pos;
    let u = pos - pos_at(px - vec2<i32>(0, 1), size);
    let dx = select(l, r, abs(r.z) < abs(l.z));
    let dy = select(u, d, abs(d.z) < abs(u.z));
    var n = normalize(cross(dx, dy));
    if (dot(n, -pos) < 0.0) {
        n = -n;
    }
    return n;
}

// How lit `pos` (its normal `n`) is from light `k`: 1 unless something near is in the way.
fn march(k: u32, pos: vec3<f32>, n: vec3<f32>, jitter: f32, size: vec2<u32>) -> f32 {
    let kind = p.kinds[k];
    if (kind < 0.5) {
        return 1.0;
    }
    let l = p.lights[k];
    var dir = l.xyz;
    var reach = l.w;
    if (kind > 1.5) {
        let to = l.xyz - pos;
        let dist = max(length(to), 1e-4);
        if (dist > p.ranges[k]) {
            return 1.0;
        }
        dir = to / dist;
        // Not past the light itself.
        reach = min(reach, dist * 0.9);
    }
    dir = normalize(dir);
    // Facing away from the light: its own lighting has it dark.
    if (dot(n, dir) <= 0.0) {
        return 1.0;
    }
    let steps = max(i32(p.opts.x), 1);
    let step = reach / f32(steps);
    // Thicker far away, where depth is coarser.
    let thick = max(l.w * 0.25, 0.02) * max(1.0, -pos.z * 0.05);
    // Off the surface by a little more the further it is, and nothing on its own plane counts
    // (within as much).
    let lift = 0.002 + 0.002 * -pos.z;
    let origin = pos + n * lift;
    var lit = 1.0;
    for (var i = 0; i < steps; i++) {
        let q = origin + dir * step * (f32(i) + 0.5 + 0.5 * jitter);
        let clip = p.proj * vec4<f32>(q, 1.0);
        if (clip.w <= 0.0) {
            break;
        }
        let ndc = clip.xyz / clip.w;
        let suv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
        if (suv.x < 0.0 || suv.y < 0.0 || suv.x > 1.0 || suv.y > 1.0) {
            break;
        }
        let sp = min(vec2<i32>(suv * p.size.xy), vec2<i32>(size) - vec2<i32>(1));
        let sd = textureLoad(depth_tex, sp, 0);
        // Where the depth was taken: its pixel's centre (with the ray's own place on screen
        // and that depth, a floor at a grazing angle seemed to stand in front of the ray: its
        // depth changes a lot across one pixel).
        let scene = view_pos((vec2<f32>(sp) + 0.5) * p.size.zw, sd);
        let scene_z = scene.z;
        // The scene in front of the ray's point, but not by more than a surface is thick, and
        // not the surface the ray left (its plane, extended).
        let diff = scene_z - q.z;
        // (The normal, from the depth, is a little off: the plane's allowance grows with the
        // distance from the pixel.)
        let off_plane = dot(scene - pos, n) > lift * 2.0 + distance(scene, pos) * 0.08;
        if (diff > thick * 0.02 && diff < thick && off_plane) {
            // Softer towards the ray's end, and near the screen's edges.
            let along = f32(i + 1) / f32(steps);
            let edge = min(min(suv.x, 1.0 - suv.x), min(suv.y, 1.0 - suv.y));
            let fade = (1.0 - along * along) * smoothstep(0.0, 0.05, edge);
            lit = 1.0 - fade;
            break;
        }
    }
    return mix(1.0, lit, p.strengths[k]);
}

@compute @workgroup_size(8, 8)
fn cs_contact(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = vec2<u32>(p.size.xy);
    if (id.x >= size.x || id.y >= size.y) {
        return;
    }
    let px = vec2<i32>(id.xy);
    let d = textureLoad(depth_tex, px, 0);
    var lit = vec4<f32>(1.0);
    if (d < 1.0) {
        let uv = (vec2<f32>(id.xy) + 0.5) * p.size.zw;
        let pos = view_pos(uv, d);
        let n = normal_at(px, pos, size);
        // Blue noise: the steps' start differs pixel to pixel (and frame to frame with TAA),
        // so steps don't show as bands.
        var jitter = 0.5;
        if (p.extra.x > 0.5) {
            jitter = blue_noise(blue_tex, id.xy, u32(p.opts.w), 0u).x;
        }
        lit = vec4<f32>(
            march(0u, pos, n, jitter, size),
            march(1u, pos, n, jitter, size),
            march(2u, pos, n, jitter, size),
            march(3u, pos, n, jitter, size),
        );
        let traced = i32(p.extra.y) - 1;
        if (traced >= 0) {
            lit[traced] *= mix(1.0, textureLoad(sun_tex, px, 0).r, p.strengths[traced]);
        }
    }
    textureStore(out_tex, px, lit);
}
