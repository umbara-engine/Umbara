// Particles sorted far to near (for blending over what's behind), on the GPU: each slot's key
// (its distance from the eye; free slots last), then a bitonic sort of keys and slots.

struct KeyParams {
    world: mat4x4<f32>,
    // xyz: the eye; w: 1 when particles are in the world, 0 in the system's space.
    eye: vec4<f32>,
}

struct SortStep {
    // x: j, y: k (bitonic sort's distances), z: elements.
    jk: vec4<u32>,
}

@group(0) @binding(0) var<storage, read> slots: array<vec4<f32>>;
@group(0) @binding(1) var<storage, read_write> keys: array<f32>;
@group(0) @binding(2) var<storage, read_write> order: array<u32>;
@group(0) @binding(3) var<uniform> kp: KeyParams;
// The draws' arguments (a billboard's, then a trail's: vertices, instances, 0, 0), with the
// instances counted here: those alive, first once sorted.
@group(0) @binding(4) var<storage, read_write> draw_args: array<atomic<u32>>;
@group(1) @binding(0) var<uniform> step: SortStep;

var<workgroup> alive: atomic<u32>;

// Particles are 4 vec4s: the first is position and age, the second velocity and life.
@compute @workgroup_size(64)
fn cs_keys(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(local_invocation_index) lid: u32,
) {
    if (lid == 0u) {
        atomicStore(&alive, 0u);
    }
    workgroupBarrier();
    key(id.x);
    workgroupBarrier();
    // One count a workgroup into the arguments.
    if (lid == 0u) {
        let n = atomicLoad(&alive);
        if (n > 0u) {
            atomicAdd(&draw_args[1], n);
            atomicAdd(&draw_args[5], n);
        }
    }
}

fn key(i: u32) {
    if (i >= arrayLength(&keys)) {
        return;
    }
    order[i] = i;
    let a = slots[i * 4u];
    let b = slots[i * 4u + 1u];
    if (b.w <= 0.0) {
        keys[i] = -1.0;
        return;
    }
    atomicAdd(&alive, 1u);
    var p = a.xyz;
    if (kp.eye.w < 0.5) {
        p = (kp.world * vec4<f32>(p, 1.0)).xyz;
    }
    let d = p - kp.eye.xyz;
    keys[i] = dot(d, d);
}

@compute @workgroup_size(64)
fn cs_sort(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    let n = step.jk.z;
    if (i >= n) {
        return;
    }
    let l = i ^ step.jk.x;
    if (l <= i) {
        return;
    }
    let a = keys[i];
    let b = keys[l];
    // Far first: descending within each run that goes up, ascending in the others.
    let up = (i & step.jk.y) == 0u;
    if ((up && a < b) || (!up && a > b)) {
        keys[i] = b;
        keys[l] = a;
        let o = order[i];
        order[i] = order[l];
        order[l] = o;
    }
}
