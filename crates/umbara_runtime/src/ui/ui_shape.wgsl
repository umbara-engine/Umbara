// Interface effects on a rounded rectangle (a UI element's shape): its shadow, glow, the
// picture behind it (blurred, or seen through liquid glass), its fill (a colour, times a
// gradient), an inner shadow and an outline, each from the rectangle's signed distance,
// antialiased.

struct Globals {
    // xy: the drawn area's top left (points), zw: its size.
    area: vec4<f32>,
    // Where the game's picture behind shows (points): xy, size.
    backdrop: vec4<f32>,
    // x: the target is sRGB (1), y: the picture's mip levels (the first as it is, each next
    // half as big and blurred), z: there is one (1), w: pixels a point.
    misc: vec4<f32>,
    // The mask it's cut to (points): left, top, right, bottom.
    mask: vec4<f32>,
    // x: its corner radius, y: its softness (points), z: there is one (1), w: pixels a point.
    mask_shape: vec4<f32>,
};

@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var blurred: texture_2d<f32>;
@group(0) @binding(2) var smp: sampler;
// The gradients' colours and opacity along them (straight sRGB), a row each.
@group(0) @binding(3) var ramps: texture_2d<f32>;

struct Instance {
    // The shape (points): left, top, right, bottom.
    @location(0) rect: vec4<f32>,
    // The quad drawn (the shape and its effects' reach).
    @location(1) quad: vec4<f32>,
    // x: corner radius, y: outline width, z: shadow softness, w: shadow spread.
    @location(2) shape: vec4<f32>,
    @location(3) fill0: vec4<f32>,
    @location(4) fill1: vec4<f32>,
    // x, y: the gradient's direction; z: 0 none, 1 linear, 2 radial; w: its ramp's row.
    @location(5) gradient: vec4<f32>,
    @location(6) outline: vec4<f32>,
    @location(7) shadow: vec4<f32>,
    // xy: the shadow's offset, z: glow size, w: inner shadow size (points).
    @location(8) sizes: vec4<f32>,
    @location(9) glow: vec4<f32>,
    @location(10) inner: vec4<f32>,
    // x: backdrop (0 none, 1 blur, 2 glass), y: blur radius (points), z: saturation,
    // w: tint amount.
    @location(11) backdrop: vec4<f32>,
    @location(12) tint: vec4<f32>,
    // x: the layers drawn (bits: 1 shadow, 2 glow, 4 backdrop, 8 fill, 16 inner shadow,
    // 32 outline), y: opacity, z: outline placement (-1 inside, 0 centred, 1 outside),
    // w: glass, where the light comes from (radians round from the right, 90 degrees above).
    @location(13) flags: vec4<f32>,
    // Glass: x how far its rim bends what's behind (points), y the rim's width (points),
    // z the colours' split (0 to 1), w its highlight (0 to 1).
    @location(14) glass: vec4<f32>,
};

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) p: vec2<f32>,
    @location(1) @interpolate(flat) rect: vec4<f32>,
    @location(2) @interpolate(flat) shape: vec4<f32>,
    @location(3) @interpolate(flat) fill0: vec4<f32>,
    @location(4) @interpolate(flat) fill1: vec4<f32>,
    @location(5) @interpolate(flat) gradient: vec4<f32>,
    @location(6) @interpolate(flat) outline: vec4<f32>,
    @location(7) @interpolate(flat) shadow: vec4<f32>,
    @location(8) @interpolate(flat) sizes: vec4<f32>,
    @location(9) @interpolate(flat) glow: vec4<f32>,
    @location(10) @interpolate(flat) inner: vec4<f32>,
    @location(11) @interpolate(flat) backdrop: vec4<f32>,
    @location(12) @interpolate(flat) tint: vec4<f32>,
    @location(13) @interpolate(flat) flags: vec4<f32>,
    @location(14) @interpolate(flat) glass: vec4<f32>,
};

