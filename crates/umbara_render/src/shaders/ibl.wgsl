// Image-based lighting from the environment cubemap: its mips, the irradiance (diffuse light
// from every direction) and the prefiltered specular cubemap (one mip per roughness).

struct IblParams {
    // x: roughness (prefilter), y: source size, z: samples, w: source mip count.
    p: vec4<f32>,
};

@group(0) @binding(0) var src: texture_cube<f32>;
@group(0) @binding(1) var src_sampler: sampler;
@group(0) @binding(2) var dst: texture_storage_2d_array<rgba16float, write>;
@group(0) @binding(3) var<uniform> params: IblParams;
// The level below, as an array, for building mips.
@group(0) @binding(4) var below: texture_2d_array<f32>;
// A reflection probe's face as the camera drew it (HDR), for cs_probe_face.
@group(0) @binding(5) var face_src: texture_2d<f32>;

const PI: f32 = 3.14159265359;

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

fn hammersley(i: u32, n: u32) -> vec2<f32> {
    var b = i;
    b = (b << 16u) | (b >> 16u);
    b = ((b & 0x55555555u) << 1u) | ((b & 0xAAAAAAAAu) >> 1u);
    b = ((b & 0x33333333u) << 2u) | ((b & 0xCCCCCCCCu) >> 2u);
    b = ((b & 0x0F0F0F0Fu) << 4u) | ((b & 0xF0F0F0F0u) >> 4u);
    b = ((b & 0x00FF00FFu) << 8u) | ((b & 0xFF00FF00u) >> 8u);
    return vec2<f32>(f32(i) / f32(n), f32(b) * 2.3283064365386963e-10);
}

fn basis(n: vec3<f32>) -> mat3x3<f32> {
    let up = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), abs(n.y) < 0.999);
    let t = normalize(cross(up, n));
    let b = cross(n, t);
    return mat3x3<f32>(t, b, n);
}

// A mip of the environment: the average of the 2×2 texels above.
@compute @workgroup_size(8, 8, 1)
fn cs_downsample(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(dst).x;
    if (id.x >= size || id.y >= size) {
        return;
    }
    let p = vec2<i32>(id.xy) * 2;
    let f = i32(id.z);
    let c = textureLoad(below, p, f, 0) + textureLoad(below, p + vec2<i32>(1, 0), f, 0)
        + textureLoad(below, p + vec2<i32>(0, 1), f, 0) + textureLoad(below, p + vec2<i32>(1, 1), f, 0);
    textureStore(dst, vec2<i32>(id.xy), f, c * 0.25);
}

// Cosine-weighted light from the hemisphere around each direction.
@compute @workgroup_size(8, 8, 1)
fn cs_irradiance(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(dst).x;
    if (id.x >= size || id.y >= size) {
        return;
    }
    let n = cube_dir(id.z, (vec2<f32>(id.xy) + 0.5) / f32(size));
    let tbn = basis(n);
    let count = u32(params.p.z);
    let lod = max(params.p.w - 4.0, 0.0);
    var sum = vec3<f32>(0.0);
    for (var i = 0u; i < count; i++) {
        let xi = hammersley(i, count);
        let phi = 2.0 * PI * xi.x;
        let ct = sqrt(1.0 - xi.y);
        let st = sqrt(xi.y);
        let d = tbn * vec3<f32>(cos(phi) * st, sin(phi) * st, ct);
        sum = sum + textureSampleLevel(src, src_sampler, d, lod).rgb;
    }
    textureStore(dst, vec2<i32>(id.xy), i32(id.z), vec4<f32>(sum / f32(count), 1.0));
}

fn d_ggx(noh: f32, a: f32) -> f32 {
    let a2 = a * a;
    let d = noh * noh * (a2 - 1.0) + 1.0;
    return a2 / (PI * d * d);
}

