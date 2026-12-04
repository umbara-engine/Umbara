// Ambient occlusion, two ways:
//
// - CORTAO (Circular Occluder Ray-Traced Ambient Occlusion, Daniel Isheden, MIT licence; see
//   shaders/cortao/LICENSE-CORTAO): the reference implementation's prepass, main pass and
//   filter pass, ported to WGSL. Depth and a small normal are packed into one R32Uint
//   texture with mips; the main pass gathers circular occluders on a golden-angle spiral and
//   traces 16 rays against them through a lookup table; the filter blurs sparsely, aware of
//   depth and normals, for the temporal anti-aliasing to finish.
// - GTAO (ground-truth AO, after Jimenez et al. and XeGTAO): horizons searched along slices
//   of the hemisphere, integrated against the normal, then a small depth-aware blur.

struct AoParams {
    proj: mat4x4<f32>,
    inv_proj: mat4x4<f32>,
    // xy: size, zw: 1 / size.
    size: vec4<f32>,
    // x: radius (meters), y: intensity, z: random seed, w: mip count.
    a: vec4<f32>,
    unproject: vec4<f32>,
    projection: vec4<f32>,
    // x: normal bias, y: max apparent circle radius coefficient, z: mip bias,
    // w: inverse max slope compensation.
    c: vec4<f32>,
    // x: backface threshold, y: backface boost, z: depth scale, w: depth offset.
    d: vec4<f32>,
    // x: filter depth sensitivity, y: filter normal sensitivity, z: samples (CORTAO) or
    // slices (GTAO), w: steps (GTAO).
    e: vec4<f32>,
    // x: orthographic (1), y: how many full-resolution pixels each way one of its pixels is
    // (1, or 2 at half resolution).
    f: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: AoParams;
@group(0) @binding(1) var depth_tex: texture_depth_2d;
@group(0) @binding(2) var normal_tex: texture_2d<f32>;
@group(0) @binding(3) var packed_out: texture_storage_2d<r32uint, write>;
@group(0) @binding(4) var packed_below: texture_2d<u32>;
@group(0) @binding(5) var packed: texture_2d<u32>;
@group(0) @binding(6) var lut: texture_3d<u32>;
@group(0) @binding(7) var raw_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(8) var raw: texture_2d<f32>;
@group(0) @binding(10) var ao_out: texture_storage_2d<rgba16float, write>;

// At half resolution a pixel stands for the top-left one of the 2×2 it covers: its depth and
// normal are that one's, and so is its position on screen.
fn src(p: vec2<i32>) -> vec2<i32> {
    return p * i32(params.f.y);
}

fn depth_at(p: vec2<i32>) -> f32 {
    return textureLoad(depth_tex, src(p), 0);
}

fn normal_at(p: vec2<i32>) -> vec3<f32> {
    return normalize(textureLoad(normal_tex, src(p), 0).xyz);
}

// The screen position of pixel `p`'s source (the centre of that full-resolution pixel).
fn uv_of(p: vec2<i32>) -> vec2<f32> {
    return (vec2<f32>(p) + 0.5 / params.f.y) * params.size.zw;
}

const PI2: f32 = 6.283185307179586;
const GOLDEN: f32 = 2.3999632297286533;
const RAYS: u32 = 16u;
const NORMAL_BITS: u32 = 10u;

fn seed_of(c: vec2<u32>) -> u32 {
    let q = c * vec2<u32>(1597334677u, 3812015801u);
    return q.x ^ q.y;
}

fn hash1(n: u32) -> u32 {
    return n * (n ^ (n >> 15u));
}

fn hash2(n: vec2<u32>) -> vec2<u32> {
    return n * (n ^ (n >> vec2<u32>(15u)));
}

fn unpack16(x: u32) -> vec2<u32> {
    return vec2<u32>(x & 0xFFFFu, x >> 16u);
}

fn encode_normal(n: vec3<f32>, dither: vec2<f32>) -> u32 {
    let bits = NORMAL_BITS / 2u;
    let mask = (1u << bits) - 1u;
    let max_ = f32(mask >> 1u);
    let e = n.xy * inverseSqrt(max(n.z * 2.0 + 2.0, 1e-6));
    let v = vec2<i32>(floor(e * max_ + dither));
    return (u32(v.x) & mask) | ((u32(v.y) & mask) << bits);
}

fn decode_normal(p: u32) -> vec3<f32> {
    let bits = NORMAL_BITS / 2u;
    let max_ = f32(((1u << bits) - 1u) >> 1u);
    let x = (i32(p) << (32u - bits)) >> (32u - bits);
    let y = (i32(p) << (32u - bits * 2u)) >> (32u - bits);
    let e = vec2<f32>(f32(x), f32(y)) / max_;
    let z = 1.0 - e.x * e.x - e.y * e.y;
    return vec3<f32>(e * (2.0 * sqrt(max(z, 0.0))), z * 2.0 - 1.0);
}

// ---- CORTAO prepass: linear depth with the normal in its lowest bits. ----

@compute @workgroup_size(8, 8, 1)
fn cs_cortao_prepass(@builtin(global_invocation_id) id: vec3<u32>) {
    let res = vec2<u32>(params.size.xy);
    if (id.x >= res.x || id.y >= res.y) {
        return;
    }
    let depth = depth_at(vec2<i32>(id.xy));
    var data = 0u;
    if (depth < 1.0) {
        var linear: f32;
        if (params.f.x > 0.5) {
            linear = depth * params.d.z + params.d.w;
        } else {
            linear = 1.0 / (depth * params.d.z + params.d.w);
        }
        let n = normal_at(vec2<i32>(id.xy));
        let s = hash1(seed_of(id.xy) + u32(params.a.z));
        let dither = vec2<f32>(unpack16(s)) * (1.0 / 65535.0);
        let mask = (1u << NORMAL_BITS) - 1u;
        data = (bitcast<u32>(linear) & ~mask) | (encode_normal(n, dither) & mask);
    }
    textureStore(packed_out, vec2<i32>(id.xy), vec4<u32>(data, 0u, 0u, 0u));
}

// A mip: one of the four texels below, picked by a dither that changes with the seed (as
// the reference's single-pass recursion picks it).
@compute @workgroup_size(8, 8, 1)
fn cs_cortao_mip(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(packed_out);
    if (id.x >= size.x || id.y >= size.y) {
        return;
    }
    let level = u32(params.size.w);
    let seed = u32(params.a.z);
    let dx = (seed >> (level * 2u)) & 1u;
    let dy = (seed >> (level * 2u + 1u)) & 1u;
    let child = id.xy * 2u + vec2<u32>((id.y ^ dx) & 1u, (id.x ^ dy) & 1u);
    let below = textureDimensions(packed_below);
    let c = min(child, below - vec2<u32>(1u));
    textureStore(packed_out, vec2<i32>(id.xy), vec4<u32>(textureLoad(packed_below, vec2<i32>(c), 0).r, 0u, 0u, 0u));
}

// ---- CORTAO main pass. ----

fn sample_packed(uv: vec2<f32>, mip: f32) -> u32 {
    let levels = i32(params.a.w);
    let level = clamp(i32(floor(mip + 0.5)), 0, levels - 1);
    let dims = vec2<i32>(textureDimensions(packed, level));
    let p = vec2<i32>(floor(uv * vec2<f32>(dims)));
    if (any(p < vec2<i32>(0)) || any(p >= dims)) {
        return 0u;
    }
    return textureLoad(packed, p, level).r;
}

fn unproject_offset(uv: vec2<f32>, depth: f32, offset: vec3<f32>) -> vec3<f32> {
    let dir = uv * params.unproject.xy + params.unproject.zw;
    if (params.f.x > 0.5) {
        return vec3<f32>(dir, -depth) + offset;
    }
    return vec3<f32>(dir, -1.0) * depth + offset;
}

fn sample_lut(c: vec3<f32>) -> u32 {
    let dims = vec3<i32>(textureDimensions(lut));
    let p = clamp(vec3<i32>(floor(c * vec3<f32>(dims))), vec3<i32>(0), dims - 1);
    return textureLoad(lut, p, 0).r;
}

fn basis(n: vec3<f32>) -> mat2x3<f32> {
    let a = 1.0 / (1.0 + n.z);
    let b = n.x * n.y * a;
    return mat2x3<f32>(vec3<f32>(n.x * n.x * a - 1.0, b, n.x), vec3<f32>(b, n.y * n.y * a - 1.0, n.y));
}

@compute @workgroup_size(8, 8, 1)
fn cs_cortao_main(@builtin(global_invocation_id) id: vec3<u32>) {
    let res = vec2<u32>(params.size.xy);
    if (id.x >= res.x || id.y >= res.y) {
        return;
    }
    let uv = uv_of(vec2<i32>(id.xy));
    let linear = bitcast<f32>(sample_packed(uv, 0.0));
    if (linear == 0.0) {
        textureStore(raw_out, vec2<i32>(id.xy), vec4<f32>(1.0));
        return;
    }
    let normal = normal_at(vec2<i32>(id.xy));
    var view_pos = unproject_offset(uv, linear, vec3<f32>(0.0));
    let seed = u32(params.a.z);
    let random = hash2(vec2<u32>(seed_of(id.xy)) + unpack16(seed));
    let sample_rot = f32(random.x) * (PI2 / 4294967295.0);
    let dither = f32(random.y) * (1.0 / 4294967295.0);
    let tangent_rot = f32(random.x ^ random.y ^ seed) * (PI2 / 4294967295.0);
    let rot = vec2<f32>(sin(sample_rot), cos(sample_rot));
    var radius: f32;
    var view_dir: vec3<f32>;
    var mip_bias: f32;
    var transform: mat3x3<f32>;
    if (params.f.x > 0.5) {
        radius = params.a.x;
        view_dir = vec3<f32>(0.0, 0.0, 1.0);
        mip_bias = params.c.z;
        view_pos = normal * params.c.x + view_pos;
        let rs = mat3x3<f32>(rot.x, -rot.y, 0.0, rot.y, rot.x, 0.0, 0.0, 0.0, 1.0);
        let pm = mat3x3<f32>(radius * params.projection.x, 0.0, 0.0, 0.0, radius * params.projection.y, 0.0, uv.x, uv.y, 1.0);
        transform = pm * rs;
    } else {
        radius = min(params.a.x, linear * params.c.y);
        let inv_dist = inverseSqrt(max(linear * linear - radius * radius, 1e-8));
        let apparent = radius * inv_dist;
        let circle = apparent * linear;
        view_dir = -normalize(view_pos);
        let stretch = inverseSqrt(max(view_dir.z, 1e-4));
        mip_bias = log2(apparent * stretch) + params.c.z;
        view_pos = normal * (params.c.x * linear) + view_pos;
        let sr = rot * circle;
        let rs = mat3x3<f32>(sr.x, -sr.y, 0.0, sr.y, sr.x, 0.0, 0.0, 0.0, 1.0);
        let b = basis(view_dir);
        var right = b[0];
        let up = b[1];
        if ((random.x & 1u) == 0u) {
            right = -right;
        }
        let cm = mat3x3<f32>(right, up, view_pos);
        let pm = mat3x3<f32>(params.projection.x, 0.0, 0.0, 0.0, params.projection.y, 0.0, params.projection.z, params.projection.w, -1.0);
        transform = pm * (cm * rs);
    }
    let tb = basis(normal);
    let s = sin(tangent_rot);
    let c = cos(tangent_rot);
    let tangent = c * tb[0] + s * tb[1];
    let bitangent = c * tb[1] - s * tb[0];
    let tangent_space = mat3x3<f32>(tangent, bitangent, normal);

    let count = u32(params.e.z);
    let inv_count = 1.0 / f32(count);
    let skew = 3.5;
    var bits = 0u;
    for (var i = 0u; i < count; i++) {
        let a = f32(i) * GOLDEN;
        let spiral = vec2<f32>(cos(a), sin(a));
        let inner_r = pow(f32(i) * inv_count, skew * 0.5);
        let outer_r = pow(f32(i + 1u) * inv_count, skew * 0.5);
        let inner = spiral * inner_r;
        let outer = spiral * outer_r;
        let weight = sqrt(outer_r * outer_r - inner_r * inner_r);
        let offset = (outer - inner) * dither + inner;
        let projected = transform * vec3<f32>(offset, 1.0);
        var coords = projected.xy;
        if (params.f.x < 0.5) {
            coords = coords / projected.z;
        }
        let data = sample_packed(coords, mip_bias + log2(max(outer_r, 1e-6)));
        let sample_depth = bitcast<f32>(data);
        let d_pos = unproject_offset(coords, sample_depth, -view_pos);
        let len2 = dot(d_pos, d_pos);
        if (len2 < radius * radius && dot(d_pos, normal) > 0.0) {
            let inv_len = inverseSqrt(len2);
            var dir = d_pos * inv_len;
            let sn = decode_normal(data);
            let slope = inverseSqrt(max(dot(sn, view_dir), params.c.w));
            var occ_radius = (radius * weight) * (slope * inv_len);
            if (dot(sn, dir) < params.d.x) {
                let adjusted = -occ_radius / max(1.0 - occ_radius * occ_radius * 0.5, 1e-6);
                dir = normalize(sn * adjusted + dir);
            } else {
                occ_radius = occ_radius * mix(1.0, slope, params.d.y);
            }
            let hemi = dir * tangent_space;
            let mul = inverseSqrt(max(hemi.z * 8.0 + 8.0, 1e-6));
            let sphere = hemi.xy * mul + 0.5;
            var ray_bits = sample_lut(vec3<f32>(sphere, occ_radius * 0.70710678));
            if (hemi.z <= -0.99) {
                ray_bits = 0u;
            }
            bits = bits | ray_bits;
        }
    }
    let occlusion = 1.0 - f32(countOneBits(bits & 0xFFFFu)) / f32(RAYS);
    textureStore(raw_out, vec2<i32>(id.xy), vec4<f32>(occlusion, 0.0, 0.0, 1.0));
}

// ---- CORTAO filter: four pixels per thread, a sparse depth- and normal-aware blur. ----

fn unpack_nx(p: vec4<u32>) -> vec4<i32> {
    let b = NORMAL_BITS / 2u;
    return (vec4<i32>(p) << vec4<u32>(32u - b)) >> vec4<u32>(32u - b);
}

fn unpack_ny(p: vec4<u32>) -> vec4<i32> {
    let b = NORMAL_BITS / 2u;
    return (vec4<i32>(p) << vec4<u32>(32u - b * 2u)) >> vec4<u32>(32u - b);
}

struct Weights {
    depth_mul: vec4<f32>,
    depth_offset: f32,
    delta_x: vec4<f32>,
    delta_y: vec4<f32>,
    nx: vec4<i32>,
    ny: vec4<i32>,
    normal_mul: f32,
};

fn weight(w: Weights, data: vec4<u32>, offset: vec2<i32>) -> vec4<f32> {
    let depth = bitcast<vec4<f32>>(data) * w.depth_mul + vec4<f32>(w.depth_offset);
    var error = abs(w.delta_x * f32(offset.x) + (w.delta_y * f32(offset.y) + depth));
    let dx = unpack_nx(data) - w.nx;
    let dy = unpack_ny(data) - w.ny;
    let ne = vec4<f32>(dx * dx + dy * dy);
    error = ne * w.normal_mul + error;
    return exp2(-error);
}

// The four texels around a corner, in the order a gather returns them: (-x,+y), (+x,+y),
// (+x,-y), (-x,-y).
fn quad_u(c: vec2<i32>) -> vec4<u32> {
    let dims = vec2<i32>(textureDimensions(packed, 0));
    let a = clamp(c + vec2<i32>(-1, 0), vec2<i32>(0), dims - 1);
    let b = clamp(c, vec2<i32>(0), dims - 1);
    let e = clamp(c + vec2<i32>(0, -1), vec2<i32>(0), dims - 1);
    let f = clamp(c + vec2<i32>(-1, -1), vec2<i32>(0), dims - 1);
    return vec4<u32>(textureLoad(packed, a, 0).r, textureLoad(packed, b, 0).r, textureLoad(packed, e, 0).r, textureLoad(packed, f, 0).r);
}

fn quad_f(c: vec2<i32>) -> vec4<f32> {
    let dims = vec2<i32>(textureDimensions(raw, 0));
    let a = clamp(c + vec2<i32>(-1, 0), vec2<i32>(0), dims - 1);
    let b = clamp(c, vec2<i32>(0), dims - 1);
    let e = clamp(c + vec2<i32>(0, -1), vec2<i32>(0), dims - 1);
    let f = clamp(c + vec2<i32>(-1, -1), vec2<i32>(0), dims - 1);
    return vec4<f32>(textureLoad(raw, a, 0).r, textureLoad(raw, b, 0).r, textureLoad(raw, e, 0).r, textureLoad(raw, f, 0).r);
}

@compute @workgroup_size(8, 8, 1)
fn cs_cortao_filter(@builtin(global_invocation_id) id: vec3<u32>) {
    let res = vec2<u32>(params.size.xy);
    let p = (id.xy << vec2<u32>(1u)) | vec2<u32>(1u);
    if (p.x > res.x || p.y > res.y) {
        return;
    }
    let c = vec2<i32>(p);
    let center = quad_u(c);
    if (all(center == vec4<u32>(0u))) {
        return;
    }
    let cd = bitcast<vec4<f32>>(center);
    let inv = 1.0 / max(cd, vec4<f32>(1e-6));
    var w: Weights;
    let sens = params.e.x;
    w.depth_mul = sens * inv;
    w.depth_offset = -sens;
    w.delta_x = (cd.xxww - cd.yyzz) * inv * sens;
    w.delta_y = (cd.wzzw - cd.xyyx) * inv * sens;
    w.nx = unpack_nx(center);
    w.ny = unpack_ny(center);
    w.normal_mul = params.e.y * (1.0 / f32(1u << (NORMAL_BITS / 2u)));
    var sum = quad_f(c);
    var wsum = vec4<f32>(1.0);
    let offsets = array<vec2<i32>, 4>(vec2<i32>(-3, 0), vec2<i32>(3, 0), vec2<i32>(0, -3), vec2<i32>(0, 3));
    for (var i = 0; i < 4; i++) {
        let o = offsets[i];
        let ww = weight(w, quad_u(c + o), o);
        sum = sum + quad_f(c + o) * ww;
        wsum = wsum + ww;
    }
    let ao = pow(clamp(sum / wsum, vec4<f32>(0.0), vec4<f32>(1.0)), vec4<f32>(params.a.y));
    let coords = vec4<u32>(p - vec2<u32>(1u), p);
    let out = array<vec2<u32>, 4>(coords.xw, coords.zw, coords.zy, coords.xy);
    for (var i = 0u; i < 4u; i++) {
        let o = out[i];
        if (center[i] != 0u && o.x < res.x && o.y < res.y) {
            textureStore(ao_out, vec2<i32>(o), vec4<f32>(ao[i], 0.0, 0.0, 1.0));
        }
    }
}

// ---- CORTAO denoise: a separable blur that keeps edges. ----

// Neighbours along `dir`, up to 4 pixels away, weighted by distance (a Gaussian), by how close
// their depth is (relative to the centre's, so it works near and far) and by how alike their
// normals are: noise is smoothed, creases and silhouettes are not. Sky pixels are left out.
fn cortao_blur(p: vec2<i32>, dir: vec2<i32>) {
    let size = vec2<i32>(params.size.xy);
    if (p.x >= size.x || p.y >= size.y) {
        return;
    }
    if (depth_at(p) >= 1.0) {
        textureStore(ao_out, p, vec4<f32>(1.0, 0.0, 0.0, 1.0));
        return;
    }
    let z0 = view_at(p).z;
    let n0 = normal_at(p);
    var sum = textureLoad(raw, p, 0).r;
    var wsum = 1.0;
    for (var i = 1; i <= 4; i++) {
        let g = exp(-f32(i * i) / 8.0);
        for (var s = -1; s <= 1; s += 2) {
            let q = p + dir * (i * s);
            if (any(q < vec2<i32>(0)) || any(q >= size) || depth_at(q) >= 1.0) {
                continue;
            }
            let dz = abs(view_at(q).z - z0) / max(abs(z0), 1e-3);
            let nd = max(dot(n0, normal_at(q)), 0.0);
            let w = g * exp2(-dz * 80.0) * pow(nd, 16.0);
            sum = sum + textureLoad(raw, q, 0).r * w;
            wsum = wsum + w;
        }
    }
    textureStore(ao_out, p, vec4<f32>(sum / wsum, 0.0, 0.0, 1.0));
}

@compute @workgroup_size(8, 8, 1)
fn cs_cortao_blur_x(@builtin(global_invocation_id) id: vec3<u32>) {
    cortao_blur(vec2<i32>(id.xy), vec2<i32>(1, 0));
}

@compute @workgroup_size(8, 8, 1)
fn cs_cortao_blur_y(@builtin(global_invocation_id) id: vec3<u32>) {
    cortao_blur(vec2<i32>(id.xy), vec2<i32>(0, 1));
}

// ---- GTAO. ----

fn view_at(p: vec2<i32>) -> vec3<f32> {
    return view_from(uv_of(p), depth_at(p));
}

fn view_from(uv: vec2<f32>, d: f32) -> vec3<f32> {
    let ndc = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
    let v = params.inv_proj * ndc;
    return v.xyz / v.w;
}

fn fast_acos(x: f32) -> f32 {
    let a = abs(x);
    var r = -0.156583 * a + 1.570796;
    r = r * sqrt(max(1.0 - a, 0.0));
    return select(3.14159265 - r, r, x >= 0.0);
}

@compute @workgroup_size(8, 8, 1)
fn cs_gtao(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = vec2<i32>(params.size.xy);
    let p = vec2<i32>(id.xy);
    if (p.x >= size.x || p.y >= size.y) {
        return;
    }
    if (depth_at(p) >= 1.0) {
        textureStore(raw_out, p, vec4<f32>(1.0));
        return;
    }
    let pos = view_at(p);
    let n = normal_at(p);
    var v = normalize(-pos);
    if (params.f.x > 0.5) {
        v = vec3<f32>(0.0, 0.0, 1.0);
    }
    let radius = params.a.x;
    // The radius in pixels at this depth.
    var screen_radius: f32;
    if (params.f.x > 0.5) {
        screen_radius = radius * params.proj[1][1] * params.size.y * 0.5;
    } else {
        screen_radius = radius * params.proj[1][1] * params.size.y * 0.5 / max(-pos.z, 1e-3);
    }
    if (screen_radius < 1.0) {
        textureStore(raw_out, p, vec4<f32>(1.0));
        return;
    }
    let slices = u32(params.e.z);
    let steps = u32(params.e.w);
    let noise_seed = hash1(seed_of(id.xy) + u32(params.a.z));
    let noise_slice = f32(noise_seed & 0xFFFFu) / 65535.0;
    let noise_step = f32(noise_seed >> 16u) / 65535.0;
    let falloff_range = 0.615 * radius;
    let falloff_from = radius * (1.0 - 0.615);
    let falloff_mul = -1.0 / falloff_range;
    let falloff_add = falloff_from / falloff_range + 1.0;
    var visibility = 0.0;
    for (var s = 0u; s < slices; s++) {
        let phi = (f32(s) + noise_slice) * 3.14159265 / f32(slices);
        let dir2 = vec2<f32>(cos(phi), -sin(phi));
        let dir3 = vec3<f32>(cos(phi), sin(phi), 0.0);
        let ortho = dir3 - dot(dir3, v) * v;
        let axis = normalize(cross(dir3, v));
        let pn = n - axis * dot(n, axis);
        let pn_len = length(pn);
        let sign_n = sign(dot(ortho, pn));
        let cos_n = clamp(dot(pn, v) / max(pn_len, 1e-5), 0.0, 1.0);
        let nn = sign_n * fast_acos(cos_n);
        let low0 = cos(nn + 1.5707963);
        let low1 = cos(nn - 1.5707963);
        var h0 = low0;
        var h1 = low1;
        for (var k = 0u; k < steps; k++) {
            var t = (f32(k) + noise_step) / f32(steps);
            t = t * t;
            let off = dir2 * max(t * screen_radius, f32(k) + 1.0);
            let q0 = clamp(p + vec2<i32>(round(off)), vec2<i32>(0), size - 1);
            let q1 = clamp(p - vec2<i32>(round(off)), vec2<i32>(0), size - 1);
            let d0 = view_at(q0) - pos;
            let d1 = view_at(q1) - pos;
            let l0 = length(d0);
            let l1 = length(d1);
            let w0 = clamp(l0 * falloff_mul + falloff_add, 0.0, 1.0);
            let w1 = clamp(l1 * falloff_mul + falloff_add, 0.0, 1.0);
            let c0 = mix(low0, dot(d0 / max(l0, 1e-5), v), w0);
            let c1 = mix(low1, dot(d1 / max(l1, 1e-5), v), w1);
            h0 = max(h0, c0);
            h1 = max(h1, c1);
        }
        var a0 = -fast_acos(clamp(h1, -1.0, 1.0));
        var a1 = fast_acos(clamp(h0, -1.0, 1.0));
        a0 = nn + clamp(a0 - nn, -1.5707963, 1.5707963);
        a1 = nn + clamp(a1 - nn, -1.5707963, 1.5707963);
        let arc0 = (cos_n + 2.0 * a0 * sin(nn) - cos(2.0 * a0 - nn)) / 4.0;
        let arc1 = (cos_n + 2.0 * a1 * sin(nn) - cos(2.0 * a1 - nn)) / 4.0;
        visibility = visibility + pn_len * (arc0 + arc1);
    }
    visibility = clamp(visibility / f32(slices), 0.0, 1.0);
    textureStore(raw_out, p, vec4<f32>(visibility, 0.0, 0.0, 1.0));
}

// A 4×4 blur that keeps to similar depths.
@compute @workgroup_size(8, 8, 1)
fn cs_gtao_denoise(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = vec2<i32>(params.size.xy);
    let p = vec2<i32>(id.xy);
    if (p.x >= size.x || p.y >= size.y) {
        return;
    }
    let center = view_at(p).z;
    var sum = 0.0;
    var wsum = 0.0;
    for (var y = -2; y <= 1; y++) {
        for (var x = -2; x <= 1; x++) {
            let q = clamp(p + vec2<i32>(x, y), vec2<i32>(0), size - 1);
            let dz = abs(view_at(q).z - center) / max(abs(center), 1e-3);
            let w = exp2(-dz * 60.0);
            sum = sum + textureLoad(raw, q, 0).r * w;
            wsum = wsum + w;
        }
    }
    let ao = pow(clamp(sum / max(wsum, 1e-5), 0.0, 1.0), params.a.y);
    textureStore(ao_out, p, vec4<f32>(ao, 0.0, 0.0, 1.0));
}

// ---- Half resolution, brought up to full. ----

// The view-space depth of full-resolution pixel `q`.
fn full_z(q: vec2<i32>) -> f32 {
    let uv = (vec2<f32>(q) + 0.5) / vec2<f32>(textureDimensions(depth_tex));
    return view_from(uv, textureLoad(depth_tex, q, 0)).z;
}

// Each full-resolution pixel from the four half-resolution ones around it (`raw`), weighed
// bilinearly and by how close their depth is to its own: no dark fringe crosses an edge onto
// what's in front. Where none is close, the closest in depth.
@compute @workgroup_size(8, 8, 1)
fn cs_upsample(@builtin(global_invocation_id) id: vec3<u32>) {
    let full = vec2<i32>(textureDimensions(depth_tex));
    let q = vec2<i32>(id.xy);
    if (q.x >= full.x || q.y >= full.y) {
        return;
    }
    if (textureLoad(depth_tex, q, 0) >= 1.0) {
        textureStore(ao_out, q, vec4<f32>(1.0, 0.0, 0.0, 1.0));
        return;
    }
    let low = vec2<i32>(textureDimensions(raw));
    let z = full_z(q);
    // A half-resolution pixel sits on the full one at twice its coordinates.
    let f = vec2<f32>(q) * 0.5;
    let base = vec2<i32>(floor(f));
    let t = f - floor(f);
    var sum = 0.0;
    var wsum = 0.0;
    var best = 1.0;
    var best_dz = 1e30;
    for (var y = 0; y <= 1; y++) {
        for (var x = 0; x <= 1; x++) {
            let p = min(base + vec2<i32>(x, y), low - 1);
            let bilinear = select(1.0 - t.x, t.x, x == 1) * select(1.0 - t.y, t.y, y == 1);
            let dz = abs(full_z(min(p * 2, full - 1)) - z) / max(abs(z), 1e-3);
            let ao = textureLoad(raw, p, 0).r;
            let w = bilinear * exp2(-dz * 80.0);
            sum = sum + ao * w;
            wsum = wsum + w;
            if (dz < best_dz) {
                best_dz = dz;
                best = ao;
            }
        }
    }
    var ao = best;
    if (wsum > 1e-4) {
        ao = sum / wsum;
    }
    textureStore(ao_out, q, vec4<f32>(ao, 0.0, 0.0, 1.0));
}
