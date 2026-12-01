// SMAA 1x (Jimenez et al., "SMAA: Enhanced Subpixel Morphological Antialiasing"): luma
// edges, blending weights from the edges' patterns (area and search lookup textures, made by
// `smaa.rs`), and blending with the neighbours. Orthogonal patterns and corner rounding;
// no diagonal detection. Three entry points, built as three modules from the pieces below.

// xy: 1 / size, zw: size.
struct SmaaParams {
    rt: vec4<f32>,
};

const THRESHOLD: f32 = 0.1;
const MAX_SEARCH_STEPS: f32 = 16.0;
const CORNER_ROUNDING_NORM: f32 = 0.25;
const LOCAL_CONTRAST_FACTOR: f32 = 2.0;
const AREATEX_PIXEL: vec2<f32> = vec2<f32>(1.0 / 80.0, 1.0 / 80.0);
const SEARCHTEX_SIZE: vec2<f32> = vec2<f32>(66.0, 33.0);
const SEARCHTEX_PACKED: vec2<f32> = vec2<f32>(64.0, 16.0);

//@@EDGES
@group(0) @binding(0) var color_gamma: texture_2d<f32>;
@group(0) @binding(1) var smp: sampler;
@group(0) @binding(2) var<uniform> params: SmaaParams;

