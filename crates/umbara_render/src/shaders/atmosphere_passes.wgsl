// The atmosphere's tables, the clouds' noise, the clouds the eye sees and their shadows
// (see atmosphere.rs). Each entry point binds only what it reads.

@group(0) @binding(0) var<uniform> atmo: AtmoParams;
@group(0) @binding(1) var transmittance_lut: texture_2d<f32>;
@group(0) @binding(2) var multi_lut: texture_2d<f32>;
@group(0) @binding(3) var lut_sampler: sampler;
@group(0) @binding(4) var out_2d: texture_storage_2d<rgba16float, write>;
@group(0) @binding(5) var sky_view_lut: texture_2d<f32>;
@group(0) @binding(6) var shape_noise: texture_3d<f32>;
@group(0) @binding(7) var detail_noise: texture_3d<f32>;
@group(0) @binding(8) var noise_sampler: sampler;
@group(0) @binding(9) var out_3d: texture_storage_3d<rgba8unorm, write>;
@group(0) @binding(10) var<uniform> cloud_view: CloudView;

struct CloudView {
    inv_view: mat4x4<f32>,
    inv_proj: mat4x4<f32>,
    // xyz: the eye (m); w: 1 for an orthographic camera.
    eye: vec4<f32>,
    // Shadows: the sun's right and up across its light, and where it goes; w: the meters
    // the shadow map covers, its strength, its noise's frequency.
    right: vec4<f32>,
    up: vec4<f32>,
    forward: vec4<f32>,
};

fn transmittance_to_top(r: f32, mu: f32) -> vec3<f32> {
    // Into the ground: none.
    let o = vec3<f32>(0.0, r, 0.0);
    let d = vec3<f32>(sqrt(max(1.0 - mu * mu, 0.0)), mu, 0.0);
    if (sphere_near(o, d, GROUND_KM) > 0.0) {
        return vec3<f32>(0.0);
    }
    return textureSampleLevel(transmittance_lut, lut_sampler, transmittance_uv(r, mu), 0.0).rgb;
}

fn multi_at(r: f32, mu_sun: f32) -> vec3<f32> {
    return textureSampleLevel(multi_lut, lut_sampler, multi_uv(r, mu_sun), 0.0).rgb;
}

@compute @workgroup_size(8, 8)
fn cs_transmittance(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(out_2d);
    if (id.x >= size.x || id.y >= size.y) {
        return;
    }
    let uv = (vec2<f32>(id.xy) + 0.5) / vec2<f32>(size);
    let rm = transmittance_r_mu(uv);
    let o = vec3<f32>(0.0, rm.x, 0.0);
    let d = vec3<f32>(sqrt(max(1.0 - rm.y * rm.y, 0.0)), rm.y, 0.0);
    let t_max = max(sphere_far(o, d, TOP_KM), 0.0);
    let n = 40;
    let dt = t_max / f32(n);
    var depth = vec3<f32>(0.0);
    for (var i = 0; i < n; i = i + 1) {
        let p = o + d * ((f32(i) + 0.5) * dt);
        depth = depth + medium_at(length(p) - GROUND_KM, atmo).extinction * dt;
    }
    textureStore(out_2d, id.xy, vec4<f32>(exp(-depth), 1.0));
}

