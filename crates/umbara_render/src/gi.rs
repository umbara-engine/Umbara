//! Realtime light probes: a light probe group's probes traced on the GPU every frame against
//! the scene's hierarchy (`shaders/gi.wgsl`), 64 rays each, blended with what they found
//! before, light bouncing once more each frame (like DDGI's probes, without their visibility).
//! The probes' spherical harmonics come back a frame or two later, read without waiting, and
//! light objects as baked probes do.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use glam::Vec3;

use crate::pathtrace::GpuBvh;
use crate::util;

/// A group of probes to trace: its key, and where its probes are in the world.
#[derive(Clone, Debug)]
pub struct GiProbes {
    pub key: u64,
    pub positions: Arc<Vec<Vec3>>,
}

const IDLE: u8 = 0;
const SUBMITTED: u8 = 1;
const MAPPING: u8 = 2;
const READY: u8 = 3;

/// How much of the last frame's light each frame keeps: smooth, a few frames to settle.
const KEEP: f32 = 0.9;

struct Readback {
    buffer: wgpu::Buffer,
    state: Arc<AtomicU8>,
}

struct Group {
    count: usize,
    positions: Arc<Vec<Vec3>>,
    at: wgpu::Buffer,
    sh: wgpu::Buffer,
    /// Its own parameters: every group's dispatch is recorded before any runs, so one
    /// buffer written for each would leave them all the last one's.
    params: wgpu::Buffer,
    slots: Vec<Readback>,
    /// The latest read back: 27 numbers a probe.
    latest: Vec<f32>,
    frames: u32,
    used: u64,
}

pub(crate) struct Gi {
    update: wgpu::ComputePipeline,
    bvh_group: Option<(u64, wgpu::BindGroup)>,
    groups: HashMap<u64, Group>,
    frame: u64,
}

impl Gi {
    pub fn new(device: &wgpu::Device) -> Gi {
        let module = crate::hwrt::module(
            device,
            "realtime light probes",
            &[
                include_str!("shaders/structs.wgsl"),
                include_str!("shaders/rt.wgsl"),
                include_str!("shaders/gi.wgsl"),
            ],
        );
        Gi {
            update: util::compute(device, &module, "cs_update"),
            bvh_group: None,
            groups: HashMap::new(),
            frame: 0,
        }
    }

