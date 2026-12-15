// The image finished: brought to the output's size (bilinear when not upscaled otherwise),
// its colours fringed towards the edges (chromatic aberration), exposed, with bloom, colour
// graded, tonemapped and vignetted.

struct CompositeParams {
    // x: exposure (stops), y: auto exposure (1), z: tonemapper (0 none, 1 neutral, 2 agx,
    // 3 aces, 4 lookup), w: bloom intensity.
    a: vec4<f32>,
    // rgb: white balance multipliers, w: contrast.
    balance: vec4<f32>,
    // rgb: shadows tint, w: saturation.
    shadows: vec4<f32>,
    // rgb: highlights tint, w: vignette intensity.
    highlights: vec4<f32>,
    // rgb: vignette colour, w: vignette smoothness.
    vignette: vec4<f32>,
    // rgb: bloom tint, w: output alpha from the image (overlay cameras: 1).
    bloom: vec4<f32>,
    // xy: the source's used part (uv scale), z: aspect for a round vignette (1: the screen's
    // shape), w: chromatic aberration.
    uv: vec4<f32>,
    // Colour grading: the channel mixer's rows (what red, green and blue out take from
    // the red, green and blue in); w: grading on (1), the hue shift (turns), curves on (1).
    mix_r: vec4<f32>,
    mix_g: vec4<f32>,
    mix_b: vec4<f32>,
    // Lift, gamma and gain (rgb).
    lift: vec4<f32>,
    gamma: vec4<f32>,
    gain: vec4<f32>,
    // Local exposure: x strength (0: off), y the most it changes (stops). z: HDR output's
    // headroom, the display's peak over paper white (1 or less: SDR output; see `hdr_gain`).
    local: vec4<f32>,
    // Lookup tables: x tonemapping's side (0: none), y how much of it shows; z colour
    // grading's side (0: none), w how much of it shows.
    lut: vec4<f32>,
};

@group(0) @binding(0) var scene: texture_2d<f32>;
@group(0) @binding(1) var bloom_tex: texture_2d<f32>;
@group(0) @binding(2) var smp: sampler;
@group(0) @binding(3) var<uniform> params: CompositeParams;
@group(0) @binding(4) var<storage, read> exposure: array<f32, 4>;
// Colour grading's curves: row 0 master, red, green, blue; row 1 hue against hue, hue
// against saturation, luminance against saturation.
@group(0) @binding(5) var curves: texture_2d<f32>;
// The scene's own: smooth when stretched, or nearest for a pixelated look.
@group(0) @binding(6) var scene_smp: sampler;
// Local exposure: its areas' brightness (local_exposure.wgsl), an eighth of the scene's size.
@group(0) @binding(7) var local_tex: texture_2d<f32>;
// Lookup tables (red along x, green along y, blue along z): tonemapping's, colour grading's.
@group(0) @binding(8) var tonemap_lut: texture_3d<f32>;
@group(0) @binding(9) var grade_lut: texture_3d<f32>;

// A lookup table's colour for `c` (0 to 1 each), between its colours' centres.
fn lut_at(t: texture_3d<f32>, side: f32, c: vec3<f32>) -> vec3<f32> {
    let uvw = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0)) * ((side - 1.0) / side) + 0.5 / side;
    return max(textureSampleLevel(t, smp, uvw, 0.0).rgb, vec3<f32>(0.0));
}

// Linear light in LogC (EI 800), the log curve LUTs made for tonemapping take: mid grey at
// 0.39, 0 to 1 covering about -0.02 to 59.
fn to_logc(x: vec3<f32>) -> vec3<f32> {
    let lg = 0.244161 * log2(5.555556 * max(x, vec3<f32>(0.0)) + 0.047996) / log2(10.0) + 0.386036;
    return select(5.301883 * x + 0.092819, lg, x > vec3<f32>(0.011361));
}

fn srgb_encode(c: vec3<f32>) -> vec3<f32> {
    let x = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    return select(1.055 * pow(x, vec3<f32>(1.0 / 2.4)) - 0.055, x * 12.92, x <= vec3<f32>(0.0031308));
}

fn srgb_decode(c: vec3<f32>) -> vec3<f32> {
    let x = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    return select(pow((x + 0.055) / 1.055, vec3<f32>(2.4)), x / 12.92, x <= vec3<f32>(0.04045));
}

