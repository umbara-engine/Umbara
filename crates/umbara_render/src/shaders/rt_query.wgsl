// rt_trace by the GPU's ray-tracing hardware: a ray query against the scene's objects, each
// its mesh's acceleration structure where the object is now (hwrt.rs keeps them). See rt.wgsl.
// The module starts with `enable wgpu_ray_query;` (hwrt.rs puts it there).
//
// The meshes' triangles (bvh_tris), in their own space, each mesh's together: v0.xyz and
// e1.xyz the edges from its first corner; the corners' texture coordinates in v0.w and e1.w
// (the first's), e2.xy and e2.zw.

// An object: where its mesh's triangles start in bvh_tris, its material record, and (cut
// out) where its picture's coverage starts among the materials and how the picture is laid
// (tiling xy, offset zw).
struct RtObject {
    tris: u32,
    material: u32,
    mask: u32,
    cut: u32,
    uv: vec4<f32>,
};

@group(1) @binding(3) var rt_scene: acceleration_structure;
@group(1) @binding(4) var<storage, read> rt_objects: array<RtObject>;

// Whether the object's triangle `p` shows where the ray meets it (`w`: the weights of its
// second and third corners): a cut-out one where its picture's coverage says so.
fn rt_object_shows(o: RtObject, p: u32, w: vec2<f32>) -> bool {
    if (o.cut == 0u) {
        return true;
    }
    let t = bvh_tris[o.tris + p];
    let uv = vec2<f32>(t.v0.w, t.e1.w) * (1.0 - w.x - w.y) + t.e2.xy * w.x + t.e2.zw * w.y;
    return rt_covered(o.mask, uv * o.uv.xy + o.uv.zw);
}

// The nearest triangle the ray meets before `tmax` (with `any`: the first found, for
// shadows). `nodes`: how many objects there are (0: nothing to meet). Cut-out triangles are
// met only where their pictures are: the hardware hands them over as candidates, kept where
// their coverage says.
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
        if (rt_object_shows(rt_objects[c.instance_custom_data], c.primitive_index, c.barycentrics)) {
            rayQueryConfirmIntersection(&q);
        }
    }
    let h = rayQueryGetCommittedIntersection(&q);
    if (h.kind == RAY_QUERY_INTERSECTION_TRIANGLE) {
        let ob = rt_objects[h.instance_custom_data];
        let t = bvh_tris[ob.tris + h.primitive_index];
        // The edges where the object is: its normal, whichever way it's turned or mirrored.
        let m = mat3x3<f32>(h.object_to_world[0], h.object_to_world[1], h.object_to_world[2]);
        hit.t = h.t;
        hit.found = true;
        hit.n = cross(m * t.v0.xyz, m * t.e1.xyz);
        hit.material = ob.material;
    }
    return hit;
}
