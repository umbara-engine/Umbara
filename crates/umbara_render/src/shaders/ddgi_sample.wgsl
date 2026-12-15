// Realtime global illumination (see ddgi.rs): a grid of probes over the scene, each with the
// light arriving at it (nine colours of spherical harmonics) and how far it sees in each
// direction (an 8 × 8 octahedral map of the mean distance and its square). A point is lit by
// the eight probes round it, each weighted by where the point is between them, by whether it
// faces the probe and by whether the probe sees it (Chebyshev's bound on its distances), so
// light doesn't leak through walls. The shader using it declares `ddgi_grid` (a `DdgiGrid`,
// structs.wgsl) and `ddgi_data`: every probe's light (27 numbers each), then every probe's
// distances (two numbers a texel).


const DDGI_DEPTH: u32 = 8u;

// A direction as a place on the octahedral map (0 to 1), and back.
fn ddgi_oct(d: vec3<f32>) -> vec2<f32> {
    let n = d / (abs(d.x) + abs(d.y) + abs(d.z));
    var p = n.xy;
    if (n.z < 0.0) {
        p = (vec2<f32>(1.0) - abs(n.yx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), n.xy >= vec2<f32>(0.0));
    }
    return p * 0.5 + vec2<f32>(0.5);
}

fn ddgi_oct_dir(uv: vec2<f32>) -> vec3<f32> {
    let p = uv * 2.0 - vec2<f32>(1.0);
    var n = vec3<f32>(p.x, p.y, 1.0 - abs(p.x) - abs(p.y));
    if (n.z < 0.0) {
        let xy = (vec2<f32>(1.0) - abs(n.yx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), n.xy >= vec2<f32>(0.0));
        n = vec3<f32>(xy, n.z);
    }
    return normalize(n);
}

fn ddgi_basis(d: vec3<f32>) -> array<f32, 9> {
    return array<f32, 9>(
        0.282095,
        0.488603 * d.y,
        0.488603 * d.z,
        0.488603 * d.x,
        1.092548 * d.x * d.y,
        1.092548 * d.y * d.z,
        0.315392 * (3.0 * d.z * d.z - 1.0),
        1.092548 * d.x * d.z,
        0.546274 * (d.x * d.x - d.y * d.y),
    );
}

// Where the probes' distances start in `ddgi_data` (after their light).
fn ddgi_depth_base() -> u32 {
    let n = vec3<u32>(ddgi_grid.counts.xyz);
    return n.x * n.y * n.z * 27u;
}

fn ddgi_index(c: vec3<i32>) -> u32 {
    let n = vec3<i32>(ddgi_grid.counts.xyz);
    return u32(c.x + c.y * n.x + c.z * n.x * n.y);
}

