//! Occlusion culling on the GPU, in two phases, nothing read back:
//!
//! - **A**: of each draw's instances (its objects in view), those seen last frame are drawn
//!   into the prepass.
//! - The depth they leave is brought down into a pyramid ([`crate::occlusion`]).
//! - **B**: every instance's box is tested against it; those not drawn in A and not hidden
//!   are drawn too, and what each test found is kept for the next frame's A.
//!
//! Each draw is a record: its run of the view's instance list (object slots) and its mesh's
//! indices. A workgroup a record writes the instances that pass, packed in their order (a
//! prefix sum, not atomics: the same order every frame), into a list of its own, and the
//! draw's indirect arguments with their count. The passes draw them with multi-draws: an
//! object hidden behind others costs nothing on the CPU, and one that shows is drawn in the
//! frame it shows in.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use crate::util;

const IDLE: u8 = 0;
const SUBMITTED: u8 = 1;
const MAPPING: u8 = 2;
const READY: u8 = 3;

/// A frame's arguments copied back, to count what was culled (for the stats), read without
/// waiting a frame or two later.
struct Readback {
    buffer: wgpu::Buffer,
    records: u32,
    /// The instances the records had, culled or not, and their meshlets (for each
    /// instance).
    candidates: u32,
    meshlets: u32,
    state: Arc<AtomicU8>,
}

const SHADER: &str = "
struct Record {
    first: u32,
    count: u32,
    index_count: u32,
    first_index: u32,
    base_vertex: i32,
    // Its first draw's arguments (a draw, or a meshlet's for each instance).
    arg_base: u32,
    // Its mesh's meshlets in the meshlet list (none: drawn whole).
    meshlet_first: u32,
    meshlet_count: u32,
    // Bit 0: its meshlets' cones may leave them out (one sided, its vertices where the
    // mesh has them). Bit 1: its instances are counted (a mesh's meshlets may be split
    // into several records: the first's).
    flags: u32,
    // As far as its shader may move its vertices (world units).
    margin: f32,
    _pad0: u32,
    _pad1: u32,
};
struct Meshlet {
    // xyz: its sphere's centre (in the mesh's space), w: its radius.
    sphere: vec4<f32>,
    // xyz: its triangles' cone's axis, w: its cutoff.
    cone: vec4<f32>,
    // x: its first index (from the mesh's first), y: how many.
    range: vec4<u32>,
};
struct Params {
    view_proj: mat4x4<f32>,
    // xy: the pyramid's first level's size, z: its levels, w: records.
    size: vec4<f32>,
    // xyz: the eye; w: a margin round it (inside a box: always drawn).
    eye: vec4<f32>,
    // x: where phase B's instances start in the out list; y: the records; z: the
    // workgroups a row of the dispatch; w: bit 0 for a shadow cascade (every instance
    // drawn, its meshlets tested against its sides and facing the light, which `view_proj`
    // looks along), bit 1 when the meshlets' draws are counted by their tally (the rest of
    // their room isn't read: left as it is).
    counts: vec4<u32>,
    // Where the seen flags are read (last frame's) and written (this frame's), in words:
    // two halves taking turns, so records sharing an instance read what it was.
    seen_at: vec4<u32>,
};
@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> records: array<Record>;
@group(0) @binding(2) var<storage, read> candidates: array<u32>;
// The objects' records, as vec4s (`OBJECT_VEC4S` an object; its world box at `BOX`).
@group(0) @binding(3) var<storage, read> objects: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read_write> seen: array<u32>;
@group(0) @binding(5) var<storage, read_write> out_instances: array<u32>;
@group(0) @binding(6) var<storage, read_write> args: array<atomic<u32>>;
@group(0) @binding(7) var pyramid: texture_2d<f32>;
@group(0) @binding(8) var<storage, read> meshlets: array<Meshlet>;
// Each record's instances drawn, meshlets' draws written (a draw count) and meshlets
// drawn.
@group(0) @binding(9) var<storage, read_write> tally: array<u32>;

