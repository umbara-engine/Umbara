// The view's bindings (group 0) and what reads them.

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var<storage, read> lights: array<GpuLight>;
@group(0) @binding(2) var<storage, read> cluster_ranges: array<vec2<u32>>;
@group(0) @binding(3) var<storage, read> cluster_items: array<u32>;
@group(0) @binding(4) var shadow_cascades: texture_depth_2d_array;
@group(0) @binding(5) var shadow_atlas: texture_depth_2d;
@group(0) @binding(6) var shadow_cmp: sampler_comparison;
@group(0) @binding(7) var<storage, read> shadow_tiles: array<ShadowTile>;
// The sky's light on a surface (its irradiance), as nine spherical harmonics.
@group(0) @binding(8) var<uniform> sky_sh: SkySh;
@group(0) @binding(9) var specular_map: texture_cube<f32>;
@group(0) @binding(10) var linear_clamp: sampler;
@group(0) @binding(11) var ao_map: texture_2d<f32>;
@group(0) @binding(12) var probe_maps: texture_cube_array<f32>;
@group(0) @binding(13) var<storage, read> probes: array<GpuProbe>;
// Contact shadows of the sun (white without).
@group(0) @binding(14) var contact_map: texture_2d<f32>;
// The opaque scene behind transparent surfaces (copied before they're drawn): its colour
// and depth.
@group(0) @binding(15) var scene_color_map: texture_2d<f32>;
@group(0) @binding(16) var scene_depth_map: texture_depth_2d;
// A flat mirror's reflection (drawn flipped left to right), for the object that's the mirror.
@group(0) @binding(17) var planar_map: texture_2d<f32>;
// The scene's baked lightmap, for objects with a place in it.
@group(0) @binding(18) var lightmap_map: texture_2d<f32>;
// Realtime global illumination's probes (see ddgi_sample.wgsl).
@group(0) @binding(19) var<uniform> ddgi_grid: DdgiGrid;
@group(0) @binding(20) var<storage, read> ddgi_data: array<f32>;
// The pictures lights shine through (their cookies), a layer each with its mips.
@group(0) @binding(21) var cookie_maps: texture_2d_array<f32>;

struct SkySh {
    c: array<vec4<f32>, 9>,
};

// The sky's light on a surface facing `n` (the cosine-weighted light of the half of the sky
// it faces), from its spherical harmonics.
fn sky_irradiance(n: vec3<f32>) -> vec3<f32> {
    let b = array<f32, 9>(
        0.282095,
        0.488603 * n.y,
        0.488603 * n.z,
        0.488603 * n.x,
        1.092548 * n.x * n.y,
        1.092548 * n.y * n.z,
        0.315392 * (3.0 * n.z * n.z - 1.0),
        1.092548 * n.x * n.z,
        0.546274 * (n.x * n.x - n.y * n.y),
    );
    var e = vec3<f32>(0.0);
    for (var k = 0u; k < 9u; k++) {
        e += sky_sh.c[k].rgb * b[k];
    }
    return max(e, vec3<f32>(0.0));
}

// Light `l`'s cookie at `uv` (0 to 1 across and down it), at mip `lod` (0 sharp, 8 its
// mean): white without one.
fn light_cookie(l: GpuLight, uv: vec2<f32>, lod: f32) -> vec3<f32> {
    let layer = i32(l.cookie.x + 0.5) - 1;
    if (layer < 0) {
        return vec3<f32>(1.0);
    }
    return textureSampleLevel(cookie_maps, linear_clamp, uv, layer, lod).rgb;
}


// The cluster of a pixel: screen tile, then an exponential slice of view depth.
fn cluster_index(frag: vec2<f32>, view_z: f32) -> u32 {
    let counts = vec3<u32>(frame.cluster.xyz);
    let tile = vec2<u32>(frag * frame.viewport.zw * vec2<f32>(counts.xy));
    let d = max(-view_z, frame.planes.x);
    let slice = u32(max(log2(d / frame.planes.x) * frame.cluster.w, 0.0));
    let t = min(tile, counts.xy - vec2<u32>(1u));
    let s = min(slice, counts.z - 1u);
    return t.x + t.y * counts.x + s * counts.x * counts.y;
}

// World position of a pixel from its depth: in the view's space (the projection alone), then
// placed by the view. Not through the inverse of view and projection together: far from the
// world's origin, single precision loses centimetres there and positions shook from frame to
// frame as the camera moved.
fn world_from_depth(uv: vec2<f32>, depth: f32) -> vec3<f32> {
    return (frame.inv_view * vec4<f32>(view_from_depth(uv, depth), 1.0)).xyz;
}

fn view_from_depth(uv: vec2<f32>, depth: f32) -> vec3<f32> {
    let ndc = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth, 1.0);
    let v = frame.inv_proj * ndc;
    return v.xyz / v.w;
}

// The world direction a point of the screen (NDC) looks along, from the eye (perspective).
fn view_ray(ndc: vec2<f32>) -> vec3<f32> {
    let v = frame.inv_proj * vec4<f32>(ndc, 1.0, 1.0);
    return normalize((frame.inv_view * vec4<f32>(v.xyz / v.w, 0.0)).xyz);
}

// ---- The sky, shared by the background, the IBL capture and reflections. ----

fn sky_procedural(dir: vec3<f32>) -> vec3<f32> {
    let sun = -normalize(frame.sun_dir.xyz);
    let sun_col = frame.sun_color.rgb;
    let up = dir.y;
    let air = max(frame.sky.y, 0.0);
    // Rayleigh-like blue, deeper overhead, whiter and brighter at the horizon; the sun's
    // height sets the brightness and warms the horizon at dusk.
    let sun_h = clamp(sun.y, -0.2, 1.0);
    let day = smoothstep(-0.15, 0.25, sun_h);
    let tint = frame.sky_tint.rgb * 2.0;
    let zenith = vec3<f32>(0.18, 0.36, 0.86) * tint * (0.25 + 0.75 * day);
    let warm = mix(vec3<f32>(1.0, 0.45, 0.2), vec3<f32>(0.85, 0.9, 1.0), smoothstep(0.0, 0.35, sun_h));
    let horizon = warm * (0.35 + 0.9 * day) * mix(vec3<f32>(1.0), tint, 0.4);
    let h = pow(saturate(1.0 - max(up, 0.0)), 4.0 / max(air, 0.05));
    var col = mix(zenith, horizon, h);
    // Mie: a glow around the sun.
    let mu = max(dot(dir, sun), 0.0);
    col = col + sun_col * (pow(mu, 8.0) * 0.08 + pow(mu, 64.0) * 0.25) * air;
    // The sun's disc.
    let size = max(frame.sky.z, 0.001);
    let disc = smoothstep(cos(size * 0.5), cos(size * 0.45), mu);
    col = col + sun_col * disc * 40.0 * step(0.0, up + 0.02);
    if (up < 0.0) {
        // Below the horizon the ground's colour, reached smoothly (no seam at the horizon).
        let g = frame.sky_ground.rgb * (0.15 + 0.85 * day);
        col = mix(col, g, smoothstep(0.0, 0.2, -up));
    }
    // The night is not black.
    return col * max(day, 0.02) + vec3<f32>(0.002, 0.003, 0.006);
}

fn sky_gradient(dir: vec3<f32>) -> vec3<f32> {
    let y = dir.y;
    if (y >= 0.0) {
        return mix(frame.gradient_horizon.rgb, frame.gradient_top.rgb, pow(saturate(y), 0.6));
    }
    return mix(frame.gradient_horizon.rgb, frame.gradient_bottom.rgb, pow(saturate(-y), 0.4));
}
