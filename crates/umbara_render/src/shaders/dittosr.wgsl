// DittoSR 0.7.1: a temporal upscaler. Each frame is rendered at the internal resolution with a
// sub-pixel jitter; four compute passes rebuild an image at the output resolution from it and
// from the frames before.
//
//   convert  (internal size) the motion of the nearest of each 3x3, and its nearness; one row of
//            groups more measures how much of the image changed and the encoding's exposure.
//   motion   (internal size) where the history cannot be trusted: motion unlike its
//            neighbours', disocclusion, and a reactive mask for what changes without motion.
//   upscale  (output size) the new frame's samples around each output pixel, weighted by their
//            distance, blended with the reprojected history clipped to the samples' range.
//   sharpen  (output size) contrast-adaptive sharpening of the history into the output, unless
//            the upscale already wrote it (its fused sharpening, up to 2.55x).
//
// Colour is worked on in an encoded, roughly perceptual domain: Reinhard by the brightest
// channel (reversible), then a square root; YCoCg for the clip box.
//
// Derived from Snapdragon Game Super Resolution 2 (BSD 3-Clause, see ATTRIBUTION.md).

struct Consts {
    rs: vec2<f32>,
    os: vec2<f32>,
    rs_rcp: vec2<f32>,
    os_rcp: vec2<f32>,
    // The sample at pixel p + 0.5 stands for the scene at p + 0.5 - jit (internal pixels).
    jit: vec2<f32>,
    ratio: f32,
    width: f32,
    alpha_rest: f32,
    conf: f32,
    reset: f32,
    gamma_rest: f32,
    react: f32,
    stab_step: f32,
    motion_gamma: f32,
    motion_share: f32,
    motion_min_max: f32,
    anti_shimmer: f32,
    sharpness: f32,
    change_scale: f32,
    share_far: f32,
    share_near: f32,
    motion_near: f32,
    frame_weight: f32,
    auto_reactive: f32,
    history_sharpen: f32,
    fused_sharpen: f32,
    // 0: CAS, 1: RCAS, 2: off (the upscale writes the output).
    sharpen_mode: f32,
    ramp_lo: f32,
    ramp_hi: f32,
    alpha_slow: f32,
    // Which of the two exposure slots is this frame's.
    slot: f32,
};

@group(0) @binding(0) var<uniform> u: Consts;
@group(0) @binding(1) var lin: sampler;
@group(0) @binding(2) var depth_tex: texture_depth_2d;
@group(0) @binding(3) var velocity_tex: texture_2d<f32>;
@group(0) @binding(4) var color_tex: texture_2d<f32>;
@group(0) @binding(5) var prev_hist: texture_2d<f32>;
// [exposure slot 0, exposure slot 1, change, unused]
@group(0) @binding(6) var<storage, read_write> state_rw: array<f32, 4>;
@group(0) @binding(7) var<storage, read> state_r: array<f32, 4>;
@group(0) @binding(8) var out_mda: texture_storage_2d<rgba16float, write>;
@group(0) @binding(9) var mda_tex: texture_2d<f32>;
@group(0) @binding(10) var prev_mda_tex: texture_2d<f32>;
@group(0) @binding(11) var prev_motion_tex: texture_2d<f32>;
@group(0) @binding(12) var out_motion: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(13) var motion_tex: texture_2d<f32>;
// x the stability level, y the anti-shimmer's running sign, zw the luma's moments.
@group(0) @binding(14) var prev_stab: texture_2d<f32>;
@group(0) @binding(15) var out_hist: texture_storage_2d<rgba16float, write>;
@group(0) @binding(16) var out_stab: texture_storage_2d<rgba16float, write>;
@group(0) @binding(17) var out_color: texture_storage_2d<rgba16float, write>;
@group(0) @binding(18) var hist_tex: texture_2d<f32>;
@group(0) @binding(19) var stab_tex: texture_2d<f32>;

const LUMA: vec3<f32> = vec3<f32>(0.25, 0.5, 0.25);

fn max3(c: vec3<f32>) -> f32 {
    return max(c.r, max(c.g, c.b));
}

// smoothstep that tolerates equal edges (a step there).
fn sstep(a: f32, b: f32, x: f32) -> f32 {
    let t = saturate((x - a) / max(b - a, 1e-6));
    return t * t * (3.0 - 2.0 * t);
}

fn exposure() -> f32 {
    return max(state_r[u32(u.slot)], 1e-8);
}

// Linear HDR -> the encoded domain. NaN and negatives -> 0.
fn enc(c0: vec3<f32>, e: f32) -> vec3<f32> {
    var c = select(vec3<f32>(0.0), c0, c0 > vec3<f32>(0.0));
    c = min(c * e, vec3<f32>(65000.0));
    c = c / (1.0 + max3(c));
    return sqrt(saturate(c));
}

fn dec(g: vec3<f32>, e: f32) -> vec3<f32> {
    var t = saturate(g);
    t = t * t;
    t = t / max(1.0 - max3(t), 1.0 / 4096.0);
    return t / e;
}

fn ycc(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(0.25 * c.r + 0.5 * c.g + 0.25 * c.b, 0.5 * (c.r - c.b), 0.5 * c.g - 0.25 * (c.r + c.b));
}