var<workgroup> scan: array<u32, 64>;
var<workgroup> wg_total: u32;
var<workgroup> wg_record: Record;
// The instances a chunk found to draw (meshlet records).
var<workgroup> chunk_slots: array<u32, 64>;
// A chunk's meshlets shown, and whether the one before the chunk's first was.
var<workgroup> shown: array<u32, 64>;
var<workgroup> wg_before: u32;
var<workgroup> wg_visible: atomic<u32>;
// The instance whose meshlets are tested: its matrix, the eye in its space (w: 1 if its
// meshlets' cones may cull), its biggest scale.
var<workgroup> wg_model: mat4x4<f32>;
var<workgroup> wg_eye: vec4<f32>;
var<workgroup> wg_scale: f32;

// A box (in the world) hidden behind the pyramid's depth.
fn hidden_box(lo3: vec3<f32>, hi3: vec3<f32>) -> bool {
    let m = vec3<f32>(params.eye.w);
    let e = params.eye.xyz;
    // The eye inside (or at) its box.
    if (all(e >= lo3 - m) && all(e <= hi3 + m)) {
        return false;
    }
    var lo = vec3<f32>(1e9);
    var hi = vec3<f32>(-1e9);
    for (var c = 0u; c < 8u; c++) {
        let p = vec3<f32>(
            select(lo3.x, hi3.x, (c & 1u) != 0u),
            select(lo3.y, hi3.y, (c & 2u) != 0u),
            select(lo3.z, hi3.z, (c & 4u) != 0u),
        );
        let clip = params.view_proj * vec4<f32>(p, 1.0);
        // Reaching behind the eye: kept.
        if (clip.w <= 1e-4) {
            return false;
        }
        let ndc = clip.xyz / clip.w;
        lo = min(lo, ndc);
        hi = max(hi, ndc);
    }
    if (lo.z <= 0.0) {
        return false;
    }
    let a = clamp(vec2<f32>(lo.x * 0.5 + 0.5, 0.5 - hi.y * 0.5), vec2<f32>(0.0), vec2<f32>(1.0));
    let z = clamp(vec2<f32>(hi.x * 0.5 + 0.5, 0.5 - lo.y * 0.5), vec2<f32>(0.0), vec2<f32>(1.0));
    let px = (z - a) * params.size.xy;
    let levels = i32(params.size.z);
    let level = clamp(i32(ceil(log2(max(max(px.x, px.y), 1.0)))), 0, levels - 1);
    let dims = vec2<i32>(textureDimensions(pyramid, level));
    let t0 = clamp(vec2<i32>(floor(a * vec2<f32>(dims))), vec2<i32>(0), dims - vec2<i32>(1));
    let t1 = clamp(vec2<i32>(floor(z * vec2<f32>(dims))), vec2<i32>(0), dims - vec2<i32>(1));
    var far = 0.0;
    for (var y = t0.y; y <= min(t1.y, t0.y + 1); y++) {
        for (var x = t0.x; x <= min(t1.x, t0.x + 1); x++) {
            far = max(far, textureLoad(pyramid, vec2<i32>(x, y), level).r);
        }
    }
    return lo.z > far;
}

fn hidden(slot: u32) -> bool {
    return hidden_box(
        objects[slot * OBJECT_VEC4S + BOX].xyz,
        objects[slot * OBJECT_VEC4S + BOX + 1u].xyz,
    );
}

// A sphere (in the world) wholly outside the view's sides or before its near plane (a
// shadow cascade's sides only: what's before it casts too).
fn outside(c: vec3<f32>, r: f32) -> bool {
    let m = transpose(params.view_proj);
    let planes = array<vec4<f32>, 5>(m[3] + m[0], m[3] - m[0], m[3] + m[1], m[3] - m[1], m[2]);
    let sides = select(5u, 4u, (params.counts.w & 1u) != 0u);
    for (var k = 0u; k < sides; k++) {
        let p = planes[k];
        if (dot(p.xyz, c) + p.w < -r * length(p.xyz)) {
            return true;
        }
    }
    return false;
}

