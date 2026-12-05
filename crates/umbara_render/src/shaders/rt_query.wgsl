// rt_trace by the GPU's ray-tracing hardware: a ray query against the scene's triangles in an
// acceleration structure (hwrt.rs builds it from the same triangles bvh.rs keeps). See rt.wgsl.
// The module starts with `enable wgpu_ray_query;` (hwrt.rs puts it there).

@group(1) @binding(3) var rt_scene: acceleration_structure;
// Which of bvh_tris each of the structure's triangles is: first, where each of its two
// geometries' starts (after these two; the opaque triangles', then the cut-out ones'), then the
// triangles' own.
@group(1) @binding(4) var<storage, read> rt_order: array<u32>;

fn rt_index(geometry: u32, primitive: u32) -> u32 {
    return rt_order[2u + rt_order[min(geometry, 1u)] + primitive];
}

// The nearest triangle the ray meets before `tmax` (with `any`: the first found, for
// shadows). `nodes`: how many the hierarchy has (0: nothing to meet). Cut-out triangles are
// met only where their pictures are: the hardware hands them over as candidates, kept where
// rt_shows says.
fn rt_trace(o: vec3<f32>, d: vec3<f32>, tmax: f32, any: bool, nodes: u32) -> RtHit {
    var hit: RtHit;
    hit.t = tmax;
    hit.found = false;
    if (nodes == 0u) {
        return hit;
    }
    var q: ray_query;
    let flags = select(RAY_FLAG_NONE, RAY_FLAG_TERMINATE_ON_FIRST_HIT, any);
    rayQueryInitialize(&q, rt_scene, RayDesc(flags, 0xFFu, 1e-4, tmax, o, d));
    while (rayQueryProceed(&q)) {
        let c = rayQueryGetCandidateIntersection(&q);
        let k = rt_index(c.geometry_index, c.primitive_index);
        if (rt_shows(bvh_tris[k], c.barycentrics)) {
            rayQueryConfirmIntersection(&q);
        }
    }
    let h = rayQueryGetCommittedIntersection(&q);
    if (h.kind == RAY_QUERY_INTERSECTION_TRIANGLE) {
        hit.t = h.t;
        hit.tri = rt_index(h.geometry_index, h.primitive_index);
        hit.found = true;
    }
    return hit;
}
