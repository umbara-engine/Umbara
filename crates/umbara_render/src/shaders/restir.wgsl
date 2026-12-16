
// Per-pixel realtime global illumination (see restir.rs): ReSTIR GI over a world-space
// radiance cache, at half the view's resolution.
//
// Each pixel of the GI picks one of the view's pixels (a different one of its 2 x 2 each
// frame) and sends a ray from that surface over its hemisphere (cosine-weighted, by blue
// noise). What the ray meets is lit by its glow, the lights (through shadow rays) and the
// cache's light there (the bounces after); a ray meeting nothing brings the sky's. That sample
// starts the pixel's reservoir, which then takes in the one the pixel had last frame (where
// its surface was, the same surface) and its neighbours' (moved to this surface's point of
// view: reconnected, by the change in solid angle, and checked by a shadow ray). What the
// reservoir keeps gives the pixel's light; frames add up and an edge-aware blur (a-trous, by
// depth and normal) smooths what noise is left. The view's forward pass reads it as the
// ambient light of what has no lightmap.
//
// The cache (gi_cache.wgsl): a hash table of cells, each a stretch of surface (its size
// growing with its distance from the eye) facing one of six ways. The GI's rays ask it for the
// light where they end, and add the cells they find missing; each frame every cell asked for
// in the last two seconds sends a ray of its own and adds what it brings to its light (the
// next bounce asks the cache in turn, so light keeps bouncing, a frame later each time), and
// passes its light on to the bigger cells round it (4 and 16 times as wide), which send no
// rays: they're what's read where a place has no cell of its own yet, or never will (glass).
// Cells nobody asked for in that while are freed. The renderer keeps one cache for every view
// (its cells measured from one eye), and what has no per-pixel light reads it: glass, ray-
// traced reflections, reflection probes' captures.

struct GiParams {
    inv_proj: mat4x4<f32>,
    inv_view: mat4x4<f32>,
    view: mat4x4<f32>,
    // xy: the GI's size (half the view's), zw: the view's.
    size: vec4<f32>,
    // x: lights, y: the hierarchy's nodes, z: the sky's brightness, w: the frame.
    p: vec4<f32>,
    // xyz: the eye, w: whether the frames before are kept (1) or not (a cut, a new size).
    eye: vec4<f32>,
    // x: the most samples a reservoir counts from the frames before, y: the most frames the
    // light adds up, z: the cache's frame (a u32's bits: the renderer's, the same for every
    // view, which cells' ages are counted in), w: the cache's cells that send rays this frame:
    // one in so many.
    q: vec4<f32>,
    // x: orthographic (1), y: the neighbours' reach (GI pixels), z: the brightest a sample's
    // light (luminance) counts, w: unused.
    r: vec4<f32>,
    // xyz: the eye the cache's cells are measured from (the biggest view's), w: unused.
    cache: vec4<f32>,
};

