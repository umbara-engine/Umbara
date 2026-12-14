// A planar reflection's blur. A polished floor reflects sharply where things touch it and
// softer the higher up what it reflects is: each pixel of the mirror's image is blurred by
// how far what it shows is from the mirror's plane (from the image's depth), as wide on
// screen as `blur` meters for each meter of height make it there. The image is first halved
// again and again (`cs_down`); the blur reads the halving as wide as it needs, in a ring of
// taps round the pixel, so a wide blur costs what a narrow one does.

struct PlanarParams {
    inv_proj: mat4x4<f32>,
    inv_view: mat4x4<f32>,
    // The mirror's plane: dot(xyz, p) + w is a world point's height above it.
    plane: vec4<f32>,
    // xy: size, zw: 1 / size.
    size: vec4<f32>,
    // x: blur (meters of spread for each meter above the plane), y: the projection's vertical
    // scale, z: the widest blur (pixels), w: the halvings.
    p: vec4<f32>,
    // x: orthographic.
    q: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: PlanarParams;
@group(0) @binding(1) var depth_tex: texture_depth_2d;
@group(0) @binding(2) var mips: texture_2d<f32>;
@group(0) @binding(3) var linear_clamp: sampler;
@group(0) @binding(4) var out_tex: texture_storage_2d<rgba16float, write>;

// How wide (pixels) the blur is at a pixel: from how high above the plane what it shows is.
fn radius(px: vec2<u32>) -> f32 {
    let d = textureLoad(depth_tex, vec2<i32>(px), 0);
    if (d >= 1.0) {
        // nothing drawn there (the sky, what the plane left out): as far as can be
        return params.p.z;
    }
    let uv = (vec2<f32>(px) + 0.5) * params.size.zw;
    let ndc = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, d, 1.0);
    let h4 = params.inv_proj * ndc;
    let v = h4.xyz / h4.w;
    let world = (params.inv_view * vec4<f32>(v, 1.0)).xyz;
    let height = abs(dot(params.plane.xyz, world) + params.plane.w);
    // a meter there is this many pixels
    var per_meter = params.p.y * params.size.y * 0.5;
    if (params.q.x < 0.5) {
        per_meter = per_meter / max(-v.z, 0.01);
    }
    return min(params.p.x * height * per_meter, params.p.z);
}

@compute @workgroup_size(8, 8)
fn cs_blur(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = vec2<u32>(params.size.xy);
    if (id.x >= size.x || id.y >= size.y) {
        return;
    }
    let r = radius(id.xy);
    if (r < 0.75) {
        textureStore(out_tex, vec2<i32>(id.xy), textureLoad(mips, vec2<i32>(id.xy), 0));
        return;
    }
    let uv = (vec2<f32>(id.xy) + 0.5) * params.size.zw;
    // the halving whose pixels are about half the blur's radius, so the ring's taps overlap
    let lod = clamp(log2(r) - 1.0, 0.0, params.p.w - 1.0);
    var c = textureSampleLevel(mips, linear_clamp, uv, lod);
    for (var i = 0; i < 8; i++) {
        let a = f32(i) * 0.7853982 + 0.3927;
        let o = vec2<f32>(cos(a), sin(a)) * (r * 0.6) * params.size.zw;
        c += textureSampleLevel(mips, linear_clamp, uv + o, lod);
    }
    textureStore(out_tex, vec2<i32>(id.xy), c / 9.0);
}
