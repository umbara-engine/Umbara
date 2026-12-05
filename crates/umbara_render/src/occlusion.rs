//! Occlusion culling on the GPU with a depth pyramid (Hi-Z).
//!
//! After the depth prepass, the depth is brought down into a pyramid of images, each half the
//! last, every texel the farthest depth under it. A compute shader then tests every opaque
//! object in view at once: its bounding box, projected, covers a texel or two of the level
//! as big as it is; if the box's nearest point is farther than what's drawn there, it's
//! hidden. The results come back a frame or two later, read without waiting; objects found
//! hidden are left out of the following frames' drawing, and their box keeps being tested,
//! so they're drawn again as soon as a part of it shows. What a camera's frames keep is per
//! camera ([`OcclusionState`]).

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use glam::{Mat4, Vec3};

use crate::util;

const SHADER: &str = "
// The pyramid's first level from the depth: each texel the farthest of the depth's texels
// under it (and the next ones, for odd sizes).
@group(0) @binding(0) var depth_in: texture_depth_2d;
@group(0) @binding(1) var first_out: texture_storage_2d<r32float, write>;

@compute @workgroup_size(8, 8)
fn cs_first(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(first_out);
    if (id.x >= size.x || id.y >= size.y) {
        return;
    }
    let src = vec2<i32>(textureDimensions(depth_in)) - vec2<i32>(1);
    let base = vec2<i32>(id.xy) * 2;
    var m = 0.0;
    for (var y = 0; y < 3; y++) {
        for (var x = 0; x < 3; x++) {
            m = max(m, textureLoad(depth_in, min(base + vec2<i32>(x, y), src), 0));
        }
    }
    textureStore(first_out, vec2<i32>(id.xy), vec4<f32>(m));
}

// A level from the one before it.
@group(0) @binding(2) var level_in: texture_2d<f32>;
@group(0) @binding(3) var level_out: texture_storage_2d<r32float, write>;

@compute @workgroup_size(8, 8)
fn cs_down(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(level_out);
    if (id.x >= size.x || id.y >= size.y) {
        return;
    }
    let src = vec2<i32>(textureDimensions(level_in)) - vec2<i32>(1);
    let base = vec2<i32>(id.xy) * 2;
    var m = 0.0;
    for (var y = 0; y < 3; y++) {
        for (var x = 0; x < 3; x++) {
            m = max(m, textureLoad(level_in, min(base + vec2<i32>(x, y), src), 0).r);
        }
    }
    textureStore(level_out, vec2<i32>(id.xy), vec4<f32>(m));
}

struct Box { lo: vec4<f32>, hi: vec4<f32> };
struct Params {
    view_proj: mat4x4<f32>,
    // xy: the first level's size, z: levels, w: boxes.
    size: vec4<f32>,
};
@group(0) @binding(4) var<uniform> params: Params;
@group(0) @binding(5) var<storage, read> boxes: array<Box>;
@group(0) @binding(6) var pyramid: texture_2d<f32>;
@group(0) @binding(7) var<storage, read_write> seen: array<u32>;

@compute @workgroup_size(64)
fn cs_test(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if (i >= u32(params.size.w)) {
        return;
    }
    let b = boxes[i];
    var lo = vec3<f32>(1e9);
    var hi = vec3<f32>(-1e9);
    for (var c = 0u; c < 8u; c++) {
        let p = vec3<f32>(
            select(b.lo.x, b.hi.x, (c & 1u) != 0u),
            select(b.lo.y, b.hi.y, (c & 2u) != 0u),
            select(b.lo.z, b.hi.z, (c & 4u) != 0u),
        );
        let clip = params.view_proj * vec4<f32>(p, 1.0);
        // Reaching behind the eye: kept.
        if (clip.w <= 1e-4) {
            seen[i] = 1u;
            return;
        }
        let ndc = clip.xyz / clip.w;
        lo = min(lo, ndc);
        hi = max(hi, ndc);
    }
    if (lo.z <= 0.0) {
        seen[i] = 1u;
        return;
    }
    // On screen: from the top left, 0 to 1.
    let a = clamp(vec2<f32>(lo.x * 0.5 + 0.5, 0.5 - hi.y * 0.5), vec2<f32>(0.0), vec2<f32>(1.0));
    let z = clamp(vec2<f32>(hi.x * 0.5 + 0.5, 0.5 - lo.y * 0.5), vec2<f32>(0.0), vec2<f32>(1.0));
    // The level where it's a texel wide at most: two texels a side to read.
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
    seen[i] = select(1u, 0u, lo.z > far);
}
";