// Light scattered once more and more, as a factor of what's scattered once (isotropic, from
// every direction round each point).
@compute @workgroup_size(8, 8)
fn cs_multi(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(out_2d);
    if (id.x >= size.x || id.y >= size.y) {
        return;
    }
    let uv = (vec2<f32>(id.xy) + 0.5) / vec2<f32>(size);
    let mu_sun = uv.x * 2.0 - 1.0;
    let r = GROUND_KM + clamp(uv.y, 0.002, 0.998) * (TOP_KM - GROUND_KM);
    let sun = vec3<f32>(sqrt(max(1.0 - mu_sun * mu_sun, 0.0)), mu_sun, 0.0);
    let o = vec3<f32>(0.0, r, 0.0);
    var lum = vec3<f32>(0.0);
    var fms = vec3<f32>(0.0);
    let n_dirs = 8;
    for (var i = 0; i < n_dirs; i = i + 1) {
        for (var j = 0; j < n_dirs; j = j + 1) {
            let ct = 1.0 - 2.0 * (f32(i) + 0.5) / f32(n_dirs);
            let st = sqrt(max(1.0 - ct * ct, 0.0));
            let phi = 2.0 * ATMO_PI * (f32(j) + 0.5) / f32(n_dirs);
            let d = vec3<f32>(st * cos(phi), ct, st * sin(phi));
            let ground = sphere_near(o, d, GROUND_KM);
            var t_max = sphere_far(o, d, TOP_KM);
            if (ground > 0.0) {
                t_max = ground;
            }
            let steps = 20;
            let dt = max(t_max, 0.0) / f32(steps);
            var through = vec3<f32>(1.0);
            var l = vec3<f32>(0.0);
            var f = vec3<f32>(0.0);
            for (var s = 0; s < steps; s = s + 1) {
                let p = o + d * ((f32(s) + 0.3) * dt);
                let pr = length(p);
                let m = medium_at(pr - GROUND_KM, atmo);
                let ext = max(m.extinction, vec3<f32>(1e-7));
                let scat = m.rayleigh + vec3<f32>(m.mie);
                let sample_t = exp(-ext * dt);
                let sun_t = transmittance_to_top(pr, dot(p / pr, sun));
                let source = sun_t * scat * (1.0 / (4.0 * ATMO_PI));
                l = l + through * (source - source * sample_t) / ext;
                f = f + through * (scat - scat * sample_t) / ext;
                through = through * sample_t;
            }
            if (ground > 0.0) {
                let p = o + d * ground;
                let up = normalize(p);
                let sun_t = transmittance_to_top(length(p), dot(up, sun));
                l = l + through * sun_t * max(dot(up, sun), 0.0) * atmo.ground.rgb / ATMO_PI;
            }
            lum = lum + l;
            fms = fms + f;
        }
    }
    let count = f32(n_dirs * n_dirs);
    lum = lum / count;
    fms = fms / count;
    let psi = lum / max(vec3<f32>(1.0) - fms, vec3<f32>(1e-3));
    textureStore(out_2d, id.xy, vec4<f32>(psi, 1.0));
}

// The sky round the eye, for a sun of unit light.
@compute @workgroup_size(8, 8)
fn cs_sky_view(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(out_2d);
    if (id.x >= size.x || id.y >= size.y) {
        return;
    }
    let uv = (vec2<f32>(id.xy) + 0.5) / vec2<f32>(size);
    let r = eye_radius(atmo);
    let angles = sky_view_angles(r, uv);
    let ct = angles.x;
    let st = sqrt(max(1.0 - ct * ct, 0.0));
    let cp = clamp(angles.y, -1.0, 1.0);
    let sp = sqrt(max(1.0 - cp * cp, 0.0));
    let sun_y = clamp(normalize(atmo.sun.xyz).y, -1.0, 1.0);
    let sun = vec3<f32>(sqrt(max(1.0 - sun_y * sun_y, 0.0)), sun_y, 0.0);
    let d = vec3<f32>(st * cp, ct, st * sp);
    let o = vec3<f32>(0.0, r, 0.0);
    let ground = sphere_near(o, d, GROUND_KM);
    var t_max = sphere_far(o, d, TOP_KM);
    if (ground > 0.0) {
        t_max = ground;
    }
    let c = dot(d, sun);
    let rp = rayleigh_phase(c);
    let mp = mie_phase(c, atmo.air.z);
    let steps = 32;
    var through = vec3<f32>(1.0);
    var l = vec3<f32>(0.0);
    var t_prev = 0.0;
    for (var s = 0; s < steps; s = s + 1) {
        // Denser near the eye.
        let k = (f32(s) + 0.5) / f32(steps);
        let t = max(t_max, 0.0) * k * k;
        let dt = t - t_prev;
        t_prev = t;
        let p = o + d * t;
        let pr = length(p);
        let m = medium_at(pr - GROUND_KM, atmo);
        let ext = max(m.extinction, vec3<f32>(1e-7));
        let mu_s = dot(p / pr, sun);
        let sun_t = transmittance_to_top(pr, mu_s);
        let source = sun_t * (m.rayleigh * rp + vec3<f32>(m.mie * mp))
            + multi_at(pr, mu_s) * (m.rayleigh + vec3<f32>(m.mie));
        let sample_t = exp(-ext * dt);
        l = l + through * (source - source * sample_t) / ext;
        through = through * sample_t;
    }
    textureStore(out_2d, id.xy, vec4<f32>(l, 1.0));
}