struct CacheCell {
    // xyz: where (the surface it was first asked for at), w: how much bigger it is than the
    // cells the view's rays make (0, 2, 4 levels: 4 and 16 times as wide).
    at: vec4<f32>,
    // xyz: which way it faces, w: how many rays it has added up.
    n: vec4<f32>,
    // rgb: its light, as ambient light (what a surface reflecting all of it gives back).
    light: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: GiParams;
@group(0) @binding(1) var depth_tex: texture_depth_2d;
// View-space normals.
@group(0) @binding(2) var normal_tex: texture_2d<f32>;
// How far each pixel moved since the frame before (uv).
@group(0) @binding(3) var velocity_tex: texture_2d<f32>;
@group(0) @binding(4) var blue_tex: texture_2d<f32>;
@group(0) @binding(5) var sky_map: texture_cube<f32>;
@group(0) @binding(6) var sky_sampler: sampler;
@group(0) @binding(7) var<storage, read> rt_lights: array<GpuLight>;
// Each cell's key (0: free) then the frame it was last asked for, side by side.
@group(0) @binding(8) var<storage, read_write> cache_keys: array<atomic<u32>>;
@group(0) @binding(9) var<storage, read_write> cache_cells: array<CacheCell>;
// A reservoir: its sample's point and weight (W), as bits; its sample's light (rgb, as half
// floats), how many samples it stands for (M), and the normal there (snorm8, w 1).
@group(0) @binding(10) var init0_out: texture_storage_2d<rgba32uint, write>;
@group(0) @binding(11) var init1_out: texture_storage_2d<rgba32uint, write>;
// The surface each GI pixel took: its point (bits) and normal (snorm8, w 1; 0: the sky).
@group(0) @binding(12) var surf_out: texture_storage_2d<rgba32uint, write>;
@group(0) @binding(13) var init0_tex: texture_2d<u32>;
@group(0) @binding(14) var init1_tex: texture_2d<u32>;
@group(0) @binding(15) var surf_tex: texture_2d<u32>;
@group(0) @binding(16) var prev0_tex: texture_2d<u32>;
@group(0) @binding(17) var prev1_tex: texture_2d<u32>;
@group(0) @binding(18) var prev_surf_tex: texture_2d<u32>;
@group(0) @binding(19) var res0_out: texture_storage_2d<rgba32uint, write>;
@group(0) @binding(20) var res1_out: texture_storage_2d<rgba32uint, write>;
@group(0) @binding(21) var res0_tex: texture_2d<u32>;
@group(0) @binding(22) var res1_tex: texture_2d<u32>;
// This frame's light (rgb), the frames' added up (rgb, w how many).
@group(0) @binding(23) var light_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(24) var light_tex: texture_2d<f32>;
@group(0) @binding(25) var hist_tex: texture_2d<f32>;
@group(0) @binding(26) var hist_out: texture_storage_2d<rgba16float, write>;
// The blur's: what it reads and writes (rgb).
@group(0) @binding(27) var filter_tex: texture_2d<f32>;
@group(0) @binding(28) var filter_out: texture_storage_2d<rgba16float, write>;
// x: the blur's step (GI pixels), y: whether it's the last (writing gi_out).
@group(0) @binding(29) var<uniform> blur: vec4<f32>;
// What the forward pass reads (the cache's buffer, after its cells): each GI pixel's light
// (rgb) and depth from the eye (0: none).
@group(0) @binding(30) var<storage, read_write> gi_out: array<vec4<f32>>;

// The cache's frames a cell lives without being asked for.
const CELL_LIFE: u32 = 120u;
const LUMA: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);

// ---- The cache ----

// The cell of `p` (facing `n`), `coarser` levels bigger than the view's rays' (0, 2, 4): its
// slot, made if `make` and it's missing (-1: none, or no room). Asked with `make` (by the
// view's rays, and the bigger cells by the smaller ones passing their light on), it's marked
// asked for this frame: cells only other cells' rays ask for die out.
fn cache_cell(p: vec3<f32>, n: vec3<f32>, make: bool, coarser: u32) -> i32 {
    let k = gi_cell_key(p, n, params.cache.xyz, coarser);
    let frame = bitcast<u32>(params.q.z);
    for (var i = 0u; i < 8u; i++) {
        let slot = (k.x + i) % GI_CELLS;
        let key = atomicLoad(&cache_keys[slot * 2u]);
        if (key == k.y) {
            if (make) {
                atomicStore(&cache_keys[slot * 2u + 1u], frame);
            }
            return i32(slot);
        }
        if (key == 0u && make) {
            var r = atomicCompareExchangeWeak(&cache_keys[slot * 2u], 0u, k.y);
            // A weak exchange may fail with the slot still free: tried again.
            for (var t = 0u; t < 4u && !r.exchanged && r.old_value == 0u; t++) {
                r = atomicCompareExchangeWeak(&cache_keys[slot * 2u], 0u, k.y);
            }
            if (r.exchanged) {
                cache_cells[slot].at = vec4<f32>(p, f32(coarser));
                cache_cells[slot].n = vec4<f32>(n, 0.0);
                cache_cells[slot].light = vec4<f32>(0.0);
                atomicStore(&cache_keys[slot * 2u + 1u], frame);
                return i32(slot);
            }
            if (r.old_value == k.y) {
                return i32(slot);
            }
        }
    }
    return -1;
}

// The sky's light coming from `d`.
fn sky(d: vec3<f32>) -> vec3<f32> {
    let level = f32(textureNumLevels(sky_map) - 1u) * 0.6;
    return textureSampleLevel(sky_map, sky_sampler, d, level).rgb * params.p.z;
}

