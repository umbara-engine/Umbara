//! Meshes' vertices and indices kept together in a few big buffers (pages), each mesh a range
//! of them: draws of different meshes share their buffers, so one multi-draw can draw them
//! all, and switching meshes sets no buffer. A page grows (copied on the GPU into a bigger
//! one) until it's as big as a page may be; then another is made. A mesh too big for a page
//! has one of its own.

use crate::cache::VERTEX_STRIDE;

/// What a page starts with, and grows by doubling up to [`PAGE_BYTES`] (or the device's
/// largest buffer).
const START_BYTES: u64 = 4 << 20;
const PAGE_BYTES: u64 = 256 << 20;
const INDEX_BYTES: u64 = 4;

/// Free ranges of a span of `cap` units (vertices or indices), first fit, merged as freed.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct RangeAlloc {
    /// (start, length), sorted by start, none touching another.
    free: Vec<(u32, u32)>,
    cap: u32,
}

impl RangeAlloc {
    pub fn new(cap: u32) -> Self {
        RangeAlloc {
            free: if cap > 0 { vec![(0, cap)] } else { Vec::new() },
            cap,
        }
    }

    pub fn cap(&self) -> u32 {
        self.cap
    }

    /// A range of `len` units, where the first free one fits.
    pub fn alloc(&mut self, len: u32) -> Option<u32> {
        if len == 0 {
            return Some(0);
        }
        let i = self.free.iter().position(|&(_, l)| l >= len)?;
        let (start, l) = self.free[i];
        if l == len {
            self.free.remove(i);
        } else {
            self.free[i] = (start + len, l - len);
        }
        Some(start)
    }

    /// Gives `len` units from `start` back, merged with the free ranges either side.
    pub fn free(&mut self, start: u32, len: u32) {
        if len == 0 {
            return;
        }
        let i = self.free.partition_point(|&(s, _)| s < start);
        self.free.insert(i, (start, len));
        // With the next…
        if i + 1 < self.free.len() && start + len == self.free[i + 1].0 {
            self.free[i].1 += self.free[i + 1].1;
            self.free.remove(i + 1);
        }
        // …and the one before.
        if i > 0 && self.free[i - 1].0 + self.free[i - 1].1 == start {
            self.free[i - 1].1 += self.free[i].1;
            self.free.remove(i);
        }
    }

    /// Makes the span `cap` units long (longer than it is): the new part free.
    pub fn grow(&mut self, cap: u32) {
        if cap <= self.cap {
            return;
        }
        let old = self.cap;
        self.cap = cap;
        self.free(old, cap - old);
    }

    /// The units in use.
    #[cfg(test)]
    pub fn used(&self) -> u32 {
        self.cap - self.free.iter().map(|f| f.1).sum::<u32>()
    }
}

pub(crate) struct Page {
    pub vertices: wgpu::Buffer,
    pub indices: wgpu::Buffer,
    vfree: RangeAlloc,
    ifree: RangeAlloc,
    /// A page made for one mesh too big for any other: never grown.
    own: bool,
}

/// Where a mesh is: its page, and its vertices' and indices' ranges there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Slot {
    pub page: u32,
    pub first_vertex: u32,
    pub vertex_count: u32,
    pub first_index: u32,
    pub index_count: u32,
}

impl Slot {
    /// Its indices' range in its page's index buffer.
    pub fn indices(&self) -> std::ops::Range<u32> {
        self.first_index..self.first_index + self.index_count
    }

    /// What its indices are added to (they count from its first vertex).
    pub fn base_vertex(&self) -> i32 {
        self.first_vertex as i32
    }
}

pub(crate) struct MeshArena {
    pub pages: Vec<Page>,
    /// The biggest buffer a page may be.
    max_bytes: u64,
}

fn buffer(
    device: &wgpu::Device,
    label: &str,
    bytes: u64,
    usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: bytes.max(4),
        usage: usage
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    })
}

impl MeshArena {
    pub fn new(device: &wgpu::Device) -> Self {
        MeshArena {
            pages: Vec::new(),
            max_bytes: PAGE_BYTES.min(device.limits().max_buffer_size),
        }
    }

    fn page(device: &wgpu::Device, vbytes: u64, ibytes: u64, own: bool) -> Page {
        let vcap = (vbytes / VERTEX_STRIDE) as u32;
        let icap = (ibytes / INDEX_BYTES) as u32;
        Page {
            vertices: buffer(
                device,
                "mesh vertices",
                u64::from(vcap) * VERTEX_STRIDE,
                wgpu::BufferUsages::VERTEX,
            ),
            indices: buffer(
                device,
                "mesh indices",
                u64::from(icap) * INDEX_BYTES,
                wgpu::BufferUsages::INDEX,
            ),
            vfree: RangeAlloc::new(vcap),
            ifree: RangeAlloc::new(icap),
            own,
        }
    }

