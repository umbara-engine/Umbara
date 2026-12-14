// A planar reflection's image halved: each pixel the mean of the four under it in the level
// before (see planar.wgsl).

@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var dst: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(8, 8)
fn cs_down(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(dst);
    if (id.x >= size.x || id.y >= size.y) {
        return;
    }
    let last = vec2<i32>(textureDimensions(src)) - 1;
    let p = vec2<i32>(id.xy) * 2;
    let c = textureLoad(src, min(p, last), 0) + textureLoad(src, min(p + vec2<i32>(1, 0), last), 0)
        + textureLoad(src, min(p + vec2<i32>(0, 1), last), 0) + textureLoad(src, min(p + vec2<i32>(1, 1), last), 0);
    textureStore(dst, vec2<i32>(id.xy), c * 0.25);
}
