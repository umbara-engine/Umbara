// Rays against a scene's bounding volume hierarchy (see bvh.rs): what compute shaders that
// trace rays share. The hierarchy's node count is given by the shader using it (`rt_nodes`).

struct BvhNode {
    // xyz: the box's low corner, w: its first child or triangle (bits).
    lo: vec4<f32>,
    // xyz: the high corner, w: how many triangles (bits; 0: an inner node).
    hi: vec4<f32>,
};

struct BvhTri {
    // xyz: a corner, w: its material (bits).
    v0: vec4<f32>,
    // xyz: an edge from it, w: a cut-out triangle's texture record (bits; 0: none). A record
    // (after the triangles): the corners' texture coordinates in v0.xy, v0.zw, e1.xy, and
    // where its picture's coverage starts among the materials in e1.z (bits).
    e1: vec4<f32>,
    e2: vec4<f32>,
};

struct RtMaterial {
    color: vec4<f32>,
    glow: vec4<f32>,
};

@group(1) @binding(0) var<storage, read> bvh_nodes: array<BvhNode>;
@group(1) @binding(1) var<storage, read> bvh_tris: array<BvhTri>;
@group(1) @binding(2) var<storage, read> bvh_materials: array<RtMaterial>;

struct RtHit {
    t: f32,
    tri: u32,
    found: bool,
};

// How far along the ray meets the triangle (x; -1: it doesn't), and where (yz: the weights of
// its second and third corners).
fn rt_triangle(t: BvhTri, o: vec3<f32>, d: vec3<f32>) -> vec3<f32> {
    let p = cross(d, t.e2.xyz);
    let det = dot(t.e1.xyz, p);
    if (abs(det) < 1e-12) {
        return vec3<f32>(-1.0);
    }
    let inv = 1.0 / det;
    let s = o - t.v0.xyz;
    let u = dot(s, p) * inv;
    if (u < 0.0 || u > 1.0) {
        return vec3<f32>(-1.0);
    }
    let q = cross(s, t.e1.xyz);
    let v = dot(d, q) * inv;
    if (v < 0.0 || u + v > 1.0) {
        return vec3<f32>(-1.0);
    }
    let dist = dot(t.e2.xyz, q) * inv;
    return vec3<f32>(select(-1.0, dist, dist > 1e-4), u, v);
}

// Whether the triangle shows where the ray meets it (`w`: the weights of its second and third
// corners): a cut-out one where its picture's coverage (512 cells a side, 16 a float, as
// bvh.rs packs it) says so.
fn rt_shows(t: BvhTri, w: vec2<f32>) -> bool {
    let record = bitcast<u32>(t.e1.w);
    if (record == 0u) {
        return true;
    }
    let r = bvh_tris[record];
    let uv = r.v0.xy * (1.0 - w.x - w.y) + r.v0.zw * w.x + r.e1.xy * w.y;
    let cell = min(vec2<u32>(fract(uv) * 512.0), vec2<u32>(511u));
    let bit = cell.y * 512u + cell.x;
    let word = bit / 16u;
    let m = bvh_materials[bitcast<u32>(r.e1.z) + word / 8u];
    let i = word % 8u;
    let bits = u32(select(m.glow, m.color, i < 4u)[i % 4u]);
    return ((bits >> (bit % 16u)) & 1u) == 1u;
}

// Where a ray enters a node's box (-1: it misses it before `tmax`).
fn rt_box(n: BvhNode, o: vec3<f32>, inv: vec3<f32>, tmax: f32) -> f32 {
    let a = (n.lo.xyz - o) * inv;
    let b = (n.hi.xyz - o) * inv;
    let near = max(max(max(min(a.x, b.x), min(a.y, b.y)), min(a.z, b.z)), 0.0);
    let far = min(min(min(max(a.x, b.x), max(a.y, b.y)), max(a.z, b.z)), tmax);
    return select(-1.0, near, near <= far);
}