    /// Traces `requests`' probes once more (their lights in `lights`, `count` of them).
    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        requests: &[GiProbes],
        bvh: &GpuBvh,
        lights: (&wgpu::Buffer, u32),
        sky: (&wgpu::TextureView, &wgpu::Sampler),
    ) {
        self.frame += 1;
        if self.bvh_group.as_ref().is_none_or(|g| g.0 != bvh.signature) {
            let g = bvh.group(device, &self.update.get_bind_group_layout(1));
            self.bvh_group = Some((bvh.signature, g));
        }
        let Some((_, bvh_group)) = &self.bvh_group else {
            return;
        };
        for r in requests {
            let n = r.positions.len();
            if n == 0 {
                continue;
            }
            let fresh = self.groups.get(&r.key).is_none_or(|g| {
                g.count != n
                    || !Arc::ptr_eq(&g.positions, &r.positions) && *g.positions != *r.positions
            });
            if fresh {
                let at = util::storage_buffer(device, "probe places", (n * 16) as u64);
                let sh = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("probe light"),
                    size: ((n * 27 * 4) as u64).next_multiple_of(16),
                    usage: wgpu::BufferUsages::STORAGE
                        | wgpu::BufferUsages::COPY_SRC
                        | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let places: Vec<f32> = r
                    .positions
                    .iter()
                    .flat_map(|p| [p.x, p.y, p.z, 0.0])
                    .collect();
                queue.write_buffer(&at, 0, util::f32s(&places));
                self.groups.insert(
                    r.key,
                    Group {
                        count: n,
                        positions: r.positions.clone(),
                        at,
                        sh,
                        params: util::uniform(device, "realtime light probes", 32),
                        slots: Vec::new(),
                        latest: Vec::new(),
                        frames: 0,
                        used: self.frame,
                    },
                );
            }
            let Some(g) = self.groups.get_mut(&r.key) else {
                continue;
            };
            g.used = self.frame;
            // The first frame keeps nothing of the (empty) last.
            let keep = if g.frames == 0 { 0.0 } else { KEEP };
            g.frames += 1;
            queue.write_buffer(
                &g.params,
                0,
                util::f32s(&[
                    n as f32,
                    lights.1 as f32,
                    bvh.nodes as f32,
                    (self.frame % 65_536) as f32,
                    1.0,
                    keep,
                    0.0,
                    0.0,
                ]),
            );
            let group = util::bind_at(
                device,
                &self.update.get_bind_group_layout(0),
                &[
                    (0, g.params.as_entire_binding()),
                    (1, g.at.as_entire_binding()),
                    (2, g.sh.as_entire_binding()),
                    (3, lights.0.as_entire_binding()),
                    (4, util::tex(sky.0)),
                    (5, wgpu::BindingResource::Sampler(sky.1)),
                ],
            );
            util::dispatch(
                encoder,
                &self.update,
                &[&group, bvh_group],
                [n as u32, 1, 1],
            );
            // Read back into an idle slot (three at most on their way).
            let bytes = (n * 27 * 4) as u64;
            let slot = match g
                .slots
                .iter()
                .position(|s| s.state.load(Ordering::Acquire) == IDLE)
            {
                Some(i) => Some(i),
                None if g.slots.len() < 3 => {
                    g.slots.push(Readback {
                        buffer: device.create_buffer(&wgpu::BufferDescriptor {
                            label: Some("probe light read back"),
                            size: bytes.next_multiple_of(16),
                            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                            mapped_at_creation: false,
                        }),
                        state: Arc::new(AtomicU8::new(IDLE)),
                    });
                    Some(g.slots.len() - 1)
                }
                None => None,
            };
            if let Some(s) = slot.and_then(|i| g.slots.get(i)) {
                encoder.copy_buffer_to_buffer(&g.sh, 0, &s.buffer, 0, bytes.next_multiple_of(4));
                s.state.store(SUBMITTED, Ordering::Release);
            }
        }
        // Groups no longer asked for.
        let frame = self.frame;
        self.groups.retain(|_, g| frame - g.used < 120);
    }

    /// After the frame's commands went to the GPU: what was copied is read back when ready.
    pub fn after_submit(&mut self) {
        for g in self.groups.values_mut() {
            let bytes = (g.count * 27 * 4) as u64;
            for s in &mut g.slots {
                if s.state.load(Ordering::Acquire) != SUBMITTED {
                    continue;
                }
                s.state.store(MAPPING, Ordering::Release);
                let state = s.state.clone();
                s.buffer
                    .slice(..bytes)
                    .map_async(wgpu::MapMode::Read, move |r| {
                        state.store(if r.is_ok() { READY } else { IDLE }, Ordering::Release);
                    });
            }
        }
    }

    /// What came back since: each group's probes' light (27 numbers a probe), by key.
    pub fn collect(&mut self, device: &wgpu::Device) {
        let _ = device.poll(wgpu::PollType::Poll);
        for g in self.groups.values_mut() {
            let bytes = (g.count * 27 * 4) as u64;
            for s in &mut g.slots {
                if s.state.load(Ordering::Acquire) != READY {
                    continue;
                }
                if let Ok(data) = s.buffer.slice(..bytes).get_mapped_range() {
                    g.latest = data
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|b| f32::from_le_bytes(*b))
                        .collect();
                }
                s.buffer.unmap();
                s.state.store(IDLE, Ordering::Release);
            }
        }
    }

    /// Whether a group has been traced a dozen frames or more (its light near settled).
    #[cfg(test)]
    pub fn settled(&self, key: u64) -> bool {
        self.groups.get(&key).is_some_and(|g| g.frames >= 12)
    }

    /// The latest light of each group read back, by key.
    pub fn results(&self) -> HashMap<u64, Vec<f32>> {
        self.groups
            .iter()
            .filter(|(_, g)| !g.latest.is_empty())
            .map(|(k, g)| (*k, g.latest.clone()))
            .collect()
    }
}
