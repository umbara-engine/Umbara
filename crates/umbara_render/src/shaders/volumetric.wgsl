// Volumetric fog: what each froxel (see `froxels.wgsl`) holds of fog and of the light it
// scatters towards the eye: from the sun (through its shadow cascades: shafts of light where
// it shines between things; through its cookie: the clouds' shadow), the sky, and the point
// and spot lights of the light clusters it's in (through their shadows). Each frame takes
// another point inside each froxel, blended with last frame's grid where it saw the same
// place, so the grid's coarse steps average out over frames. `fog_composite.wgsl` then adds
// it up along the view and lays it over the image.

@group(1) @binding(0) var<uniform> fp: FogParams;
// Last frame's grid.
@group(1) @binding(1) var history: texture_3d<f32>;
// Per froxel: rgb the light it scatters towards the eye per meter, a how much it dims per
// meter.
@group(1) @binding(2) var scatter_out: texture_storage_3d<rgba16float, write>;

// Henyey-Greenstein: how much light turns by the angle whose cosine is `c`.
fn phase(c: f32, g: f32) -> f32 {
    let gg = g * g;
    return (1.0 - gg) / (4.0 * PI * pow(max(1.0 + gg - 2.0 * g * c, 1e-4), 1.5));
}

// Fog density at a height.
fn density(y: f32) -> f32 {
    return fp.fog.x * exp(-fp.fog.z * max(y - fp.fog.y, 0.0));
}

// Three numbers 0 to 1 that look random, from a froxel's place (pcg3d).
fn froxel_hash(p: vec3<u32>) -> vec3<f32> {
    var v = p * 1664525u + 1013904223u;
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    v = v ^ (v >> vec3<u32>(16u));
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    return vec3<f32>(v >> vec3<u32>(8u)) * (1.0 / 16777216.0);
}

// How much of the sun reaches a point, from its cascades (one comparison: fog blurs it).
fn sun_visibility(first: u32, p: vec3<f32>) -> f32 {
    let d = -(frame.view * vec4<f32>(p, 1.0)).z;
    if (d > frame.counts.w) {
        return 1.0;
    }
    let cascades = u32(frame.counts.z);
    var c = 0u;
    for (var i = 0u; i < cascades; i++) {
        if (d > frame.cascade_splits[i]) {
            c = i + 1u;
        }
    }
    c = min(c, cascades - 1u);
    let t = shadow_tiles[first + c];
    let q = t.view_proj * vec4<f32>(p, 1.0);
    let ndc = q.xyz / q.w;
    let local = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if (any(local < vec2<f32>(0.0)) || any(local > vec2<f32>(1.0)) || ndc.z > 1.0) {
        return 1.0;
    }
    let uv = t.rect.xy + local * t.rect.zw;
    return textureSampleCompareLevel(shadow_cascades, shadow_cmp, uv, i32(c), ndc.z - 0.002);
}

// A directional light's cookie at `p` (the clouds' shadow, for the sun that has them),
// repeating across the world as forward.wgsl has it; white without one.
fn sun_cookie(l: GpuLight, p: vec3<f32>) -> vec3<f32> {
    if (l.cookie.x < 0.5) {
        return vec3<f32>(1.0);
    }
    let f = normalize(l.direction.xyz);
    let right = normalize(l.extra.yzw);
    let up = normalize(cross(f, right));
    let across = vec2<f32>(dot(p, right) / l.cookie.y, -dot(p, up) / l.cookie.z);
    return light_cookie(l, fract(across + 0.5), 0.0);
}