// The nearest triangle the ray meets before `tmax` (with `any`: the first found, for
// shadows). `nodes`: how many the hierarchy has (0: nothing to meet).
fn rt_trace(o: vec3<f32>, d: vec3<f32>, tmax: f32, any: bool, nodes: u32) -> RtHit {
    var hit: RtHit;
    hit.t = tmax;
    hit.found = false;
    if (nodes == 0u) {
        return hit;
    }
    let safe = select(d, sign(d) * 1e-9 + d, abs(d) < vec3<f32>(1e-9));
    let inv = 1.0 / safe;
    var stack: array<u32, 48>;
    var sp = 1u;
    stack[0] = 0u;
    loop {
        if (sp == 0u) {
            break;
        }
        sp = sp - 1u;
        let n = bvh_nodes[stack[sp]];
        if (rt_box(n, o, inv, hit.t) < 0.0) {
            continue;
        }
        let a = bitcast<u32>(n.lo.w);
        let count = bitcast<u32>(n.hi.w);
        if (count == 0u) {
            // The nearer child last, so it's walked first.
            let dl = rt_box(bvh_nodes[a], o, inv, hit.t);
            let dr = rt_box(bvh_nodes[a + 1u], o, inv, hit.t);
            let left_first = dl >= 0.0 && (dr < 0.0 || dl <= dr);
            let first = select(a + 1u, a, left_first);
            let second = select(a, a + 1u, left_first);
            let d_first = select(dr, dl, left_first);
            let d_second = select(dl, dr, left_first);
            if (d_second >= 0.0 && sp < 47u) {
                stack[sp] = second;
                sp = sp + 1u;
            }
            if (d_first >= 0.0 && sp < 47u) {
                stack[sp] = first;
                sp = sp + 1u;
            }
            continue;
        }
        for (var k = a; k < a + count; k++) {
            let tri = bvh_tris[k];
            let m = rt_triangle(tri, o, d);
            let t = m.x;
            if (t > 0.0 && t < hit.t && rt_shows(tri, m.yz)) {
                hit.t = t;
                hit.tri = k;
                hit.found = true;
                if (any) {
                    return hit;
                }
            }
        }
    }
    return hit;
}

// The triangle's normal, facing back along `d`.
fn rt_normal(k: u32, d: vec3<f32>) -> vec3<f32> {
    let t = bvh_tris[k];
    let n = normalize(cross(t.e1.xyz, t.e2.xyz));
    return select(n, -n, dot(n, d) > 0.0);
}

fn rt_material(k: u32) -> RtMaterial {
    return bvh_materials[bitcast<u32>(bvh_tris[k].v0.w)];
}

// Random numbers (PCG), each invocation its own.
var<private> rt_seed: u32;

// A number's bits mixed (PCG's output step): seeds for rt_random apart from each other.
fn rt_hash(x: u32) -> u32 {
    let s = x * 747796405u + 2891336453u;
    let w = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
    return (w >> 22u) ^ w;
}

fn rt_random() -> f32 {
    rt_seed = rt_seed * 747796405u + 2891336453u;
    var w = ((rt_seed >> ((rt_seed >> 28u) + 4u)) ^ rt_seed) * 277803737u;
    w = (w >> 22u) ^ w;
    return f32(w) / 4294967296.0;
}

// A direction round `n`, more of them near it (by the cosine).
fn rt_cosine(n: vec3<f32>) -> vec3<f32> {
    let r = sqrt(rt_random());
    let a = 6.2831853 * rt_random();
    let up = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(n.y) > 0.9);
    let t = normalize(cross(up, n));
    let b = cross(n, t);
    return normalize(t * (r * cos(a)) + b * (r * sin(a)) + n * sqrt(max(0.0, 1.0 - r * r)));
}

// One light's light at `p` (facing `n`): which way to it (xyz) and how far (w), and what a
// matte white surface there gets from it unshadowed, times pi (zero: none). Area lights at a
// random point on them.
struct RtLightSample {
    to: vec4<f32>,
    light: vec3<f32>,
};

