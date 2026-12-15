
// ---- Blue noise (see noise.rs). ----

// Four blue noise numbers, 0 to 1, for `pixel` in frame `frame`: the texture tiled across the
// screen, shifted for each `dimension` (so a pass taking several numbers a pixel doesn't take
// the same ones twice), and each value moved on by the golden ratio every frame, so a pixel's
// values over time are evenly spread too.
fn blue_noise(tex: texture_2d<f32>, pixel: vec2<u32>, frame: u32, dimension: u32) -> vec4<f32> {
    let shift = vec2<u32>(dimension * 37u, dimension * 71u);
    let v = textureLoad(tex, (pixel + shift) % vec2<u32>(128u), 0);
    return fract(v + f32(frame % 4096u) * 0.61803398875 + f32(dimension) * 0.41421356);
}