@vertex
fn vs_shape(@builtin(vertex_index) vi: u32, i: Instance) -> VsOut {
    let corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
    );
    let p = mix(i.quad.xy, i.quad.zw, corners[vi]);
    let ndc = (p - g.area.xy) / g.area.zw * 2.0 - 1.0;
    var o: VsOut;
    o.pos = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
    o.p = p;
    o.rect = i.rect;
    o.shape = i.shape;
    o.fill0 = i.fill0;
    o.fill1 = i.fill1;
    o.gradient = i.gradient;
    o.outline = i.outline;
    o.shadow = i.shadow;
    o.sizes = i.sizes;
    o.glow = i.glow;
    o.inner = i.inner;
    o.backdrop = i.backdrop;
    o.tint = i.tint;
    o.flags = i.flags;
    o.glass = i.glass;
    return o;
}

// The rounded rectangle's signed distance (negative inside).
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

// Which way the rounded rectangle's edge nearest `p` faces (out of it).
fn round_rect_normal(p: vec2<f32>, rect: vec4<f32>, r: f32) -> vec2<f32> {
    let c = (rect.xy + rect.zw) * 0.5;
    let h = (rect.zw - rect.xy) * 0.5;
    let rr = min(r, min(h.x, h.y));
    let rel = p - c;
    let s = select(vec2<f32>(-1.0), vec2<f32>(1.0), rel >= vec2<f32>(0.0));
    let q = abs(rel) - h + rr;
    if (q.x > 0.0 && q.y > 0.0) {
        return s * normalize(q);
    }
    if (q.x > q.y) {
        return vec2<f32>(s.x, 0.0);
    }
    return vec2<f32>(0.0, s.y);
}

// What's behind at `uv`, as blurred as `px` pixels (the chain's first level as it is).
fn behind(uv: vec2<f32>, px: f32) -> vec3<f32> {
    let lod = clamp(log2(max(px, 1.0)), 0.0, g.misc.y - 1.0);
    return textureSampleLevel(blurred, smp, uv, lod).rgb;
}

fn to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}

fn to_srgb(c: vec3<f32>) -> vec3<f32> {
    let x = max(c, vec3<f32>(0.0));
    return select(1.055 * pow(x, vec3<f32>(1.0 / 2.4)) - 0.055, x * 12.92, x <= vec3<f32>(0.0031308));
}

// A straight sRGB colour, linear (blended in linear light, then as the target wants).
fn lin(c: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(to_linear(c.rgb), c.a);
}

// `top` (premultiplied) over `under`.
fn over(top: vec4<f32>, under: vec4<f32>) -> vec4<f32> {
    return top + under * (1.0 - top.a);
}

fn layer(c: vec4<f32>, a: f32) -> vec4<f32> {
    let k = c.a * saturate(a);
    return vec4<f32>(c.rgb * k, k);
}

fn has(flags: f32, bit: u32) -> bool {
    return (u32(flags) & bit) != 0u;
}

