// Interface text: each glyph a quad of the atlas' distance field, its edge found at any
// size (the median of three channels: sharp corners), with an outline, a shadow and a glow
// from the field around it (the alpha channel: the true distance).

struct Fx {
    // xy: the drawn area's top left (points), zw: its size.
    area: vec4<f32>,
    // rgb: colour (straight sRGB), a: opacity.
    outline: vec4<f32>,
    shadow: vec4<f32>,
    glow: vec4<f32>,
    // x: outline width, y: shadow softness, z: glow size (all of the field's reach, 0 to 1),
    // w: what this pass draws (0 the text, 1 its shadow, 2 its glow).
    p: vec4<f32>,
    // xy: the shadow's offset (points), z: the target is sRGB (1), w: dilation (fake bold).
    q: vec4<f32>,
    // The box a gradient spans (points): left, top, right, bottom.
    gbox: vec4<f32>,
    // xy: the gradient's direction, z: 0 none, 1 linear, 2 radial.
    gdir: vec4<f32>,
    // The mask it's cut to (points): left, top, right, bottom.
    mask: vec4<f32>,
    // x: its corner radius, y: its softness (points), z: there is one (1), w: pixels a point.
    mask_shape: vec4<f32>,
};

@group(0) @binding(0) var<uniform> fx: Fx;
@group(0) @binding(1) var atlas: texture_2d<f32>;
@group(0) @binding(2) var smp: sampler;
// The gradient's colours and opacity along it (straight sRGB).
@group(0) @binding(3) var ramp: texture_2d<f32>;

struct Instance {
    // The quad (points): left, top, right, bottom.
    @location(0) rect: vec4<f32>,
    // Its texels in the atlas (0 to 1).
    @location(1) uv: vec4<f32>,
    // Straight sRGB, 0 to 1.
    @location(2) color: vec4<f32>,
    // x: the baseline (points), y: fake bold, z: fake italic.
    @location(3) extra: vec4<f32>,
};

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) @interpolate(flat) cell: vec4<f32>,
    @location(3) @interpolate(flat) bold: f32,
    @location(4) p: vec2<f32>,
};

@vertex
fn vs_text(@builtin(vertex_index) vi: u32, inst: Instance) -> VsOut {
    let corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
    );
    let c = corners[vi];
    var p = mix(inst.rect.xy, inst.rect.zw, c);
    // Slanted for a fake italic: the top leans right.
    if (inst.extra.z > 0.5) {
        p.x = p.x + (inst.extra.x - p.y) * 0.2;
    }
    let at = p;
    if (fx.p.w > 0.5 && fx.p.w < 1.5) {
        p = p + fx.q.xy;
    }
    let ndc = (p - fx.area.xy) / fx.area.zw * 2.0 - 1.0;
    var o: VsOut;
    o.pos = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
    o.uv = mix(inst.uv.xy, inst.uv.zw, c);
    o.color = inst.color;
    o.cell = inst.uv;
    o.bold = inst.extra.y;
    o.p = at;
    return o;
}

fn to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}

// Straight sRGB colour and coverage, premultiplied as the target wants it.
fn out_color(rgb: vec3<f32>, a: f32) -> vec4<f32> {
    var c = rgb;
    if (fx.q.z > 0.5) {
        c = to_linear(rgb);
    }
    return vec4<f32>(c * a, a);
}

// The gradient's colour where `p` is (white without one).
fn gradient(p: vec2<f32>) -> vec4<f32> {
    let mode = fx.gdir.z;
    if (mode < 0.5) {
        return vec4<f32>(1.0);
    }
    let size = max(fx.gbox.zw - fx.gbox.xy, vec2<f32>(1.0));
    let f = clamp((p - fx.gbox.xy) / size, vec2<f32>(0.0), vec2<f32>(1.0));
    var t = 0.0;
    if (mode < 1.5) {
        let d = fx.gdir.xy;
        t = saturate(dot(f - 0.5, d) / max(abs(d.x) + abs(d.y), 1e-3) + 0.5);
    } else {
        t = saturate(length(f - 0.5) * 2.0);
    }
    return textureSampleLevel(ramp, smp, vec2<f32>(t, 0.5), 0.0);
}

fn sd_round_rect(p: vec2<f32>, rect: vec4<f32>, r: f32) -> f32 {
    let c = (rect.xy + rect.zw) * 0.5;
    let h = (rect.zw - rect.xy) * 0.5;
    let rr = min(r, min(h.x, h.y));
    let q = abs(p - c) - h + rr;
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - rr;
}

// How much of `p` (points) its mask shows: 1 within its rounded rectangle (and its soft
// edge's reach), 0 past it; everything with no mask.
fn masked(p: vec2<f32>, mask: vec4<f32>, shape: vec4<f32>) -> f32 {
    if (shape.z < 0.5) {
        return 1.0;
    }
    let aa = 1.0 / max(shape.w, 1e-3);
    let d = sd_round_rect(p, mask, shape.x);
    return saturate((0.5 * aa - d) / (shape.y + aa));
}

// Texels the atlas' field reaches out and in from an edge (`text::atlas::RANGE`).
const RANGE: f32 = 12.0;

fn median(v: vec3<f32>) -> f32 {
    return max(min(v.r, v.g), min(max(v.r, v.g), v.b));
}

@fragment
fn fs_text(in: VsOut) -> @location(0) vec4<f32> {
    return text(in) * masked(in.p, fx.mask, fx.mask_shape);
}

fn text(in: VsOut) -> vec4<f32> {
    let uv = clamp(in.uv, in.cell.xy, in.cell.zw);
    let s = textureSampleLevel(atlas, smp, uv, 0.0);
    let dilate = fx.q.w + in.bold * 0.06;
    let sd = median(s.rgb) + dilate;
    let true_sd = s.a + dilate;
    // How much the field changes across a pixel: the atlas' texels a pixel covers, over the
    // field's reach. (Not the field's own change, which stops in the middle of a stroke
    // thinner than a pixel or two: its edges went hard there, and a stroke falling between
    // pixels was lost.)
    let texels = fwidth(in.uv) * vec2<f32>(textureDimensions(atlas));
    let w = max(0.5 * (texels.x + texels.y), 1e-3) / (2.0 * RANGE);
    let mode = fx.p.w;
    if (mode > 1.5) {
        // The glow: the field's falloff outside, up to its size.
        let reach = max(fx.p.z, 1e-3) * 0.5;
        let t = saturate((true_sd - (0.5 - reach)) / reach);
        let a = t * t * fx.glow.a * in.color.a;
        return out_color(fx.glow.rgb, a);
    }
    if (mode > 0.5) {
        // The shadow: the shape, softened.
        let soft = max(fx.p.y * 0.5, w);
        let a = smoothstep(0.5 - soft, 0.5 + soft, true_sd) * fx.shadow.a * in.color.a;
        return out_color(fx.shadow.rgb, a);
    }
    let fill = saturate((sd - 0.5) / w + 0.5);
    let color = in.color * gradient(in.p);
    let ow = fx.p.x * 0.5;
    if (ow > 0.0 && fx.outline.a > 0.0) {
        let outer = saturate((sd - (0.5 - ow)) / w + 0.5);
        let rgb = mix(fx.outline.rgb, color.rgb, fill);
        let a = mix(fx.outline.a, color.a, fill) * outer;
        return out_color(rgb, a);
    }
    return out_color(color.rgb, fill * color.a);
}
