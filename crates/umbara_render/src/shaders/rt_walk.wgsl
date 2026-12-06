// rt_trace by walking the scene's hierarchy (bvh.rs) in the shader: what every GPU (and the
// browser) traces with. See rt.wgsl.
//
// Its triangles (bvh_tris) are in the world: v0.xyz a corner, v0.w its material (bits); e1.xyz
// and e2.xyz its edges from it, e1.w a cut-out triangle's texture record (bits; 0: none). A
// record (after the triangles): the corners' texture coordinates in v0.xy, v0.zw, e1.xy, and
// where its picture's coverage starts among the materials in e1.z (bits).

struct BvhNode {
    // xyz: the box's low corner, w: its first child or triangle (bits).
    lo: vec4<f32>,
    // xyz: the high corner, w: how many triangles (bits; 0: an inner node).
    hi: vec4<f32>,
};

@group(1) @binding(0) var<storage, read> bvh_nodes: array<BvhNode>;

// Whether the triangle shows where the ray meets it (`w`: the weights of its second and third
// corners): a cut-out one where its picture's coverage says so.
fn rt_shows(t: BvhTri, w: vec2<f32>) -> bool {
    let record = bitcast<u32>(t.e1.w);
    if (record == 0u) {
        return true;
    }
    let r = bvh_tris[record];
    let uv = r.v0.xy * (1.0 - w.x - w.y) + r.v0.zw * w.x + r.e1.xy * w.y;
    return rt_covered(bitcast<u32>(r.e1.z), uv);
}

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
    var met = 0u;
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
                met = k;
                hit.found = true;
                if (any) {
                    break;
                }
            }
        }
        if (any && hit.found) {
            break;
        }
    }
    if (hit.found) {
        let t = bvh_tris[met];
        hit.n = cross(t.e1.xyz, t.e2.xyz);
        hit.material = bitcast<u32>(t.v0.w);
    }
    return hit;
}