// Whether meshlet `k` of the instance in `wg_model` is drawn: in view, facing the eye (some
// of it), and (phase B) not hidden.
fn meshlet_shows(k: u32, margin: f32, phase_b: bool) -> bool {
    let ml = meshlets[k];
    let c = (wg_model * vec4<f32>(ml.sphere.xyz, 1.0)).xyz;
    let r = ml.sphere.w * wg_scale + margin;
    if (outside(c, r)) {
        return false;
    }
    if (wg_eye.w > 0.5) {
        if ((params.counts.w & 1u) != 0u) {
            // Seen along one way (`wg_eye`, in its space): its triangles all facing away.
            if (dot(wg_eye.xyz, ml.cone.xyz) >= ml.cone.w) {
                return false;
            }
        } else {
            let d = ml.sphere.xyz - wg_eye.xyz;
            if (dot(d, ml.cone.xyz) >= ml.cone.w * length(d) + ml.sphere.w) {
                return false;
            }
        }
    }
    return !(phase_b && hidden_box(c - vec3<f32>(r), c + vec3<f32>(r)));
}

// The workgroup's flags (one a thread) made into each one's place among those set; how many
// are is left in `wg_total` (read with `workgroupUniformLoad`): a scan in shared memory.
fn place(lid: u32, flag: u32) -> u32 {
    scan[lid] = flag;
    workgroupBarrier();
    for (var d = 1u; d < 64u; d = d * 2u) {
        var v = scan[lid];
        if (lid >= d) {
            v = v + scan[lid - d];
        }
        workgroupBarrier();
        scan[lid] = v;
        workgroupBarrier();
    }
    let inclusive = scan[lid];
    if (lid == 63u) {
        wg_total = inclusive;
    }
    return inclusive - flag;
}

// Readies the meshlet tests of the instance in `slot` (by the first thread).
fn instance(slot: u32, cones: bool) {
    let o = slot * OBJECT_VEC4S;
    let model = mat4x4<f32>(objects[o], objects[o + 1u], objects[o + 2u], objects[o + 3u]);
    // The normals' matrix is the inverse's transpose: transposed, from the world to its space.
    let inverse = transpose(
        mat4x4<f32>(objects[o + 4u], objects[o + 5u], objects[o + 6u], objects[o + 7u]),
    );
    let x = model[0].xyz;
    let y = model[1].xyz;
    let z = model[2].xyz;
    wg_model = model;
    wg_scale = sqrt(max(max(dot(x, x), dot(y, y)), dot(z, z)));
    // (Mirrored, its triangles turn the other way: no cones.)
    let ok = select(0.0, 1.0, cones && dot(cross(x, y), z) > 0.0);
    if ((params.counts.w & 1u) != 0u) {
        // The way the cascade looks (its depth's growth), in the instance's space.
        let along = transpose(params.view_proj)[2].xyz;
        wg_eye = vec4<f32>(normalize((inverse * vec4<f32>(along, 0.0)).xyz), ok);
    } else {
        wg_eye = vec4<f32>((inverse * vec4<f32>(params.eye.xyz, 1.0)).xyz, ok);
    }
}