// ---- The clouds' noise: tiling Perlin-Worley shapes and Worley detail. ----

fn hash3(p: vec3<u32>) -> vec3<f32> {
    var v = p * 1664525u + 1013904223u;
    v.x = v.x + v.y * v.z;
    v.y = v.y + v.z * v.x;
    v.z = v.z + v.x * v.y;
    v = v ^ (v >> vec3<u32>(16u));
    v.x = v.x + v.y * v.z;
    v.y = v.y + v.z * v.x;
    v.z = v.z + v.x * v.y;
    return vec3<f32>(v & vec3<u32>(0xffffffu)) / f32(0xffffff);
}

fn wrap_cell(c: vec3<i32>, n: i32) -> vec3<u32> {
    return vec3<u32>(((c % n) + n) % n);
}

// Worley (cells): 1 at a cell's point, falling off between; tiling every `n` cells.
fn worley(p: vec3<f32>, n: i32) -> f32 {
    let q = p * f32(n);
    let cell = vec3<i32>(floor(q));
    let f = fract(q);
    var best = 1.0;
    for (var x = -1; x <= 1; x = x + 1) {
        for (var y = -1; y <= 1; y = y + 1) {
            for (var z = -1; z <= 1; z = z + 1) {
                let o = vec3<i32>(x, y, z);
                let point = vec3<f32>(o) + hash3(wrap_cell(cell + o, n));
                best = min(best, length(point - f));
            }
        }
    }
    return 1.0 - clamp(best, 0.0, 1.0);
}

fn grad(c: vec3<i32>, n: i32, f: vec3<f32>) -> f32 {
    let g = hash3(wrap_cell(c, n) + vec3<u32>(7u, 131u, 977u)) * 2.0 - 1.0;
    return dot(normalize(g + vec3<f32>(1e-4)), f);
}

// Perlin (gradients): -1 to 1, tiling every `n` cells.
fn perlin(p: vec3<f32>, n: i32) -> f32 {
    let q = p * f32(n);
    let c = vec3<i32>(floor(q));
    let f = fract(q);
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let a = mix(
        mix(grad(c, n, f), grad(c + vec3<i32>(1, 0, 0), n, f - vec3<f32>(1.0, 0.0, 0.0)), u.x),
        mix(grad(c + vec3<i32>(0, 1, 0), n, f - vec3<f32>(0.0, 1.0, 0.0)), grad(c + vec3<i32>(1, 1, 0), n, f - vec3<f32>(1.0, 1.0, 0.0)), u.x),
        u.y,
    );
    let b = mix(
        mix(grad(c + vec3<i32>(0, 0, 1), n, f - vec3<f32>(0.0, 0.0, 1.0)), grad(c + vec3<i32>(1, 0, 1), n, f - vec3<f32>(1.0, 0.0, 1.0)), u.x),
        mix(grad(c + vec3<i32>(0, 1, 1), n, f - vec3<f32>(0.0, 1.0, 1.0)), grad(c + vec3<i32>(1, 1, 1), n, f - vec3<f32>(1.0, 1.0, 1.0)), u.x),
        u.y,
    );
    return mix(a, b, u.z) * 1.4;
}

fn worley_fbm(p: vec3<f32>, n: i32) -> f32 {
    return worley(p, n) * 0.625 + worley(p, n * 2) * 0.25 + worley(p, n * 4) * 0.125;
}

fn spread(v: f32, lo: f32, hi: f32) -> f32 {
    return clamp((v - lo) / (hi - lo), 0.0, 1.0);
}