/// The pyramid's and the test's pipelines, shared by every camera.
pub(crate) struct OcclusionPipeline {
    first: wgpu::ComputePipeline,
    down: wgpu::ComputePipeline,
    test: wgpu::ComputePipeline,
}

impl OcclusionPipeline {
    pub fn new(device: &wgpu::Device) -> OcclusionPipeline {
        let module = util::module(device, "occlusion (hi-z)", &[SHADER]);
        OcclusionPipeline {
            first: util::compute(device, &module, "cs_first"),
            down: util::compute(device, &module, "cs_down"),
            test: util::compute(device, &module, "cs_test"),
        }
    }
}

const IDLE: u8 = 0;
const SUBMITTED: u8 = 1;
const MAPPING: u8 = 2;
const READY: u8 = 3;

/// One frame's results on their way back.
struct Slot {
    buffer: wgpu::Buffer,
    keys: Vec<u64>,
    state: Arc<AtomicU8>,
}

/// A camera's depth pyramid: its size (the first level's), each level's view, and one of
/// them all.
struct Pyramid {
    size: [u32; 2],
    levels: Vec<wgpu::TextureView>,
    all: wgpu::TextureView,
}

/// What a camera's frames keep: its pyramid, the results on their way back, and which
/// objects were hidden.
#[derive(Default)]
pub(crate) struct OcclusionState {
    pyramid: Option<Pyramid>,
    boxes: Option<(wgpu::Buffer, u64)>,
    seen: Option<(wgpu::Buffer, u64)>,
    uniform: Option<wgpu::Buffer>,
    slots: Vec<Slot>,
    /// Objects (by key) whose box was hidden in the latest result.
    pub hidden: HashSet<u64>,
}

/// An object's box in the world: its mesh's bounds through its matrix, grown a little
/// (2 cm and 1 % of its size) so its faces stand in front of the object's own surfaces. Tested
/// against the depth the object itself drew, a box flush with it (a flat plane's) passes or
/// fails on rounding, and the object would flicker out.
pub(crate) fn world_box(model: Mat4, min: Vec3, max: Vec3) -> (Vec3, Vec3) {
    let (lo, hi) = transformed_box(model, min, max);
    let margin = Vec3::splat(0.02 + (hi - lo).length() * 0.01);
    (lo - margin, hi + margin)
}

fn transformed_box(model: Mat4, min: Vec3, max: Vec3) -> (Vec3, Vec3) {
    let mut lo = Vec3::splat(f32::MAX);
    let mut hi = Vec3::splat(f32::MIN);
    for i in 0..8 {
        let c = Vec3::new(
            if i & 1 == 0 { min.x } else { max.x },
            if i & 2 == 0 { min.y } else { max.y },
            if i & 4 == 0 { min.z } else { max.z },
        );
        let p = model.transform_point3(c);
        lo = lo.min(p);
        hi = hi.max(p);
    }
    (lo, hi)
}

/// A buffer of at least `bytes`, kept while big enough.
fn room(
    device: &wgpu::Device,
    slot: &mut Option<(wgpu::Buffer, u64)>,
    label: &str,
    bytes: u64,
    usage: wgpu::BufferUsages,
) {
    if slot.as_ref().is_none_or(|b| b.1 < bytes) {
        let cap = bytes.next_power_of_two().max(256);
        let b = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: cap,
            usage,
            mapped_at_creation: false,
        });
        *slot = Some((b, cap));
    }
}

