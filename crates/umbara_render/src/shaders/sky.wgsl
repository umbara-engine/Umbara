// The sky behind everything, its capture into the environment cubemap, and the editor's grid.

@group(1) @binding(0) var hdri: texture_2d<f32>;
@group(1) @binding(1) var hdri_sampler: sampler;
// The physical sky: the air's settings, its tables (atmosphere.rs) and the clouds the eye
// sees (rgb their light, a the sky showing through).
@group(1) @binding(2) var<uniform> atmo: AtmoParams;
@group(1) @binding(3) var transmittance_lut: texture_2d<f32>;
@group(1) @binding(4) var sky_view_lut: texture_2d<f32>;
@group(1) @binding(5) var lut_sampler: sampler;
@group(1) @binding(6) var cloud_map: texture_2d<f32>;

// The physical sky: the sky-view table round the eye, the sun's disc through the air, and
// below the horizon the ground lit by the sun, fading into the haze.
fn sky_physical(dir: vec3<f32>) -> vec3<f32> {
    let r = eye_radius(atmo);
    let sun = normalize(atmo.sun.xyz);
    let o = vec3<f32>(0.0, r, 0.0);
    let ground = sphere_near(o, dir, GROUND_KM);
    var lvc = 1.0;
    if (dot(dir.xz, dir.xz) > 1e-8 && dot(sun.xz, sun.xz) > 1e-8) {
        lvc = dot(normalize(dir.xz), normalize(sun.xz));
    }
    let uv = sky_view_uv(r, dir.y, lvc, ground > 0.0);
    let light = atmo.sun_color.rgb;
    var col = textureSampleLevel(sky_view_lut, lut_sampler, uv, 0.0).rgb * light * atmo.air.w;
    if (ground < 0.0) {
        let size = max(atmo.sun_color.w, 0.001);
        let disc = smoothstep(cos(size * 0.5), cos(size * 0.45), dot(dir, sun));
        let through = textureSampleLevel(transmittance_lut, lut_sampler, transmittance_uv(r, dir.y), 0.0).rgb;
        col = col + light * through * disc * 40.0;
    } else {
        let p = o + dir * ground;
        let up = normalize(p);
        let mu = dot(up, sun);
        var sun_t = vec3<f32>(0.0);
        if (mu > 0.0) {
            sun_t = textureSampleLevel(transmittance_lut, lut_sampler, transmittance_uv(GROUND_KM, mu), 0.0).rgb;
        }
        let near_ground = medium_at(0.0, atmo).extinction;
        let seen = exp(-near_ground * min(ground, 300.0));
        // Lit by the sun and, dimly, by the sky.
        let sky_light = textureSampleLevel(sky_view_lut, lut_sampler, sky_view_uv(r, 1.0, 1.0, false), 0.0).rgb * atmo.air.w * ATMO_PI;
        col = col + seen * atmo.ground.rgb / ATMO_PI * light * (sun_t * max(mu, 0.0) + sky_light);
    }
    return col;
}

// The physical sky's light as the clouds leave it, for the cubemap (what lights the scene
// and shows in reflections; the clouds themselves are drawn over the background): greyer
// and dimmer the more they cover.
fn overcast(col: vec3<f32>) -> vec3<f32> {
    let cover = clamp(atmo.clouds.x * min(atmo.clouds.y, 1.0), 0.0, 1.0);
    let grey = vec3<f32>(dot(col, vec3<f32>(0.2126, 0.7152, 0.0722)));
    return mix(col, grey * 0.8, cover * 0.7);
}

fn sky_hdri(dir: vec3<f32>) -> vec3<f32> {
    let r = frame.sky.w;
    let c = cos(r);
    let s = sin(r);
    let d = vec3<f32>(c * dir.x - s * dir.z, dir.y, s * dir.x + c * dir.z);
    let u = atan2(d.x, -d.z) / (2.0 * PI) + 0.5;
    let v = acos(clamp(d.y, -1.0, 1.0)) / PI;
    return textureSampleLevel(hdri, hdri_sampler, vec2<f32>(u, v), 0.0).rgb * frame.sun_dir.w;
}

fn sky_radiance(dir: vec3<f32>) -> vec3<f32> {
    let mode = u32(frame.sky.x);
    if (mode == 0u) {
        return sky_procedural(dir);
    }
    if (mode == 1u) {
        return sky_gradient(dir);
    }
    if (mode == 2u) {
        return sky_hdri(dir);
    }
    if (mode == 4u) {
        return sky_physical(dir);
    }
    return frame.sky_tint.rgb;
}

struct SkyOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) ndc: vec2<f32>,
};

@vertex
fn vs_sky(@builtin(vertex_index) i: u32) -> SkyOut {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    let ndc = uv * 2.0 - 1.0;
    var out: SkyOut;
    // At the far plane: only where nothing was drawn.
    out.clip = vec4<f32>(ndc, 1.0, 1.0);
    out.ndc = ndc;
    return out;
}

@fragment
fn fs_sky(in: SkyOut) -> @location(0) vec4<f32> {
    var dir: vec3<f32>;
    if (frame.eye.w > 0.5) {
        dir = frame.forward.xyz;
    } else {
        // Through the projection, then turned by the view: never a point far off with the
        // eye taken away, which far from the world's origin loses the pixels' directions
        // (the sky shook as the camera moved).
        dir = view_ray(in.ndc);
    }
    var c = sky_radiance(dir);
    if (u32(frame.sky.x) == 4u && atmo.clouds.x > 0.0) {
        let uv = vec2<f32>(in.ndc.x * 0.5 + 0.5, 0.5 - in.ndc.y * 0.5);
        let cl = textureSampleLevel(cloud_map, lut_sampler, uv, 0.0);
        c = c * cl.a + cl.rgb;
    }
    return vec4<f32>(c, 1.0);
}

