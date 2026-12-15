// DittoSR's frame generation: the image between two frames, from both and the motion the
// renderer wrote for the newer one. Four compute passes:
//
//   field   (internal size) this frame's motion field: xy the motion in uv (this frame's
//           position - the previous frame's), z the distance (linear depth); and, of each 3x3,
//           the farthest's motion (the background's: what an uncovered pixel moves with), the
//           nearest distance and the farthest.
//   splat   (internal size) each texel moved back to where it is at t, the nearest of those
//           landing on a texel kept (an atomic max of its nearness).
//   motion  (internal size) the motion and distance of each landing place's winner.
//   warp    (output size) the in-between image at t (0 the previous frame, 1 this one).
//
// The warp, for each pixel q: the point of this frame at q at t is the splat's winner there;
// where nothing landed (a hole the motion stretched open), a few fixed-point steps of
// q + (1 - t) v(p) = p from two starts (the farthest motion round q, q's own), each checked
// against its own motion. Found: this frame's image there, blended by t with the previous
// frame's where the point was (p - v), unless the previous field shows something nearer there
// (it was covered: this frame's alone); and where one sample's filter reaches something nearer
// and the other's doesn't, the clean one alone (no outline dragged along). Not found
// (uncovered between t and now): the previous image along the farthest motion the splat put
// round q (what's behind). Both images sampled Catmull-Rom (bilinear softens a moved image), in
// their sRGB encoding.

struct Consts {
    // The output's size and its reciprocal.
    size: vec2<f32>,
    size_rcp: vec2<f32>,
    // The field's (internal) size and its reciprocal.
    field: vec2<f32>,
    field_rcp: vec2<f32>,
    near: f32,
    far: f32,
    // 1: an orthographic camera (depth linear in distance).
    ortho: f32,
    t: f32,
    // 1: the previous frame's field is there (the warp's covered test).
    has_prev: f32,
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
};

@group(0) @binding(0) var<uniform> u: Consts;
@group(0) @binding(1) var lin: sampler;
@group(0) @binding(2) var depth_tex: texture_depth_2d;
@group(0) @binding(3) var velocity_tex: texture_2d<f32>;
@group(0) @binding(4) var out_field: texture_storage_2d<rgba16float, write>;
@group(0) @binding(5) var field_tex: texture_2d<f32>;
@group(0) @binding(6) var out_around: texture_storage_2d<rgba16float, write>;
// Of each 3x3: xy the farthest's motion, z the nearest distance, w the farthest.
@group(0) @binding(7) var around_tex: texture_2d<f32>;
@group(0) @binding(8) var prev_field_tex: texture_2d<f32>;
@group(0) @binding(9) var prev_tex: texture_2d<f32>;
@group(0) @binding(10) var cur_tex: texture_2d<f32>;
@group(0) @binding(11) var out_color: texture_storage_2d<rgba8unorm, write>;
// The splat: for each field texel at t, the nearest of what lands there (a key that's larger
// the nearer, 0 for nothing), and that one's motion and distance.
@group(0) @binding(12) var<storage, read_write> splat: array<atomic<u32>>;
@group(0) @binding(13) var out_mid: texture_storage_2d<rgba16float, write>;
@group(0) @binding(14) var<storage, read> splat_r: array<u32>;
@group(0) @binding(15) var mid_tex: texture_2d<f32>;
@group(0) @binding(16) var prev_around_tex: texture_2d<f32>;

// The distance from the depth buffer's value (0 near, 1 far).
fn linear_depth(d: f32) -> f32 {
    if (u.ortho > 0.5) {
        return u.near + d * (u.far - u.near);
    }
    return u.near * u.far / max(u.far - d * (u.far - u.near), 1e-7);
}