fn rt_light_at(l: GpuLight, p: vec3<f32>, n: vec3<f32>, start: vec3<f32>) -> RtLightSample {
    var s: RtLightSample;
    s.light = vec3<f32>(0.0);
    s.to = vec4<f32>(0.0, 1.0, 0.0, 0.0);
    let kind = u32(l.direction.w);
    if (kind == 0u) {
        let ld = -normalize(l.direction.xyz);
        let nol = dot(n, ld);
        if (nol > 0.0) {
            s.to = vec4<f32>(ld, 1e6);
            s.light = l.color.rgb * nol;
        }
        return s;
    }
    var aim = l.position.xyz;
    var scale = 1.0;
    if (kind == 3u || kind == 4u) {
        // A point on the rectangle or disc, its light by the part of the sphere it covers.
        let facing = normalize(l.direction.xyz);
        let right = normalize(l.extra.yzw);
        let up = normalize(cross(facing, right));
        let hw = l.color.w;
        let hh = l.params.x;
        var area = 4.0 * hw * hh;
        if (kind == 4u) {
            let r = sqrt(rt_random());
            let a = 6.2831853 * rt_random();
            aim = l.position.xyz + right * (r * cos(a) * hw) + up * (r * sin(a) * hh);
            area = 3.14159265 * hw * hh;
        } else {
            aim = l.position.xyz + right * ((rt_random() * 2.0 - 1.0) * hw) + up * ((rt_random() * 2.0 - 1.0) * hh);
        }
        let back = normalize(p - aim);
        scale = max(dot(back, facing), 0.0) * area / 3.14159265;
    }
    if (kind == 5u) {
        // A point along the tube: its light a point light's, spread along it.
        aim = l.position.xyz + normalize(l.extra.yzw) * ((rt_random() * 2.0 - 1.0) * l.color.w);
    }
    if (kind >= 6u) {
        // A pyramid or box: within its beam. A box's light comes straight along it, back to
        // its near side.
        let f = normalize(l.direction.xyz);
        let right = normalize(l.extra.yzw);
        let up = normalize(cross(f, right));
        let rel = p - l.position.xyz;
        let z = dot(rel, f);
        var x = abs(dot(rel, right));
        var y = abs(dot(rel, up));
        if (kind == 6u) {
            x = x / max(z, 1e-4);
            y = y / max(z, 1e-4);
        }
        if (z <= 0.0 || x > l.color.w || y > l.params.x || (kind == 7u && z > l.shadow.z)) {
            return s;
        }
        if (kind == 7u) {
            let nol = dot(n, -f);
            if (nol > 0.0) {
                s.to = vec4<f32>(-f, z);
                s.light = l.color.rgb * nol;
            }
            return s;
        }
    }
    let to = aim - start;
    let dist = length(to);
    let ld = to / max(dist, 1e-4);
    let nol = dot(n, ld);
    if (nol <= 0.0 || scale <= 0.0) {
        return s;
    }
    let r = length(l.position.xyz - p) / max(l.position.w, 1e-3);
    let window = saturate(1.0 - r * r * r * r);
    var att = window * window / max(dist * dist, 1e-4) * scale;
    if (kind == 2u) {
        att = att * smoothstep(l.params.x, l.color.w, dot(-ld, normalize(l.direction.xyz)));
    }
    if (att <= 0.0) {
        return s;
    }
    s.to = vec4<f32>(ld, dist - 2e-3);
    s.light = l.color.rgb * nol * att;
    return s;
}

// The direct light at `p` (facing `n`) from the lights (see GpuLight), each seen by a shadow
// ray: what a matte white surface there gets, times pi.
fn rt_direct(p: vec3<f32>, n: vec3<f32>, count: u32, nodes: u32) -> vec3<f32> {
    var c = vec3<f32>(0.0);
    let start = p + n * 2e-3;
    for (var i = 0u; i < count; i++) {
        let s = rt_light_at(rt_lights[i], p, n, start);
        if (any(s.light > vec3<f32>(0.0)) && !rt_trace(start, s.to.xyz, s.to.w, true, nodes).found) {
            c = c + s.light;
        }
    }
    return c;
}

// rt_direct, for many lights: `picks` shadow rays in all, each towards a light chosen by how
// much it gives unshadowed (the rest of the light, estimated from those). Noisier, far
// cheaper where many lights reach: for effects that blend frames over time.
fn rt_direct_sampled(p: vec3<f32>, n: vec3<f32>, count: u32, nodes: u32, picks: u32) -> vec3<f32> {
    let start = p + n * 2e-3;
    var c = vec3<f32>(0.0);
    for (var k = 0u; k < picks; k++) {
        // One pass over the lights keeps one of them, each by its share of the total.
        var total = 0.0;
        var kept: RtLightSample;
        var kept_w = 0.0;
        for (var i = 0u; i < count; i++) {
            let s = rt_light_at(rt_lights[i], p, n, start);
            let w = dot(s.light, vec3<f32>(0.2126, 0.7152, 0.0722));
            if (w <= 0.0) {
                continue;
            }
            total = total + w;
            if (rt_random() * total <= w) {
                kept = s;
                kept_w = w;
            }
        }
        if (kept_w > 0.0 && !rt_trace(start, kept.to.xyz, kept.to.w, true, nodes).found) {
            c = c + kept.light * (total / kept_w);
        }
    }
    return c / f32(max(picks, 1u));
}
