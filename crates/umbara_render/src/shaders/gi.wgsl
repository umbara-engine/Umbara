// Realtime light probes (see gi.rs): each probe a workgroup, each of its invocations a ray
// against the scene's hierarchy (rt.wgsl). What a ray finds is lit by the lights (through
// shadow rays), by what the probe found before (so light bounces again each frame), or is
// the sky; the rays' light, gathered as spherical harmonics, blends into the probe's.

struct GiParams {
    // x: probes, y: lights, z: the hierarchy's nodes, w: this frame's seed.
    count: vec4<f32>,
    // x: the sky's brightness, y: how much of the last frame's light is kept.
    sky: vec4<f32>,
};

@group(0) @binding(0) var<uniform> gi: GiParams;
@group(0) @binding(1) var<storage, read> probe_at: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read_write> probe_sh: array<f32>;
@group(0) @binding(3) var<storage, read> rt_lights: array<GpuLight>;
@group(0) @binding(4) var sky_map: texture_cube<f32>;
@group(0) @binding(5) var sky_sampler: sampler;

const RAYS: u32 = 64u;

var<workgroup> gathered: array<array<f32, 27>, 64>;

fn gi_basis(d: vec3<f32>) -> array<f32, 9> {
    return array<f32, 9>(
        0.282095,
        0.488603 * d.y,
        0.488603 * d.z,
        0.488603 * d.x,
        1.092548 * d.x * d.y,
        1.092548 * d.y * d.z,
        0.315392 * (3.0 * d.z * d.z - 1.0),
        1.092548 * d.x * d.z,
        0.546274 * (d.x * d.x - d.y * d.y),
    );
}

// What the probe found last, on a matte white surface facing `n`.
fn gi_last(probe: u32, n: vec3<f32>) -> vec3<f32> {
    let b = gi_basis(n);
    var c = vec3<f32>(0.0);
    for (var k = 0u; k < 9u; k++) {
        let at = probe * 27u + k * 3u;
        c = c + vec3<f32>(probe_sh[at], probe_sh[at + 1u], probe_sh[at + 2u]) * b[k];
    }
    return max(c, vec3<f32>(0.0));
}

@compute @workgroup_size(64)
fn cs_update(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) li: u32) {
    let probe = wg.x;
    let probes = u32(gi.count.x);
    let lights = u32(gi.count.y);
    let nodes = u32(gi.count.z);
    rt_seed = (probe * 9781u + li * 6271u + u32(gi.count.w) * 26699u) | 1u;
    var radiance = vec3<f32>(0.0);
    var d = vec3<f32>(0.0, 1.0, 0.0);
    if (probe < probes) {
        let o = probe_at[probe].xyz;
        // A direction anywhere on the sphere, another each frame.
        let z = 1.0 - 2.0 * rt_random();
        let a = 6.2831853 * rt_random();
        let r = sqrt(max(0.0, 1.0 - z * z));
        d = vec3<f32>(r * cos(a), r * sin(a), z);
        let h = rt_trace(o, d, 1e6, false, nodes);
        if (!h.found) {
            // The sky blurred (its reflections' mip for roughness 0.6): a ray stands for a
            // 64th of the sphere, and one meeting the sun's small, bright disc would light the
            // probe many times over for a frame (every probe at once where they turn alike).
            let blurred = f32(textureNumLevels(sky_map) - 1u) * 0.6;
            radiance = textureSampleLevel(sky_map, sky_sampler, d, blurred).rgb * gi.sky.x;
        } else {
            let m = rt_material(h.tri);
            let n = rt_normal(h.tri, d);
            let p = o + d * h.t;
            radiance = m.glow.rgb
                + m.color.rgb * (rt_direct(p, n, lights, nodes) / 3.14159265 + gi_last(probe, n));
        }
    }
    let b = gi_basis(d);
    let w = 12.5663706 / f32(RAYS);
    for (var k = 0u; k < 9u; k++) {
        gathered[li][k * 3u] = b[k] * radiance.x * w;
        gathered[li][k * 3u + 1u] = b[k] * radiance.y * w;
        gathered[li][k * 3u + 2u] = b[k] * radiance.z * w;
    }
    workgroupBarrier();
    if (probe < probes && li < 27u) {
        var s = 0.0;
        for (var j = 0u; j < RAYS; j++) {
            s = s + gathered[j][li];
        }
        // The cosine's convolution over π, by band (as light_probes.rs does).
        let k = li / 3u;
        var band = 0.25;
        if (k == 0u) {
            band = 1.0;
        } else if (k <= 3u) {
            band = 2.0 / 3.0;
        }
        let at = probe * 27u + li;
        probe_sh[at] = mix(s * band, probe_sh[at], gi.sky.y);
    }
}