    /// Room for a mesh of `vertices` and `indices`: in a page with room, one grown to make
    /// room, or a new one.
    pub fn alloc(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        vertices: u32,
        indices: u32,
    ) -> Slot {
        let (vb, ib) = (
            u64::from(vertices) * VERTEX_STRIDE,
            u64::from(indices) * INDEX_BYTES,
        );
        let slot = |page: usize, p: &mut Page| -> Option<Slot> {
            let v = p.vfree.alloc(vertices)?;
            let Some(i) = p.ifree.alloc(indices) else {
                p.vfree.free(v, vertices);
                return None;
            };
            Some(Slot {
                page: page as u32,
                first_vertex: v,
                vertex_count: vertices,
                first_index: i,
                index_count: indices,
            })
        };
        // A mesh bigger than a page: a page of its own.
        if vb > self.max_bytes || ib > self.max_bytes {
            self.pages.push(Self::page(device, vb, ib, true));
            let n = self.pages.len() - 1;
            if let Some(s) = slot(n, &mut self.pages[n]) {
                return s;
            }
            unreachable!("made to fit");
        }
        for n in 0..self.pages.len() {
            if let Some(s) = slot(n, &mut self.pages[n]) {
                return s;
            }
        }
        // A page grown until it fits, if one can be.
        for n in 0..self.pages.len() {
            if self.pages[n].own {
                continue;
            }
            let (vcap, icap) = (self.pages[n].vfree.cap(), self.pages[n].ifree.cap());
            let need_v = u64::from(vcap) * VERTEX_STRIDE + vb;
            let need_i = u64::from(icap) * INDEX_BYTES + ib;
            if need_v > self.max_bytes || need_i > self.max_bytes {
                continue;
            }
            let grow = |cur: u64, need: u64| -> u64 {
                let mut b = cur.max(START_BYTES);
                while b < need {
                    b *= 2;
                }
                b.min(self.max_bytes)
            };
            let nv = grow(u64::from(vcap) * VERTEX_STRIDE, need_v);
            let ni = grow(u64::from(icap) * INDEX_BYTES, need_i);
            self.grow(device, queue, n, nv, ni);
            if let Some(s) = slot(n, &mut self.pages[n]) {
                return s;
            }
        }
        let start = |need: u64| {
            let mut b = START_BYTES;
            while b < need {
                b *= 2;
            }
            b.min(self.max_bytes)
        };
        self.pages
            .push(Self::page(device, start(vb), start(ib), false));
        let n = self.pages.len() - 1;
        match slot(n, &mut self.pages[n]) {
            Some(s) => s,
            None => unreachable!("made to fit"),
        }
    }

    /// Room for `indices` indices drawing the vertices of `shared` (another mesh's): on its
    /// page (its index buffer grown if it must be and can be), a slot with no vertices of its
    /// own. None if the page can't hold them.
    pub fn alloc_indices(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        shared: Slot,
        indices: u32,
    ) -> Option<Slot> {
        let n = shared.page as usize;
        let p = self.pages.get_mut(n)?;
        let first = match p.ifree.alloc(indices) {
            Some(i) => i,
            None => {
                if p.own {
                    return None;
                }
                let have = u64::from(p.ifree.cap()) * INDEX_BYTES;
                let need = have + u64::from(indices) * INDEX_BYTES;
                if need > self.max_bytes {
                    return None;
                }
                let mut bytes = have.max(START_BYTES);
                while bytes < need {
                    bytes *= 2;
                }
                let vbytes = u64::from(p.vfree.cap()) * VERTEX_STRIDE;
                self.grow(device, queue, n, vbytes, bytes.min(self.max_bytes));
                self.pages[n].ifree.alloc(indices)?
            }
        };
        Some(Slot {
            page: shared.page,
            first_vertex: shared.first_vertex,
            vertex_count: 0,
            first_index: first,
            index_count: indices,
        })
    }