// The brightness of the area a pixel of brightness `lp` at `uv` is in: its four nearest areas,
// bilinearly, each by how many stops it is from the pixel (a much brighter or darker one
// counts little: no halo along a bright edge), the pixel itself a little.
fn area_luma(uv: vec2<f32>, lp: f32) -> f32 {
    let dims = vec2<i32>(textureDimensions(local_tex));
    let t = uv * vec2<f32>(dims) - 0.5;
    let base = floor(t);
    let f = t - base;
    var sum = 0.05 * lp;
    var weights = 0.05;
    for (var k = 0; k < 4; k++) {
        let o = vec2<i32>(k & 1, k >> 1);
        let q = clamp(vec2<i32>(base) + o, vec2<i32>(0), dims - 1);
        let la = textureLoad(local_tex, q, 0).r;
        let b = mix(1.0 - f, f, vec2<f32>(o));
        let st = log2(max(la, 1e-5) / max(lp, 1e-5));
        let w = b.x * b.y * exp(-0.5 * st * st) + 1e-6;
        sum = sum + la * w;
        weights = weights + w;
    }
    return sum / weights;
}

fn curve_at(row: f32, x: f32) -> vec4<f32> {
    let w = f32(textureDimensions(curves).x);
    let u = (clamp(x, 0.0, 1.0) * (w - 1.0) + 0.5) / w;
    return textureSampleLevel(curves, smp, vec2<f32>(u, row), 0.0);
}

fn rgb_to_hsv(c: vec3<f32>) -> vec3<f32> {
    let k = vec4<f32>(0.0, -1.0 / 3.0, 2.0 / 3.0, -1.0);
    let p = mix(vec4<f32>(c.bg, k.wz), vec4<f32>(c.gb, k.xy), step(c.b, c.g));
    let q = mix(vec4<f32>(p.xyw, c.r), vec4<f32>(c.r, p.yzx), step(p.x, c.r));
    let d = q.x - min(q.w, q.y);
    let e = 1.0e-10;
    return vec3<f32>(abs(q.z + (q.w - q.y) / (6.0 * d + e)), d / (q.x + e), q.x);
}

fn hsv_to_rgb(c: vec3<f32>) -> vec3<f32> {
    let p = abs(fract(c.xxx + vec3<f32>(1.0, 2.0 / 3.0, 1.0 / 3.0)) * 6.0 - 3.0);
    return c.z * mix(vec3<f32>(1.0), clamp(p - 1.0, vec3<f32>(0.0), vec3<f32>(1.0)), c.y);
}

