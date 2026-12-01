// Impostor capture: a model drawn from each direction of the atlas, unlit: its colour (linear,
// written through an sRGB target) and its normals in the model's own space.

struct Part {
    model: mat4x4<f32>,
    normal: mat4x4<f32>,
    // Linear base colour.
    color: vec4<f32>,
    // x: alpha cutoff (negative: opaque), y: normal scale, z: 1 with a normal map.
    params: vec4<f32>,
};

// Each view's projection times its view: the instance drawn is the view.
@group(0) @binding(0) var<storage, read> views: array<mat4x4<f32>>;

@group(1) @binding(0) var<uniform> part: Part;
@group(1) @binding(1) var base_map: texture_2d<f32>;
@group(1) @binding(2) var normal_map: texture_2d<f32>;
@group(1) @binding(3) var s_map: sampler;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) tangent: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec4<f32>,
};

@vertex
fn vs_bake(in: VsIn, @builtin(instance_index) view: u32) -> VsOut {
    var out: VsOut;
    out.clip = views[view] * part.model * vec4<f32>(in.pos, 1.0);
    out.uv = in.uv;
    out.normal = (part.normal * vec4<f32>(in.normal, 0.0)).xyz;
    out.tangent = vec4<f32>((part.model * vec4<f32>(in.tangent.xyz, 0.0)).xyz, in.tangent.w);
    return out;
}

struct FsOut {
    @location(0) color: vec4<f32>,
    @location(1) normal: vec4<f32>,
};

@fragment
fn fs_bake(in: VsOut, @builtin(front_facing) front: bool) -> FsOut {
    let c = textureSample(base_map, s_map, in.uv) * part.color;
    let texel = textureSample(normal_map, s_map, in.uv);
    if (part.params.x >= 0.0 && c.a < part.params.x) {
        discard;
    }
    var n = normalize(in.normal);
    if (!front) {
        n = -n;
    }
    if (part.params.z > 0.5) {
        var tn = texel.xyz * 2.0 - 1.0;
        tn = vec3<f32>(tn.xy * part.params.y, tn.z);
        let t = normalize(in.tangent.xyz - n * dot(n, in.tangent.xyz) + vec3<f32>(1.0e-6));
        let b = cross(n, t) * in.tangent.w;
        n = normalize(t * tn.x + b * tn.y + n * tn.z);
    }
    var out: FsOut;
    out.color = vec4<f32>(c.rgb, 1.0);
    out.normal = vec4<f32>(n * 0.5 + 0.5, 1.0);
    return out;
}