    /// Page `n` made `vbytes` and `ibytes` big, what it held copied into the new buffers.
    fn grow(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        n: usize,
        vbytes: u64,
        ibytes: u64,
    ) {
        let p = &mut self.pages[n];
        let (old_v, old_i) = (
            u64::from(p.vfree.cap()) * VERTEX_STRIDE,
            u64::from(p.ifree.cap()) * INDEX_BYTES,
        );
        let vcap = (vbytes / VERTEX_STRIDE) as u32;
        let icap = (ibytes / INDEX_BYTES) as u32;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("mesh page grown"),
        });
        if vcap > p.vfree.cap() {
            let v = buffer(
                device,
                "mesh vertices",
                u64::from(vcap) * VERTEX_STRIDE,
                wgpu::BufferUsages::VERTEX,
            );
            if old_v > 0 {
                encoder.copy_buffer_to_buffer(&p.vertices, 0, &v, 0, old_v);
            }
            p.vertices = v;
            p.vfree.grow(vcap);
        }
        if icap > p.ifree.cap() {
            let i = buffer(
                device,
                "mesh indices",
                u64::from(icap) * INDEX_BYTES,
                wgpu::BufferUsages::INDEX,
            );
            if old_i > 0 {
                encoder.copy_buffer_to_buffer(&p.indices, 0, &i, 0, old_i);
            }
            p.indices = i;
            p.ifree.grow(icap);
        }
        queue.submit([encoder.finish()]);
    }

    /// Sets slot `s`'s page's buffers as the vertex buffer 0 and index buffer.
    pub fn bind(&self, pass: &mut wgpu::RenderPass<'_>, s: Slot) {
        let p = &self.pages[s.page as usize];
        pass.set_vertex_buffer(0, p.vertices.slice(..));
        pass.set_index_buffer(p.indices.slice(..), wgpu::IndexFormat::Uint32);
    }

    /// Gives a mesh's ranges back (its page kept; a page of its own let go once empty).
    pub fn free(&mut self, s: Slot) {
        let Some(p) = self.pages.get_mut(s.page as usize) else {
            return;
        };
        p.vfree.free(s.first_vertex, s.vertex_count);
        p.ifree.free(s.first_index, s.index_count);
    }

    /// Writes a mesh's vertices (as [`crate::cache::pack_vertices`] packs them) and indices
    /// into its ranges.
    pub fn write(&self, queue: &wgpu::Queue, s: Slot, vertices: &[u8], indices: Option<&[u8]>) {
        let Some(p) = self.pages.get(s.page as usize) else {
            return;
        };
        if !vertices.is_empty() {
            queue.write_buffer(
                &p.vertices,
                u64::from(s.first_vertex) * VERTEX_STRIDE,
                vertices,
            );
        }
        if let Some(ix) = indices
            && !ix.is_empty()
        {
            queue.write_buffer(&p.indices, u64::from(s.first_index) * INDEX_BYTES, ix);
        }
    }

    /// The vertices and indices in use, over all pages.
    #[cfg(test)]
    pub fn used(&self) -> (u64, u64) {
        self.pages.iter().fold((0, 0), |(v, i), p| {
            (v + u64::from(p.vfree.used()), i + u64::from(p.ifree.used()))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_are_found_freed_and_merged() {
        let mut a = RangeAlloc::new(100);
        assert_eq!(a.alloc(30), Some(0));
        assert_eq!(a.alloc(30), Some(30));
        assert_eq!(a.alloc(30), Some(60));
        assert_eq!(a.alloc(30), None, "10 left");
        assert_eq!(a.used(), 90);
        a.free(30, 30);
        assert_eq!(a.alloc(20), Some(30), "first fit");
        a.free(0, 30);
        a.free(30, 20);
        // 0..60 free again, merged into one: a 55 fits.
        assert_eq!(a.alloc(55), Some(0));
        a.free(0, 55);
        a.free(60, 30);
        assert_eq!(a.used(), 0);
        assert_eq!(a.free, vec![(0, 100)], "all one range");
        a.grow(150);
        assert_eq!(a.free, vec![(0, 150)], "the new part joins the free end");
        assert_eq!(a.alloc(150), Some(0));
        assert_eq!(a.alloc(0), Some(0), "nothing takes no room");
    }

    #[test]
    fn freeing_between_two_free_ranges_joins_all_three() {
        let mut a = RangeAlloc::new(30);
        for _ in 0..3 {
            let _ = a.alloc(10);
        }
        a.free(0, 10);
        a.free(20, 10);
        a.free(10, 10);
        assert_eq!(a.free, vec![(0, 30)]);
    }

    /// Meshes go into pages, which grow (keeping what they held) and are added as needed;
    /// what's freed is used again.
    #[test]
    fn meshes_share_pages_that_grow() {
        let Some((device, queue, _gpu)) = crate::tests::device() else {
            return;
        };
        let mut arena = MeshArena::new(&device);
        let a = arena.alloc(&device, &queue, 1000, 3000);
        let b = arena.alloc(&device, &queue, 1000, 3000);
        assert_eq!((a.page, b.page), (0, 0));
        assert_eq!(b.first_vertex, 1000);
        assert_eq!(b.first_index, 3000);
        // Bigger than the first page: grown, the others kept where they were.
        let big = (START_BYTES / VERTEX_STRIDE) as u32;
        let c = arena.alloc(&device, &queue, big, 30);
        assert_eq!(c.page, 0, "grown");
        assert_eq!(c.first_vertex, 2000);
        assert!(arena.pages[0].vfree.cap() >= 2000 + big);
        assert_eq!(arena.used(), (2000 + u64::from(big), 6030));
        arena.free(a);
        let d = arena.alloc(&device, &queue, 500, 600);
        assert_eq!((d.first_vertex, d.first_index), (0, 0), "a's room");
        // What was written before the page grew is still there after.
        let words: Vec<u32> = (0..3000).collect();
        arena.write(&queue, b, &[], Some(bytemuck::cast_slice(&words)));
        let e = arena.alloc(&device, &queue, 4 * big, 10);
        assert_eq!(e.page, 0, "grown again");
        let got = crate::tests::read_buffer(
            &device,
            &queue,
            &arena.pages[0].indices,
            u64::from(b.first_index) * 4,
            3000 * 4,
        );
        assert_eq!(bytemuck::cast_slice::<u8, u32>(&got), &words[..]);
    }
}
