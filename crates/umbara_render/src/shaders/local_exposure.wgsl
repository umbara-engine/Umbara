// Local exposure: each area of the image brought towards a mid grey (the shade lifted, the
// glare tamed, the contrast within each area kept). Its areas' brightness is worked out here,
// at an eighth of the size; the composite reads it back by brightness (an area much brighter
// or darker than a pixel counts little for it: no halos along a bright edge).

@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var smp: sampler;

const LUMA: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);

// An 8 x 8 block's mean brightness: 16 bilinear taps, 2 x 2 pixels each.
@fragment
fn fs_down(v: FsOut) -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(src));
    let centre = floor(v.pos.xy) * 8.0 + 4.0;
    var sum = 0.0;
    for (var y = 0; y < 4; y++) {
        for (var x = 0; x < 4; x++) {
            let p = centre + vec2<f32>(f32(x) * 2.0 - 3.0, f32(y) * 2.0 - 3.0);
            let c = textureSampleLevel(src, smp, clamp(p / size, vec2<f32>(0.0), vec2<f32>(1.0)), 0.0).rgb;
            sum = sum + min(max(dot(c, LUMA), 0.0), 1.0e4);
        }
    }
    return vec4<f32>(sum / 16.0, 0.0, 0.0, 1.0);
}

// Each area smoothed over its 3 x 3 neighbours like it (by distance and by how many stops
// apart they are; a neighbour counts at most 4 x its own brightness: a lamp beside a wall
// doesn't brighten the wall's area).
@fragment
fn fs_blur(v: FsOut) -> @location(0) vec4<f32> {
    let size = vec2<i32>(textureDimensions(src));
    let p = vec2<i32>(v.pos.xy);
    let l0 = textureLoad(src, p, 0).r;
    var sum = 0.0;
    var weights = 0.0;
    for (var k = 0; k < 9; k++) {
        let o = vec2<i32>(k % 3 - 1, k / 3 - 1);
        let lq = textureLoad(src, clamp(p + o, vec2<i32>(0), size - 1), 0).r;
        let st = log2(max(lq, 1e-5) / max(l0, 1e-5));
        let w = exp(-f32(dot(o, o)) * 0.7 - 0.5 * st * st);
        sum = sum + min(lq, 4.0 * l0 + 1e-3) * w;
        weights = weights + w;
    }
    return vec4<f32>(sum / max(weights, 1e-5), 0.0, 0.0, 1.0);
}