@compute @workgroup_size(8, 8)
fn cs_field(@builtin(global_invocation_id) id: vec3<u32>) {
    if (any(vec2<f32>(id.xy) >= u.field)) {
        return;
    }
    let p = vec2<i32>(id.xy);
    let fs = vec2<i32>(u.field) - 1;
    // (Depth is monotonic in distance: the extremes found on it, converted once.)
    var far_at = p;
    var dn = 2.0;
    var df = -1.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let n = clamp(p + vec2<i32>(x, y), vec2<i32>(0), fs);
            let d = textureLoad(depth_tex, n, 0);
            dn = min(dn, d);
            if (d > df) {
                df = d;
                far_at = n;
            }
        }
    }
    let ln = max(linear_depth(dn), 1e-4);
    let lf = max(linear_depth(df), 1e-4);
    let bg = textureLoad(velocity_tex, far_at, 0).xy;
    let v = textureLoad(velocity_tex, p, 0).xy;
    let l = max(linear_depth(textureLoad(depth_tex, p, 0)), 1e-4);
    textureStore(out_field, p, vec4<f32>(v, l, 1.0));
    textureStore(out_around, p, vec4<f32>(bg, ln, lf));
}

// Where field texel p lands at t, as a texel index (or -1 off the field), and its key.
fn landing(p: vec2<i32>) -> vec2<i32> {
    let f = textureLoad(field_tex, p, 0);
    let q = (vec2<f32>(p) + 0.5) * u.field_rcp - (1.0 - u.t) * f.xy;
    let qi = vec2<i32>(floor(q * u.field));
    if (any(qi < vec2<i32>(0)) || any(qi >= vec2<i32>(u.field))) {
        return vec2<i32>(-1, 0);
    }
    return vec2<i32>(qi.y * i32(u.field.x) + qi.x, i32(0xffffffffu - bitcast<u32>(f.z)));
}

// Each texel of this frame moved back to where it is at t: the nearest of those landing on
// a texel kept (every texel lands somewhere: thin things and edges aren't lost however far
// they move from what was around them).
@compute @workgroup_size(8, 8)
fn cs_splat(@builtin(global_invocation_id) id: vec3<u32>) {
    if (any(vec2<f32>(id.xy) >= u.field)) {
        return;
    }
    let l = landing(vec2<i32>(id.xy));
    if (l.x >= 0) {
        atomicMax(&splat[l.x], u32(l.y));
    }
}

// The motion of the texel that won each landing place.
@compute @workgroup_size(8, 8)
fn cs_splat_motion(@builtin(global_invocation_id) id: vec3<u32>) {
    if (any(vec2<f32>(id.xy) >= u.field)) {
        return;
    }
    let p = vec2<i32>(id.xy);
    let l = landing(p);
    if (l.x >= 0 && atomicLoad(&splat[l.x]) == u32(l.y)) {
        let w = i32(u.field.x);
        textureStore(out_mid, vec2<i32>(l.x % w, l.x / w), textureLoad(field_tex, p, 0));
    }
}

fn inside(uv: vec2<f32>) -> bool {
    return all(uv >= vec2<f32>(0.0)) && all(uv < vec2<f32>(1.0));
}

// The field texel under uv.
fn at(t: texture_2d<f32>, uv: vec2<f32>) -> vec4<f32> {
    let fs = vec2<i32>(u.field);
    return textureLoad(t, clamp(vec2<i32>(uv * u.field), vec2<i32>(0), fs - 1), 0);
}

// Catmull-Rom in 5 bilinear taps (the corners left out).
fn cr(t: texture_2d<f32>, uv: vec2<f32>) -> vec3<f32> {
    let sz = u.size;
    let p = uv * sz;
    let c1 = floor(p - 0.5) + 0.5;
    let f = p - c1;
    let w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    let w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    let w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    let w3 = f * f * (-0.5 + 0.5 * f);
    let w12 = w1 + w2;
    let t0 = (c1 - 1.0) / sz;
    let t3 = (c1 + 2.0) / sz;
    let t12 = (c1 + w2 / w12) / sz;
    let r = textureSampleLevel(t, lin, vec2<f32>(t12.x, t0.y), 0.0).rgb * (w12.x * w0.y)
        + textureSampleLevel(t, lin, vec2<f32>(t0.x, t12.y), 0.0).rgb * (w0.x * w12.y)
        + textureSampleLevel(t, lin, t12, 0.0).rgb * (w12.x * w12.y)
        + textureSampleLevel(t, lin, vec2<f32>(t3.x, t12.y), 0.0).rgb * (w3.x * w12.y)
        + textureSampleLevel(t, lin, vec2<f32>(t12.x, t3.y), 0.0).rgb * (w12.x * w3.y);
    let ws = w12.x * w0.y + w0.x * w12.y + w12.x * w12.y + w3.x * w12.y + w12.x * w3.y;
    return clamp(r / ws, vec3<f32>(0.0), vec3<f32>(1.0));
}