// The light coming back along a ray from `start` towards `d`: what it meets lit (its glow,
// the lights, and the cache's light there: the bounces after, its bigger cells' while its own
// has none yet, or while the cache has none the light probes' round it or the sky's), or the
// sky's. xyz of `hit`: where it ended (far along
// `d` for the sky), w: 1 if it met something. Cells missing are made if `make`.
struct Bounce {
    light: vec3<f32>,
    at: vec3<f32>,
    n: vec3<f32>,
    met: bool,
};

fn bounce(start: vec3<f32>, d: vec3<f32>, make: bool) -> Bounce {
    var b: Bounce;
    let nodes = u32(params.p.y);
    let hit = rt_trace(start, d, 1e5, false, nodes);
    if (!hit.found) {
        b.light = sky(d);
        b.at = start + d * 1e4;
        b.n = -d;
        b.met = false;
        return b;
    }
    let m = rt_material(hit);
    let hn = rt_normal(hit, d);
    let hp = start + d * hit.t;
    var ambient = vec3<f32>(0.0);
    var cached = false;
    for (var coarser = 0u; coarser <= 4u && !cached; coarser += 2u) {
        let slot = cache_cell(hp, hn, make && coarser == 0u, coarser);
        if (slot >= 0) {
            let c = cache_cells[slot];
            if (c.n.w > 0.0) {
                ambient = c.light.rgb;
                cached = true;
            }
        }
    }
    if (!cached) {
        if (m.glow.w >= 0.0) {
            let rg = unpack2x16float(bitcast<u32>(m.color.w));
            ambient = vec3<f32>(rg.x, rg.y, m.glow.w);
        } else {
            ambient = sky(hn) * 0.5;
        }
    }
    let direct = rt_direct_sampled(hp, hn, u32(params.p.x), nodes, 1u);
    b.light = m.glow.rgb + m.color.rgb * (direct / PI + ambient);
    b.at = hp;
    b.n = hn;
    b.met = true;
    return b;
}

// Light no brighter than the brightest a sample counts (one ray meeting a bright light
// otherwise speckles everything round it).
fn tamed(c: vec3<f32>) -> vec3<f32> {
    let l = dot(c, LUMA);
    return c * min(1.0, params.r.z / max(l, 1e-6));
}

// Every cell asked for lately: one ray of its own, its light the mean of what they brought.
@compute @workgroup_size(64, 1, 1)
fn cs_cache(@builtin(global_invocation_id) gid: vec3<u32>) {
    let slot = gid.x;
    if (slot >= GI_CELLS) {
        return;
    }
    if (atomicLoad(&cache_keys[slot * 2u]) == 0u) {
        return;
    }
    let frame = bitcast<u32>(params.q.z);
    let asked = atomicLoad(&cache_keys[slot * 2u + 1u]);
    if (frame - asked > CELL_LIFE) {
        // Freed with no samples: a cell made in its place before its maker clears it reads as
        // empty, not as this one's light.
        cache_cells[slot].n.w = 0.0;
        atomicStore(&cache_keys[slot * 2u], 0u);
        return;
    }
    let c = cache_cells[slot];
    // A bigger cell: its light is its smaller ones'.
    if (c.at.w > 0.5) {
        return;
    }
    let every = max(u32(params.q.w), 1u);
    if ((slot + frame) % every != 0u) {
        return;
    }
    rt_seed = gi_hash(slot ^ gi_hash(frame)) | 1u;
    let n = normalize(c.n.xyz);
    let d = rt_cosine(n);
    let far = distance(c.at.xyz, params.cache.xyz);
    let start = c.at.xyz + n * (0.02 + 0.002 * far);
    let b = bounce(start, d, false);
    let count = min(c.n.w + 1.0, 32.0);
    let light = mix(c.light.rgb, tamed(b.light), 1.0 / count);
    cache_cells[slot].light = vec4<f32>(light, 0.0);
    cache_cells[slot].n.w = count;
    // Passed on to the bigger cells round it (made if missing, and kept while it lives): the
    // mean of their smaller ones' lately. (Two passing theirs on at once may lose one: it's a
    // mean over many.)
    for (var coarser = 2u; coarser <= 4u; coarser += 2u) {
        let big = cache_cell(c.at.xyz, n, true, coarser);
        if (big >= 0) {
            let had = cache_cells[big];
            let m = min(had.n.w + 1.0, 64.0);
            cache_cells[big].light = vec4<f32>(mix(had.light.rgb, light, 1.0 / m), 0.0);
            cache_cells[big].n.w = m;
        }
    }
}