fn run(wid: vec3<u32>, lid: u32, phase_b: bool) {
    let r = wid.x + wid.y * params.counts.z;
    if (r >= params.counts.y) {
        return;
    }
    if (lid == 0u) {
        wg_record = records[r];
        atomicStore(&wg_visible, 0u);
    }
    let rec = workgroupUniformLoad(&wg_record);
    let out_base = select(0u, params.counts.x, phase_b) + rec.first;
    let parts = rec.meshlet_count > 0u;
    var drawn = 0u;
    var emitted = 0u;
    for (var c = 0u; c < rec.count; c += 64u) {
        let i = c + lid;
        var flag = 0u;
        var slot = 0u;
        if (i < rec.count && (params.counts.w & 1u) != 0u) {
            slot = candidates[rec.first + i];
            flag = 1u;
        } else if (i < rec.count) {
            slot = candidates[rec.first + i];
            let was = seen[params.seen_at.x + slot] != 0u;
            if (phase_b) {
                let shows = !hidden(slot);
                seen[params.seen_at.y + slot] = select(0u, 1u, shows);
                flag = select(0u, 1u, shows && !was);
            } else {
                flag = select(0u, 1u, was);
            }
        }
        let at = place(lid, flag);
        let n = workgroupUniformLoad(&wg_total);
        if (flag != 0u) {
            out_instances[out_base + drawn + at] = slot;
            chunk_slots[at] = slot;
        }
        if (parts) {
            workgroupBarrier();
            // Each instance's meshlets that show, a draw a run of them side by side (their
            // indices follow on).
            for (var j = 0u; j < n; j++) {
                workgroupBarrier();
                if (lid == 0u) {
                    instance(chunk_slots[j], (rec.flags & 1u) != 0u);
                    wg_before = 0u;
                }
                workgroupBarrier();
                for (var m = 0u; m < rec.meshlet_count; m += 64u) {
                    let k = m + lid;
                    var shows = 0u;
                    if (k < rec.meshlet_count) {
                        shows = select(0u, 1u, meshlet_shows(rec.meshlet_first + k, rec.margin, phase_b));
                    }
                    shown[lid] = shows;
                    workgroupBarrier();
                    let before = select(wg_before, shown[max(lid, 1u) - 1u], lid > 0u);
                    let starts = select(0u, 1u, shows != 0u && before == 0u);
                    let q = place(lid, starts);
                    let total = workgroupUniformLoad(&wg_total);
                    // Its run: the latest begun at it or before.
                    let run = rec.arg_base + emitted + q + starts - 1u;
                    let ml = meshlets[rec.meshlet_first + min(k, rec.meshlet_count - 1u)];
                    if (starts != 0u) {
                        let a = run * 5u;
                        atomicStore(&args[a], 0u);
                        atomicStore(&args[a + 1u], 1u);
                        atomicStore(&args[a + 2u], rec.first_index + ml.range.x);
                        atomicStore(&args[a + 3u], bitcast<u32>(rec.base_vertex));
                        atomicStore(&args[a + 4u], out_base + drawn + j);
                    }
                    storageBarrier();
                    workgroupBarrier();
                    // The run reaches as far as its last's indices (made a count below).
                    if (shows != 0u) {
                        atomicMax(&args[run * 5u], rec.first_index + ml.range.x + ml.range.y);
                        atomicAdd(&wg_visible, 1u);
                    }
                    if (lid == 63u) {
                        wg_before = shows;
                    }
                    emitted += total;
                }
            }
        }
        drawn += n;
    }
    if (parts) {
        storageBarrier();
        workgroupBarrier();
        // Each run's reach made its index count.
        for (var k = lid; k < emitted; k += 64u) {
            let a = (rec.arg_base + k) * 5u;
            atomicStore(&args[a], atomicLoad(&args[a]) - atomicLoad(&args[a + 2u]));
        }
        // The rest of its room: draws of nothing (unless their count is taken).
        if ((params.counts.w & 2u) == 0u) {
            let room = rec.count * rec.meshlet_count;
            for (var k = emitted + lid; k < room; k += 64u) {
                let a = (rec.arg_base + k) * 5u;
                for (var w = 0u; w < 5u; w++) {
                    atomicStore(&args[a + w], 0u);
                }
            }
        }
    }
    workgroupBarrier();
    if (lid == 0u) {
        if (!parts) {
            let a = rec.arg_base * 5u;
            atomicStore(&args[a], rec.index_count);
            atomicStore(&args[a + 1u], drawn);
            atomicStore(&args[a + 2u], rec.first_index);
            atomicStore(&args[a + 3u], bitcast<u32>(rec.base_vertex));
            atomicStore(&args[a + 4u], out_base);
        }
        tally[r * 4u] = select(0u, drawn, !parts || (rec.flags & 2u) != 0u);
        tally[r * 4u + 1u] = emitted;
        tally[r * 4u + 2u] = atomicLoad(&wg_visible);
    }
}

@compute @workgroup_size(64)
fn cs_a(@builtin(workgroup_id) wid: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    run(wid, lid, false);
}

@compute @workgroup_size(64)
fn cs_b(@builtin(workgroup_id) wid: vec3<u32>, @builtin(local_invocation_index) lid: u32) {
    run(wid, lid, true);
}
";

/// A record ([`SHADER`]'s `Record`): twelve words.
pub(crate) type Record = [u32; 12];