@compute @workgroup_size(4, 4, 4)
fn cs_shape_noise(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(out_3d);
    if (any(id >= size)) {
        return;
    }
    let p = (vec3<f32>(id) + 0.5) / vec3<f32>(size);
    let pfbm = clamp(
        (perlin(p, 4) * 0.5 + perlin(p, 8) * 0.25 + perlin(p, 16) * 0.125) * 0.5 + 0.5,
        0.0,
        1.0,
    );
    // Perlin-Worley: billowy Perlin, carved by cells. Each spread over 0 to 1 (they keep to
    // a narrow band round the middle as they are).
    let pw = clamp(remap(pfbm, worley_fbm(p, 4) - 1.0, 1.0, 0.0, 1.0), 0.0, 1.0);
    textureStore(
        out_3d,
        id,
        vec4<f32>(
            spread(pw, 0.55, 0.78),
            spread(worley_fbm(p, 4), 0.25, 0.72),
            spread(worley_fbm(p, 8), 0.25, 0.72),
            spread(worley_fbm(p, 16), 0.25, 0.72),
        ),
    );
}

@compute @workgroup_size(4, 4, 4)
fn cs_detail_noise(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(out_3d);
    if (any(id >= size)) {
        return;
    }
    let p = (vec3<f32>(id) + 0.5) / vec3<f32>(size);
    textureStore(
        out_3d,
        id,
        vec4<f32>(
            spread(worley_fbm(p, 2), 0.25, 0.72),
            spread(worley_fbm(p, 4), 0.25, 0.72),
            spread(worley_fbm(p, 8), 0.25, 0.72),
            1.0,
        ),
    );
}

// ---- The clouds. ----

// How dense the clouds are at `p` (world metres): 0 outside them. `detail`: their edges
// worn by the finer noise (not for the light's march).
fn cloud_density(p: vec3<f32>, detail: bool) -> f32 {
    let coverage = atmo.clouds.x;
    let base = atmo.clouds.z;
    let thickness = max(atmo.clouds.w, 1.0);
    let h = (p.y - base) / thickness;
    if (h <= 0.0 || h >= 1.0 || coverage <= 0.001) {
        return 0.0;
    }
    // Carried along by the wind.
    let wp = vec3<f32>(p.x - atmo.wind.x, p.y, p.z - atmo.wind.y);
    // Where there are clouds: a large, slow pattern, more of it with more coverage (about as
    // much of the sky as the coverage asks).
    let w = textureSampleLevel(shape_noise, noise_sampler, vec3<f32>(wp.x / 16000.0, 0.37, wp.z / 16000.0), 0.0);
    let field = spread(w.r * 0.6 + w.g * 0.4, 0.15, 0.85);
    let m = clamp((field - (1.0 - coverage) * 0.85) / 0.3, 0.0, 1.0);
    if (m <= 0.0) {
        return 0.0;
    }
    // Round bottoms, tops thinning out.
    let profile = clamp(remap(h, 0.0, 0.12, 0.0, 1.0), 0.0, 1.0)
        * clamp(remap(h, 0.3, 1.0, 1.0, 0.0), 0.0, 1.0);
    let s = textureSampleLevel(shape_noise, noise_sampler, wp / 3600.0, 0.0);
    let fbm = s.g * 0.625 + s.b * 0.25 + s.a * 0.125;
    let shape = clamp(remap(s.r, (fbm - 1.0) * 0.6, 1.0, 0.0, 1.0), 0.0, 1.0);
    // Broken into heaps, but for an overcast sky.
    let solid = mix(0.6, 0.9, smoothstep(0.7, 1.0, coverage));
    var d = clamp(remap(shape * profile, 1.0 - m * solid, 1.0, 0.0, 1.0), 0.0, 1.0) * m;
    if (detail && d > 0.0) {
        let dn = textureSampleLevel(detail_noise, noise_sampler, wp / 800.0, 0.0).rgb;
        let dfbm = dn.r * 0.625 + dn.g * 0.25 + dn.b * 0.125;
        // Wispy below, billowy above.
        let e = mix(dfbm, 1.0 - dfbm, clamp(h * 4.0, 0.0, 1.0));
        d = clamp(remap(d, e * 0.35, 1.0, 0.0, 1.0), 0.0, 1.0);
    }
    return d * max(atmo.clouds.y, 0.0);
}

// Their extinction (per metre) at full density.
const CLOUD_EXTINCTION: f32 = 0.04;
// The sunlight the clouds send on (their phase functions' sum, for light scattered many
// times): white as paper in the sun.
const CLOUD_SUN: f32 = 5.0;