fn rgb(y: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(y.x + y.y - y.z, y.x + y.z, y.x - y.y - y.z);
}

// max(r, g, b) of a YCoCg colour.
fn mxc(y: vec3<f32>) -> f32 {
    return y.x + max(y.z, abs(y.y) - y.z);
}

// The encoded colour in linear light and back (the exposure cancels out).
fn to_lin(t0: vec3<f32>) -> vec3<f32> {
    var t = saturate(t0);
    t = t * t;
    return t / max(1.0 - max3(t), 1.0 / 4096.0);
}

fn from_lin(c0: vec3<f32>) -> vec3<f32> {
    let c = max(c0, vec3<f32>(0.0));
    return sqrt(c / (1.0 + max3(c)));
}

// ---- Convert ----

var<workgroup> gs_hit: array<f32, 64>;
var<workgroup> gs_seen: array<f32, 64>;
var<workgroup> gs_depth: array<f32, 100>;

fn depth_at(p: vec2<i32>, ds: vec2<i32>) -> f32 {
    return textureLoad(depth_tex, clamp(p, vec2<i32>(0), ds), 0);
}

// The motion (uv - the previous uv) at render pixel p offset by best.
fn motion_of(p: vec2<i32>, best: vec2<i32>) -> vec2<f32> {
    let ds = vec2<i32>(u.rs) - 1;
    return textureLoad(velocity_tex, clamp(p + best, vec2<i32>(0), ds), 0).xy;
}

// The motion of the nearest of the 3x3 around p.
fn motion_at(p: vec2<i32>) -> vec2<f32> {
    let ds = vec2<i32>(u.rs) - 1;
    var best = vec2<i32>(0);
    var dmin = depth_at(p, ds);
    for (var i = 0; i < 9; i++) {
        let q = vec2<i32>(i % 3 - 1, i / 3 - 1);
        let dd = depth_at(p + q, ds);
        if (dd < dmin) {
            dmin = dd;
            best = q;
        }
    }
    return motion_of(p, best);
}

// How much of the image changed against the history: 16 x 16 points in 4 x 4 cells.
fn change(li: u32) {
    let prev = 1u - u32(u.slot);
    let e = max(state_rw[prev], 1e-8);
    let cell = i32(li) / 4;
    let part = i32(li) % 4;
    let cp = vec2<i32>(cell % 4, cell / 4);
    let r = vec2<i32>(u.rs);
    var n = 0.0;
    var hit = 0.0;
    for (var k = 0; k < 4; k++) {
        let i = part * 4 + k;
        let g = (vec2<f32>(cp * 4 + vec2<i32>(i % 4, i / 4)) + 0.5) / 16.0;
        let q = vec2<i32>(g * vec2<f32>(r));
        let puv = (vec2<f32>(q) + 0.5) * u.rs_rcp - motion_at(q);
        if (all(puv >= vec2<f32>(0.0)) && all(puv <= vec2<f32>(1.0))) {
            let cur = enc(textureLoad(color_tex, q, 0).rgb, e);
            let d = abs(dot(cur - textureSampleLevel(prev_hist, lin, puv, 0.0).rgb, LUMA));
            hit += step(0.1, d);
            n += 1.0;
        }
    }
    gs_hit[li] = hit;
    gs_seen[li] = n;
    workgroupBarrier();
    if (li != 0u) {
        return;
    }
    var s = 0.0;
    for (var k = 0; k < 16; k++) {
        let cc = gs_hit[k * 4] + gs_hit[k * 4 + 1] + gs_hit[k * 4 + 2] + gs_hit[k * 4 + 3];
        let nn = gs_seen[k * 4] + gs_seen[k * 4 + 1] + gs_seen[k * 4 + 2] + gs_seen[k * 4 + 3];
        if (nn > 0.0) {
            s += cc / nn;
        }
    }
    state_rw[2] = select(s / 16.0, 0.0, u.reset > 0.5);
}

// The encoding's exposure: 1 / (2.4 x the scene's geometric mean luminance), at most 1, eased
// over the frames. It only sets where the encoding compresses; decoding undoes it.
fn autoexp(li: u32) {
    let r = vec2<i32>(u.rs);
    var s = 0.0;
    for (var i = 0; i < 16; i++) {
        let k = i32(li) * 16 + i;
        let q = vec2<i32>((vec2<f32>(f32(k % 32), f32(k / 32)) + 0.5) / 32.0 * vec2<f32>(r));
        let c = max(textureLoad(color_tex, q, 0).rgb, vec3<f32>(0.0));
        s += log2(max(dot(c, vec3<f32>(0.2126, 0.7152, 0.0722)), 1e-5));
    }
    gs_hit[li] = s;
    workgroupBarrier();
    if (li != 0u) {
        return;
    }
    var t = 0.0;
    for (var j = 0; j < 64; j++) {
        t += gs_hit[j];
    }
    let target_log = min(-log2(2.4) - t / 1024.0, 0.0);
    let prev = state_rw[1u - u32(u.slot)];
    let fresh = u.reset > 0.5 || !(prev > 1e-12 && prev < 1e12);
    state_rw[u32(u.slot)] = exp2(select(mix(log2(max(prev, 1e-12)), target_log, 0.1), target_log, fresh));
}

