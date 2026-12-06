//! The meshes' meshlets ([`umbara_assets::Meshlet`]) in one storage buffer, for the culling
//! compute ([`crate::gpu_cull`]): each mesh's side by side, found and given back like the mesh
//! arena's ranges. The CPU keeps a copy, so the buffer is made again bigger (and written
//! whole) when it runs out of room.

use umbara_assets::Meshlet;

use crate::arena::RangeAlloc;

/// A meshlet as the shader has it: its sphere, its cone, its run of indices (and two words
/// of padding).
pub(crate) type GpuMeshlet = [u32; 12];
const MESHLET_BYTES: u64 = 48;
const FIRST_ROOM: u32 = 4096;

fn gpu_meshlet(m: &Meshlet) -> GpuMeshlet {
    let f = |v: f32| v.to_bits();
    [
        f(m.center[0]),
        f(m.center[1]),
        f(m.center[2]),
        f(m.radius),
        f(m.axis[0]),
        f(m.axis[1]),
        f(m.axis[2]),
        f(m.cutoff),
        m.first,
        m.count,
        0,
        0,
    ]
}

/// A mesh's meshlets in the pool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MeshletRange {
    pub first: u32,
    pub count: u32,
}

pub(crate) struct MeshletPool {
    pub buffer: wgpu::Buffer,
    free: RangeAlloc,
    copy: Vec<GpuMeshlet>,
}

fn make(device: &wgpu::Device, room: u32) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("meshlets"),
        size: u64::from(room) * MESHLET_BYTES,
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}

impl MeshletPool {
    pub fn new(device: &wgpu::Device) -> Self {
        MeshletPool {
            buffer: make(device, FIRST_ROOM),
            free: RangeAlloc::new(FIRST_ROOM),
            copy: vec![[0; 12]; FIRST_ROOM as usize],
        }
    }

    /// Room for `meshlets`, written; the buffer grown (and written again) if it's full.
    pub fn add(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        meshlets: &[Meshlet],
    ) -> Option<MeshletRange> {
        let count = u32::try_from(meshlets.len()).ok().filter(|&n| n > 0)?;
        let first = match self.free.alloc(count) {
            Some(f) => f,
            None => {
                let room = (self.free.cap() + count).next_power_of_two();
                self.free.grow(room);
                self.copy.resize(room as usize, [0; 12]);
                self.buffer = make(device, room);
                let f = self.free.alloc(count)?;
                // (Everything else in it, written again below with these.)
                queue.write_buffer(&self.buffer, 0, bytemuck::cast_slice(&self.copy));
                f
            }
        };
        let words: Vec<GpuMeshlet> = meshlets.iter().map(gpu_meshlet).collect();
        self.copy[first as usize..(first + count) as usize].copy_from_slice(&words);
        queue.write_buffer(
            &self.buffer,
            u64::from(first) * MESHLET_BYTES,
            bytemuck::cast_slice(&words),
        );
        Some(MeshletRange { first, count })
    }

    pub fn free(&mut self, r: MeshletRange) {
        self.free.free(r.first, r.count);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Meshlets go side by side, come back and are found again; past its room the pool grows
    /// and keeps what it had.
    #[test]
    fn meshlets_are_kept_given_back_and_grown() {
        let Some((device, queue, _gpu)) = crate::tests::device() else {
            return;
        };
        let mut pool = MeshletPool::new(&device);
        let m = |k: u32| Meshlet {
            first: k * 3,
            count: 3,
            radius: k as f32,
            ..Default::default()
        };
        let a: Vec<Meshlet> = (0..1000).map(m).collect();
        let Some(ra) = pool.add(&device, &queue, &a) else {
            unreachable!()
        };
        let Some(rb) = pool.add(&device, &queue, &a[..10]) else {
            unreachable!()
        };
        assert_eq!((ra.first, rb.first), (0, 1000));
        pool.free(ra);
        let Some(rc) = pool.add(&device, &queue, &a[..500]) else {
            unreachable!()
        };
        assert_eq!(rc.first, 0, "its room again");
        let big: Vec<Meshlet> = (0..5000).map(m).collect();
        let Some(rd) = pool.add(&device, &queue, &big) else {
            unreachable!()
        };
        assert!(pool.free.cap() >= 1010 + 5000);
        // What was there before it grew is still there.
        let bytes = crate::tests::read_buffer(&device, &queue, &pool.buffer, 0, pool.buffer.size());
        let words: Vec<u32> = bytemuck::cast_slice(&bytes).to_vec();
        let at = |i: u32| &words[i as usize * 12..i as usize * 12 + 12];
        assert_eq!(at(rb.first + 3)[3], 3.0f32.to_bits());
        assert_eq!(at(rd.first + 4999)[8], 4999 * 3);
        assert_eq!(pool.add(&device, &queue, &[]), None);
    }
}