fn sky_view_at(dir: vec3<f32>) -> vec3<f32> {
    let r = eye_radius(atmo);
    let sun = normalize(atmo.sun.xyz);
    let o = vec3<f32>(0.0, r, 0.0);
    let hits_ground = sphere_near(o, dir, GROUND_KM) > 0.0;
    var lvc = 1.0;
    let a = dir.xz;
    let b = sun.xz;
    if (dot(a, a) > 1e-8 && dot(b, b) > 1e-8) {
        lvc = dot(normalize(a), normalize(b));
    }
    let uv = sky_view_uv(r, dir.y, lvc, hits_ground);
    return textureSampleLevel(sky_view_lut, lut_sampler, uv, 0.0).rgb;
}

fn ign(p: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(dot(p, vec2<f32>(0.06711056, 0.00583715))));
}

// The clouds the eye sees through each pixel: their light (rgb) and how much of the sky
// still shows through them (a).
@compute @workgroup_size(8, 8)
fn cs_clouds(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(out_2d);
    if (id.x >= size.x || id.y >= size.y) {
        return;
    }
    let uv = (vec2<f32>(id.xy) + 0.5) / vec2<f32>(size);
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let v = cloud_view.inv_proj * vec4<f32>(ndc, 1.0, 1.0);
    var dir = normalize((cloud_view.inv_view * vec4<f32>(v.xyz / v.w, 0.0)).xyz);
    if (cloud_view.eye.w > 0.5) {
        dir = normalize(cloud_view.forward.xyz);
    }
    let eye = cloud_view.eye.xyz;
    let base = atmo.clouds.z;
    let top = base + max(atmo.clouds.w, 1.0);
    var t0 = 0.0;
    var t1 = 0.0;
    if (eye.y < base) {
        if (dir.y <= 0.0) {
            textureStore(out_2d, id.xy, vec4<f32>(0.0, 0.0, 0.0, 1.0));
            return;
        }
        t0 = (base - eye.y) / dir.y;
        t1 = (top - eye.y) / dir.y;
    } else if (eye.y > top) {
        if (dir.y >= 0.0) {
            textureStore(out_2d, id.xy, vec4<f32>(0.0, 0.0, 0.0, 1.0));
            return;
        }
        t0 = (top - eye.y) / dir.y;
        t1 = (base - eye.y) / dir.y;
    } else if (dir.y > 0.0) {
        t1 = (top - eye.y) / dir.y;
    } else if (dir.y < 0.0) {
        t1 = (base - eye.y) / dir.y;
    } else {
        t1 = 20000.0;
    }
    // Far away they fade into the haze.
    let reach = 60000.0;
    if (t0 > reach) {
        textureStore(out_2d, id.xy, vec4<f32>(0.0, 0.0, 0.0, 1.0));
        return;
    }
    t1 = min(t1, t0 + 20000.0);
    let steps = 64;
    let dt = (t1 - t0) / f32(steps);
    let jitter = ign(vec2<f32>(id.xy) + 5.588 * (atmo.wind.w % 64.0));
    let sun = normalize(atmo.sun.xyz);
    let cos_sun = dot(dir, sun);
    let gain = atmo.air.w;
    // The sun's light where the clouds are (reddened at dusk), and the sky's from above and
    // round about (the sky as the eye sees it); below, the ground's light, bounced up.
    let r_cloud = GROUND_KM + (base + 0.5 * (top - base)) * 0.001;
    let sun_light = atmo.sun_color.rgb * transmittance_to_top(r_cloud, sun.y);
    let sky_up = sky_view_at(vec3<f32>(0.0, 1.0, 0.0));
    let sky_side = sky_view_at(normalize(vec3<f32>(-sun.x, 0.1, -sun.z) + vec3<f32>(0.0, 1e-4, 0.0)));
    let sky_light = (sky_up * 0.6 + sky_side * 0.4) * atmo.sun_color.rgb * gain;
    let ground_light = atmo.ground.rgb * (sun_light * max(sun.y, 0.0) / ATMO_PI + sky_light * 0.5);
    // Light scattered many times: octaves, each weaker, less forward and reaching further
    // (Wrenninge's approximation), so that the clouds' shaded sides aren't black.
    var phases = array<f32, 4>();
    for (var o = 0; o < 4; o = o + 1) {
        let c = pow(0.5, f32(o));
        phases[o] = mix(hg(cos_sun, 0.8 * c), hg(cos_sun, -0.3 * c), 0.3);
    }
    var through = 1.0;
    var light = vec3<f32>(0.0);
    for (var i = 0; i < steps; i = i + 1) {
        let t = t0 + (f32(i) + jitter) * dt;
        let p = eye + dir * t;
        let d = cloud_density(p, true);
        if (d > 0.002) {
            // Towards the sun: how much of its light gets here.
            var od = 0.0;
            var reach_l = 0.0;
            for (var k = 0; k < 6; k = k + 1) {
                let step = 60.0 * f32(k + 1);
                let q = p + sun * (reach_l + step * 0.5);
                od = od + cloud_density(q, false) * step;
                reach_l = reach_l + step;
            }
            let e = CLOUD_EXTINCTION;
            var sun_part = 0.0;
            for (var o = 0; o < 4; o = o + 1) {
                let k = pow(0.5, f32(o));
                sun_part = sun_part + k * phases[o] * exp(-e * od * k);
            }
            // Darker just inside their sunlit edges (the "powder" look).
            let powder = 1.0 - exp(-e * d * 400.0) * 0.6;
            let h = clamp((p.y - base) / max(top - base, 1.0), 0.0, 1.0);
            let ambient = mix(ground_light, sky_light, h);
            let sigma = e * d;
            let source = sigma * (sun_light * sun_part * powder * CLOUD_SUN + ambient);
            let sample_t = exp(-sigma * dt);
            light = light + through * (source - source * sample_t) / sigma;
            through = through * sample_t;
            if (through < 0.03) {
                break;
            }
        }
    }
    // A thick cloud hides the sun (whose disc is bright enough to shine through what light
    // the march leaves).
    let seen = clamp((through - 0.03) / 0.97, 0.0, 1.0);
    // The air between: far clouds take the sky's colour, then fade into it.
    let haze = 1.0 - exp(-t0 / 25000.0);
    let sky = sky_view_at(dir) * atmo.sun_color.rgb * gain;
    let fade = smoothstep(reach, reach * 0.6, t0);
    let rgb = mix(light, sky * (1.0 - seen), haze) * fade;
    textureStore(out_2d, id.xy, vec4<f32>(rgb, mix(1.0, seen, fade)));
}

