// Decals, projected on the screen: each decal's box is drawn (its inside faces, so it works
// with the camera inside it too); each pixel it covers finds the surface there (from the
// depth image), and if that's inside the box, facing back along the decal's forward (-Z) and
// willing (its object receives decals), takes the decal's picture there, lit by the sun (with
// its shadows), the sky and the lights near it.

struct DecalParams {
    world: mat4x4<f32>,
    inv_world: mat4x4<f32>,
    // Colour (linear) and opacity.
    color: vec4<f32>,
    // x: has a picture, y: how far from facing it still shows (cosine), z: smoothness.
    extra: vec4<f32>,
}

@group(1) @binding(0) var<uniform> dp: DecalParams;
@group(1) @binding(1) var depth_tex: texture_depth_2d;
@group(1) @binding(2) var normal_tex: texture_2d<f32>;
@group(1) @binding(3) var base_tex: texture_2d<f32>;
@group(1) @binding(4) var base_sampler: sampler;

// A unit box's 36 corners (its inside faces turned to the eye: front faces are culled).
fn box_corner(i: u32) -> vec3<f32> {
    let faces = array<vec3<u32>, 12>(
        vec3<u32>(0u, 2u, 1u), vec3<u32>(1u, 2u, 3u),
        vec3<u32>(4u, 5u, 6u), vec3<u32>(5u, 7u, 6u),
        vec3<u32>(0u, 1u, 4u), vec3<u32>(1u, 5u, 4u),
        vec3<u32>(2u, 6u, 3u), vec3<u32>(3u, 6u, 7u),
        vec3<u32>(0u, 4u, 2u), vec3<u32>(2u, 4u, 6u),
        vec3<u32>(1u, 3u, 5u), vec3<u32>(3u, 7u, 5u),
    );
    let tri = faces[i / 3u];
    let k = tri[i % 3u];
    return vec3<f32>(f32(k & 1u), f32((k >> 1u) & 1u), f32((k >> 2u) & 1u)) - 0.5;
}

@vertex
fn vs_decal(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let w = dp.world * vec4<f32>(box_corner(i), 1.0);
    return frame.view_proj * w;
}

// The sun's shadow at a point (one comparison of its cascade).
fn decal_sun_shadow(first: u32, p: vec3<f32>) -> f32 {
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
    return textureSampleCompareLevel(shadow_cascades, shadow_cmp, t.rect.xy + local * t.rect.zw, i32(c), ndc.z - 0.003);
}

// The ambient light a surface facing `n` gets (as the forward pass's `ambient_diffuse`).
fn decal_ambient(n: vec3<f32>) -> vec3<f32> {
    let mode = u32(frame.ambient.x);
    var c: vec3<f32>;
    if (mode == 0u) {
        c = textureSampleLevel(irradiance_map, linear_clamp, n, 0.0).rgb;
    } else if (mode == 1u) {
        if (n.y >= 0.0) {
            c = mix(frame.gradient_horizon.rgb, frame.gradient_top.rgb, n.y);
        } else {
            c = mix(frame.gradient_horizon.rgb, frame.gradient_bottom.rgb, -n.y);
        }
    } else {
        c = frame.ambient_color.rgb;
    }
    return c * frame.ambient.y;
}

@fragment
fn fs_decal(@builtin(position) clip: vec4<f32>) -> @location(0) vec4<f32> {
    let px = vec2<i32>(clip.xy);
    let d = textureLoad(depth_tex, px, 0);
    if (d >= 1.0) {
        discard;
    }
    let packed = textureLoad(normal_tex, px, 0);
    // Its object doesn't receive decals.
    if (packed.a < 0.0) {
        discard;
    }
    let uv = clip.xy * frame.viewport.zw;
    let world = world_from_depth(uv, d);
    let local = (dp.inv_world * vec4<f32>(world, 1.0)).xyz;
    if (any(abs(local) > vec3<f32>(0.5))) {
        discard;
    }
    let n = normalize((frame.inv_view * vec4<f32>(normalize(packed.xyz), 0.0)).xyz);
    // Facing back along the decal's forward (its +Z towards what it lands on).
    let back = normalize((dp.world * vec4<f32>(0.0, 0.0, 1.0, 0.0)).xyz);
    let facing = dot(n, back);
    let fade = smoothstep(dp.extra.y, dp.extra.y + 0.25, facing);
    if (fade <= 0.0) {
        discard;
    }
    var c = dp.color;
    if (dp.extra.x > 0.5) {
        c = c * textureSampleLevel(base_tex, base_sampler, vec2<f32>(local.x + 0.5, 0.5 - local.y), 0.0);
    }
    let alpha = c.a * fade;
    if (alpha <= 0.002) {
        discard;
    }
    // Light: the directional lights (the sun's shadow), the sky, then nearby lights.
    var light = vec3<f32>(0.0);
    let dirs = u32(frame.counts.x);
    for (var i = 0u; i < dirs; i++) {
        let l = lights[i];
        var sh = 1.0;
        if (l.params.y == 0.0) {
            sh = mix(1.0, decal_sun_shadow(0u, world), l.params.z);
        }
        light = light + l.color.rgb * max(dot(n, -normalize(l.direction.xyz)), 0.0) * sh;
    }
    let view_z = (frame.view * vec4<f32>(world, 1.0)).z;
    let range = cluster_ranges[cluster_index(clip.xy, view_z)];
    for (var k = 0u; k < range.y; k++) {
        let l = lights[cluster_items[range.x + k]];
        let to = l.position.xyz - world;
        let dist = length(to);
        let ld = to / max(dist, 1e-4);
        let r = l.position.w;
        let rr = dist / max(r, 1e-3);
        let window = saturate(1.0 - rr * rr * rr * rr);
        var att = window * window / max(dist * dist, 1e-4);
        if (u32(l.direction.w) == 2u) {
            let cd = dot(-ld, normalize(l.direction.xyz));
            att = att * smoothstep(l.params.x, l.color.w, cd);
        }
        light = light + l.color.rgb * att * max(dot(n, ld), 0.0);
    }
    light = light / PI + decal_ambient(n);
    let rgb = c.rgb * light;
    return vec4<f32>(rgb * alpha, alpha);
}