/// A mesh's meshlets for a record: where they are in the meshlet list, and whether their
/// cones may cull (the record's mesh drawn one sided, its vertices where the mesh has them).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Parts {
    pub first: u32,
    pub count: u32,
    pub cones: bool,
    /// Its instances counted (for the stats): the first record of them.
    pub counted: bool,
}

/// The most meshlets a record tests (a workgroup's): a mesh with more is split.
pub(crate) const SEGMENT: u32 = 512;

/// The records drawing `count` instances (from `first` in the instance list) of a mesh in
/// meshlets (`parts`): one an instance and a [`SEGMENT`] of its meshlets, each a workgroup
/// (many, side by side on the GPU), their draws from `arg_base` on (moved past them).
#[allow(clippy::too_many_arguments)]
pub(crate) fn part_records(
    first: u32,
    count: u32,
    indices: std::ops::Range<u32>,
    base_vertex: i32,
    arg_base: &mut u32,
    parts: Parts,
    margin: f32,
) -> Vec<Record> {
    let mut out = Vec::new();
    for k in 0..count {
        let mut at = 0;
        while at < parts.count {
            let n = SEGMENT.min(parts.count - at);
            let r = record(
                first + k,
                1,
                indices.clone(),
                base_vertex,
                *arg_base,
                Parts {
                    first: parts.first + at,
                    count: n,
                    counted: at == 0,
                    ..parts
                },
                margin,
            );
            *arg_base += record_draws(&r);
            out.push(r);
            at += n;
        }
    }
    out
}

/// A record: its run of instances (`first`, `count`), its mesh's indices, where its draws'
/// arguments start, its meshlets (none: drawn whole) and how far its shader may move its
/// vertices.
pub(crate) fn record(
    first: u32,
    count: u32,
    indices: std::ops::Range<u32>,
    base_vertex: i32,
    arg_base: u32,
    parts: Parts,
    margin: f32,
) -> Record {
    [
        first,
        count,
        indices.end - indices.start,
        indices.start,
        base_vertex as u32,
        arg_base,
        parts.first,
        parts.count,
        u32::from(parts.cones) | (u32::from(parts.counted) << 1),
        margin.to_bits(),
        0,
        0,
    ]
}

/// The draws a record's arguments take: one, or a meshlet's for each instance.
pub(crate) fn record_draws(r: &Record) -> u32 {
    if r[7] == 0 { 1 } else { r[1] * r[7] }
}

/// Whether a record's instances are counted (see [`Parts::counted`]).
fn counted(r: &Record) -> bool {
    r[7] == 0 || r[8] & 2 != 0
}

/// The two phases' pipelines, shared by every camera.
pub(crate) struct CullPipeline {
    a: wgpu::ComputePipeline,
    b: wgpu::ComputePipeline,
    /// What phase A is given for the pyramid it doesn't read.
    none: wgpu::TextureView,
}

impl CullPipeline {
    pub fn new(device: &wgpu::Device) -> CullPipeline {
        let vec4s = crate::objects::OBJECT_FLOATS / 4;
        let consts = format!(
            "const OBJECT_VEC4S: u32 = {vec4s}u;\nconst BOX: u32 = {}u;\n",
            crate::objects::BOX_FLOATS / 4
        );
        let module = util::module(device, "occlusion culling (two phases)", &[&consts, SHADER]);
        let none = util::texture(
            device,
            "no pyramid",
            [1, 1],
            1,
            1,
            wgpu::TextureFormat::R32Float,
            wgpu::TextureUsages::TEXTURE_BINDING,
        );
        CullPipeline {
            a: util::compute(device, &module, "cs_a"),
            b: util::compute(device, &module, "cs_b"),
            none: none.create_view(&Default::default()),
        }
    }
}

/// A buffer of at least `bytes`, kept while big enough; true if made anew.
fn room(
    device: &wgpu::Device,
    slot: &mut Option<wgpu::Buffer>,
    label: &str,
    bytes: u64,
    usage: wgpu::BufferUsages,
) -> bool {
    if slot.as_ref().is_some_and(|b| b.size() >= bytes) {
        return false;
    }
    *slot = Some(device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: bytes.next_power_of_two().max(256),
        usage,
        mapped_at_creation: false,
    }));
    true
}