// An image's alpha at uv, bilinear (for HDR output, how much brighter each pixel shows: see
// composite.wgsl's `hdr_gain`; 1 otherwise).
fn alpha_at(t: texture_2d<f32>, uv: vec2<f32>) -> f32 {
    return textureSampleLevel(t, lin, uv, 0.0).a;
}

@compute @workgroup_size(8, 8)
fn cs_warp(@builtin(global_invocation_id) id: vec3<u32>) {
    if (any(vec2<f32>(id.xy) >= u.size)) {
        return;
    }
    let q = (vec2<f32>(id.xy) + 0.5) * u.size_rcp;
    let s = 1.0 - u.t;
    var p = q;
    var f = vec4<f32>(0.0);
    var found = false;
    let d0 = at(around_tex, q);
    // What the splat put here: the nearest point of this frame at q at t.
    let w = i32(u.field.x);
    let qi = clamp(vec2<i32>(q * u.field), vec2<i32>(0), vec2<i32>(u.field) - 1);
    if (splat_r[qi.y * w + qi.x] != 0u) {
        f = textureLoad(mid_tex, qi, 0);
        p = q + s * f.xy;
        found = inside(p);
    }
    // A hole: searched for from the farthest motion round q, then q's own.
    for (var k = 0; k < 2 && !found; k++) {
        var c = q + s * select(at(field_tex, q).xy, d0.xy, k == 0);
        for (var i = 0; i < 2; i++) {
            c = q + s * select(at(field_tex, c).xy, at(around_tex, c).xy, k == 0);
        }
        let g = at(field_tex, c);
        let e = (q + s * g.xy - c) * u.field;
        if (dot(e, e) < 2.25 && inside(c)) {
            found = true;
            p = c;
            f = g;
        }
    }
    var col: vec3<f32>;
    var alpha: f32;
    if (found) {
        let r = p - f.xy;
        var ok0 = inside(r);
        if (ok0 && u.has_prev > 0.5 && at(prev_field_tex, r).z < f.z * 0.94) {
            ok0 = false;
        }
        let n1 = cr(cur_tex, p);
        col = n1;
        alpha = alpha_at(cur_tex, p);
        if (ok0) {
            // A sample next to something nearer takes some of it in (the filter's reach): the
            // frame where it's clear alone, when only one is.
            var w1 = u.t;
            let near1 = at(around_tex, p).z < f.z * 0.94;
            let near0 = u.has_prev > 0.5 && at(prev_around_tex, r).z < f.z * 0.94;
            if (near1 && !near0) {
                w1 = 0.0;
            } else if (near0 && !near1) {
                w1 = 1.0;
            }
            col = mix(cr(prev_tex, r), n1, w1);
            alpha = mix(alpha_at(prev_tex, r), alpha, w1);
        }
    } else {
        // Uncovered between t and now: the farthest motion the splat put round it, on rings 1,
        // 2 and 4 texels out (what's behind, seen in the frame before), else the farthest of
        // this frame's round it.
        var vb = at(around_tex, q + s * d0.xy).xy;
        var zb = -1.0;
        let fmax = vec2<i32>(u.field) - 1;
        for (var rad = 1; rad <= 4; rad *= 2) {
            for (var y = -1; y <= 1; y++) {
                for (var x = -1; x <= 1; x++) {
                    let n = clamp(qi + vec2<i32>(x, y) * rad, vec2<i32>(0), fmax);
                    if ((x != 0 || y != 0) && splat_r[n.y * w + n.x] != 0u) {
                        let m = textureLoad(mid_tex, n, 0);
                        if (m.z > zb) {
                            zb = m.z;
                            vb = m.xy;
                        }
                    }
                }
            }
        }
        let r = q - u.t * vb;
        if (inside(r)) {
            col = cr(prev_tex, r);
            alpha = alpha_at(prev_tex, r);
        } else {
            col = cr(cur_tex, q + s * vb);
            alpha = alpha_at(cur_tex, q + s * vb);
        }
    }
    textureStore(out_color, vec2<i32>(id.xy), vec4<f32>(col, alpha));
}