// ---- Motion: what's behind everything (nothing drawn there) moves as the camera turns. ----

struct SkyMotion {
    @location(0) normal: vec4<f32>,
    @location(1) velocity: vec2<f32>,
};

// Written in the prepass where nothing was drawn: the background's motion, as far away as can
// be (only the camera's turning moves it), so temporal passes don't take it for still (the
// edges of what stands against the sky trailed over it as the camera turned).
@fragment
fn fs_sky_motion(in: SkyOut) -> SkyMotion {
    var out: SkyMotion;
    out.normal = vec4<f32>(0.0, 0.0, 1.0, 1.0);
    out.velocity = vec2<f32>(0.0);
    if (frame.eye.w > 0.5) {
        return out;
    }
    let dir = view_ray(in.ndc);
    let c = frame.clean_view_proj * vec4<f32>(dir, 0.0);
    let p = frame.prev_view_proj * vec4<f32>(dir, 0.0);
    if (c.w > 1e-6 && p.w > 1e-6) {
        out.velocity = (c.xy / c.w - p.xy / p.w) * vec2<f32>(0.5, -0.5);
    }
    return out;
}

// ---- Capture: the sky into the six faces of the environment cubemap. ----

@group(2) @binding(0) var env_out: texture_storage_2d_array<rgba16float, write>;

fn cube_dir(face: u32, uv: vec2<f32>) -> vec3<f32> {
    let p = uv * 2.0 - 1.0;
    switch face {
        case 0u: { return normalize(vec3<f32>(1.0, -p.y, -p.x)); }
        case 1u: { return normalize(vec3<f32>(-1.0, -p.y, p.x)); }
        case 2u: { return normalize(vec3<f32>(p.x, 1.0, p.y)); }
        case 3u: { return normalize(vec3<f32>(p.x, -1.0, -p.y)); }
        case 4u: { return normalize(vec3<f32>(p.x, -p.y, 1.0)); }
        default: { return normalize(vec3<f32>(-p.x, -p.y, -1.0)); }
    }
}

@compute @workgroup_size(8, 8, 1)
fn cs_capture(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(env_out).x;
    if (id.x >= size || id.y >= size) {
        return;
    }
    // The sun's disc is too bright and small for the cubemap's texels: its light comes from
    // the directional light itself.
    let most = vec3<f32>(64.0);
    var c = vec3<f32>(0.0);
    if (u32(frame.sky.x) == 2u) {
        // A picture's detail is finer than the texels: 4 x 4 looks a texel, or what lights
        // the scene would change as the sky turns (a thin line met at some turns, missed at
        // others).
        for (var j = 0u; j < 4u; j++) {
            for (var i = 0u; i < 4u; i++) {
                let at = vec2<f32>(id.xy) + (vec2<f32>(f32(i), f32(j)) + 0.5) / 4.0;
                c += min(sky_radiance(cube_dir(id.z, at / f32(size))), most);
            }
        }
        c /= 16.0;
    } else {
        let uv = (vec2<f32>(id.xy) + 0.5) / f32(size);
        c = min(sky_radiance(cube_dir(id.z, uv)), most);
        if (u32(frame.sky.x) == 4u) {
            c = overcast(c);
        }
    }
    textureStore(env_out, vec2<i32>(id.xy), i32(id.z), vec4<f32>(c, 1.0));
}

// ---- The editor's ground grid. ----

struct GridOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
};

@vertex
fn vs_grid(@builtin(vertex_index) i: u32) -> GridOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0),
    );
    let c = corners[i] * frame.grid.y;
    let world = vec3<f32>(frame.eye.x + c.x, 0.0, frame.eye.z + c.y);
    var out: GridOut;
    var clip = frame.view_proj * vec4<f32>(world, 1.0);
    clip.z = clip.z - 2e-5 * clip.w;
    out.clip = clip;
    out.world = world;
    return out;
}

fn grid_lines(coord: vec2<f32>, step_size: f32) -> f32 {
    let c = coord / step_size;
    let d = max(fwidth(c), vec2<f32>(1e-6));
    let gr = abs(fract(c - 0.5) - 0.5) / d;
    return 1.0 - min(min(gr.x, gr.y), 1.0);
}

@fragment
fn fs_grid(in: GridOut) -> @location(0) vec4<f32> {
    let s = frame.grid.x;
    let p = in.world.xz;
    let minor = grid_lines(p, s);
    let major = grid_lines(p, s * 10.0);
    let dist = length(in.world - frame.eye.xyz);
    let fade = 1.0 - smoothstep(frame.grid.y * 0.35, frame.grid.y * 0.95, dist);
    let w = fwidth(p);
    let on_x = 1.0 - min(abs(p.y) / max(w.y, 1e-6), 1.0);
    let on_z = 1.0 - min(abs(p.x) / max(w.x, 1e-6), 1.0);
    var color = vec3<f32>(frame.grid.z);
    var alpha = max(minor * 0.16, major * 0.32);
    if (on_x > 0.0) {
        color = mix(color, vec3<f32>(0.85, 0.16, 0.16), on_x);
        alpha = max(alpha, on_x * 0.85);
    }
    if (on_z > 0.0) {
        color = mix(color, vec3<f32>(0.16, 0.36, 0.9), on_z);
        alpha = max(alpha, on_z * 0.85);
    }
    alpha = alpha * fade;
    if (alpha < 0.002) {
        discard;
    }
    return vec4<f32>(color, alpha);
}