/// What a camera keeps from frame to frame: which objects (by slot) its last frame's test
/// found shown, and the buffers its frames reuse.
#[derive(Default)]
pub(crate) struct CullState {
    seen: Option<wgpu::Buffer>,
    records: Option<wgpu::Buffer>,
    params: Option<wgpu::Buffer>,
    /// Phase A's and B's indirect arguments.
    pub args: [Option<wgpu::Buffer>; 2],
    /// Phase A's and B's tallies: each record's instances drawn and meshlets' draws written
    /// (a draw count for the meshlets' multi-draws).
    pub tally: [Option<wgpu::Buffer>; 2],
    /// The instances drawn: phase A's, then B's from the candidates' count.
    pub instances: Option<wgpu::Buffer>,
    /// The records this frame.
    pub count: u32,
    /// Their instances, culled or not.
    candidates: u32,
    /// Meshlets they had, for each instance.
    pub meshlets: u32,
    /// The device takes a multi-draw's count from a buffer (the meshlets' tallies).
    pub draw_count: bool,
    /// Which half of the seen flags this frame writes.
    parity: bool,
    back: Option<Readback>,
    /// Instances left out (hidden) in the latest frame whose counts came back.
    pub hidden: u32,
    /// Meshlets (for each instance) left out and those there were, in that frame.
    pub meshlets_hidden: u32,
    pub meshlets_tested: u32,
}

/// What a frame's culling is given.
pub(crate) struct CullInput {
    /// The view's instance list (object slots): the records' runs of it.
    pub candidates: wgpu::Buffer,
    pub candidate_count: u32,
    pub objects: wgpu::Buffer,
    /// The meshes' meshlets ([`crate::meshlets::MeshletPool`]).
    pub meshlets: wgpu::Buffer,
    /// Object slots there are (the seen flags' size).
    pub slots: u32,
    pub view_proj: glam::Mat4,
    pub eye: glam::Vec3,
    pub near: f32,
    /// A shadow cascade's: every instance drawn (one phase), its meshlets tested against
    /// the cascade's sides and the light's way.
    pub shadow: bool,
}

impl CullState {
    /// Readies the frame's buffers and writes its records and parameters; phase A's
    /// arguments and instances once [`CullState::phase_a`] runs.
    pub fn begin(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        input: &CullInput,
        records: &[Record],
    ) {
        let n = records.len() as u64;
        self.count = n as u32;
        self.draw_count = device
            .features()
            .contains(wgpu::Features::MULTI_DRAW_INDIRECT_COUNT);
        self.candidates = records.iter().filter(|r| counted(r)).map(|r| r[1]).sum();
        self.meshlets = records.iter().map(|r| r[1] * r[7]).sum();
        let draws: u64 = records.iter().map(|r| u64::from(record_draws(r))).sum();
        // Seen flags: zero (nothing seen) when made, so all is tested in phase B.
        let flags = u64::from(input.slots.max(1)) * 8;
        if room(
            device,
            &mut self.seen,
            "objects seen",
            flags,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        ) && let Some(s) = &self.seen
        {
            queue.write_buffer(s, 0, &vec![0u8; s.size() as usize]);
        }
        room(
            device,
            &mut self.records,
            "cull records",
            n.max(1) * 48,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        );
        for a in &mut self.args {
            room(
                device,
                a,
                "culled draws",
                draws.max(1) * 20,
                wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::INDIRECT
                    | wgpu::BufferUsages::COPY_SRC,
            );
        }
        for t in &mut self.tally {
            room(
                device,
                t,
                "culled tally",
                n.max(1) * 16,
                wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::INDIRECT
                    | wgpu::BufferUsages::COPY_SRC,
            );
        }
        room(
            device,
            &mut self.instances,
            "culled instances",
            u64::from(input.candidate_count.max(1)) * 8,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_SRC,
        );
        if self.params.is_none() {
            self.params = Some(util::uniform(device, "cull params", 128));
        }
        self.parity = !self.parity;
        if let Some(r) = &self.records
            && n > 0
        {
            queue.write_buffer(r, 0, bytemuck::cast_slice(records));
        }
    }