// ---- The view's surfaces ----

fn view_pos(uv: vec2<f32>, d: f32) -> vec3<f32> {
    let ndc = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
    let v = params.inv_proj * ndc;
    return v.xyz / v.w;
}

// The view's pixel a GI pixel takes this frame: one of its 2 x 2, in turn.
fn full_pixel(g: vec2<i32>) -> vec2<i32> {
    let turn = u32(params.p.w) % 4u;
    let offsets = array<vec2<i32>, 4>(vec2<i32>(0, 0), vec2<i32>(1, 1), vec2<i32>(1, 0), vec2<i32>(0, 1));
    return min(g * 2 + offsets[turn], vec2<i32>(params.size.zw) - 1);
}

struct Surface {
    at: vec3<f32>,
    n: vec3<f32>,
    valid: bool,
};

fn surface_of(s: vec4<u32>) -> Surface {
    var o: Surface;
    o.valid = s.w != 0u;
    o.at = vec3<f32>(bitcast<f32>(s.x), bitcast<f32>(s.y), bitcast<f32>(s.z));
    o.n = normalize(unpack4x8snorm(s.w).xyz + vec3<f32>(0.0, 0.0, 1e-6));
    return o;
}

fn pack_surface(at: vec3<f32>, n: vec3<f32>) -> vec4<u32> {
    return vec4<u32>(bitcast<u32>(at.x), bitcast<u32>(at.y), bitcast<u32>(at.z), pack4x8snorm(vec4<f32>(n, 1.0)));
}

// Its depth from the eye.
fn eye_depth(at: vec3<f32>) -> f32 {
    return max(-(params.view * vec4<f32>(at, 1.0)).z, 1e-4);
}

struct Reservoir {
    // The sample: where it was met, its normal there, the light coming from it.
    at: vec3<f32>,
    n: vec3<f32>,
    light: vec3<f32>,
    // Its weight (the sample's contribution over its target), and how many samples.
    w: f32,
    m: f32,
};

fn load_reservoir(a: vec4<u32>, b: vec4<u32>) -> Reservoir {
    var r: Reservoir;
    r.at = vec3<f32>(bitcast<f32>(a.x), bitcast<f32>(a.y), bitcast<f32>(a.z));
    r.w = bitcast<f32>(a.w);
    let rg = unpack2x16float(b.x);
    let bm = unpack2x16float(b.y);
    r.light = vec3<f32>(rg, bm.x);
    r.m = bm.y;
    r.n = normalize(unpack4x8snorm(b.z).xyz + vec3<f32>(0.0, 0.0, 1e-6));
    return r;
}

fn packed(r: Reservoir) -> array<vec4<u32>, 2> {
    let a = vec4<u32>(bitcast<u32>(r.at.x), bitcast<u32>(r.at.y), bitcast<u32>(r.at.z), bitcast<u32>(r.w));
    let b = vec4<u32>(pack2x16float(r.light.rg), pack2x16float(vec2<f32>(r.light.b, r.m)), pack4x8snorm(vec4<f32>(r.n, 1.0)), 0u);
    return array<vec4<u32>, 2>(a, b);
}

// This frame's sample, as the reservoir it starts.
fn store_sample(p: vec2<i32>, r: Reservoir) {
    let v = packed(r);
    textureStore(init0_out, p, v[0]);
    textureStore(init1_out, p, v[1]);
}

// The reservoir kept (for the neighbours, and the next frame).
fn store_reservoir(p: vec2<i32>, r: Reservoir) {
    let v = packed(r);
    textureStore(res0_out, p, v[0]);
    textureStore(res1_out, p, v[1]);
}

// What a sample is worth at surface `s`: its light's brightness as `s` receives it.
fn target_of(s: Surface, r: Reservoir) -> f32 {
    let d = normalize(r.at - s.at);
    return dot(r.light, LUMA) * max(dot(s.n, d), 0.0);
}