// Colour grading on the tonemapped image, as a screen shows it (gamma-encoded): lift, gamma
// and gain, the hue shift, the colour wheel's curves, then the master and channel curves.
fn grade(linear: vec3<f32>) -> vec3<f32> {
    var g = pow(clamp(linear, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(1.0 / 2.2));
    g = params.gain.rgb * (g + params.lift.rgb * (1.0 - g));
    g = pow(max(g, vec3<f32>(0.0)), 1.0 / params.gamma.rgb);
    g = clamp(g, vec3<f32>(0.0), vec3<f32>(1.0));
    let curves_on = params.mix_b.w > 0.5;
    if (params.mix_g.w != 0.0 || curves_on) {
        var hsv = rgb_to_hsv(g);
        hsv.x = hsv.x + params.mix_g.w;
        if (curves_on) {
            let by_hue = curve_at(0.75, fract(hsv.x));
            let luma = dot(g, vec3<f32>(0.2126, 0.7152, 0.0722));
            let by_luma = curve_at(0.75, luma);
            hsv.x = hsv.x + by_hue.x - 0.5;
            hsv.y = clamp(hsv.y * by_hue.y * 2.0 * by_luma.z * 2.0, 0.0, 1.0);
        }
        hsv.x = fract(hsv.x);
        g = hsv_to_rgb(hsv);
    }
    if (curves_on) {
        g = vec3<f32>(curve_at(0.25, g.r).x, curve_at(0.25, g.g).x, curve_at(0.25, g.b).x);
        g = vec3<f32>(curve_at(0.25, g.r).y, curve_at(0.25, g.g).z, curve_at(0.25, g.b).w);
    }
    return pow(clamp(g, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(2.2));
}

fn tonemap_neutral(color: vec3<f32>) -> vec3<f32> {
    let start = 0.76;
    let desat = 0.15;
    let x = min(color.r, min(color.g, color.b));
    var offset = 0.04;
    if (x < 0.08) {
        offset = x - 6.25 * x * x;
    }
    var c = color - offset;
    let peak = max(c.r, max(c.g, c.b));
    if (peak < start) {
        return c;
    }
    let d = 1.0 - start;
    let new_peak = 1.0 - d * d / (peak + d - start);
    c = c * (new_peak / peak);
    let g = 1.0 - 1.0 / (desat * (peak - new_peak) + 1.0);
    return mix(c, vec3<f32>(new_peak), g);
}

fn tonemap_agx(color: vec3<f32>) -> vec3<f32> {
    let inset = mat3x3<f32>(
        vec3<f32>(0.842479062253094, 0.0423282422610123, 0.0423756549057051),
        vec3<f32>(0.0784335999999992, 0.878468636469772, 0.0784336),
        vec3<f32>(0.0792237451477643, 0.0791661274605434, 0.879142973793104),
    );
    let outset = mat3x3<f32>(
        vec3<f32>(1.19687900512017, -0.0528968517574562, -0.0529716355144438),
        vec3<f32>(-0.0980208811401368, 1.15190312990417, -0.0980434501171241),
        vec3<f32>(-0.0990297440797205, -0.0989611768448433, 1.15107367264116),
    );
    let min_ev = -12.47393;
    let max_ev = 4.026069;
    var v = inset * max(color, vec3<f32>(0.0));
    v = clamp(log2(max(v, vec3<f32>(1e-10))), vec3<f32>(min_ev), vec3<f32>(max_ev));
    v = (v - min_ev) / (max_ev - min_ev);
    let x2 = v * v;
    let x4 = x2 * x2;
    v = 15.5 * x4 * x2 - 40.14 * x4 * v + 31.96 * x4 - 6.868 * x2 * v + 0.4298 * x2 + 0.1191 * v - 0.00232;
    v = outset * v;
    return pow(max(v, vec3<f32>(0.0)), vec3<f32>(2.2));
}

fn tonemap_aces(color: vec3<f32>) -> vec3<f32> {
    let input_ = mat3x3<f32>(
        vec3<f32>(0.59719, 0.07600, 0.02840),
        vec3<f32>(0.35458, 0.90834, 0.13383),
        vec3<f32>(0.04823, 0.01566, 0.83777),
    );
    let output_ = mat3x3<f32>(
        vec3<f32>(1.60475, -0.10208, -0.00327),
        vec3<f32>(-0.53108, 1.10813, -0.07276),
        vec3<f32>(-0.07367, -0.00605, 1.07602),
    );
    var v = input_ * color;
    let a = v * (v + 0.0245786) - 0.000090537;
    let b = v * (0.983729 * v + 0.4329510) + 0.238081;
    v = a / b;
    return clamp(output_ * v, vec3<f32>(0.0), vec3<f32>(1.0));
}

// HDR output: how many times brighter than its SDR colour `sdr` (tonemapped from the scene's
// `scene`) a pixel shows, up to `headroom` (the display's peak over paper white). Below the
// SDR picture's highlights it's as the SDR picture has it; through them the scene's own
// brightness takes over, rolled off smoothly towards the peak. The SDR picture keeps its
// colour; this gain, kept in its alpha (log2 over the headroom's), brightens it as it's shown
// (see present.rs), so every pass after (anti-aliasing, sharpening, frame generation) works
// on the SDR picture as before.
fn hdr_gain(scene: vec3<f32>, sdr: vec3<f32>, headroom: f32) -> f32 {
    let w = vec3<f32>(0.2126, 0.7152, 0.0722);
    let s = max(dot(sdr, w), 1e-4);
    let l = max(dot(scene, w), 0.0);
    let rolled = headroom * l / (l + headroom);
    let h = s + smoothstep(0.5, 1.0, s) * max(rolled - s, 0.0);
    return clamp(h / s, 1.0, headroom);
}

@fragment
fn fs_composite(v: FsOut) -> @location(0) vec4<f32> {
    let uv = v.uv * params.uv.xy;
    let src = textureSampleLevel(scene, scene_smp, uv, 0.0);
    var c = src.rgb;
    if (params.uv.w > 0.0) {
        // Red pushed out and blue in, more the further from the centre.
        let d = v.uv - 0.5;
        let shift = d * dot(d, d) * params.uv.w * 0.1;
        c.r = textureSampleLevel(scene, scene_smp, clamp(v.uv - shift, vec2<f32>(0.0), vec2<f32>(1.0)) * params.uv.xy, 0.0).r;
        c.b = textureSampleLevel(scene, scene_smp, clamp(v.uv + shift, vec2<f32>(0.0), vec2<f32>(1.0)) * params.uv.xy, 0.0).b;
    }
    if (params.a.w > 0.0) {
        c = c + textureSampleLevel(bloom_tex, smp, uv, 0.0).rgb * params.a.w * params.bloom.rgb;
    }
    var stops = params.a.x;
    if (params.a.y > 0.5) {
        stops = exposure[0];
    }
    c = c * exp2(stops);
    if (params.local.x > 0.0) {
        // Each area towards a mid grey, by the strength (in stops), within the limit.
        let lp = max(dot(src.rgb, vec3<f32>(0.2126, 0.7152, 0.0722)), 0.0);
        let area = area_luma(uv, lp) * exp2(stops);
        let limit = exp2(params.local.y);
        c = c * pow(clamp(0.18 / max(area, 1e-5), 1.0 / limit, limit), 0.5 * params.local.x);
    }
    // White balance, then contrast around middle grey (in log), saturation and tints.
    c = c * params.balance.rgb;
    if (params.balance.w != 0.0) {
        let lc = log2(max(c, vec3<f32>(1e-6))) - log2(0.18);
        c = exp2(lc * (1.0 + params.balance.w) + log2(0.18));
    }
    let l = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
    c = max(mix(vec3<f32>(l), c, 1.0 + params.shadows.w), vec3<f32>(0.0));
    let t = smoothstep(0.0, 1.0, l / (l + 0.5));
    c = c * mix(params.shadows.rgb, params.highlights.rgb, t);
    let grading = params.mix_r.w > 0.5;
    if (grading) {
        c = max(vec3<f32>(dot(params.mix_r.rgb, c), dot(params.mix_g.rgb, c), dot(params.mix_b.rgb, c)), vec3<f32>(0.0));
    }
    let scene_c = c;
    let mode = u32(params.a.z);
    if (mode == 1u) {
        c = tonemap_neutral(c);
    } else if (mode == 2u) {
        c = tonemap_agx(c);
    } else if (mode == 3u) {
        c = tonemap_aces(c);
    } else if (mode == 4u) {
        // The table in place of a curve, over Neutral by how much of it shows.
        let neutral = tonemap_neutral(c);
        if (params.lut.x > 0.0) {
            c = mix(neutral, lut_at(tonemap_lut, params.lut.x, to_logc(c)), params.lut.y);
        } else {
            c = neutral;
        }
    } else {
        c = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    let headroom = params.local.z;
    var gain = 1.0;
    if (headroom > 1.0) {
        gain = hdr_gain(scene_c, c, headroom);
    }
    if (grading) {
        c = grade(c);
    }
    if (params.lut.z > 0.0) {
        // Colour grading's table: the image as a screen shows it, in and out.
        let looked = srgb_decode(lut_at(grade_lut, params.lut.z, srgb_encode(c)));
        c = mix(c, looked, params.lut.w);
    }
    if (params.highlights.w > 0.0) {
        let d = (v.uv - 0.5) * vec2<f32>(params.uv.z, 1.0);
        let r = length(d) * 1.414;
        let smoothness = max(params.vignette.w, 0.01);
        let f = smoothstep(1.0 - smoothness, 1.0 + smoothness * 0.25, r) * params.highlights.w;
        c = mix(c, params.vignette.rgb, saturate(f));
    }
    var alpha = 1.0;
    if (params.bloom.w > 0.5) {
        alpha = src.a;
    } else if (headroom > 1.0) {
        alpha = log2(gain) / log2(headroom);
    }
    return vec4<f32>(c, alpha);
}