@compute @workgroup_size(8, 8, 1)
fn cs_convert(
    @builtin(global_invocation_id) id3: vec3<u32>,
    @builtin(workgroup_id) gid3: vec3<u32>,
    @builtin(local_invocation_index) li: u32,
) {
    let id = id3.xy;
    let gid = gid3.xy;
    if (gid.y == (u32(u.rs.y) + 7u) / 8u) {
        if (gid.x == 0u) {
            change(li);
        } else if (gid.x == 1u) {
            autoexp(li);
        }
        return;
    }
    let ds = vec2<i32>(u.rs) - 1;
    for (var k = 0u; k < 2u; k++) {
        let i = li + k * 64u;
        if (i < 100u) {
            gs_depth[i] = depth_at(vec2<i32>(gid * 8u) - 1 + vec2<i32>(i32(i % 10u), i32(i / 10u)), ds);
        }
    }
    workgroupBarrier();
    if (any(id >= vec2<u32>(u.rs))) {
        return;
    }
    let o = vec2<i32>(id) - vec2<i32>(gid * 8u);
    var best = vec2<i32>(0);
    var dmin = gs_depth[(o.y + 1) * 10 + o.x + 1];
    for (var i = 0; i < 9; i++) {
        let dd = gs_depth[(o.y + i / 3) * 10 + o.x + i % 3];
        if (dd < dmin) {
            dmin = dd;
            best = vec2<i32>(i % 3 - 1, i / 3 - 1);
        }
    }
    let v = motion_of(vec2<i32>(id), best);
    textureStore(out_mda, id, vec4<f32>(2.0 * v, 0.0, 1.0 - dmin));
}

// ---- Motion ----

var<workgroup> gs_luma: array<f32, 100>;

// x: the motion's change against its neighbours', y: disocclusion, z: the derived reactive
// mask, w: the luma (read by the next frame where the pixel went).
fn motion_core(uv: vec2<f32>, mda4: vec4<f32>, lc: f32, lmn: f32, lmx: f32) -> vec4<f32> {
    let puv = uv - 0.5 * mda4.xy;
    let off = any(puv < vec2<f32>(0.0)) || any(puv > vec2<f32>(1.0));
    if (u.reset > 0.5 || off) {
        return vec4<f32>(0.0, 0.0, 0.0, lc);
    }
    let pm = textureSampleLevel(prev_mda_tex, lin, puv, 0.0);
    let dlt = 0.5 * (mda4.xy - pm.xy) * u.os;
    let rad = clamp(length(dlt), 2.0, 16.0);
    var pdif = 0.0;
    let dirs = array<vec2<f32>, 4>(vec2<f32>(1.0, 0.0), vec2<f32>(-1.0, 0.0), vec2<f32>(0.0, 1.0), vec2<f32>(0.0, -1.0));
    for (var n = 0; n < 4; n++) {
        let nuv = uv + dirs[n] * rad * u.os_rcp;
        let nm = textureSampleLevel(mda_tex, lin, nuv, 0.0).xy;
        let npm = textureSampleLevel(prev_mda_tex, lin, nuv - 0.5 * nm, 0.0).xy;
        pdif = max(pdif, length(dlt - 0.5 * (nm - npm) * u.os));
    }
    let rj = smoothstep(0.5, 2.0, pdif);
    let pn = textureGather(3, prev_mda_tex, lin, puv);
    let np = min(min(pn.x, pn.y), min(pn.z, pn.w));
    let nc = mda4.w;
    var nearer = 0.0;
    if (np > 1e-7) {
        nearer = smoothstep(0.03, 0.15, 1.0 - nc / np);
    }
    let dz = nearer * smoothstep(0.25, 1.0, pdif);
    var rv = 0.0;
    if (u.auto_reactive > 0.0) {
        let lp = textureSampleLevel(prev_motion_tex, lin, puv, 0.0).w;
        rv = u.auto_reactive * saturate((abs(lc - lp) - 2.0 * (lmx - lmn) - 0.06) * 5.0);
    }
    return vec4<f32>(rj, dz, rv, lc);
}

@compute @workgroup_size(8, 8, 1)
fn cs_motion(
    @builtin(global_invocation_id) id3: vec3<u32>,
    @builtin(workgroup_id) gid3: vec3<u32>,
    @builtin(local_invocation_index) li: u32,
) {
    let id = id3.xy;
    let gid = gid3.xy;
    let e = exposure();
    let p = vec2<i32>(id);
    let cs = vec2<i32>(u.rs) - 1;
    for (var k = 0u; k < 2u; k++) {
        let i = li + k * 64u;
        if (i < 100u) {
            let q = clamp(vec2<i32>(gid * 8u) - 1 + vec2<i32>(i32(i % 10u), i32(i / 10u)), vec2<i32>(0), cs);
            gs_luma[i] = dot(enc(textureLoad(color_tex, q, 0).rgb, e), LUMA);
        }
    }
    workgroupBarrier();
    if (any(id >= vec2<u32>(u.rs))) {
        return;
    }
    var lc = 0.0;
    var lmn = 1.0;
    var lmx = 0.0;
    let o = p - vec2<i32>(gid * 8u);
    for (var i = 0; i < 9; i++) {
        let l = gs_luma[(o.y + i / 3) * 10 + o.x + i % 3];
        lmn = min(lmn, l);
        lmx = max(lmx, l);
        if (i == 4) {
            lc = l;
        }
    }
    let ax = motion_core((vec2<f32>(id) + 0.5) * u.rs_rcp, textureLoad(mda_tex, p, 0), lc, lmn, lmx);
    textureStore(out_motion, id, ax);
}