// The clouds' shadow across the sun's light: a square `right.w` metres wide round the eye,
// repeating (as a directional light's cookie does), how much sunlight gets through.
@compute @workgroup_size(8, 8)
fn cs_cloud_shadow(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(out_2d);
    if (id.x >= size.x || id.y >= size.y) {
        return;
    }
    let uv = (vec2<f32>(id.xy) + 0.5) / vec2<f32>(size);
    let tile = max(cloud_view.right.w, 1.0);
    let right = cloud_view.right.xyz;
    let up = cloud_view.up.xyz;
    let f = cloud_view.forward.xyz;
    let eye = cloud_view.eye.xyz;
    // The texel's place across the light nearest the eye's (the map repeats).
    let ca = dot(eye, right) / tile;
    let cb = -dot(eye, up) / tile;
    let ua = uv.x - 0.5;
    let ub = uv.y - 0.5;
    let a = tile * (ua + round(ca - ua));
    let b = -tile * (ub + round(cb - ub));
    let x0 = right * a + up * b;
    let base = atmo.clouds.z;
    let top = base + max(atmo.clouds.w, 1.0);
    var lit = 1.0;
    if (f.y < -0.01) {
        let s_top = (top - x0.y) / f.y;
        let s_base = (base - x0.y) / f.y;
        let steps = 12;
        let ds = (s_base - s_top) / f32(steps);
        var od = 0.0;
        for (var i = 0; i < steps; i = i + 1) {
            let p = x0 + f * (s_top + (f32(i) + 0.5) * ds);
            od = od + cloud_density(p, false) * ds;
        }
        // Some light still comes through the thickest (scattered on through them).
        lit = max(exp(-CLOUD_EXTINCTION * od * 0.5), 0.12);
    }
    let strength = clamp(cloud_view.up.w, 0.0, 1.0);
    let v = mix(1.0, lit, strength);
    textureStore(out_2d, id.xy, vec4<f32>(v, v, v, 1.0));
}
