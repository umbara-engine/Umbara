// Automatic exposure: a histogram of the image's log luminance, its average (the darkest and
// brightest tenths left out), and an exposure that follows it over time, as eyes adapt.

struct ExposureParams {
    // x: min log2 luminance, y: log2 range, z: dt × speed, w: compensation (stops).
    p: vec4<f32>,
    // x: min stops, y: max stops, z: first frame (1), w: pixels.
    q: vec4<f32>,
};

@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var<storage, read_write> histogram: array<atomic<u32>, 256>;
@group(0) @binding(2) var<uniform> params: ExposureParams;
@group(0) @binding(3) var<storage, read_write> state: array<f32, 4>;

var<workgroup> bins: array<atomic<u32>, 256>;

@compute @workgroup_size(16, 16, 1)
fn cs_histogram(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_index) li: u32) {
    atomicStore(&bins[li], 0u);
    workgroupBarrier();
    let size = textureDimensions(src);
    // Every other pixel each way: plenty for an average.
    let p = id.xy * 2u;
    if (p.x < size.x && p.y < size.y) {
        let c = textureLoad(src, p, 0).rgb;
        let l = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
        var bin = 0u;
        if (l > 1e-5) {
            let t = clamp((log2(l) - params.p.x) / params.p.y, 0.0, 1.0);
            bin = u32(t * 254.0) + 1u;
        }
        atomicAdd(&bins[bin], 1u);
    }
    workgroupBarrier();
    atomicAdd(&histogram[li], atomicLoad(&bins[li]));
}

var<workgroup> counts: array<u32, 256>;

@compute @workgroup_size(256, 1, 1)
fn cs_average(@builtin(local_invocation_index) li: u32) {
    counts[li] = atomicLoad(&histogram[li]);
    atomicStore(&histogram[li], 0u);
    workgroupBarrier();
    if (li != 0u) {
        return;
    }
    var total = 0u;
    for (var i = 1u; i < 256u; i++) {
        total = total + counts[i];
    }
    let lo = f32(total) * 0.1;
    let hi = f32(total) * 0.9;
    var seen = 0.0;
    var sum = 0.0;
    var weight = 0.0;
    for (var i = 1u; i < 256u; i++) {
        let c = f32(counts[i]);
        let from_ = max(seen, lo);
        let to = min(seen + c, hi);
        let w = max(to - from_, 0.0);
        let log_l = params.p.x + (f32(i - 1u) + 0.5) / 254.0 * params.p.y;
        sum = sum + log_l * w;
        weight = weight + w;
        seen = seen + c;
    }
    var avg = log2(0.18);
    if (weight > 0.0) {
        avg = sum / weight;
    }
    // The stops that bring the average to middle grey.
    let target_ = clamp(log2(0.18) - avg, params.q.x, params.q.y) + params.p.w;
    if (params.q.z > 0.5) {
        state[0] = target_;
    } else {
        state[0] = state[0] + (target_ - state[0]) * (1.0 - exp(-params.p.z));
    }
}