impl OcclusionState {
    /// Results that came back since: the objects they found hidden, and those they didn't.
    pub fn collect(&mut self, device: &wgpu::Device) {
        let _ = device.poll(wgpu::PollType::Poll);
        for slot in &mut self.slots {
            if slot.state.load(Ordering::Acquire) != READY {
                continue;
            }
            {
                let len = slot.keys.len() as u64 * 4;
                let Ok(data) = slot.buffer.slice(..len.max(4)).get_mapped_range() else {
                    slot.state.store(IDLE, Ordering::Release);
                    continue;
                };
                let seen: Vec<u32> = data
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|b| u32::from_le_bytes(*b))
                    .collect();
                for (k, key) in slot.keys.iter().enumerate() {
                    if seen.get(k).copied().unwrap_or(1) == 0 {
                        self.hidden.insert(*key);
                    } else {
                        self.hidden.remove(key);
                    }
                }
            }
            slot.buffer.unmap();
            slot.state.store(IDLE, Ordering::Release);
        }
    }

    /// The depth pyramid for a depth image of `size`, made (again) when it's another size.
    fn pyramid(&mut self, device: &wgpu::Device, size: [u32; 2]) {
        let first = [size[0].div_ceil(2).max(1), size[1].div_ceil(2).max(1)];
        if self.pyramid.as_ref().is_some_and(|p| p.size == first) {
            return;
        }
        let levels = 32 - first[0].max(first[1]).leading_zeros();
        let texture = util::texture(
            device,
            "depth pyramid",
            first,
            1,
            levels,
            wgpu::TextureFormat::R32Float,
            wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let levels = (0..levels)
            .map(|m| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    base_mip_level: m,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        self.pyramid = Some(Pyramid {
            size: first,
            levels,
            all: util::view(&texture),
        });
    }

    /// Tests `boxes` (keyed) against `depth` (the prepass's, `size` big): its pyramid made,
    /// then every box at once. Nothing is tested when every slot is still on its way back.
    #[allow(clippy::too_many_arguments)]
    pub fn test(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &OcclusionPipeline,
        depth: &wgpu::TextureView,
        size: [u32; 2],
        view_proj: Mat4,
        boxes: &[(u64, Vec3, Vec3)],
    ) {
        if boxes.is_empty() {
            return;
        }
        let slot = match self
            .slots
            .iter()
            .position(|s| s.state.load(Ordering::Acquire) == IDLE)
        {
            Some(i) => i,
            None if self.slots.len() < 3 => {
                self.slots.push(Slot {
                    buffer: device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("occlusion results"),
                        size: 256,
                        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    }),
                    keys: Vec::new(),
                    state: Arc::new(AtomicU8::new(IDLE)),
                });
                self.slots.len() - 1
            }
            None => return,
        };
        if self
            .build_pyramid(device, encoder, pipeline, depth, size)
            .is_none()
        {
            return;
        }
        let Some(p) = &self.pyramid else {
            return;
        };
        // The boxes, all at once.
        self.test_boxes(
            device,
            queue,
            encoder,
            pipeline,
            p.size,
            p.levels.len(),
            view_proj,
            boxes,
            slot,
        );
    }

    /// Brings `depth` (`size`) down into the camera's pyramid; its first level's size, its
    /// levels, and a view of them all.
    pub fn build_pyramid(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &OcclusionPipeline,
        depth: &wgpu::TextureView,
        size: [u32; 2],
    ) -> Option<([u32; 2], u32, wgpu::TextureView)> {
        self.pyramid(device, size);
        let p = self.pyramid.as_ref()?;
        // Level by level.
        let g = util::bind(
            device,
            &pipeline.first.get_bind_group_layout(0),
            &[util::tex(depth), util::tex(&p.levels[0])],
        );
        util::dispatch(
            encoder,
            &pipeline.first,
            &[&g],
            [util::groups(p.size[0], 8), util::groups(p.size[1], 8), 1],
        );
        for m in 1..p.levels.len() {
            let w = (p.size[0] >> m).max(1);
            let h = (p.size[1] >> m).max(1);
            let g = util::bind_at(
                device,
                &pipeline.down.get_bind_group_layout(0),
                &[
                    (2, util::tex(&p.levels[m - 1])),
                    (3, util::tex(&p.levels[m])),
                ],
            );
            util::dispatch(
                encoder,
                &pipeline.down,
                &[&g],
                [util::groups(w, 8), util::groups(h, 8), 1],
            );
        }
        Some((p.size, p.levels.len() as u32, p.all.clone()))
    }

    #[allow(clippy::too_many_arguments)]
    fn test_boxes(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &OcclusionPipeline,
        size: [u32; 2],
        levels: usize,
        view_proj: Mat4,
        boxes: &[(u64, Vec3, Vec3)],
        slot: usize,
    ) {
        let Some(p) = &self.pyramid else {
            return;
        };
        let n = boxes.len() as u64;
        room(
            device,
            &mut self.boxes,
            "occlusion boxes",
            n * 32,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        );
        room(
            device,
            &mut self.seen,
            "occlusion seen",
            n * 4,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        );
        let uniform = self
            .uniform
            .get_or_insert_with(|| util::uniform(device, "occlusion params", 80));
        let (Some((box_buf, _)), Some((seen_buf, _))) = (&self.boxes, &self.seen) else {
            return;
        };
        let mut data: Vec<f32> = Vec::with_capacity(boxes.len() * 8);
        for (_, lo, hi) in boxes {
            data.extend_from_slice(&[lo.x, lo.y, lo.z, 0.0, hi.x, hi.y, hi.z, 0.0]);
        }
        queue.write_buffer(box_buf, 0, util::f32s(&data));
        let mut params = view_proj.to_cols_array().to_vec();
        params.extend_from_slice(&[size[0] as f32, size[1] as f32, levels as f32, n as f32]);
        queue.write_buffer(uniform, 0, util::f32s(&params));
        let g = util::bind_at(
            device,
            &pipeline.test.get_bind_group_layout(0),
            &[
                (4, uniform.as_entire_binding()),
                (5, box_buf.as_entire_binding()),
                (6, util::tex(&p.all)),
                (7, seen_buf.as_entire_binding()),
            ],
        );
        util::dispatch(
            encoder,
            &pipeline.test,
            &[&g],
            [util::groups(n as u32, 64), 1, 1],
        );
        let s = &mut self.slots[slot];
        if s.buffer.size() < n * 4 {
            s.buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("occlusion results"),
                size: (n * 4).next_power_of_two().max(256),
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        encoder.copy_buffer_to_buffer(seen_buf, 0, &s.buffer, 0, (n * 4).next_multiple_of(4));
        s.keys = boxes.iter().map(|b| b.0).collect();
        s.state.store(SUBMITTED, Ordering::Release);
    }

    /// After the frame's commands went to the GPU: its results are read back when ready.
    pub fn after_submit(&mut self) {
        for s in &mut self.slots {
            if s.state.load(Ordering::Acquire) != SUBMITTED {
                continue;
            }
            s.state.store(MAPPING, Ordering::Release);
            let state = s.state.clone();
            let len = (s.keys.len() as u64 * 4).max(4);
            s.buffer
                .slice(..len)
                .map_async(wgpu::MapMode::Read, move |r| {
                    state.store(if r.is_ok() { READY } else { IDLE }, Ordering::Release);
                });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_stand_clear_of_flat_meshes() {
        // A plane: no thickness. Its box has some, on both sides.
        let (lo, hi) = world_box(
            Mat4::IDENTITY,
            Vec3::new(-5.0, 0.0, -5.0),
            Vec3::new(5.0, 0.0, 5.0),
        );
        assert!(lo.y < -0.02 && hi.y > 0.02, "{lo} {hi}");
        assert!(lo.x < -5.0 && hi.x > 5.0);
    }
}