    /// Writes the parameters (the pyramid's size: zero before there is one).
    fn params(&self, queue: &wgpu::Queue, input: &CullInput, pyramid: [u32; 3]) {
        let Some(p) = &self.params else {
            return;
        };
        let mut data: Vec<f32> = input.view_proj.to_cols_array().to_vec();
        data.extend_from_slice(&[
            pyramid[0] as f32,
            pyramid[1] as f32,
            pyramid[2] as f32,
            self.count as f32,
        ]);
        data.extend_from_slice(&input.eye.to_array());
        data.push(input.near * 2.0);
        let words = [
            input.candidate_count,
            self.count,
            ROW,
            u32::from(input.shadow) | (u32::from(self.draw_count) << 1),
        ];
        // The seen flags' halves: last frame's read, this frame's written.
        let half = self.seen.as_ref().map_or(0, |b| (b.size() / 8) as u32);
        let (read, write) = if self.parity { (half, 0) } else { (0, half) };
        let words = [words, [read, write, 0, 0]].concat();
        let mut bytes = bytemuck::cast_slice::<f32, u8>(&data).to_vec();
        bytes.extend_from_slice(bytemuck::cast_slice(&words));
        queue.write_buffer(p, 0, &bytes);
    }

    fn dispatch(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &wgpu::ComputePipeline,
        input: &CullInput,
        phase: usize,
        pyramid: &wgpu::TextureView,
    ) {
        let (Some(params), Some(records), Some(seen), Some(instances), Some(args), Some(tally)) = (
            &self.params,
            &self.records,
            &self.seen,
            &self.instances,
            &self.args[phase],
            &self.tally[phase],
        ) else {
            return;
        };
        if self.count == 0 {
            return;
        }
        let entries = [
            (0, params.as_entire_binding()),
            (1, records.as_entire_binding()),
            (2, input.candidates.as_entire_binding()),
            (3, input.objects.as_entire_binding()),
            (4, seen.as_entire_binding()),
            (5, instances.as_entire_binding()),
            (6, args.as_entire_binding()),
            (7, util::tex(pyramid)),
            (8, input.meshlets.as_entire_binding()),
            (9, tally.as_entire_binding()),
        ];
        let g = util::bind_at(device, &pipeline.get_bind_group_layout(0), &entries);
        let rows = self.count.div_ceil(ROW);
        util::dispatch(encoder, pipeline, &[&g], [self.count.min(ROW), rows, 1]);
    }

    /// Phase A: the instances seen last frame, into the first arguments.
    pub fn phase_a(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &CullPipeline,
        input: &CullInput,
    ) {
        self.params(queue, input, [1, 1, 1]);
        self.dispatch(device, encoder, &pipeline.a, input, 0, &pipeline.none);
    }

    /// Phase B: every instance tested against the pyramid of what phase A drew; those that
    /// show and weren't drawn, into the second arguments. (The parameters were written for
    /// phase A: the pyramid's size is the same buffer's, written again before the commands
    /// run, so both phases read the same values: phase A doesn't use the pyramid.)
    pub fn phase_b(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &CullPipeline,
        input: &CullInput,
        pyramid: &wgpu::TextureView,
    ) {
        self.dispatch(device, encoder, &pipeline.b, input, 1, pyramid);
    }

