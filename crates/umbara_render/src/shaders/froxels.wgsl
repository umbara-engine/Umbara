// Volumetric fog's froxels: a grid of cells lined up with the camera, its screen cut into
// tiles and its view depth into slices (thin near the camera, thicker further away) up to
// the fog's distance. Shared by the passes that fill the grid (`volumetric.wgsl`) and add it
// up and lay it over the image (`fog_composite.wgsl`); each declares `fp`.

struct FogParams {
    // The camera's projection undone (without jitter), and its view space placed in the world.
    inv_proj: mat4x4<f32>,
    inv_view: mat4x4<f32>,
    // From this frame's view space to last frame's, and last frame's projection.
    reproject: mat4x4<f32>,
    prev_proj: mat4x4<f32>,
    // xyz: froxels across, down and deep; w: 1 when last frame's grid carries over.
    grid: vec4<f32>,
    // The view depths the slices span: this frame's (xy), last frame's (zw).
    slices: vec4<f32>,
    // Density (per meter, at the base height), base height, falloff (per meter above it),
    // anisotropy (-1 back to 1 forward scattering).
    fog: vec4<f32>,
    // Tint (rgb); w: how much the sky lights it.
    tint: vec4<f32>,
    // x: how much point and spot lights light it, y: the frame, z: the share of last frame's
    // grid kept.
    opts: vec4<f32>,
}

// The slices' spacing: each slice's far side at `near + (far - near) * (2^(5w) - 1) / 31`
// for `w` 0 to 1 through them; about 30 times thicker at the far end than at the near one.
const SLICE_CURVE: f32 = 5.0;

// The view depth `w` (0 to 1) through slices spanning `near` to `far`.
fn slice_depth(w: f32, near: f32, far: f32) -> f32 {
    return near + (far - near) * (exp2(w * SLICE_CURVE) - 1.0) / 31.0;
}

// How far (0 to 1, more past the far end) through slices spanning `near` to `far` the view
// depth `d` is.
fn depth_slice(d: f32, near: f32, far: f32) -> f32 {
    return log2(1.0 + 31.0 * max(d - near, 0.0) / max(far - near, 1e-3)) / SLICE_CURVE;
}

// The view ray through a point of the screen (`uv` 0 to 1 from the top left), in view space:
// where it meets the near plane and the far one. Parallel to the view for an orthographic
// camera, from the eye for a perspective one.
struct FroxelRay {
    a: vec3<f32>,
    b: vec3<f32>,
}

fn froxel_ray(uv: vec2<f32>) -> FroxelRay {
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let a = fp.inv_proj * vec4<f32>(ndc, 0.0, 1.0);
    let b = fp.inv_proj * vec4<f32>(ndc, 1.0, 1.0);
    var r: FroxelRay;
    r.a = a.xyz / a.w;
    r.b = b.xyz / b.w;
    return r;
}

// The point of `r` at view depth `d` (view space).
fn ray_point(r: FroxelRay, d: f32) -> vec3<f32> {
    let t = (-d - r.a.z) / (r.b.z - r.a.z);
    return mix(r.a, r.b, t);
}