// The light at `p` (facing `n`) from the probes round it: rgb, and w above 0 where there are.
fn ddgi_irradiance(p: vec3<f32>, n: vec3<f32>) -> vec4<f32> {
    let spacing = ddgi_grid.origin.w;
    let counts = vec3<i32>(ddgi_grid.counts.xyz);
    if (spacing <= 0.0 || counts.x < 2) {
        return vec4<f32>(0.0);
    }
    // Moved off the surface a little, so the probes behind it don't count it as hidden.
    let at = p + n * (spacing * 0.2);
    let f = (at - ddgi_grid.origin.xyz) / spacing;
    let base = clamp(vec3<i32>(floor(f)), vec3<i32>(0), counts - vec3<i32>(2));
    let t = clamp(f - vec3<f32>(base), vec3<f32>(0.0), vec3<f32>(1.0));
    if (any(f < vec3<f32>(-0.5)) || any(f > vec3<f32>(counts) - vec3<f32>(0.5))) {
        return vec4<f32>(0.0);
    }
    let b = ddgi_basis(n);
    var sum = vec3<f32>(0.0);
    var weights = 0.0;
    for (var c = 0u; c < 8u; c++) {
        let off = vec3<i32>(i32(c & 1u), i32((c >> 1u) & 1u), i32((c >> 2u) & 1u));
        let cell = base + off;
        let probe = ddgi_grid.origin.xyz + vec3<f32>(cell) * spacing;
        let tri = mix(vec3<f32>(1.0) - t, t, vec3<f32>(off));
        var w = tri.x * tri.y * tri.z;
        let to = probe - at;
        let dist = length(to);
        let dir = to / max(dist, 1e-4);
        // Facing the probe (softly: light wraps round).
        let face = (dot(dir, n) + 1.0) * 0.5;
        w = w * (face * face + 0.2);
        // Whether the probe sees the point: Chebyshev's bound on its distances that way.
        let i = ddgi_index(cell);
        let uv = ddgi_oct(-dir);
        let texel = min(vec2<u32>(uv * f32(DDGI_DEPTH)), vec2<u32>(DDGI_DEPTH - 1u));
        let at = ddgi_depth_base() + (i * DDGI_DEPTH * DDGI_DEPTH + texel.y * DDGI_DEPTH + texel.x) * 2u;
        let m = vec2<f32>(ddgi_data[at], ddgi_data[at + 1u]);
        if (dist > m.x) {
            let variance = abs(m.y - m.x * m.x);
            let d = dist - m.x;
            let cheb = variance / (variance + d * d);
            w = w * max(cheb * cheb * cheb, 0.0);
        }
        w = max(w, 1e-5);
        var c3 = vec3<f32>(0.0);
        for (var k = 0u; k < 9u; k++) {
            let o = i * 27u + k * 3u;
            c3 = c3 + vec3<f32>(ddgi_data[o], ddgi_data[o + 1u], ddgi_data[o + 2u]) * b[k];
        }
        sum = sum + max(c3, vec3<f32>(0.0)) * w;
        weights = weights + w;
    }
    return vec4<f32>(sum / max(weights, 1e-5), 1.0);
}

// The light in per-pixel global illumination's cache (gi_cache.wgsl) at `p` facing `n`,
// `coarser` levels bigger than its smallest cells, when `ddgi_data` is its buffer (w 0: no
// cell there, or one with no light yet). `eye`: where its cells are measured from.
fn gi_cache_cell(p: vec3<f32>, n: vec3<f32>, eye: vec3<f32>, coarser: u32) -> vec4<f32> {
    let k = gi_cell_key(p, n, eye, coarser);
    for (var i = 0u; i < 8u; i++) {
        let slot = (k.x + i) % GI_CELLS;
        if (bitcast<u32>(ddgi_data[slot * 2u]) == k.y) {
            let at = GI_CELLS_AT + slot * 12u;
            if (ddgi_data[at + 7u] > 0.0) {
                return vec4<f32>(ddgi_data[at + 8u], ddgi_data[at + 9u], ddgi_data[at + 10u], 1.0);
            }
            break;
        }
    }
    return vec4<f32>(0.0);
}

// The cache's light at `p` facing `n`, as ambient light: its cell's, or while that has none
// (or there's none: glass, which rays go through) the bigger ones' round it facing its way,
// or with none of those either the biggest round it facing any way, each by how near its way
// is to `n` (w 0: none at all).
fn gi_cache_light(p: vec3<f32>, n: vec3<f32>, eye: vec3<f32>) -> vec4<f32> {
    for (var coarser = 0u; coarser <= 4u; coarser += 2u) {
        let c = gi_cache_cell(p, n, eye, coarser);
        if (c.w > 0.0) {
            return c;
        }
    }
    var sum = vec3<f32>(0.0);
    var weight = 0.0;
    for (var f = 0u; f < 6u; f++) {
        let axis = vec3<f32>(f32(f / 2u == 0u), f32(f / 2u == 1u), f32(f / 2u == 2u)) * select(1.0, -1.0, f % 2u == 1u);
        let c = gi_cache_cell(p, axis, eye, 4u);
        if (c.w > 0.0) {
            let w = max(dot(n, axis), 0.0) + 0.25;
            sum += c.rgb * w;
            weight += w;
        }
    }
    if (weight > 0.0) {
        return vec4<f32>(sum / weight, 1.0);
    }
    return vec4<f32>(0.0);
}