    /// After phase B: both phases' tallies copied for the stats, unless the last copy is
    /// still on its way back.
    pub fn copy_back(&mut self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder) {
        let (Some(a), Some(b)) = (&self.tally[0], &self.tally[1]) else {
            return;
        };
        let bytes = u64::from(self.count) * 16;
        if bytes == 0 {
            return;
        }
        if self
            .back
            .as_ref()
            .is_some_and(|r| r.state.load(Ordering::Acquire) != IDLE)
        {
            return;
        }
        if self
            .back
            .as_ref()
            .is_none_or(|r| r.buffer.size() < bytes * 2)
        {
            self.back = Some(Readback {
                buffer: device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("culled counts"),
                    size: (bytes * 2).next_power_of_two().max(256),
                    usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }),
                records: 0,
                candidates: 0,
                meshlets: 0,
                state: Arc::new(AtomicU8::new(IDLE)),
            });
        }
        let Some(r) = &mut self.back else {
            return;
        };
        encoder.copy_buffer_to_buffer(a, 0, &r.buffer, 0, bytes);
        encoder.copy_buffer_to_buffer(b, 0, &r.buffer, bytes, bytes);
        r.records = self.count;
        r.candidates = self.candidates;
        r.meshlets = self.meshlets;
        r.state.store(SUBMITTED, Ordering::Release);
    }

    /// Once the frame is submitted: its copy mapped when it's done.
    pub fn after_submit(&mut self) {
        let Some(r) = &self.back else {
            return;
        };
        if r.state.load(Ordering::Acquire) != SUBMITTED {
            return;
        }
        r.state.store(MAPPING, Ordering::Release);
        let state = r.state.clone();
        let bytes = u64::from(r.records) * 32;
        r.buffer
            .slice(..bytes)
            .map_async(wgpu::MapMode::Read, move |res| {
                state.store(if res.is_ok() { READY } else { IDLE }, Ordering::Release);
            });
    }

    /// Counts that came back since: [`CullState::hidden`].
    pub fn collect(&mut self, device: &wgpu::Device) {
        let _ = device.poll(wgpu::PollType::Poll);
        let Some(r) = &self.back else {
            return;
        };
        if r.state.load(Ordering::Acquire) != READY {
            return;
        }
        let n = r.records as usize;
        let (drawn, parts): (u32, u32) = {
            let Ok(data) = r.buffer.slice(..(n as u64) * 32).get_mapped_range() else {
                r.state.store(IDLE, Ordering::Release);
                return;
            };
            let words: &[u32] = bytemuck::cast_slice(&data);
            (
                (0..n * 2).map(|k| words[k * 4]).sum(),
                (0..n * 2).map(|k| words[k * 4 + 2]).sum(),
            )
        };
        r.buffer.unmap();
        self.hidden = r.candidates.saturating_sub(drawn);
        self.meshlets_tested = r.meshlets;
        self.meshlets_hidden = r.meshlets.saturating_sub(parts);
        r.state.store(IDLE, Ordering::Release);
    }

    /// Writes the parameters with the pyramid's size (once it's known, before the frame is
    /// submitted).
    pub fn set_pyramid(&self, queue: &wgpu::Queue, input: &CullInput, size: [u32; 2], levels: u32) {
        self.params(queue, input, [size[0], size[1], levels]);
    }
}

/// Workgroups a row of a dispatch (the most a dimension may have).
const ROW: u32 = 65535;

#[cfg(test)]
mod tests {
    use super::*;

    /// A mesh in meshlets: a record an instance and a segment, their draws side by side, the
    /// instance counted once; a mesh drawn whole, one record and one draw.
    #[test]
    fn big_meshes_split_into_a_record_an_instance_and_segment() {
        let parts = Parts {
            first: 100,
            count: SEGMENT * 2 + 10,
            cones: true,
            counted: true,
        };
        let mut arg_base = 7;
        let records = part_records(40, 3, 0..300, 5, &mut arg_base, parts, 0.0);
        assert_eq!(
            records.len(),
            9,
            "three segments for each of three instances"
        );
        let mut at = 7;
        for (k, r) in records.iter().enumerate() {
            assert_eq!((r[0], r[1]), (40 + k as u32 / 3, 1));
            let segment = k as u32 % 3;
            assert_eq!(r[6], 100 + segment * SEGMENT);
            assert_eq!(r[7], if segment == 2 { 10 } else { SEGMENT });
            assert_eq!(r[5], at, "draws side by side");
            assert_eq!(counted(r), segment == 0);
            assert_eq!(r[8] & 1, 1, "cones kept");
            at += record_draws(r);
        }
        assert_eq!(arg_base, at);
        let whole = record(0, 4, 0..30, 0, 0, Parts::default(), 0.0);
        assert!(counted(&whole));
        assert_eq!(record_draws(&whole), 1);
    }
}