// ---- Upscale ----

const GX: i32 = 16;
const GY: i32 = 8;
const TILE: i32 = 20;
const TILEH: i32 = 12;
const L2E: f32 = 1.44269504;

// The group's render samples, encoded in YCoCg once each.
var<workgroup> gs_tile: array<vec3<f32>, 240>;

fn sample_base(p: vec2<u32>) -> vec2<i32> {
    let uv = (vec2<f32>(p) + 0.5) * u.os_rcp;
    return vec2<i32>(floor(uv * u.rs + u.jit));
}

fn sample_at(p: vec2<i32>, cs: vec2<i32>, e: f32) -> vec3<f32> {
    return ycc(enc(textureLoad(color_tex, clamp(p, vec2<i32>(0), cs), 0).rgb, e));
}

struct HistSample {
    c: vec3<f32>,
    low: vec3<f32>,
};

// The history: Catmull-Rom in 5 bilinear taps; `low` their plain mean (about 3 pixels wide).
fn hist(uv: vec2<f32>) -> HistSample {
    let sz = u.os;
    let p = uv * sz;
    let c1 = floor(p - 0.5) + 0.5;
    let f = p - c1;
    let w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    let w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    let w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    let w3 = f * f * (-0.5 + 0.5 * f);
    let w12 = w1 + w2;
    let q0 = (c1 - 1.0) / sz;
    let q3 = (c1 + 2.0) / sz;
    let q12 = (c1 + w2 / w12) / sz;
    let a = textureSampleLevel(prev_hist, lin, vec2<f32>(q12.x, q0.y), 0.0).rgb;
    let b = textureSampleLevel(prev_hist, lin, vec2<f32>(q0.x, q12.y), 0.0).rgb;
    let c = textureSampleLevel(prev_hist, lin, q12, 0.0).rgb;
    let d = textureSampleLevel(prev_hist, lin, vec2<f32>(q3.x, q12.y), 0.0).rgb;
    let g = textureSampleLevel(prev_hist, lin, vec2<f32>(q12.x, q3.y), 0.0).rgb;
    let r = a * w12.x * w0.y + b * w0.x * w12.y + c * w12.x * w12.y + d * w3.x * w12.y + g * w12.x * w3.y;
    let ws = w12.x * w0.y + w0.x * w12.y + w12.x * w12.y + w3.x * w12.y + w12.x * w3.y;
    return HistSample(saturate(r / ws), 0.2 * (a + b + c + d + g));
}

// The disocclusion's fill: Catmull-Rom over the 4 x 4 samples around q, held within the
// nearest 2 x 2's range. w = 0: not all in the tile.
fn spatial(q: vec2<f32>, t0: vec2<i32>, tw: vec2<i32>) -> vec4<f32> {
    let g = q + u.jit - 0.5;
    let p1 = vec2<i32>(floor(g));
    let f = g - vec2<f32>(p1);
    let a = p1 - 1 - t0;
    if (any(a < vec2<i32>(0)) || any(a + 3 > tw - 1)) {
        return vec4<f32>(0.0);
    }
    let wx = vec4<f32>(f.x * (-0.5 + f.x * (1.0 - 0.5 * f.x)), 1.0 + f.x * f.x * (-2.5 + 1.5 * f.x),
                       f.x * (0.5 + f.x * (2.0 - 1.5 * f.x)), f.x * f.x * (-0.5 + 0.5 * f.x));
    let wy = vec4<f32>(f.y * (-0.5 + f.y * (1.0 - 0.5 * f.y)), 1.0 + f.y * f.y * (-2.5 + 1.5 * f.y),
                       f.y * (0.5 + f.y * (2.0 - 1.5 * f.y)), f.y * f.y * (-0.5 + 0.5 * f.y));
    var s = vec3<f32>(0.0);
    var mn = vec3<f32>(1e4);
    var mx = vec3<f32>(-1e4);
    for (var j = 0; j < 4; j++) {
        for (var i = 0; i < 4; i++) {
            let c = gs_tile[(a.y + j) * TILE + a.x + i];
            s += c * (wx[i] * wy[j]);
            if ((i == 1 || i == 2) && (j == 1 || j == 2)) {
                mn = min(mn, c);
                mx = max(mx, c);
            }
        }
    }
    return vec4<f32>(clamp(s, mn, mx), 1.0);
}

// The coverage at an output pixel: this frame's alpha, scaled up. An overlay camera's image
// (a cockpit, a weapon) is laid over the one under it by its alpha, which an opaque 1 would
// black out. (1 for a camera that isn't laid over anything: the composite ignores it.)
fn coverage(id: vec2<u32>) -> f32 {
    let uv = (vec2<f32>(id) + 0.5) * u.os_rcp + u.jit * u.rs_rcp;
    return textureSampleLevel(color_tex, lin, uv, 0.0).a;
}

