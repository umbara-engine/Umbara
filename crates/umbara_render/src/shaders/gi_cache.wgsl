
// Per-pixel global illumination's cache of the scene's light (restir.wgsl), as the shaders
// that write it and those that read it find its cells: one buffer of the keys (two numbers a
// cell: its key, 0 when free, and the frame it was last asked for), then the cells (12 numbers
// each: where, its normal and samples, its light), then per-pixel GI's light for the view (4
// numbers a GI pixel). Cells are a stretch of surface facing one of six ways, their size
// growing with the distance from the eye the cache was made for; each place has cells at
// three sizes (that one, 4 and 16 times as wide), so what has none of its own size near
// (glass, which rays go through) takes the light of the bigger ones round it.

const GI_CELLS: u32 = 262144u;
// The smallest cell's side (meters), near the eye, and how much wider a meter further away.
const GI_CELL: f32 = 0.25;
const GI_GROWTH: f32 = 0.04;
// Where the cells start, and per-pixel GI's light, in numbers from the buffer's start.
const GI_CELLS_AT: u32 = 524288u;
const GI_OUT_AT: u32 = 3670016u;

fn gi_hash(x: u32) -> u32 {
    var v = x * 747796405u + 2891336453u;
    v = ((v >> ((v >> 28u) + 4u)) ^ v) * 277803737u;
    return (v >> 22u) ^ v;
}

// Where `p` (facing `n`) falls, seen from `eye`, `coarser` levels up (0, 2 or 4): the slot to
// start looking at, and its key (never 0; as a number, between 1 and 2, so it reads back the
// same whichever way it's read).
fn gi_cell_key(p: vec3<f32>, n: vec3<f32>, eye: vec3<f32>, coarser: u32) -> vec2<u32> {
    let far = distance(p, eye);
    let level = clamp(ceil(log2(max(far * GI_GROWTH / GI_CELL, 1.0))), 0.0, 12.0) + f32(coarser);
    let size = GI_CELL * exp2(level);
    let c = vec3<i32>(floor(p / size));
    let a = abs(n);
    var axis = 0u;
    var negative = n.x < 0.0;
    if (a.y >= a.x && a.y >= a.z) {
        axis = 2u;
        negative = n.y < 0.0;
    } else if (a.z >= a.x) {
        axis = 4u;
        negative = n.z < 0.0;
    }
    let face = axis + select(0u, 1u, negative);
    let h = gi_hash(bitcast<u32>(c.x) ^ gi_hash(bitcast<u32>(c.y) ^ gi_hash(bitcast<u32>(c.z) ^ gi_hash(face + u32(level) * 8u))));
    return vec2<u32>(h % GI_CELLS, (gi_hash(h ^ 0x9E3779B9u) & 0x007FFFFFu) | 0x3F800000u);
}