fn sm_luma(uv: vec2<f32>) -> f32 {
    return dot(textureSampleLevel(color_gamma, smp, uv, 0.0).rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
}

@fragment
fn fs_edges(v: FsOut) -> @location(0) vec4<f32> {
    let rt = params.rt;
    let uv = v.uv;
    let l = sm_luma(uv);
    let l_left = sm_luma(uv + vec2<f32>(-rt.x, 0.0));
    let l_top = sm_luma(uv + vec2<f32>(0.0, -rt.y));
    var delta = vec4<f32>(abs(vec2<f32>(l) - vec2<f32>(l_left, l_top)), 0.0, 0.0);
    var edges = step(vec2<f32>(THRESHOLD), delta.xy);
    if (dot(edges, vec2<f32>(1.0)) == 0.0) {
        return vec4<f32>(0.0);
    }
    let l_right = sm_luma(uv + vec2<f32>(rt.x, 0.0));
    let l_bottom = sm_luma(uv + vec2<f32>(0.0, rt.y));
    delta = vec4<f32>(delta.xy, abs(vec2<f32>(l) - vec2<f32>(l_right, l_bottom)));
    var max_delta = max(delta.xy, delta.zw);
    let l_left2 = sm_luma(uv + vec2<f32>(-2.0 * rt.x, 0.0));
    let l_top2 = sm_luma(uv + vec2<f32>(0.0, -2.0 * rt.y));
    let d2 = abs(vec2<f32>(l_left, l_top) - vec2<f32>(l_left2, l_top2));
    max_delta = max(max_delta, d2);
    let final_delta = max(max_delta.x, max_delta.y);
    edges = edges * step(vec2<f32>(final_delta), LOCAL_CONTRAST_FACTOR * delta.xy);
    return vec4<f32>(edges, 0.0, 0.0);
}
//@@WEIGHTS
@group(0) @binding(0) var edges_tex: texture_2d<f32>;
@group(0) @binding(1) var area_tex: texture_2d<f32>;
@group(0) @binding(2) var search_tex: texture_2d<f32>;
@group(0) @binding(3) var linear_smp: sampler;
@group(0) @binding(4) var point_smp: sampler;
@group(0) @binding(5) var<uniform> params: SmaaParams;

fn edge_at(uv: vec2<f32>) -> vec2<f32> {
    return textureSampleLevel(edges_tex, linear_smp, uv, 0.0).rg;
}

fn search_length(e: vec2<f32>, offset: f32) -> f32 {
    var scale = SEARCHTEX_SIZE * vec2<f32>(0.5, -1.0);
    var bias = SEARCHTEX_SIZE * vec2<f32>(offset, 1.0);
    scale = scale + vec2<f32>(-1.0, 1.0);
    bias = bias + vec2<f32>(0.5, -0.5);
    scale = scale / SEARCHTEX_PACKED;
    bias = bias / SEARCHTEX_PACKED;
    return textureSampleLevel(search_tex, point_smp, scale * e + bias, 0.0).r;
}

fn search_x_left(start: vec2<f32>, end: f32) -> f32 {
    var tc = start;
    var e = vec2<f32>(0.0, 1.0);
    for (var i = 0; i < 20; i++) {
        if (!(tc.x > end && e.g > 0.8281 && e.r == 0.0)) {
            break;
        }
        e = edge_at(tc);
        tc = tc - vec2<f32>(2.0, 0.0) * params.rt.xy;
    }
    let offset = -(255.0 / 127.0) * search_length(e, 0.0) + 3.25;
    return params.rt.x * offset + tc.x;
}

fn search_x_right(start: vec2<f32>, end: f32) -> f32 {
    var tc = start;
    var e = vec2<f32>(0.0, 1.0);
    for (var i = 0; i < 20; i++) {
        if (!(tc.x < end && e.g > 0.8281 && e.r == 0.0)) {
            break;
        }
        e = edge_at(tc);
        tc = tc + vec2<f32>(2.0, 0.0) * params.rt.xy;
    }
    let offset = -(255.0 / 127.0) * search_length(e, 0.5) + 3.25;
    return -params.rt.x * offset + tc.x;
}

fn search_y_up(start: vec2<f32>, end: f32) -> f32 {
    var tc = start;
    var e = vec2<f32>(1.0, 0.0);
    for (var i = 0; i < 20; i++) {
        if (!(tc.y > end && e.r > 0.8281 && e.g == 0.0)) {
            break;
        }
        e = edge_at(tc);
        tc = tc - vec2<f32>(0.0, 2.0) * params.rt.xy;
    }
    let offset = -(255.0 / 127.0) * search_length(e.gr, 0.0) + 3.25;
    return params.rt.y * offset + tc.y;
}

fn search_y_down(start: vec2<f32>, end: f32) -> f32 {
    var tc = start;
    var e = vec2<f32>(1.0, 0.0);
    for (var i = 0; i < 20; i++) {
        if (!(tc.y < end && e.r > 0.8281 && e.g == 0.0)) {
            break;
        }
        e = edge_at(tc);
        tc = tc + vec2<f32>(0.0, 2.0) * params.rt.xy;
    }
    let offset = -(255.0 / 127.0) * search_length(e.gr, 0.5) + 3.25;
    return -params.rt.y * offset + tc.y;
}

fn area(dist: vec2<f32>, e1: f32, e2: f32) -> vec2<f32> {
    var tc = vec2<f32>(16.0) * round(4.0 * vec2<f32>(e1, e2)) + dist;
    tc = AREATEX_PIXEL * tc + 0.5 * AREATEX_PIXEL;
    return textureSampleLevel(area_tex, linear_smp, tc, 0.0).rg;
}

@fragment
fn fs_weights(v: FsOut) -> @location(0) vec4<f32> {
    let rt = params.rt;
    let uv = v.uv;
    let pix = uv * rt.zw;
    let o0 = uv.xyxy + rt.xyxy * vec4<f32>(-0.25, -0.125, 1.25, -0.125);
    let o1 = uv.xyxy + rt.xyxy * vec4<f32>(-0.125, -0.25, -0.125, 1.25);
    let o2 = vec4<f32>(o0.xz, o1.yw) + vec4<f32>(-2.0, 2.0, -2.0, 2.0) * rt.xxyy * MAX_SEARCH_STEPS;
    var weights = vec4<f32>(0.0);
    let e = textureSampleLevel(edges_tex, point_smp, uv, 0.0).rg;
    if (e.g > 0.0) {
        // An edge at the top: search left and right.
        var coords = vec4<f32>(search_x_left(o0.xy, o2.x), o1.y, search_x_right(o0.zw, o2.y), 0.0);
        var d = vec2<f32>(coords.x, coords.z);
        let e1 = textureSampleLevel(edges_tex, linear_smp, coords.xy, 0.0).r;
        d = abs(round(rt.zz * d - pix.xx));
        let sqrt_d = sqrt(d);
        let e2 = textureSampleLevel(edges_tex, linear_smp, coords.zy, 0.0, vec2<i32>(1, 0)).r;
        var w = area(sqrt_d, e1, e2);
        coords.y = uv.y;
        // Corners rounded.
        let lr = step(d.xy, d.yx);
        var rounding = (1.0 - CORNER_ROUNDING_NORM) * lr;
        rounding = rounding / (lr.x + lr.y);
        var factor = vec2<f32>(1.0);
        factor.x = factor.x - rounding.x * textureSampleLevel(edges_tex, linear_smp, coords.xy, 0.0, vec2<i32>(0, 1)).r;
        factor.x = factor.x - rounding.y * textureSampleLevel(edges_tex, linear_smp, coords.zy, 0.0, vec2<i32>(1, 1)).r;
        factor.y = factor.y - rounding.x * textureSampleLevel(edges_tex, linear_smp, coords.xy, 0.0, vec2<i32>(0, -2)).r;
        factor.y = factor.y - rounding.y * textureSampleLevel(edges_tex, linear_smp, coords.zy, 0.0, vec2<i32>(1, -2)).r;
        w = w * clamp(factor, vec2<f32>(0.0), vec2<f32>(1.0));
        weights = vec4<f32>(w, weights.zw);
    }
    if (e.r > 0.0) {
        // An edge at the left: search up and down.
        var coords = vec4<f32>(o0.x, search_y_up(o1.xy, o2.z), 0.0, search_y_down(o1.zw, o2.w));
        var d = vec2<f32>(coords.y, coords.w);
        let e1 = textureSampleLevel(edges_tex, linear_smp, coords.xy, 0.0).g;
        d = abs(round(rt.ww * d - pix.yy));
        let sqrt_d = sqrt(d);
        let e2 = textureSampleLevel(edges_tex, linear_smp, coords.xw, 0.0, vec2<i32>(0, 1)).g;
        var w = area(sqrt_d, e1, e2);
        coords.x = uv.x;
        let lr = step(d.xy, d.yx);
        var rounding = (1.0 - CORNER_ROUNDING_NORM) * lr;
        rounding = rounding / (lr.x + lr.y);
        var factor = vec2<f32>(1.0);
        factor.x = factor.x - rounding.x * textureSampleLevel(edges_tex, linear_smp, coords.xy, 0.0, vec2<i32>(1, 0)).g;
        factor.x = factor.x - rounding.y * textureSampleLevel(edges_tex, linear_smp, coords.xw, 0.0, vec2<i32>(1, 1)).g;
        factor.y = factor.y - rounding.x * textureSampleLevel(edges_tex, linear_smp, coords.xy, 0.0, vec2<i32>(-2, 0)).g;
        factor.y = factor.y - rounding.y * textureSampleLevel(edges_tex, linear_smp, coords.xw, 0.0, vec2<i32>(-2, 1)).g;
        w = w * clamp(factor, vec2<f32>(0.0), vec2<f32>(1.0));
        weights = vec4<f32>(weights.xy, w);
    }
    return weights;
}
//@@BLEND
@group(0) @binding(0) var color_linear: texture_2d<f32>;
@group(0) @binding(1) var blend_tex: texture_2d<f32>;
@group(0) @binding(2) var smp: sampler;
@group(0) @binding(3) var<uniform> params: SmaaParams;

@fragment
fn fs_blend(v: FsOut) -> @location(0) vec4<f32> {
    let rt = params.rt;
    let uv = v.uv;
    let off = rt.xyxy * vec4<f32>(1.0, 0.0, 0.0, 1.0) + uv.xyxy;
    var a: vec4<f32>;
    a.x = textureSampleLevel(blend_tex, smp, off.xy, 0.0).a;
    a.y = textureSampleLevel(blend_tex, smp, off.zw, 0.0).g;
    let here = textureSampleLevel(blend_tex, smp, uv, 0.0);
    a.w = here.r;
    a.z = here.b;
    let center = textureSampleLevel(color_linear, smp, uv, 0.0);
    if (dot(a, vec4<f32>(1.0)) < 1e-5) {
        return center;
    }
    let horizontal = max(a.x, a.z) > max(a.y, a.w);
    var offset = vec4<f32>(0.0, a.y, 0.0, -a.w);
    var w = a.yw;
    if (horizontal) {
        offset = vec4<f32>(a.x, 0.0, -a.z, 0.0);
        w = a.xz;
    }
    w = w / dot(w, vec2<f32>(1.0));
    let c = offset * vec4<f32>(rt.xy, rt.xy) + uv.xyxy;
    let color = w.x * textureSampleLevel(color_linear, smp, c.xy, 0.0) + w.y * textureSampleLevel(color_linear, smp, c.zw, 0.0);
    return vec4<f32>(color.rgb, center.a);
}