// How much of a point or spot light (or another local light) reaches `p`, from its shadow in
// the atlas (one comparison), as forward.wgsl picks its tile.
fn local_visibility(l: GpuLight, p: vec3<f32>) -> f32 {
    let first = l.params.y;
    if (first < 0.0) {
        return 1.0;
    }
    let kind = u32(l.direction.w);
    var tile = u32(first);
    let to = p - l.position.xyz;
    if (kind == 1u || kind == 5u) {
        // The cube face the point is on: +X, -X, +Y, -Y, +Z, -Z.
        let a = abs(to);
        if (a.x >= a.y && a.x >= a.z) {
            tile = tile + select(1u, 0u, to.x > 0.0);
        } else if (a.y >= a.z) {
            tile = tile + select(3u, 2u, to.y > 0.0);
        } else {
            tile = tile + select(5u, 4u, to.z > 0.0);
        }
    }
    let t = shadow_tiles[tile];
    let q = t.view_proj * vec4<f32>(p, 1.0);
    let ndc = q.xyz / q.w;
    let local = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if (any(local < vec2<f32>(0.0)) || any(local > vec2<f32>(1.0)) || ndc.z > 1.0 || q.w <= 0.0) {
        return 1.0;
    }
    let uv = t.rect.xy + local * t.rect.zw;
    let s = textureSampleCompareLevel(shadow_atlas, shadow_cmp, uv, ndc.z - l.shadow.x * 0.0005);
    return mix(1.0, s, l.params.z);
}

// A pyramid's (6) or box's (7) beam at `p`: 1 inside, 0 outside, as forward.wgsl has it.
fn shaped_beam(l: GpuLight, p: vec3<f32>) -> f32 {
    let f = normalize(l.direction.xyz);
    let right = normalize(l.extra.yzw);
    let up = normalize(cross(f, right));
    let rel = p - l.position.xyz;
    let z = dot(rel, f);
    if (z <= 0.0) {
        return 0.0;
    }
    var x = abs(dot(rel, right));
    var y = abs(dot(rel, up));
    if (u32(l.direction.w) == 6u) {
        x = x / z;
        y = y / z;
    } else if (z > l.shadow.z) {
        return 0.0;
    }
    let ex = 1.0 - smoothstep(l.color.w * 0.98, l.color.w, x);
    let ey = 1.0 - smoothstep(l.params.x * 0.98, l.params.x, y);
    return ex * ey;
}

// The light a local light scatters towards the eye at `p` (before the fog's density and
// tint): its light there, by the phase function for the turn from it to `dir` (the view's
// direction). `near`: no nearer than this to the light (half the froxel's size: what's in
// the froxel shares the light through it, and a point next to the light would flicker).
fn local_light(l: GpuLight, p: vec3<f32>, dir: vec3<f32>, near: f32) -> vec3<f32> {
    let kind = u32(l.direction.w);
    let to = l.position.xyz - p;
    let dist = length(to);
    let ld = to / max(dist, 1e-4);
    // Inverse square, brought smoothly to 0 at the range.
    let r = dist / max(l.position.w, 1e-3);
    let window = saturate(1.0 - r * r * r * r);
    var att = window * window / max(dist * dist, near * near);
    if (kind == 2u) {
        att = att * smoothstep(l.params.x, l.color.w, dot(-ld, normalize(l.direction.xyz)));
    } else if (kind == 3u || kind == 4u) {
        // A rectangle or disc, seen from afar: its radiance (colour / pi) over its area, as
        // much as it faces the point.
        let facing = max(dot(-ld, normalize(l.direction.xyz)), 0.0);
        let area = select(4.0, PI, kind == 4u) * l.color.w * l.params.x;
        att = att * facing * area / PI;
    } else if (kind == 6u) {
        att = att * shaped_beam(l, p);
    } else if (kind == 7u) {
        // A box's light goes straight, as strong all through it.
        att = window * window * shaped_beam(l, p);
    }
    if (att <= 0.0) {
        return vec3<f32>(0.0);
    }
    var to_light = ld;
    if (kind == 7u) {
        to_light = -normalize(l.direction.xyz);
    }
    let vis = local_visibility(l, p);
    return l.color.rgb * att * vis * phase(dot(to_light, dir), fp.fog.w);
}

