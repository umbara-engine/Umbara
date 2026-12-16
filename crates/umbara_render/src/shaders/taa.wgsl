// Temporal anti-aliasing: each frame is jittered by a sub-pixel; this blends it with the
// history (last frames, moved along the motion vectors), clipped to what the current
// neighbourhood allows so moving things don't ghost.

struct TaaParams {
    // xy: texel size, z: first frame (1), w: blend towards the current frame.
    p: vec4<f32>,
    // x: how far the history may stray from the neighbourhood (in its spread).
    q: vec4<f32>,
};

@group(0) @binding(0) var current: texture_2d<f32>;
@group(0) @binding(1) var history: texture_2d<f32>;
@group(0) @binding(2) var velocity: texture_2d<f32>;
@group(0) @binding(3) var depth: texture_depth_2d;
@group(0) @binding(4) var smp: sampler;
@group(0) @binding(5) var<uniform> params: TaaParams;

fn to_ycocg(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        0.25 * c.r + 0.5 * c.g + 0.25 * c.b,
        0.5 * c.r - 0.5 * c.b,
        -0.25 * c.r + 0.5 * c.g - 0.25 * c.b,
    );
}

fn from_ycocg(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(c.x + c.y - c.z, c.x + c.z, c.x - c.y - c.z);
}

// Bright pixels count less (against flicker), reversibly.
fn compress(c: vec3<f32>) -> vec3<f32> {
    return c / (1.0 + max(c.r, max(c.g, c.b)));
}

fn expand(c: vec3<f32>) -> vec3<f32> {
    return c / max(1.0 - max(c.r, max(c.g, c.b)), 1e-4);
}

// Catmull-Rom history, with five bilinear taps.
fn history_sample(uv: vec2<f32>) -> vec3<f32> {
    let size = vec2<f32>(textureDimensions(history));
    let pos = uv * size;
    let c = floor(pos - 0.5) + 0.5;
    let f = pos - c;
    let w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    let w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    let w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    let w3 = f * f * (-0.5 + 0.5 * f);
    let w12 = w1 + w2;
    let o12 = w2 / w12;
    let t0 = (c - 1.0) / size;
    let t3 = (c + 2.0) / size;
    let t12 = (c + o12) / size;
    var r = vec3<f32>(0.0);
    r = r + textureSampleLevel(history, smp, vec2<f32>(t12.x, t0.y), 0.0).rgb * w12.x * w0.y;
    r = r + textureSampleLevel(history, smp, vec2<f32>(t0.x, t12.y), 0.0).rgb * w0.x * w12.y;
    r = r + textureSampleLevel(history, smp, vec2<f32>(t12.x, t12.y), 0.0).rgb * w12.x * w12.y;
    r = r + textureSampleLevel(history, smp, vec2<f32>(t3.x, t12.y), 0.0).rgb * w3.x * w12.y;
    r = r + textureSampleLevel(history, smp, vec2<f32>(t12.x, t3.y), 0.0).rgb * w12.x * w3.y;
    let total = w12.x * w0.y + w0.x * w12.y + w12.x * w12.y + w3.x * w12.y + w12.x * w3.y;
    return max(r / total, vec3<f32>(0.0));
}

@fragment
fn fs_taa(v: FsOut) -> @location(0) vec4<f32> {
    let size = vec2<i32>(textureDimensions(current));
    let p = vec2<i32>(v.pos.xy);
    let cur = textureLoad(current, p, 0);
    if (params.p.z > 0.5) {
        return cur;
    }
    // The neighbourhood's colour box (in YCoCg) and the nearest depth's motion.
    var m1 = vec3<f32>(0.0);
    var m2 = vec3<f32>(0.0);
    var nearest = 1.0;
    var nearest_p = p;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let q = clamp(p + vec2<i32>(x, y), vec2<i32>(0), size - 1);
            let c = to_ycocg(compress(textureLoad(current, q, 0).rgb));
            m1 = m1 + c;
            m2 = m2 + c * c;
            let d = textureLoad(depth, q, 0);
            if (d < nearest) {
                nearest = d;
                nearest_p = q;
            }
        }
    }
    let mean = m1 / 9.0;
    let sigma = sqrt(max(m2 / 9.0 - mean * mean, vec3<f32>(0.0)));
    let motion = textureLoad(velocity, nearest_p, 0).xy;
    let prev_uv = v.uv - motion;
    // Written so a motion that isn't a number (none should be) counts as off the screen.
    if (!(all(prev_uv >= vec2<f32>(0.0)) && all(prev_uv <= vec2<f32>(1.0)))) {
        return cur;
    }
    var hist = to_ycocg(compress(history_sample(prev_uv)));
    // Clip the history towards the box's centre (variance clipping).
    let lo = mean - sigma * params.q.x;
    let hi = mean + sigma * params.q.x;
    let center = (lo + hi) * 0.5;
    let extent = (hi - lo) * 0.5 + 1e-5;
    let dv = hist - center;
    let units = abs(dv / extent);
    let ma = max(units.x, max(units.y, units.z));
    // History that isn't a number (none should be) is clipped to the box's centre, not kept.
    if (!(ma <= 1.0)) {
        hist = select(center, center + dv / ma, ma > 1.0);
    }
    let c = to_ycocg(compress(cur.rgb));
    // Faster motion trusts the current frame more.
    let speed = length(motion / params.p.xy);
    let blend = clamp(params.p.w + speed * 0.01, params.p.w, max(params.p.w, 0.4));
    let out_ = expand(from_ycocg(mix(hist, c, blend)));
    return vec4<f32>(out_, cur.a);
}