// This frame's sample: a ray from the surface over its hemisphere.
@compute @workgroup_size(8, 8, 1)
fn cs_trace(@builtin(global_invocation_id) gid: vec3<u32>) {
    let size = vec2<i32>(params.size.xy);
    let g = vec2<i32>(gid.xy);
    if (g.x >= size.x || g.y >= size.y) {
        return;
    }
    let p = full_pixel(g);
    let d = textureLoad(depth_tex, p, 0);
    var r: Reservoir;
    if (d >= 1.0) {
        textureStore(surf_out, g, vec4<u32>(0u));
        store_sample(g, r);
        return;
    }
    let uv = (vec2<f32>(p) + 0.5) / params.size.zw;
    let v = view_pos(uv, d);
    let at = (params.inv_view * vec4<f32>(v, 1.0)).xyz;
    let n = normalize((params.inv_view * vec4<f32>(normalize(textureLoad(normal_tex, p, 0).xyz), 0.0)).xyz);
    textureStore(surf_out, g, pack_surface(at, n));
    // A direction by blue noise, cosine-weighted round the normal.
    let random = blue_noise(blue_tex, gid.xy, u32(params.p.w), 1u);
    rt_seed = gi_hash(gid.x * 1973u + gid.y * 9277u + u32(params.p.w) * 26699u) | 1u;
    let up = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(n.y) > 0.9);
    let t = normalize(cross(up, n));
    let b = cross(n, t);
    let radius = sqrt(random.x);
    let phi = 2.0 * PI * random.y;
    let dir = normalize(t * (radius * cos(phi)) + b * (radius * sin(phi)) + n * sqrt(max(1.0 - random.x, 0.0)));
    let start = at + n * (0.01 + 0.002 * abs(v.z));
    let hit = bounce(start, dir, true);
    r.at = hit.at;
    r.n = hit.n;
    r.light = tamed(hit.light);
    r.m = 1.0;
    // The source picked it as cos / pi; its target is its brightness times that cosine: its
    // weight is 1 over the source's chance (0 where it brings nothing).
    let c = max(dot(n, dir), 1e-4);
    r.w = select(0.0, PI / c, dot(r.light, LUMA) > 0.0);
    store_sample(g, r);
}

// Where a GI pixel's surface was last frame, in the GI's pixels (-1: off the view).
fn before(g: vec2<i32>) -> vec2<i32> {
    let p = full_pixel(g);
    let uv = (vec2<f32>(p) + 0.5) / params.size.zw;
    let prev = uv - textureLoad(velocity_tex, p, 0).xy;
    if (any(prev < vec2<f32>(0.0)) || any(prev >= vec2<f32>(1.0))) {
        return vec2<i32>(-1);
    }
    return min(vec2<i32>(prev * params.size.xy), vec2<i32>(params.size.xy) - 1);
}

// Whether two surfaces are the same one, about.
fn same(a: Surface, b: Surface) -> bool {
    if (!a.valid || !b.valid) {
        return false;
    }
    let depth = eye_depth(a.at);
    return distance(a.at, b.at) < 0.05 * depth + 0.05 && dot(a.n, b.n) > 0.9;
}

// Adds `r` (`goal`: its target at this surface, `jacobian` for moving it here) to the sum `out` is
// keeping: one or the other kept by their weights. Returns the new sum of weights.
fn take(out: ptr<function, Reservoir>, sum: f32, r: Reservoir, goal: f32, jacobian: f32, u: f32) -> f32 {
    let w = goal * r.w * r.m * jacobian;
    let total = sum + w;
    let m = (*out).m + r.m;
    if (total > 0.0 && u * total < w) {
        *out = r;
    }
    (*out).m = m;
    return total;
}

