// Shadow casters: depth from the light's view. Cutout materials cut their holes here too.

struct ShadowPass {
    view_proj: mat4x4<f32>,
    // x: seconds of game time.
    misc: vec4<f32>,
    // Where the light is: xyz towards a directional light (w 1), or a spot or point light's
    // position (w 0).
    eye: vec4<f32>,
};

@group(0) @binding(0) var<uniform> pass_: ShadowPass;

// The light as an eye for the object `o` (what faces the camera faces the light here):
// far back towards a directional light, as an orthographic camera's eye is.
fn light_eye(o: Object) -> vec3<f32> {
    if (pass_.eye.w > 0.5) {
        return o.model[3].xyz + pass_.eye.xyz * 1.0e4;
    }
    return pass_.eye.xyz;
}

struct ShadowOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) instance: u32,
    @location(2) world: vec3<f32>,
    @location(3) color: vec4<f32>,
    @location(4) uv1: vec2<f32>,
};

@vertex
fn vs_shadow(in: VsIn, @builtin(instance_index) inst: u32) -> ShadowOut {
    let o = objects[inst];
    let sk = posed(in, o);
    var out: ShadowOut;
    var vi: VertexInput;
    vi.position = sk.pos;
    vi.normal = sk.normal;
    vi.tangent = vec4<f32>(sk.tangent, in.tangent.w);
    vi.uv = in.uv;
    vi.uv1 = in.uv1;
    vi.color = in.color;
    vi.world = (o.model * vec4<f32>(sk.pos, 1.0)).xyz;
    vi.time = pass_.misc.x;
    vi.eye = object_eye(o, light_eye(o));
    vi.shadow = true;
    vi.origin = o.model[3].xyz;
    vi.to_object = transpose(o.normal);
    vi.wind = o.wind;
    let world = o.model * vec4<f32>(material_vertex(vi).position, 1.0);
    var clip = pass_.view_proj * world;
    // Casters behind a directional light's near plane still cast: pancaking. Not a spot or
    // point light's: what's behind those is behind the light, and flattening a triangle that
    // crosses the near plane bends the depth of the part that shows.
    if (pass_.eye.w > 0.5) {
        clip.z = max(clip.z, 0.0);
    }
    out.clip = clip;
    out.uv = material_uv(in.uv);
    out.uv1 = in.uv1;
    out.color = in.color;
    out.instance = inst;
    out.world = world.xyz;
    return out;
}

@fragment
fn fs_shadow_cutout(in: ShadowOut) {
    // Only the alpha matters here: the input has what alpha may depend on.
    var si: SurfaceInput;
    si.world = in.world;
    si.normal = vec3<f32>(0.0, 1.0, 0.0);
    si.tangent = vec4<f32>(1.0, 0.0, 0.0, 1.0);
    si.uv = in.uv;
    si.uv1 = in.uv1;
    si.color = in.color;
    si.view_dir = vec3<f32>(0.0, 1.0, 0.0);
    si.screen = in.clip.xy;
    si.screen_uv = vec2<f32>(0.0);
    si.depth = 0.0;
    si.time = pass_.misc.x;
    let o = objects[in.instance];
    si.tint = o.tint;
    si.eye = object_eye(o, light_eye(o));
    si.origin = o.model[3].xyz;
    si.to_object = transpose(o.normal);
    si.local = (si.to_object * vec4<f32>(in.world, 1.0)).xyz;
    clip_alpha(material_alpha(si));
}