fn put(id: vec2<u32>, g0: vec3<f32>, stab: vec4<f32>, e: f32, shown: vec3<f32>) {
    let g = saturate(g0);
    textureStore(out_hist, id, vec4<f32>(g, stab.x));
    textureStore(out_stab, id, stab);
    if (u.fused_sharpen <= 0.0 && u.sharpen_mode < 1.5) {
        return;
    }
    textureStore(out_color, id, vec4<f32>(dec(saturate(shown), e), coverage(id)));
}

@compute @workgroup_size(16, 8, 1)
fn cs_upscale(
    @builtin(global_invocation_id) id3: vec3<u32>,
    @builtin(workgroup_id) gid3: vec3<u32>,
    @builtin(local_invocation_index) li: u32,
) {
    let id = id3.xy;
    let e = exposure();
    let cs = vec2<i32>(u.rs) - 1;
    let g0 = gid3.xy * vec2<u32>(u32(GX), u32(GY));
    let t0 = sample_base(g0) - 2;
    let tw = sample_base(min(g0 + vec2<u32>(u32(GX - 1), u32(GY - 1)), vec2<u32>(u.os) - 1u)) + 3 - t0;
    let tiled = tw.x <= TILE && tw.y <= TILEH;
    if (tiled) {
        let count = tw.x * tw.y;
        for (var k = 0; k < 2; k++) {
            let i = i32(li) + k * GX * GY;
            if (i < count) {
                let y = i / tw.x;
                let o = vec2<i32>(i - y * tw.x, y);
                gs_tile[o.y * TILE + o.x] = sample_at(t0 + o, cs, e);
            }
        }
    }
    workgroupBarrier();
    if (any(id >= vec2<u32>(u.os))) {
        return;
    }
    let uv = (vec2<f32>(id) + 0.5) * u.os_rcp;
    let q = uv * u.rs;
    let mda4 = textureSampleLevel(mda_tex, lin, uv, 0.0);
    let mlen = length(0.5 * mda4.xy * u.os);
    let mf = saturate((mlen - 0.5) / 3.5);
    let wd = select(1.0, u.width, u.width > 0.0);
    let ks = max(u.ratio, 1.0) / wd;
    let b0 = sample_base(id);
    let in_tile = tiled && all(b0 - t0 >= vec2<i32>(1)) && all(b0 - t0 <= tw - 2);
    var cc: array<vec3<f32>, 9>;
    if (in_tile) {
        let o0 = (b0.y - t0.y - 1) * TILE + b0.x - t0.x - 1;
        for (var i = 0; i < 9; i++) {
            cc[i] = gs_tile[o0 + (i / 3) * TILE + i % 3];
        }
    } else {
        for (var i = 0; i < 9; i++) {
            cc[i] = sample_at(b0 + vec2<i32>(i % 3 - 1, i / 3 - 1), cs, e);
        }
    }
    var ymn = vec3<f32>(1e4);
    var ymx = vec3<f32>(-1e4);
    var m1h = vec3<f32>(0.0);
    var m2h = vec3<f32>(0.0);
    for (var i = 0; i < 9; i++) {
        ymn = min(ymn, cc[i]);
        ymx = max(ymx, cc[i]);
        if (i != 4) {
            let dc = cc[i] - cc[4];
            m1h += dc;
            m2h += dc * dc;
        }
    }
    let lmnh = ymn.x;
    let lmxh = ymx.x;
    // The thin-feature lock: a line one sample thin, held while it moves slowly (up to 4
    // output pixels a frame). Moving, the samples land on it only now and then: without the
    // lock a far rail or a lane line breaks into dashes that crawl along it.
    var lock_f = 0.0;
    if (mlen < 4.0) {
        let lc0 = cc[4].x;
        let la = vec4<f32>(cc[3].x, cc[1].x, cc[0].x, cc[2].x);
        let lb = vec4<f32>(cc[5].x, cc[7].x, cc[8].x, cc[6].x);
        let rg = max(min(lc0 - la, lc0 - lb), min(la - lc0, lb - lc0));
        let ridge = max(max(rg.x, rg.y), max(rg.z, rg.w));
        lock_f = saturate(ridge / max(lmxh - lmnh, 0.02) * 2.0) * saturate(ridge * 25.0);
    }
    // The edge: the narrow Gaussian stretched along the samples' luma gradient.
    let gx = (cc[2].x + 2.0 * cc[5].x + cc[8].x) - (cc[0].x + 2.0 * cc[3].x + cc[6].x);
    let gy = (cc[6].x + 2.0 * cc[7].x + cc[8].x) - (cc[0].x + 2.0 * cc[1].x + cc[2].x);
    let g2 = gx * gx + gy * gy;
    let rgi = inverseSqrt(max(g2, 1e-10));
    let es = saturate(g2 * rgi / (4.0 * (lmxh - lmnh) + 1e-3));
    let tng = select(vec2<f32>(0.0, 1.0), vec2<f32>(-gy, gx) * rgi, g2 > 1e-10);
    let kn = -2.26 * L2E * ks * ks;
    let ke = 0.75 * es;
    let d0 = vec2<f32>(b0) + 0.5 - u.jit - q;
    let dx = d0.x + vec3<f32>(-1.0, 0.0, 1.0);
    let dy = d0.y + vec3<f32>(-1.0, 0.0, 1.0);
    let dt0 = dot(d0, tng);
    var m1 = m1h / 9.0;
    var sig = sqrt(max(m2h / 9.0 - m1 * m1, vec3<f32>(0.0)));
    m1 += cc[4];
    // The smooth estimate: the bilinear of the 4 samples around the pixel.
    let gq = q + u.jit - 0.5;
    let fb = gq - floor(gq);
    let hx = floor(gq.x) >= f32(b0.x);
    let hy0 = floor(gq.y) >= f32(b0.y);
    let bx = select(0, 1, hx);
    let by = select(0, 1, hy0);
    let c00 = cc[by * 3 + bx];
    let c10 = cc[by * 3 + bx + 1];
    let c01 = cc[(by + 1) * 3 + bx];
    let c11 = cc[(by + 1) * 3 + bx + 1];
    let cs2 = mix(mix(c00, c10, fb.x), mix(c01, c11, fb.x), fb.y);
    // The narrow Gaussian over those same 4 samples.
    let ix = select(-1.0, 0.0, hx);
    let iy = select(-1.0, 0.0, hy0);
    let ddx = select(dx.xy, dx.yz, hx);
    let ddy = select(dy.xy, dy.yz, hy0);
    let tx = dt0 + tng.x * vec2<f32>(ix, ix + 1.0);
    let ty = tng.y * vec2<f32>(iy, iy + 1.0);
    let dt4 = vec4<f32>(tx.x + ty.x, tx.y + ty.x, tx.x + ty.y, tx.y + ty.y);
    let r2 = vec4<f32>(
        ddx.x * ddx.x + ddy.x * ddy.x,
        ddx.y * ddx.y + ddy.x * ddy.x,
        ddx.x * ddx.x + ddy.y * ddy.y,
        ddx.y * ddx.y + ddy.y * ddy.y,
    );
    let w4 = exp2(kn * (r2 - ke * dt4 * dt4));
    var sg = c00 * w4.x + c10 * w4.y + c01 * w4.z + c11 * w4.w;
    let wg = w4.x + w4.y + w4.z + w4.w;
    // Glints: blended in linear light, so a spark smaller than a pixel keeps its light.
    if (max(max(c00.x, c10.x), max(c01.x, c11.x)) > 0.7) {
        let lsum = to_lin(rgb(c00)) * w4.x + to_lin(rgb(c10)) * w4.y + to_lin(rgb(c01)) * w4.z + to_lin(rgb(c11)) * w4.w;
        sg = ycc(from_lin(lsum / max(wg, 1e-6))) * max(wg, 1e-6);
    }
    let cg = sg / max(wg, 1e-6);
    let cf = saturate(wg);
    let conf = select(0.6, u.conf, u.conf > 0.0);
    var cur = mix(cs2, cg, sstep(0.05, conf, cf));
    let dcur = cur.x - cs2.x;
    let puv = uv - 0.5 * mda4.xy;
    let off = any(puv < vec2<f32>(0.0)) || any(puv > vec2<f32>(1.0));
    if (u.reset > 0.5 || off) {
        var fill = cs2;
        if (in_tile) {
            let s = spatial(q, t0, tw);
            if (s.w > 0.5) {
                fill = s.xyz;
            }
        }
        put(id, rgb(fill), vec4<f32>(0.0, 0.5, cs2.x, cs2.x * cs2.x), e, rgb(fill));
        return;
    }
    let ax = textureSampleLevel(motion_tex, lin, uv, 0.0);
    let rj = ax.x;
    let dz = ax.y;
    let lost = saturate(max(rj, dz) * 1.5 - 0.25);
    if (lost > 0.0 && in_tile) {
        let s = spatial(q, t0, tw);
        if (s.w > 0.5) {
            cur = mix(cur, s.xyz, lost);
        }
    }
    let hs = hist(puv);
    var hy = ycc(hs.c);
    let hl = ycc(hs.low);
    let sp4 = textureSampleLevel(prev_stab, lin, puv, 0.0);
    let sp = sp4.x;
    let up = sp4.y * 2.0 - 1.0;
    let gch = u.change_scale * smoothstep(0.2, 0.5, state_r[2]);
    let rest = select(1.5, u.gamma_rest, u.gamma_rest > 0.0);
    var gam = mix(rest, u.motion_gamma, saturate(mlen * 0.25)) * (1.0 - 0.5 * dz);
    gam *= 1.0 - 0.6 * rj;
    // The temporal clip box: at rest and stable, the luma's moments over the frames.
    var pm = vec2<f32>(0.0);
    if (sp > 0.0 && mlen < 1.0) {
        pm = sp4.zw;
    }
    // A texture swapped under the pixel (a flipbook, particles): no lock, a narrower box.
    let chg = saturate((abs(m1.x - hl.x) / (sig.x + 0.03) - 0.5 * (1.0 + 2.0 * saturate(u.ratio - 1.5))) * 2.0);
    let lock_k = lock_f * (1.0 - saturate(mlen * 0.25)) * (1.0 - chg);
    gam *= 1.0 + lock_k;
    gam = mix(gam, min(gam, 1.0), chg);
    var tm_y = m1.x;
    var tm2 = m1.x * m1.x + sig.x * sig.x;
    {
        let rf = sp * (1.0 - saturate(mlen)) * select(0.0, 1.0, pm.y > 0.0) * (1.0 - chg);
        let w_m = mix(1.0, 0.1, rf);
        tm_y = mix(pm.x, tm_y, w_m);
        tm2 = mix(pm.y, tm2, w_m);
        let tsg = sqrt(max(tm2 - tm_y * tm_y, 0.0));
        m1.x = mix(m1.x, tm_y, rf);
        sig.x = mix(sig.x, max(sig.x, tsg), rf);
    }
    var blo = m1 - gam * sig;
    var bhi = m1 + gam * sig;
    let mm = u.motion_min_max * saturate(mlen * 0.5);
    blo = mix(blo, max(blo, ymn), mm);
    bhi = mix(bhi, min(bhi, ymx), mm);
    let bc = 0.5 * (blo + bhi);
    let ext3 = 0.5 * (bhi - blo) + 1.0 / 255.0;
    // The box against the history's low frequencies; its detail above them kept.
    let dir = hl - bc;
    let ad = abs(dir) / ext3;
    let t = max(ad.x, max(ad.y, ad.z));
    let hcc = select(hl, bc + dir / t, t > 1.0);
    let rfr = fract(puv * u.os - 0.5);
    let rl = 4.0 * rfr * (1.0 - rfr);
    // Stronger where a thin line is locked: it takes less of each new frame there, and each
    // resampling of the history would soften it the more.
    let dk = 1.0 + u.history_sharpen * (1.0 + 2.0 * lock_k) * 0.5 * (rl.x + rl.y);
    let dtl = (hy - hl) * (1.0 - smoothstep(1.0, 2.5, t));
    let bse = hcc + dtl;
    let lo = min(bse, min(hcc, ymn));
    let hi = max(bse, max(hcc, ymx));
    hy = clamp(bse + (dk - 1.0) * dtl, lo, hi);
    let dhis = hy.x - hcc.x;
    // The new frame's share.
    let hr = saturate(u.ratio - 2.0);
    let b_rest = mix(0.2, select(0.035, u.alpha_rest, u.alpha_rest > 0.0), sp);
    let b_move = u.motion_share * (1.0 + 0.67 * hr);
    let rmp = saturate((mlen - u.ramp_lo) / max(u.ramp_hi - u.ramp_lo, 1e-3));
    var base = mix(b_rest, b_move, rmp);
    if (u.alpha_slow > 0.0) {
        base = mix(mix(b_rest, max(b_rest, u.alpha_slow), rmp), b_move, saturate((mlen - u.ramp_hi) / max(8.0 - u.ramp_hi, 1e-3)));
    }
    var near = u.share_near;
    if (u.motion_near > 0.0) {
        near = mix(u.share_near, u.motion_near, mf);
    }
    near *= 1.0 - 0.33 * (1.0 - saturate((u.ratio - 1.0) * 2.0)) * sp * (1.0 - saturate(mlen));
    let landw = smoothstep(0.05, 0.8, cf);
    var a = base * mix(u.share_far, near, landw);
    let fw_rest = select(u.frame_weight, 1.0 + 0.25 * (u.frame_weight - 1.0), u.frame_weight > 1.0);
    a = saturate(a * mix(fw_rest, u.frame_weight, mf));
    // Anti-shimmer: a new frame alternating around the history is aliasing; take less of it.
    let s_in = clamp((cur.x - hy.x) * 250.0, -1.0, 1.0);
    let un = mix(up, s_in, 0.5 * landw);
    a *= 1.0 - u.anti_shimmer * (1.0 - abs(un)) * sp * saturate(2.0 - 2.0 * t);
    a *= 1.0 - 0.6 * lock_k;
    a = mix(a, 0.6, dz);
    a = mix(a, mix(0.5, 0.95, gch), saturate((t - 1.0) * u.react));
    a = mix(a, max(a, 0.5), gch);
    a = mix(a, max(a, 0.6), rj);
    let rv = ax.z;
    a = max(a, rv);
    let cut = t > 1.25 || rj > 0.5 || dz > 0.5 || gch > 0.5 || rv > 0.5;
    // The blend, in linear light.
    var res = from_lin(mix(to_lin(rgb(hy)), to_lin(rgb(cur)), saturate(a)));
    // Very bright: no channel above the brightest sample's.
    let rb = max3(res);
    if (rb > 0.8 && in_tile) {
        let o0 = (b0.y - t0.y - 1) * TILE + b0.x - t0.x - 1;
        var smx = 0.0;
        for (var i = 0; i < 9; i++) {
            smx = max(smx, mxc(gs_tile[o0 + (i / 3) * TILE + i % 3]));
        }
        res = mix(res, min(res, vec3<f32>(smx)), smoothstep(0.8, 0.9, rb));
    }
    let landed = hr <= 0.0 || cf > 0.15 * hr || mlen > 1.0;
    let stab = select(min(sp + select(0.0, u.stab_step, landed), 1.0), 0.0, cut);
    let stab4 = vec4<f32>(stab, 0.5 + 0.5 * select(un, s_in, cut), tm_y, tm2);
    // The fused sharpening: the blend's detail added to the luma, within the samples' range.
    var shown = res;
    if (u.fused_sharpen > 0.0) {
        let sh = saturate(u.sharpness);
        let boost = 1.0 + 0.3 * saturate((u.ratio - 1.5) / 1.5) + 0.3 * saturate((2160.0 - u.os.y) / 1080.0);
        let kr = select(min(0.125 * boost, 0.2) * (sh - 0.6) / 0.4, 0.25 * (sh - 0.6), sh < 0.6);
        let km = 0.1 * sh * (1.0 + 1.25 * hr);
        let mv = saturate(mlen * 0.5);
        var kk = min(mix(select(kr, kr * (0.5 + 0.5 * stab), kr > 0.0), km, mv), 0.2);
        if (kk > 0.0) {
            kk *= sqrt(saturate(min(ymn.x, 1.0 - ymx.x) / max(ymx.x, 1e-4)));
        }
        let gk = u.fused_sharpen * (0.8 - 0.5 * hr) * 4.0 * kk / (1.0 - 4.0 * kk);
        let yb = dot(res, LUMA);
        let mrg = 0.25 * (1.0 - hr) * (ymx.x - ymn.x) * mv;
        let yt = clamp(yb + gk * mix(dhis, dcur, saturate(a)), min(yb, ymn.x - mrg), max(yb, ymx.x + mrg));
        shown = res + (yt - yb) * (1.0 - smoothstep(0.8, 0.9, max3(res)));
    }
    put(id, res, stab4, e, shown);
}