@fragment
fn fs_shape(in: VsOut) -> @location(0) vec4<f32> {
    let p = in.p;
    let r = in.shape.x;
    let d = sd_round_rect(p, in.rect, r);
    let aa = max(fwidth(d), 1e-3);
    let coverage = saturate(0.5 - d / aa);
    var out = vec4<f32>(0.0);
    let bits = in.flags.x;
    // The shadow: the shape moved, grown and softened.
    if (has(bits, 1u) && in.shadow.a > 0.0) {
        let ds = sd_round_rect(p - in.sizes.xy, in.rect, r) - in.shape.w;
        let soft = max(in.shape.z, aa);
        let a = 1.0 - smoothstep(-soft, soft, ds);
        out = over(layer(lin(in.shadow), a), out);
    }
    // The glow: light falling off around it.
    if (has(bits, 2u) && in.glow.a > 0.0 && in.sizes.z > 0.0) {
        let t = saturate(1.0 - max(d, 0.0) / in.sizes.z);
        out = over(layer(lin(in.glow), t * t), out);
    }
    // What's behind: blurred, or seen through liquid glass.
    if (has(bits, 4u) && in.backdrop.x > 0.5 && g.misc.z > 0.5 && coverage > 0.0) {
        let uv = (p - g.backdrop.xy) / g.backdrop.zw;
        let px = in.backdrop.y * g.misc.w;
        var c = vec3<f32>(0.0);
        var light = vec3<f32>(0.0);
        if (in.backdrop.x > 1.5) {
            // Liquid glass: a slab with a rounded rim. Across the rim (0 at the edge, 1 where
            // it's flat) the surface curves like a quarter circle; what's behind is bent along
            // its slope, out towards (or, bending back, in from) the edge, each colour a
            // little more than the last.
            let h = (in.rect.zw - in.rect.xy) * 0.5;
            let rim = clamp(in.glass.y, 1.0, max(min(h.x, h.y), 1.0));
            // The rim's own rounding, at least as round as it is wide: smooth inside corners.
            let rr = max(r, rim);
            let dl = sd_round_rect(p, in.rect, rr);
            let x = saturate(-dl / rim);
            let n = round_rect_normal(p, in.rect, rr);
            let k = 1.0 - x;
            let bend = 1.0 - sqrt(max(1.0 - k * k, 0.0));
            let shift = n * in.glass.x * bend / g.backdrop.zw;
            let split = in.glass.z * 0.35;
            c = vec3<f32>(
                behind(uv + shift * (1.0 + split), px).r,
                behind(uv + shift, px).g,
                behind(uv + shift * (1.0 - split), px).b,
            );
            // The light on it: a thin bright edge, brightest where it faces the light (and,
            // softer, the other way: light through the glass), and a sheen across the rim.
            let l = vec2<f32>(cos(in.flags.w), -sin(in.flags.w));
            let facing = pow(saturate(dot(n, l)), 2.0) + 0.45 * pow(saturate(dot(n, -l)), 2.0);
            let inside = -d;
            let edge = 1.0 - smoothstep(0.0, 1.25 + aa, inside);
            let near = 1.0 - smoothstep(0.0, rim * 0.35 + aa, inside);
            let hl = in.glass.w;
            light = vec3<f32>(hl * (edge * (0.35 + 0.65 * facing) + near * facing * 0.35));
            // Thicker glass at the rim: a touch brighter there.
            light = light + vec3<f32>(0.05 * hl) * bend;
        } else {
            c = behind(uv, px);
        }
        let grey = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
        c = max(mix(vec3<f32>(grey), c, in.backdrop.z), vec3<f32>(0.0));
        c = mix(c, to_linear(in.tint.rgb), in.backdrop.w);
        c = c + light;
        // tint.a: how much of it shows (its groups' alpha).
        out = over(vec4<f32>(c, 1.0) * coverage * in.tint.a, out);
    }
    // The fill: a colour, times a gradient's.
    if (has(bits, 8u)) {
        var c = in.fill0;
        let mode = in.gradient.z;
        if (mode > 0.5) {
            let size = in.rect.zw - in.rect.xy;
            let local = (p - in.rect.xy) / max(size, vec2<f32>(1.0));
            var t = 0.0;
            if (mode < 1.5) {
                let dir = in.gradient.xy;
                t = saturate(dot(local - 0.5, dir) / max(abs(dir.x) + abs(dir.y), 1e-3) + 0.5);
            } else {
                t = saturate(length(local - 0.5) * 2.0);
            }
            let rows = f32(textureDimensions(ramps).y);
            c = c * textureSampleLevel(ramps, smp, vec2<f32>(t, (in.gradient.w + 0.5) / rows), 0.0);
        }
        out = over(layer(lin(c), coverage), out);
    }
    // The inner shadow: darkness along its inside edges, moved by the shadow's offset.
    if (has(bits, 16u) && in.inner.a > 0.0 && in.sizes.w > 0.0) {
        let di = sd_round_rect(p - in.sizes.xy * 0.5, in.rect, r);
        let a = (1.0 - smoothstep(0.0, in.sizes.w, -di)) * coverage;
        out = over(layer(lin(in.inner), a), out);
    }
    // The outline: a band along its edge, inside, centred on it or outside.
    if (has(bits, 32u) && in.outline.a > 0.0 && in.shape.y > 0.0) {
        let w = in.shape.y;
        let centre = in.flags.z * w * 0.5;
        let band = abs(d - centre) - w * 0.5;
        let a = saturate(0.5 - band / aa);
        out = over(layer(lin(in.outline), a), out);
    }
    out = out * in.flags.y * masked(p, g.mask, g.mask_shape);
    if (g.misc.x < 0.5) {
        // Not an sRGB target: written as sRGB numbers, premultiplied.
        let a = max(out.a, 1e-6);
        out = vec4<f32>(to_srgb(out.rgb / a) * a, out.a);
    }
    return out;
}
