// The lens: depth of field (a disc of samples as wide as each pixel's blur, from its depth
// and the focus) and motion blur (samples along each pixel's motion), on the HDR image.

struct LensParams {
    // x: near, y: far, z: orthographic (1), w: motion blur (shutter, 0 to 1).
    clip: vec4<f32>,
    // x: focus distance, y: focus range, z: samples, w: depth of field (0 off, 1 by hand,
    // 2 a lens).
    focus: vec4<f32>,
    // By hand: x, y how far in front and behind things take to blur to their most (meters),
    // z, w their most (pixels).
    manual: vec4<f32>,
    // A lens: x its aperture's width, y its focal length (meters), z pixels to a meter of
    // its sensor, w the most anything blurs (pixels).
    lens: vec4<f32>,
};

@group(0) @binding(0) var scene: texture_2d<f32>;
@group(0) @binding(1) var depth: texture_depth_2d;
@group(0) @binding(2) var velocity: texture_2d<f32>;
@group(0) @binding(3) var smp: sampler;
@group(0) @binding(4) var<uniform> params: LensParams;

// Meters from the camera at `uv`.
fn distance_at(uv: vec2<f32>) -> f32 {
    let size = vec2<f32>(textureDimensions(depth));
    let d = textureLoad(depth, vec2<i32>(clamp(uv * size, vec2<f32>(0.0), size - 1.0)), 0);
    let near = params.clip.x;
    let far = params.clip.y;
    if (params.clip.z > 0.5) {
        return near + d * (far - near);
    }
    return near * far / max(far - d * (far - near), 1e-6);
}

// The colour of the texel at `uv`, as its depth is read (no mixing across an edge), with its
// alpha: an overlay camera's image is premultiplied, blurred whole.
fn texel(uv: vec2<f32>) -> vec4<f32> {
    let size = vec2<f32>(textureDimensions(scene));
    return textureLoad(scene, vec2<i32>(clamp(uv * size, vec2<f32>(0.0), size - 1.0)), 0);
}

// How blurred `uv` is: the radius of its blur (pixels), 0 in focus.
fn blur_at(uv: vec2<f32>) -> f32 {
    let z = distance_at(uv);
    let focus = params.focus.x;
    if (params.focus.w > 1.5) {
        // A thin lens: the circle a point at `z` makes on the sensor when `focus` is sharp.
        let f = params.lens.y;
        let s = max(focus, f * 1.01);
        let coc = params.lens.x * f * abs(z - s) / max(z * (s - f), 1e-6);
        return min(coc * params.lens.z * 0.5, params.lens.w);
    }
    let half_range = max(params.focus.y, 0.0) * 0.5;
    if (z < focus - half_range) {
        let off = focus - half_range - z;
        return clamp(off / max(params.manual.x, 0.01), 0.0, 1.0) * params.manual.z;
    }
    let off = max(z - focus - half_range, 0.0);
    return clamp(off / max(params.manual.y, 0.01), 0.0, 1.0) * params.manual.w;
}

@fragment
fn fs_lens(in: FsOut) -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(scene));
    // Alpha too: an overlay camera's (a cockpit, a weapon) is laid over the one under it by
    // it, so it's blurred with the colour (premultiplied), not made opaque.
    var color = textureSampleLevel(scene, smp, in.uv, 0.0);
    // Depth of field: a golden-angle disc, each sample counted as much as its own blur
    // reaches this pixel (sharp things in front don't smear over what's behind them).
    if (params.focus.w > 0.5) {
        let coc = blur_at(in.uv);
        if (coc > 0.5) {
            var sum = color;
            var weight = 1.0;
            let n = i32(params.focus.z);
            for (var i = 1; i <= n; i++) {
                let r = sqrt(f32(i) / f32(n)) * coc;
                let a = f32(i) * 2.39996;
                let uv = in.uv + vec2<f32>(cos(a), sin(a)) * r / size;
                let reach = blur_at(uv);
                let w = clamp(reach - r + 1.0, 0.0, 1.0);
                sum += texel(uv) * w;
                weight += w;
            }
            color = sum / weight;
        }
    }
    // Motion blur: along the pixel's motion this frame, centred on it.
    if (params.clip.w > 0.0) {
        let vsize = vec2<f32>(textureDimensions(velocity));
        let at = in.uv * vsize;
        // The fastest motion around (so what moves smears over what's beside it too).
        var v = vec2<f32>(0.0);
        for (var y = -1; y <= 1; y++) {
            for (var x = -1; x <= 1; x++) {
                let p = clamp(at + vec2<f32>(f32(x), f32(y)) * 16.0, vec2<f32>(0.0), vsize - 1.0);
                let m = textureLoad(velocity, vec2<i32>(p), 0).xy;
                if (dot(m, m) > dot(v, v)) {
                    v = m;
                }
            }
        }
        v = v * params.clip.w;
        let len = length(v * size);
        if (len > 1.0) {
            let n = i32(clamp(len, 2.0, 16.0));
            var sum = color;
            for (var i = 0; i < n; i++) {
                let t = (f32(i) + 0.5) / f32(n) - 0.5;
                sum += textureSampleLevel(scene, smp, in.uv - v * t, 0.0);
            }
            color = sum / f32(n + 1);
        }
    }
    return color;
}