// ---- Sharpen ----

@compute @workgroup_size(8, 8, 1)
fn cs_sharpen(@builtin(global_invocation_id) id3: vec3<u32>) {
    let id = id3.xy;
    if (any(id >= vec2<u32>(u.os))) {
        return;
    }
    let e = exposure();
    let p = vec2<i32>(id);
    let m = vec2<i32>(u.os) - 1;
    let ch = textureLoad(hist_tex, p, 0).rgb;
    let stab = textureLoad(stab_tex, p, 0).x;
    let uv = (vec2<f32>(id) + 0.5) * u.os_rcp;
    let mlen = length(0.5 * textureSampleLevel(mda_tex, lin, uv, 0.0).xy * u.os);
    let sh = saturate(u.sharpness);
    let boost = 1.0 + 0.3 * saturate((u.ratio - 1.5) / 1.5) + 0.3 * saturate((2160.0 - u.os.y) / 1080.0);
    let kr = select(min(0.125 * boost, 0.2) * (sh - 0.6) / 0.4, 0.25 * (sh - 0.6), sh < 0.6);
    let km = 0.1 * sh * (1.0 + 1.25 * saturate(u.ratio - 2.0));
    let mv = saturate(mlen * 0.5);
    var k = min(mix(select(kr, kr * (0.5 + 0.5 * stab), kr > 0.0), km, mv), 0.2);
    if (u.sharpen_mode > 1.5) {
        k = 0.0;
    }
    let n = textureLoad(hist_tex, clamp(p + vec2<i32>(0, -1), vec2<i32>(0), m), 0).rgb;
    let s = textureLoad(hist_tex, clamp(p + vec2<i32>(0, 1), vec2<i32>(0), m), 0).rgb;
    let w = textureLoad(hist_tex, clamp(p + vec2<i32>(-1, 0), vec2<i32>(0), m), 0).rgb;
    let ea = textureLoad(hist_tex, clamp(p + vec2<i32>(1, 0), vec2<i32>(0), m), 0).rgb;
    let mn4 = min(min(n, s), min(w, ea));
    let mx4 = max(max(n, s), max(w, ea));
    let mn = min(ch, mn4);
    let mx = max(ch, mx4);
    var wgt: vec3<f32>;
    if (k < 0.0) {
        wgt = vec3<f32>(-k);
    } else if (u.sharpen_mode > 0.5) {
        // RCAS: one weight for the three channels, the most the neighbours allow.
        let hmin = mn4 / (4.0 * max(mx4, vec3<f32>(1e-3)));
        let hmax = (1.0 - mx4) / min(4.0 * mn4 - 4.0, vec3<f32>(-1e-3));
        let lb = max(-hmin, hmax);
        let lobe = max(-0.1875, min(max(lb.x, max(lb.y, lb.z)), 0.0)) * (k * 5.0);
        let lc = dot(ch, LUMA);
        let ln = dot(n, LUMA);
        let ls = dot(s, LUMA);
        let lw = dot(w, LUMA);
        let le = dot(ea, LUMA);
        let lmn = min(lc, min(min(ln, ls), min(lw, le)));
        let lmx = max(lc, max(max(ln, ls), max(lw, le)));
        let nz = saturate(abs(0.25 * (ln + ls + lw + le) - lc) / max(lmx - lmn, 1e-3));
        wgt = vec3<f32>(lobe * (1.0 - 0.5 * nz));
    } else {
        // CAS: by the room the neighbourhood leaves before black or white.
        wgt = -sqrt(saturate(min(mn, 1.0 - mx) / max(mx, vec3<f32>(1e-4)))) * k;
    }
    var r = saturate((ch + wgt * (n + s + w + ea)) / (1.0 + 4.0 * wgt));
    let mrg = 0.25 * (1.0 - saturate(u.ratio - 2.0)) * (mx - mn);
    r = mix(r, clamp(r, mn - mrg, mx + mrg), mv);
    if (u.sharpen_mode > 0.5) {
        r = clamp(r, mn, mx);
    }
    textureStore(out_color, id, vec4<f32>(dec(r, e), coverage(id)));
}