// The environment as a surface of `roughness` reflects it (GGX), for one mip of the
// specular cubemap; samples read blurrier mips where they're sparse (filtered importance
// sampling).
@compute @workgroup_size(8, 8, 1)
fn cs_prefilter(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(dst).x;
    if (id.x >= size || id.y >= size) {
        return;
    }
    let n = cube_dir(id.z, (vec2<f32>(id.xy) + 0.5) / f32(size));
    let tbn = basis(n);
    let roughness = params.p.x;
    let a = roughness * roughness;
    let count = u32(params.p.z);
    let src_size = params.p.y;
    let texel_solid = 4.0 * PI / (6.0 * src_size * src_size);
    var sum = vec3<f32>(0.0);
    var weight = 0.0;
    for (var i = 0u; i < count; i++) {
        let xi = hammersley(i, count);
        let phi = 2.0 * PI * xi.x;
        let ct = sqrt((1.0 - xi.y) / (1.0 + (a * a - 1.0) * xi.y));
        let st = sqrt(1.0 - ct * ct);
        let h = tbn * vec3<f32>(cos(phi) * st, sin(phi) * st, ct);
        let l = normalize(2.0 * dot(n, h) * h - n);
        let nol = dot(n, l);
        if (nol > 0.0) {
            let noh = max(dot(n, h), 0.0);
            let pdf = d_ggx(noh, a) * 0.25;
            let sample_solid = 1.0 / (f32(count) * pdf + 1e-5);
            let lod = clamp(0.5 * log2(sample_solid / texel_solid) + 1.0, 0.0, params.p.w - 1.0);
            sum = sum + textureSampleLevel(src, src_sampler, l, lod).rgb * nol;
            weight = weight + nol;
        }
    }
    textureStore(dst, vec2<i32>(id.xy), i32(id.z), vec4<f32>(sum / max(weight, 1e-4), 1.0));
}

// A reflection probe's face into its cubemap layer (params.p.x): mirrored, as a camera's image
// is a cube face seen from inside.
@compute @workgroup_size(8, 8, 1)
fn cs_probe_face(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(dst).x;
    if (id.x >= size || id.y >= size) {
        return;
    }
    let c = textureLoad(face_src, vec2<i32>(i32(size - 1u - id.x), i32(id.y)), 0);
    textureStore(dst, vec2<i32>(id.xy), i32(params.p.x), vec4<f32>(max(c.rgb, vec3<f32>(0.0)), 1.0));
}

// The irradiance as nine spherical harmonics (see view.wgsl's `sky_irradiance`): its cube
// (read as six layers) projected on them, each texel by the solid angle it covers. One
// workgroup; each thread sums a share of the texels, then the first adds up the rest.
@group(0) @binding(6) var<storage, read_write> sh_out: array<vec4<f32>, 9>;
var<workgroup> sh_part: array<array<vec3<f32>, 9>, 64>;
var<workgroup> sh_weight: array<f32, 64>;

fn ibl_sh9(d: vec3<f32>) -> array<f32, 9> {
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

@compute @workgroup_size(64)
fn cs_irradiance_sh(@builtin(local_invocation_index) li: u32) {
    let size = textureDimensions(below).x;
    let per_face = size * size;
    let total = per_face * 6u;
    var acc: array<vec3<f32>, 9>;
    var weight = 0.0;
    for (var i = li; i < total; i += 64u) {
        let face = i / per_face;
        let r = i % per_face;
        let xy = vec2<u32>(r % size, r / size);
        let uv = (vec2<f32>(xy) + 0.5) / f32(size);
        let st = uv * 2.0 - 1.0;
        let w = pow(1.0 + dot(st, st), -1.5);
        let c = textureLoad(below, vec2<i32>(xy), i32(face), 0).rgb * w;
        let y = ibl_sh9(cube_dir(face, uv));
        for (var k = 0u; k < 9u; k++) {
            acc[k] += c * y[k];
        }
        weight += w;
    }
    sh_part[li] = acc;
    sh_weight[li] = weight;
    workgroupBarrier();
    if (li != 0u) {
        return;
    }
    var sum: array<vec3<f32>, 9>;
    var all = 0.0;
    for (var t = 0u; t < 64u; t++) {
        for (var k = 0u; k < 9u; k++) {
            sum[k] += sh_part[t][k];
        }
        all += sh_weight[t];
    }
    // The weights add up to the sphere's 4π.
    let scale = 4.0 * PI / max(all, 1e-6);
    for (var k = 0u; k < 9u; k++) {
        sh_out[k] = vec4<f32>(sum[k] * scale, 0.0);
    }
}