// The light the fog at `p` scatters towards the eye (looking along `dir`), before its
// density and tint. `frag`: where it is on the screen (pixels), for its light cluster.
fn in_scattered(p: vec3<f32>, dir: vec3<f32>, frag: vec2<f32>, view_z: f32, near: f32) -> vec3<f32> {
    // The sun: the directional light with the cascades, else the first.
    let dirs = u32(frame.counts.x);
    var sun = 0u;
    var shadowed = false;
    for (var i = 0u; i < dirs; i++) {
        if (lights[i].params.y == 0.0) {
            sun = i;
            shadowed = true;
            break;
        }
    }
    var light = vec3<f32>(0.0);
    if (dirs > 0u) {
        let l = lights[sun];
        let to_sun = -normalize(l.direction.xyz);
        var vis = 1.0;
        if (shadowed) {
            vis = sun_visibility(sun, p);
        }
        light = l.color.rgb * sun_cookie(l, p) * phase(dot(to_sun, dir), fp.fog.w) * vis;
    }
    // The sky's light: an even sky of radiance L scatters L back (the phase sums to 1 over
    // the sphere); the irradiance map holds about that (what a white surface facing up gives
    // back), averaged with the horizon's.
    let up = sky_irradiance(vec3<f32>(0.0, 1.0, 0.0));
    let side = sky_irradiance(vec3<f32>(1.0, 0.0, 0.0));
    light = light + (up + side) * 0.5 * frame.ambient.y * fp.tint.w;
    // Point and spot lights, those of the light cluster the point is in.
    if (fp.opts.x > 0.0) {
        let range = cluster_ranges[cluster_index(frag, view_z)];
        var local = vec3<f32>(0.0);
        for (var k = 0u; k < range.y; k++) {
            local = local + local_light(lights[cluster_items[range.x + k]], p, dir, near);
        }
        light = light + local * fp.opts.x;
    }
    return light;
}

@compute @workgroup_size(4, 4, 4)
fn cs_inject(@builtin(global_invocation_id) id: vec3<u32>) {
    let dims = vec3<u32>(fp.grid.xyz);
    if (any(id >= dims)) {
        return;
    }
    let n = vec3<f32>(dims);
    // This frame's point in the froxel: a different one each frame (each froxel starting
    // elsewhere, stepping by the R3 sequence), which the blend with last frame's averages.
    let j = fract(froxel_hash(id) + fp.opts.y * vec3<f32>(0.8191725, 0.6710436, 0.5497005));
    let uv = (vec2<f32>(id.xy) + j.xy) / n.xy;
    let w = (f32(id.z) + j.z) / n.z;
    let near = fp.slices.x;
    let far = fp.slices.y;
    let ray = froxel_ray(uv);
    let d = slice_depth(w, near, far);
    let pv = ray_point(ray, d);
    let p = (fp.inv_view * vec4<f32>(pv, 1.0)).xyz;
    let dir = normalize((fp.inv_view * vec4<f32>(ray.b - ray.a, 0.0)).xyz);
    let sigma = density(p.y);
    var v = vec4<f32>(0.0);
    if (sigma > 0.0) {
        // The froxel's size: its slice's thickness, or its width there if wider.
        let thick = slice_depth(f32(id.z + 1u) / n.z, near, far) - slice_depth(f32(id.z) / n.z, near, far);
        let wide = length(ray_point(froxel_ray(uv + vec2<f32>(1.0 / n.x, 0.0)), d) - pv);
        let frag = uv * frame.viewport.xy;
        let light = in_scattered(p, dir, frag, pv.z, max(thick, wide) * 0.5);
        v = vec4<f32>(sigma * fp.tint.rgb * light, sigma);
    }
    // Last frame's, where it saw the froxel's middle (not outside its grid).
    if (fp.grid.w > 0.5) {
        let mid = ray_point(
            froxel_ray((vec2<f32>(id.xy) + 0.5) / n.xy),
            slice_depth((f32(id.z) + 0.5) / n.z, near, far),
        );
        let q = (fp.reproject * vec4<f32>(mid, 1.0)).xyz;
        let clip = fp.prev_proj * vec4<f32>(q, 1.0);
        let depth = -q.z;
        if (clip.w > 0.0 && depth >= fp.slices.z && depth <= fp.slices.w) {
            let ndc = clip.xy / clip.w;
            let at = vec3<f32>(
                ndc.x * 0.5 + 0.5,
                0.5 - ndc.y * 0.5,
                depth_slice(depth, fp.slices.z, fp.slices.w),
            );
            if (all(at >= vec3<f32>(0.0)) && all(at <= vec3<f32>(1.0))) {
                let old = textureSampleLevel(history, linear_clamp, at, 0.0);
                v = mix(v, old, fp.opts.z);
            }
        }
    }
    textureStore(scatter_out, id, v);
}
