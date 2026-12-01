// Volumetric fog: light scattered towards the eye by fog along each pixel's ray, from the sun
// (through its shadow cascades: shafts of light where it shines between things) and the sky.
// Marched at half resolution into scattered light (rgb) and what still gets through (a); see
// `fog_composite.wgsl` for laying it over the image.

struct VolParams {
    // Width, height, 1/width, 1/height of the fog image.
    size: vec4<f32>,
    // Density (per meter, at the base height), base height, falloff (per meter above it),
    // anisotropy (-1 back to 1 forward scattering).
    fog: vec4<f32>,
    // Tint (rgb); w: how much the sky lights it.
    tint: vec4<f32>,
    // Steps, how far (meters), jitter on, the frame.
    opts: vec4<f32>,
}

@group(1) @binding(0) var<uniform> vp: VolParams;
@group(1) @binding(1) var depth_tex: texture_depth_2d;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_fog(@builtin(vertex_index) i: u32) -> VsOut {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var out: VsOut;
    out.clip = vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
    out.uv = vec2<f32>(uv.x, 1.0 - uv.y);
    return out;
}


// Henyey-Greenstein: how much light turns by the angle whose cosine is `c`.
fn phase(c: f32, g: f32) -> f32 {
    let gg = g * g;
    return (1.0 - gg) / (4.0 * PI * pow(max(1.0 + gg - 2.0 * g * c, 1e-4), 1.5));
}

// Fog density at a height.
fn density(y: f32) -> f32 {
    return vp.fog.x * exp(-vp.fog.z * max(y - vp.fog.y, 0.0));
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

@fragment
fn fs_fog(in: VsOut) -> @location(0) vec4<f32> {
    let full = vec2<i32>(in.uv * frame.viewport.xy);
    let d = textureLoad(depth_tex, full, 0);
    let eye = frame.eye.xyz;
    var end = world_from_depth(in.uv, d);
    let far = d >= 1.0;
    var ray = end - eye;
    if (far) {
        ray = world_from_depth(in.uv, 0.5) - eye;
    }
    let dist = length(ray);
    let dir = ray / max(dist, 1e-4);
    var len = select(dist, vp.opts.y, far);
    len = min(len, vp.opts.y);
    let steps = max(i32(vp.opts.x), 1);
    let step = len / f32(steps);
    var jitter = 0.5;
    if (vp.opts.z > 0.5) {
        let q = in.clip.xy + vp.opts.w * 5.588238;
        jitter = fract(52.9829189 * fract(dot(q, vec2<f32>(0.06711056, 0.00583715))));
    }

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
    var sun_light = vec3<f32>(0.0);
    var to_sun = vec3<f32>(0.0, 1.0, 0.0);
    if (dirs > 0u) {
        sun_light = lights[sun].color.rgb;
        to_sun = -normalize(lights[sun].direction.xyz);
    }
    let ph = phase(dot(to_sun, dir), vp.fog.w);
    // The sky's light: an even sky of radiance L scatters L back (the phase sums to 1 over
    // the sphere); the irradiance map holds about that (what a white surface facing up gives
    // back), averaged with the horizon's.
    let up = textureSampleLevel(irradiance_map, linear_clamp, vec3<f32>(0.0, 1.0, 0.0), 0.0).rgb;
    let side = textureSampleLevel(irradiance_map, linear_clamp, vec3<f32>(1.0, 0.0, 0.0), 0.0).rgb;
    let sky = (up + side) * 0.5 * frame.ambient.y * vp.tint.w;

    var through = 1.0;
    var scatter = vec3<f32>(0.0);
    for (var i = 0; i < steps; i++) {
        let p = eye + dir * step * (f32(i) + jitter);
        let sigma = density(p.y);
        if (sigma <= 0.0) {
            continue;
        }
        var vis = 1.0;
        if (shadowed) {
            vis = sun_visibility(sun, p);
        }
        let light = (sun_light * ph * vis + sky) * vp.tint.rgb;
        // Over the step: what it scatters, dimmed by what it absorbs on the way (energy
        // kept whatever the step's length).
        let fade = exp(-sigma * step);
        scatter = scatter + through * light * (1.0 - fade);
        through = through * fade;
        if (through < 0.003) {
            break;
        }
    }
    return vec4<f32>(scatter, through);
}