// The pixel's sample and the one its surface had last frame.
@compute @workgroup_size(8, 8, 1)
fn cs_temporal(@builtin(global_invocation_id) gid: vec3<u32>) {
    let size = vec2<i32>(params.size.xy);
    let g = vec2<i32>(gid.xy);
    if (g.x >= size.x || g.y >= size.y) {
        return;
    }
    let s = surface_of(textureLoad(surf_tex, g, 0));
    let cur = load_reservoir(textureLoad(init0_tex, g, 0), textureLoad(init1_tex, g, 0));
    if (!s.valid) {
        store_reservoir(g, cur);
        return;
    }
    var out = cur;
    out.m = 0.0;
    let t_cur = target_of(s, cur);
    var sum = take(&out, 0.0, cur, t_cur, 1.0, 0.0);
    var chosen = t_cur;
    let q = before(g);
    if (params.eye.w > 0.5 && q.x >= 0) {
        let ps = surface_of(textureLoad(prev_surf_tex, q, 0));
        if (same(s, ps)) {
            var prev = load_reservoir(textureLoad(prev0_tex, q, 0), textureLoad(prev1_tex, q, 0));
            prev.m = min(prev.m, params.q.x);
            let t_prev = target_of(s, prev);
            rt_seed = gi_hash(gid.x * 7919u + gid.y * 104729u + u32(params.p.w) * 31u) | 1u;
            let u = rt_random();
            let kept_before = out.at;
            sum = take(&out, sum, prev, t_prev, 1.0, u);
            if (any(out.at != kept_before)) {
                chosen = t_prev;
            }
        }
    }
    out.w = select(0.0, sum / (out.m * chosen), chosen > 0.0 && out.m > 0.0);
    store_reservoir(g, out);
}

// Neighbours' samples taken in (moved to this surface, checked by a shadow ray), and the
// light the reservoir gives this pixel.
@compute @workgroup_size(8, 8, 1)
fn cs_spatial(@builtin(global_invocation_id) gid: vec3<u32>) {
    let size = vec2<i32>(params.size.xy);
    let g = vec2<i32>(gid.xy);
    if (g.x >= size.x || g.y >= size.y) {
        return;
    }
    let s = surface_of(textureLoad(surf_tex, g, 0));
    if (!s.valid) {
        textureStore(light_out, g, vec4<f32>(0.0));
        return;
    }
    let center = load_reservoir(textureLoad(res0_tex, g, 0), textureLoad(res1_tex, g, 0));
    var out = center;
    out.m = 0.0;
    var chosen = target_of(s, center);
    var sum = take(&out, 0.0, center, chosen, 1.0, 0.0);
    var moved = false;
    rt_seed = gi_hash(gid.x * 3571u + gid.y * 6151u + u32(params.p.w) * 7253u) | 1u;
    let random = blue_noise(blue_tex, gid.xy, u32(params.p.w), 2u);
    for (var k = 0u; k < 4u; k++) {
        let angle = 2.0 * PI * fract(random.x + f32(k) * 0.25);
        let reach = params.r.y * sqrt(fract(random.y + f32(k) * 0.618034));
        let q = g + vec2<i32>(vec2<f32>(cos(angle), sin(angle)) * max(reach, 1.0));
        if (any(q < vec2<i32>(0)) || any(q >= size)) {
            continue;
        }
        let qs = surface_of(textureLoad(surf_tex, q, 0));
        if (!qs.valid) {
            continue;
        }
        let dz = abs(eye_depth(qs.at) - eye_depth(s.at));
        if (dz > 0.1 * eye_depth(s.at) || dot(qs.n, s.n) < 0.9) {
            continue;
        }
        let r = load_reservoir(textureLoad(res0_tex, q, 0), textureLoad(res1_tex, q, 0));
        if (r.m <= 0.0 || r.w <= 0.0) {
            continue;
        }
        // Moved here: how much wider or narrower the sample looks from this surface than
        // from the neighbour's (its solid angle).
        let to_p = s.at - r.at;
        let to_q = qs.at - r.at;
        let cos_p = abs(dot(r.n, normalize(to_p)));
        let cos_q = abs(dot(r.n, normalize(to_q)));
        var jacobian = 1.0;
        if (cos_q > 1e-3) {
            jacobian = (cos_p / cos_q) * dot(to_q, to_q) / max(dot(to_p, to_p), 1e-6);
        } else {
            continue;
        }
        if (jacobian > 10.0 || jacobian < 0.1) {
            continue;
        }
        let t = target_of(s, r);
        let kept_before = out.at;
        sum = take(&out, sum, r, t, jacobian, rt_random());
        if (any(out.at != kept_before)) {
            chosen = t;
            moved = true;
        }
    }
    out.w = select(0.0, sum / (out.m * chosen), chosen > 0.0 && out.m > 0.0);
    // A neighbour's sample: something between it and this surface hides it.
    let d = out.at - s.at;
    let far = length(d);
    let dir = d / max(far, 1e-6);
    let start = s.at + s.n * (0.01 + 0.002 * eye_depth(s.at));
    if (moved && out.w > 0.0) {
        if (rt_trace(start, dir, max(far - 0.05, 0.0), true, u32(params.p.y)).found) {
            out.w = 0.0;
        }
    }
    // Its light as ambient light: the irradiance (the light times its cosine over its
    // chance) over pi.
    let light = out.light * max(dot(s.n, dir), 0.0) * out.w / PI;
    textureStore(light_out, g, vec4<f32>(light, 1.0));
}

