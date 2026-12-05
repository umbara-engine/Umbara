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
    /// The instances the records had, culled or not.
    candidates: u32,
    state: Arc<AtomicU8>,
}

const SHADER: &str = "
struct Record {
    first: u32,
    count: u32,
    index_count: u32,
    first_index: u32,
    base_vertex: i32,
    // (Words, not a vec3: that would be aligned to 16 bytes, the record 48.)
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
};
struct Params {
    view_proj: mat4x4<f32>,
    // xy: the pyramid's first level's size, z: its levels, w: records.
    size: vec4<f32>,
    // xyz: the eye; w: a margin round it (inside a box: always drawn).
    eye: vec4<f32>,
    // x: where phase B's instances start in the out list; y: the records; z: the
    // workgroups a row of the dispatch.
    counts: vec4<u32>,
};
@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> records: array<Record>;
@group(0) @binding(2) var<storage, read> candidates: array<u32>;
// The objects' records, as vec4s (`OBJECT_VEC4S` an object; its world box at `BOX`).
@group(0) @binding(3) var<storage, read> objects: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read_write> seen: array<u32>;
@group(0) @binding(5) var<storage, read_write> out_instances: array<u32>;
@group(0) @binding(6) var<storage, read_write> args: array<u32>;
@group(0) @binding(7) var pyramid: texture_2d<f32>;

var<workgroup> scan: array<u32, 64>;
var<workgroup> wg_record: Record;

fn hidden(slot: u32) -> bool {
    let lo3 = objects[slot * OBJECT_VEC4S + BOX].xyz;
    let hi3 = objects[slot * OBJECT_VEC4S + BOX + 1u].xyz;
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

// The workgroup's flags (one a thread) made into each one's place among those set, and
// returned with how many are: a scan in shared memory.
fn place(lid: u32, flag: u32) -> vec2<u32> {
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
    let total = scan[63];
    workgroupBarrier();
    return vec2<u32>(inclusive - flag, total);
}

fn run(wid: vec3<u32>, lid: u32, phase_b: bool) {
    let r = wid.x + wid.y * params.counts.z;
    if (r >= params.counts.y) {
        return;
    }
    if (lid == 0u) {
        wg_record = records[r];
    }
    let rec = workgroupUniformLoad(&wg_record);
    let out_base = select(0u, params.counts.x, phase_b) + rec.first;
    var drawn = 0u;
    for (var c = 0u; c < rec.count; c += 64u) {
        let i = c + lid;
        var flag = 0u;
        var slot = 0u;
        if (i < rec.count) {
            slot = candidates[rec.first + i];
            let was = seen[slot] != 0u;
            if (phase_b) {
                let shows = !hidden(slot);
                seen[slot] = select(0u, 1u, shows);
                flag = select(0u, 1u, shows && !was);
            } else {
                flag = select(0u, 1u, was);
            }
        }
        let p = place(lid, flag);
        if (flag != 0u) {
            out_instances[out_base + drawn + p.x] = slot;
        }
        drawn += p.y;
    }
    if (lid == 0u) {
        let a = r * 5u;
        args[a] = rec.index_count;
        args[a + 1u] = drawn;
        args[a + 2u] = rec.first_index;
        args[a + 3u] = bitcast<u32>(rec.base_vertex);
        args[a + 4u] = out_base;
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

/// A record ([`SHADER`]'s `Record`): eight words.
pub(crate) type Record = [u32; 8];

pub(crate) fn record(
    first: u32,
    count: u32,
    indices: std::ops::Range<u32>,
    base_vertex: i32,
) -> Record {
    [
        first,
        count,
        indices.end - indices.start,
        indices.start,
        base_vertex as u32,
        0,
        0,
        0,
    ]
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
    /// The instances drawn: phase A's, then B's from the candidates' count.
    pub instances: Option<wgpu::Buffer>,
    /// The records this frame.
    pub count: u32,
    /// Their instances, culled or not.
    candidates: u32,
    back: Option<Readback>,
    /// Instances left out (hidden) in the latest frame whose counts came back.
    pub hidden: u32,
}

/// What a frame's culling is given.
pub(crate) struct CullInput {
    /// The view's instance list (object slots): the records' runs of it.
    pub candidates: wgpu::Buffer,
    pub candidate_count: u32,
    pub objects: wgpu::Buffer,
    /// Object slots there are (the seen flags' size).
    pub slots: u32,
    pub view_proj: glam::Mat4,
    pub eye: glam::Vec3,
    pub near: f32,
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
        self.candidates = records.iter().map(|r| r[1]).sum();
        // Seen flags: zero (nothing seen) when made, so all is tested in phase B.
        let flags = u64::from(input.slots.max(1)) * 4;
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
            n.max(1) * 32,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        );
        for a in &mut self.args {
            room(
                device,
                a,
                "culled draws",
                n.max(1) * 20,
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
            self.params = Some(util::uniform(device, "cull params", 112));
        }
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
        let words = [input.candidate_count, self.count, ROW, 0];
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
        let (Some(params), Some(records), Some(seen), Some(instances), Some(args)) = (
            &self.params,
            &self.records,
            &self.seen,
            &self.instances,
            &self.args[phase],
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

    /// After phase B: both phases' arguments copied for the stats, unless the last copy is
    /// still on its way back.
    pub fn copy_back(&mut self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder) {
        let (Some(a), Some(b)) = (&self.args[0], &self.args[1]) else {
            return;
        };
        let bytes = u64::from(self.count) * 20;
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
        let bytes = u64::from(r.records) * 40;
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
        let drawn: u32 = {
            let Ok(data) = r.buffer.slice(..(n as u64) * 40).get_mapped_range() else {
                r.state.store(IDLE, Ordering::Release);
                return;
            };
            let words: &[u32] = bytemuck::cast_slice(&data);
            (0..n * 2).map(|k| words[k * 5 + 1]).sum()
        };
        r.buffer.unmap();
        self.hidden = r.candidates.saturating_sub(drawn);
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
