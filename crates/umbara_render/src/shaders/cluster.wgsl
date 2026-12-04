// Clustered lights: the view is cut into tiles across the screen and slices in depth; each
// cluster lists the point and spot lights whose sphere of influence touches it, so a pixel
// only evaluates those.

struct ClusterParams {
    inv_proj: mat4x4<f32>,
    view: mat4x4<f32>,
    // xyz: cluster counts, w: lights.
    counts: vec4<u32>,
    // x: near, y: far, z: slices factor (counts.z / log2(far/near)), w: first local light.
    depth: vec4<f32>,
};

// As structs.wgsl has it (its fields' meanings there).
struct GpuLight {
    position: vec4<f32>,
    direction: vec4<f32>,
    color: vec4<f32>,
    params: vec4<f32>,
    shadow: vec4<f32>,
    extra: vec4<f32>,
    cookie: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: ClusterParams;
@group(0) @binding(1) var<storage, read> lights: array<GpuLight>;
@group(0) @binding(2) var<storage, read_write> ranges: array<vec2<u32>>;
@group(0) @binding(3) var<storage, read_write> items: array<u32>;

const MAX_PER_CLUSTER: u32 = 128u;

fn view_point(ndc: vec2<f32>, view_depth: f32) -> vec3<f32> {
    // The point at `ndc` on the plane `view_depth` in front of the eye.
    let near_ = params.inv_proj * vec4<f32>(ndc, 0.0, 1.0);
    let far_ = params.inv_proj * vec4<f32>(ndc, 1.0, 1.0);
    let a = near_.xyz / near_.w;
    let b = far_.xyz / far_.w;
    let t = (-view_depth - a.z) / (b.z - a.z);
    return mix(a, b, t);
}

@compute @workgroup_size(64, 1, 1)
fn cs_assign(@builtin(global_invocation_id) id: vec3<u32>) {
    let c = params.counts;
    let total = c.x * c.y * c.z;
    let index = id.x;
    if (index >= total) {
        return;
    }
    let x = index % c.x;
    let y = (index / c.x) % c.y;
    let z = index / (c.x * c.y);
    let near_ = params.depth.x;
    let d0 = near_ * exp2(f32(z) / params.depth.z);
    let d1 = near_ * exp2(f32(z + 1u) / params.depth.z);
    let n0 = vec2<f32>(f32(x) / f32(c.x), f32(y) / f32(c.y)) * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    let n1 = vec2<f32>(f32(x + 1u) / f32(c.x), f32(y + 1u) / f32(c.y)) * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    var lo = vec3<f32>(1e30);
    var hi = vec3<f32>(-1e30);
    for (var k = 0u; k < 8u; k++) {
        let ndc = vec2<f32>(select(n0.x, n1.x, (k & 1u) != 0u), select(n0.y, n1.y, (k & 2u) != 0u));
        let d = select(d0, d1, (k & 4u) != 0u);
        let p = view_point(ndc, d);
        lo = min(lo, p);
        hi = max(hi, p);
    }
    let first = index * MAX_PER_CLUSTER;
    var count = 0u;
    for (var i = u32(params.depth.w); i < c.w; i++) {
        let l = lights[i];
        let p = (params.view * vec4<f32>(l.position.xyz, 1.0)).xyz;
        let r = l.position.w;
        let q = clamp(p, lo, hi);
        let d = q - p;
        if (dot(d, d) <= r * r && count < MAX_PER_CLUSTER) {
            items[first + count] = i;
            count = count + 1u;
        }
    }
    ranges[index] = vec2<u32>(first, count);
}