// The frames added up, where the surface was the same.
@compute @workgroup_size(8, 8, 1)
fn cs_accumulate(@builtin(global_invocation_id) gid: vec3<u32>) {
    let size = vec2<i32>(params.size.xy);
    let g = vec2<i32>(gid.xy);
    if (g.x >= size.x || g.y >= size.y) {
        return;
    }
    let s = surface_of(textureLoad(surf_tex, g, 0));
    let now = textureLoad(light_tex, g, 0).rgb;
    if (!s.valid) {
        textureStore(hist_out, g, vec4<f32>(0.0));
        return;
    }
    var res = now;
    var frames = 1.0;
    let q = before(g);
    if (params.eye.w > 0.5 && q.x >= 0) {
        let ps = surface_of(textureLoad(prev_surf_tex, q, 0));
        if (same(s, ps)) {
            // Held to what's round it now, loosely (the light is noisy), so it follows a change.
            var mean = vec3<f32>(0.0);
            var sq = vec3<f32>(0.0);
            for (var y = -1; y <= 1; y++) {
                for (var x = -1; x <= 1; x++) {
                    let c = textureLoad(light_tex, clamp(g + vec2<i32>(x, y), vec2<i32>(0), size - 1), 0).rgb;
                    mean += c;
                    sq += c * c;
                }
            }
            mean /= 9.0;
            let spread = sqrt(max(sq / 9.0 - mean * mean, vec3<f32>(0.0)));
            let h = textureLoad(hist_tex, q, 0);
            let kept = clamp(h.rgb, mean - spread * 3.0 - 0.02, mean + spread * 3.0 + 0.02);
            frames = min(h.w + 1.0, params.q.y);
            res = mix(kept, now, 1.0 / frames);
        }
    }
    textureStore(hist_out, g, vec4<f32>(res, frames));
}

// One round of the blur: 5 x 5 taps `step` apart, weighed by how alike their surfaces are.
@compute @workgroup_size(8, 8, 1)
fn cs_filter(@builtin(global_invocation_id) gid: vec3<u32>) {
    let size = vec2<i32>(params.size.xy);
    let g = vec2<i32>(gid.xy);
    if (g.x >= size.x || g.y >= size.y) {
        return;
    }
    let s = surface_of(textureLoad(surf_tex, g, 0));
    let last = blur.y > 0.5;
    let index = u32(g.y) * u32(size.x) + u32(g.x);
    if (!s.valid) {
        if (last) {
            gi_out[index] = vec4<f32>(0.0);
        } else {
            textureStore(filter_out, g, vec4<f32>(0.0));
        }
        return;
    }
    let depth = eye_depth(s.at);
    let kernel = array<f32, 3>(0.375, 0.25, 0.0625);
    var sum = vec3<f32>(0.0);
    var weight = 0.0;
    for (var y = -2; y <= 2; y++) {
        for (var x = -2; x <= 2; x++) {
            let q = g + vec2<i32>(x, y) * i32(blur.x);
            if (any(q < vec2<i32>(0)) || any(q >= size)) {
                continue;
            }
            let qs = surface_of(textureLoad(surf_tex, q, 0));
            if (!qs.valid) {
                continue;
            }
            let wd = exp(-abs(eye_depth(qs.at) - depth) / (0.03 * depth + 0.01));
            let wn = pow(max(dot(qs.n, s.n), 0.0), 32.0);
            let w = kernel[abs(x)] * kernel[abs(y)] * wd * wn;
            sum += textureLoad(filter_tex, q, 0).rgb * w;
            weight += w;
        }
    }
    let c = sum / max(weight, 1e-6);
    if (last) {
        gi_out[index] = vec4<f32>(c, depth);
    } else {
        textureStore(filter_out, g, vec4<f32>(c, 1.0));
    }
}
