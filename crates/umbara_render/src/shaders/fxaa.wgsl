// FXAA (after Timothy Lottes' FXAA 3.11, quality preset): finds edges by luma contrast,
// walks along them to their ends and blends across, on gamma-encoded colours.

@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var smp: sampler;
// xy: texel size.
@group(0) @binding(2) var<uniform> texel: vec4<f32>;

fn fx_luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.299, 0.587, 0.114));
}

fn lum_at(uv: vec2<f32>) -> f32 {
    return fx_luma(textureSampleLevel(src, smp, uv, 0.0).rgb);
}

const STEPS: array<f32, 12> = array<f32, 12>(1.0, 1.0, 1.0, 1.0, 1.0, 1.5, 2.0, 2.0, 2.0, 2.0, 4.0, 8.0);

@fragment
fn fs_fxaa(v: FsOut) -> @location(0) vec4<f32> {
    let rcp = texel.xy;
    let uv = v.uv;
    let center = textureSampleLevel(src, smp, uv, 0.0);
    let lm = fx_luma(center.rgb);
    let ln = lum_at(uv + vec2<f32>(0.0, -rcp.y));
    let ls = lum_at(uv + vec2<f32>(0.0, rcp.y));
    let le = lum_at(uv + vec2<f32>(rcp.x, 0.0));
    let lw = lum_at(uv + vec2<f32>(-rcp.x, 0.0));
    let rmax = max(lm, max(max(ln, ls), max(le, lw)));
    let rmin = min(lm, min(min(ln, ls), min(le, lw)));
    let range = rmax - rmin;
    if (range < max(0.0312, rmax * 0.125)) {
        return center;
    }
    let lnw = lum_at(uv + vec2<f32>(-rcp.x, -rcp.y));
    let lne = lum_at(uv + vec2<f32>(rcp.x, -rcp.y));
    let lsw = lum_at(uv + vec2<f32>(-rcp.x, rcp.y));
    let lse = lum_at(uv + vec2<f32>(rcp.x, rcp.y));
    // Sub-pixel aliasing: how much the centre stands out from its neighbourhood.
    let avg = (2.0 * (ln + ls + le + lw) + lnw + lne + lsw + lse) / 12.0;
    var subpix = smoothstep(0.0, 1.0, clamp(abs(avg - lm) / range, 0.0, 1.0));
    subpix = subpix * subpix * 0.75;
    // A horizontal edge (between rows) changes going up and down: the second differences
    // down the columns; a vertical one's along the rows.
    let edge_h = abs(lnw + lsw - 2.0 * lw) + 2.0 * abs(ln + ls - 2.0 * lm) + abs(lne + lse - 2.0 * le);
    let edge_v = abs(lnw + lne - 2.0 * ln) + 2.0 * abs(lw + le - 2.0 * lm) + abs(lsw + lse - 2.0 * ls);
    let horizontal = edge_h >= edge_v;
    let l1 = select(lw, ln, horizontal);
    let l2 = select(le, ls, horizontal);
    let g1 = abs(l1 - lm);
    let g2 = abs(l2 - lm);
    let steepest = g1 >= g2;
    let gscaled = 0.25 * max(g1, g2);
    var step_len = select(rcp.x, rcp.y, horizontal);
    var local_avg = 0.5 * (l2 + lm);
    if (steepest) {
        step_len = -step_len;
        local_avg = 0.5 * (l1 + lm);
    }
    var edge_uv = uv;
    if (horizontal) {
        edge_uv.y = edge_uv.y + step_len * 0.5;
    } else {
        edge_uv.x = edge_uv.x + step_len * 0.5;
    }
    let offset = select(vec2<f32>(0.0, rcp.y), vec2<f32>(rcp.x, 0.0), horizontal);
    var uv1 = edge_uv - offset;
    var uv2 = edge_uv + offset;
    var e1 = lum_at(uv1) - local_avg;
    var e2 = lum_at(uv2) - local_avg;
    var done1 = abs(e1) >= gscaled;
    var done2 = abs(e2) >= gscaled;
    for (var i = 0; i < 12; i++) {
        if (done1 && done2) {
            break;
        }
        if (!done1) {
            uv1 = uv1 - offset * STEPS[i];
            e1 = lum_at(uv1) - local_avg;
            done1 = abs(e1) >= gscaled;
        }
        if (!done2) {
            uv2 = uv2 + offset * STEPS[i];
            e2 = lum_at(uv2) - local_avg;
            done2 = abs(e2) >= gscaled;
        }
    }
    var d1: f32;
    var d2: f32;
    if (horizontal) {
        d1 = uv.x - uv1.x;
        d2 = uv2.x - uv.x;
    } else {
        d1 = uv.y - uv1.y;
        d2 = uv2.y - uv.y;
    }
    let dir1 = d1 < d2;
    let dist = min(d1, d2);
    let thickness = d1 + d2;
    let pixel_offset = -dist / thickness + 0.5;
    let center_smaller = lm < local_avg;
    let correct = (select(e2, e1, dir1) < 0.0) != center_smaller;
    var final_offset = select(0.0, pixel_offset, correct);
    final_offset = max(final_offset, subpix);
    var out_uv = uv;
    if (horizontal) {
        out_uv.y = out_uv.y + final_offset * step_len;
    } else {
        out_uv.x = out_uv.x + final_offset * step_len;
    }
    return vec4<f32>(textureSampleLevel(src, smp, out_uv, 0.0).rgb, center.a);
}
