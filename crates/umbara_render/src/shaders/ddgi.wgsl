// Realtime global illumination's probes, traced once more (see ddgi.rs): each probe a
// workgroup, each invocation a ray (64, turned another way each frame) through the scene's
// hierarchy (rt.wgsl). What a ray meets is lit by the lights through shadow rays and by the
// grid itself as it was last frame (so light bounces on, frame after frame). The rays' light, as spherical harmonics, and
// their distances, on the octahedral map, blend into last frame's.

struct DdgiParams {
    // x: lights, y: the hierarchy's nodes, z: this frame's seed, w: how much of last
    // frame's is kept.
    info: vec4<f32>,
    // x: the sky's brightness.
    sky: vec4<f32>,
};

@group(0) @binding(0) var<uniform> ddgi_grid: DdgiGrid;
@group(0) @binding(1) var<uniform> ddgi_params: DdgiParams;
// Last frame's (what the grid reads, bouncing light) and this frame's.
@group(0) @binding(2) var<storage, read> ddgi_data: array<f32>;
@group(0) @binding(4) var<storage, read_write> data_next: array<f32>;
@group(0) @binding(6) var<storage, read> rt_lights: array<GpuLight>;
@group(0) @binding(7) var sky_map: texture_cube<f32>;
@group(0) @binding(8) var sky_sampler: sampler;

const RAYS: u32 = 64u;

var<workgroup> ray_dir: array<vec3<f32>, 64>;
var<workgroup> ray_dist: array<f32, 64>;
var<workgroup> gathered: array<array<f32, 27>, 64>;

@compute @workgroup_size(64)
fn cs_update(@builtin(workgroup_id) wg: vec3<u32>, @builtin(local_invocation_index) li: u32) {
    let counts = vec3<u32>(ddgi_grid.counts.xyz);
    let total = counts.x * counts.y * counts.z;
    let probe = wg.x + wg.y * 65535u;
    let spacing = ddgi_grid.origin.w;
    let lights = u32(ddgi_params.info.x);
    let nodes = u32(ddgi_params.info.y);
    let keep = ddgi_params.info.w;
    // The same turn of the rays for the whole frame: a random rotation round a random axis.
    rt_seed = u32(ddgi_params.info.z) * 7919u + 1u;
    let axis = normalize(vec3<f32>(rt_random() - 0.5, rt_random() - 0.5, rt_random() - 0.5) + vec3<f32>(1e-3));
    let angle = rt_random() * 6.2831853;
    // A direction: the Fibonacci sphere's `li`th point, turned.
    let golden = 2.39996323;
    let z = 1.0 - (f32(li) + 0.5) * 2.0 / f32(RAYS);
    let r = sqrt(max(0.0, 1.0 - z * z));
    let p0 = vec3<f32>(cos(golden * f32(li)) * r, sin(golden * f32(li)) * r, z);
    let d = p0 * cos(angle) + cross(axis, p0) * sin(angle) + axis * dot(axis, p0) * (1.0 - cos(angle));
    var radiance = vec3<f32>(0.0);
    var dist = spacing * 1.5;
    if (probe < total) {
        rt_seed = (probe * 9781u + li * 6271u + u32(ddgi_params.info.z) * 26699u) | 1u;
        let cell = vec3<u32>(probe % counts.x, (probe / counts.x) % counts.y, probe / (counts.x * counts.y));
        let o = ddgi_grid.origin.xyz + vec3<f32>(cell) * spacing;
        let h = rt_trace(o, d, 1e6, false, nodes);
        if (!h.found) {
            // The sky blurred (its reflections' mip for roughness 0.6): a ray stands for a
            // 64th of the sphere, and one meeting the sun's small, bright disc would light the
            // probe many times over for a frame (every probe at once where they turn alike).
            let blurred = f32(textureNumLevels(sky_map) - 1u) * 0.6;
            radiance = textureSampleLevel(sky_map, sky_sampler, d, blurred).rgb * ddgi_params.sky.x;
        } else {
            let m = rt_material(h.tri);
            let n = rt_normal(h.tri, d);
            let p = o + d * h.t;
            let bounce = ddgi_irradiance(p, n);
            radiance = m.glow.rgb + m.color.rgb * (rt_direct(p, n, lights, nodes) / 3.14159265 + bounce.rgb * bounce.w);
            dist = h.t;
        }
    }
    ray_dir[li] = d;
    ray_dist[li] = min(dist, spacing * 1.5);
    let b = ddgi_basis(d);
    let w = 12.5663706 / f32(RAYS);
    for (var k = 0u; k < 9u; k++) {
        gathered[li][k * 3u] = b[k] * radiance.x * w;
        gathered[li][k * 3u + 1u] = b[k] * radiance.y * w;
        gathered[li][k * 3u + 2u] = b[k] * radiance.z * w;
    }
    workgroupBarrier();
    if (probe >= total) {
        return;
    }
    // Its light: the rays' light, convolved for matte surfaces (as light_probes.rs does).
    if (li < 27u) {
        var s = 0.0;
        for (var j = 0u; j < RAYS; j++) {
            s = s + gathered[j][li];
        }
        let k = li / 3u;
        var band = 0.25;
        if (k == 0u) {
            band = 1.0;
        } else if (k <= 3u) {
            band = 2.0 / 3.0;
        }
        let at = probe * 27u + li;
        data_next[at] = mix(s * band, ddgi_data[at], keep);
    }
    // Its distances: each texel of its map, from the rays near its direction.
    let texel_dir = ddgi_oct_dir((vec2<f32>(f32(li % DDGI_DEPTH), f32(li / DDGI_DEPTH)) + vec2<f32>(0.5)) / f32(DDGI_DEPTH));
    var sum = vec2<f32>(0.0);
    var weights = 0.0;
    for (var j = 0u; j < RAYS; j++) {
        let wt = pow(max(dot(texel_dir, ray_dir[j]), 0.0), 20.0);
        let dj = ray_dist[j];
        sum = sum + vec2<f32>(dj, dj * dj) * wt;
        weights = weights + wt;
    }
    let at = ddgi_depth_base() + (probe * DDGI_DEPTH * DDGI_DEPTH + li) * 2u;
    let before = vec2<f32>(ddgi_data[at], ddgi_data[at + 1u]);
    var now = before;
    if (weights > 1e-6) {
        now = mix(sum / weights, before, keep);
    }
    data_next[at] = now.x;
    data_next[at + 1u] = now.y;
}
