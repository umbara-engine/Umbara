//! Draws' arguments in buffers ([`wgpu::util::DrawIndexedIndirectArgs`], five words each),
//! so a run of draws that share a pipeline, a material and a mesh page goes to the GPU as one
//! `multi_draw_indexed_indirect`. The arguments of a view are written as its draws are
//! recorded, into chunks (made as needed, kept for the next views), and uploaded once before
//! its commands are submitted.

use crate::types::PassStats;

/// Draws a chunk holds.
const CHUNK_DRAWS: usize = 4096;
const ARGS_BYTES: u64 = 20;

/// One draw's arguments: index count, instance count, first index, base vertex, first
/// instance.
pub(crate) type Args = [u32; 5];

pub(crate) fn args(
    indices: std::ops::Range<u32>,
    base_vertex: i32,
    instances: std::ops::Range<u32>,
) -> Args {
    [
        indices.end - indices.start,
        instances.end - instances.start,
        indices.start,
        base_vertex as u32,
        instances.start,
    ]
}

/// Whether `device` draws with multi-draws: it can start an indirect draw at an instance
/// other than the first, and `UMBARA_MULTI_DRAW` isn't `0`.
pub(crate) fn available(device: &wgpu::Device) -> bool {
    device
        .features()
        .contains(wgpu::Features::INDIRECT_FIRST_INSTANCE)
        && std::env::var("UMBARA_MULTI_DRAW").map_or(true, |v| v != "0")
}

struct Chunk {
    buffer: wgpu::Buffer,
    args: Vec<Args>,
}

#[derive(Default)]
pub(crate) struct IndirectPool {
    chunks: Vec<Chunk>,
    /// The chunk being filled.
    current: usize,
}

impl IndirectPool {
    /// A view begins: the chunks are filled again from the first.
    pub fn reset(&mut self) {
        for c in &mut self.chunks {
            c.args.clear();
        }
        self.current = 0;
    }

    /// Room for `run` (no more than a chunk holds), side by side: its chunk's buffer and the
    /// byte offset of its first.
    pub fn push(&mut self, device: &wgpu::Device, run: &[Args]) -> (wgpu::Buffer, u64) {
        debug_assert!(run.len() <= CHUNK_DRAWS);
        if self
            .chunks
            .get(self.current)
            .is_some_and(|c| c.args.len() + run.len() > CHUNK_DRAWS)
        {
            self.current += 1;
        }
        if self.current == self.chunks.len() {
            self.chunks.push(Chunk {
                buffer: device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("draw arguments"),
                    size: CHUNK_DRAWS as u64 * ARGS_BYTES,
                    usage: wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }),
                args: Vec::with_capacity(CHUNK_DRAWS),
            });
        }
        let c = &mut self.chunks[self.current];
        let offset = c.args.len() as u64 * ARGS_BYTES;
        c.args.extend_from_slice(run);
        (c.buffer.clone(), offset)
    }

    /// Writes what the view's draws take (before its commands are submitted).
    pub fn upload(&self, queue: &wgpu::Queue) {
        for c in &self.chunks {
            if !c.args.is_empty() {
                queue.write_buffer(&c.buffer, 0, bytemuck::cast_slice(&c.args));
            }
        }
    }
}

/// Draws of the same pipeline, material and mesh page gathered as they come, sent as one
/// multi-draw when something else is set (or at the end): with `pool`, or (on a device that
/// can't start an indirect draw at an instance other than the first) one draw at a time.
pub(crate) struct Gather<'a> {
    pool: Option<(&'a wgpu::Device, &'a mut IndirectPool)>,
    run: Vec<Args>,
}

impl<'a> Gather<'a> {
    pub fn new(pool: Option<(&'a wgpu::Device, &'a mut IndirectPool)>) -> Self {
        Gather {
            pool,
            run: Vec::new(),
        }
    }

    /// A draw, after those gathered (all of them with the state set now).
    pub fn draw(&mut self, pass: &mut wgpu::RenderPass<'_>, a: Args, stats: &mut PassStats) {
        if self.pool.is_none() {
            pass.draw_indexed(a[2]..a[2] + a[0], a[3] as i32, a[4]..a[4] + a[1]);
            stats.draw(a[0], a[1]);
            return;
        }
        if self.run.len() == CHUNK_DRAWS {
            self.flush(pass, stats);
        }
        stats.gathered(a[0], a[1]);
        self.run.push(a);
    }

    /// Sends the draws gathered: to be called before the pipeline, a bind group or a buffer
    /// they use is set again.
    pub fn flush(&mut self, pass: &mut wgpu::RenderPass<'_>, stats: &mut PassStats) {
        let Some((device, pool)) = self.pool.as_mut() else {
            return;
        };
        if self.run.is_empty() {
            return;
        }
        let (buffer, offset) = pool.push(device, &self.run);
        pass.multi_draw_indexed_indirect(&buffer, offset, self.run.len() as u32);
        stats.calls += 1;
        self.run.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs go side by side in a chunk, into the next one when they don't fit; a new view
    /// fills them again from the first.
    #[test]
    fn runs_fill_chunks_in_order() {
        let Some((device, _queue, _gpu)) = crate::tests::device() else {
            return;
        };
        let mut pool = IndirectPool::default();
        let run = vec![[3, 1, 0, 0, 0]; 1000];
        let offsets: Vec<u64> = (0..5).map(|_| pool.push(&device, &run).1).collect();
        assert_eq!(
            offsets,
            vec![0, 20_000, 40_000, 60_000, 0],
            "the fifth in a second chunk"
        );
        assert_eq!(pool.chunks.len(), 2);
        pool.reset();
        assert_eq!(pool.push(&device, &run[..1]).1, 0);
        assert_eq!(pool.chunks.len(), 2, "kept");
    }
}
