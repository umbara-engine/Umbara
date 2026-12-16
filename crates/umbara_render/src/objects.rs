//! The objects' records ([`OBJECT_FLOATS`] floats each) kept on the GPU from frame to frame:
//! each drawn item has a slot that stays its own while it's drawn, and only the records that
//! changed are written again. A view writes the list of slots it draws (its instances, four
//! bytes each), in the order its draws take them.

use std::collections::HashMap;

use crate::util;

/// The floats an object's record takes (as `structs.wgsl`'s `Object` lays them out).
pub(crate) const OBJECT_FLOATS: usize = 108;
/// Where its box in the world is (its lowest corner, then its highest: two vec4s), for
/// culling on the GPU.
pub(crate) const BOX_FLOATS: usize = 100;

/// See [`ObjectTable::forget_unseen`]. Counted in the renderer's frames, which are its views
/// (a realtime reflection probe's capture is six of them; a frame with a few such probes,
/// mirrors and the editor's views is dozens): too few, and what the main view draws loses
/// its slot to the captures between two of its frames, its record written again each time.
const KEPT_FRAMES: u64 = 128;

pub(crate) type Record = [f32; OBJECT_FLOATS];

/// What an item is known by from frame to frame: its id, its mesh (by address: the same
/// mesh is shared, not made again) and, for an id with that mesh more than once, which one.
type Key = (u32, usize, u32);

/// The table's buffer: read by the shaders, written from the CPU, and copied from (when
/// grown, or read back).
fn table_buffer(device: &wgpu::Device, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("objects"),
        size,
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}

pub(crate) struct ObjectTable {
    keys: HashMap<Key, u32>,
    /// Each slot's key (`None`: free).
    key_of: Vec<Option<Key>>,
    /// Each slot's record as the GPU has it.
    mirror: Vec<f32>,
    /// The view that last took each slot (a second item with the same key takes another).
    taken: Vec<u64>,
    /// The frame each slot was last drawn in.
    seen: Vec<u64>,
    free: Vec<u32>,
    /// Slots whose records changed since they were last written.
    dirty: Vec<u32>,
    view: u64,
    pub buffer: wgpu::Buffer,
    capacity: u64,
    /// Records written to the GPU since [`ObjectTable::take_written`].
    written: u32,
}

impl ObjectTable {
    pub fn new(device: &wgpu::Device) -> Self {
        let capacity = 256;
        ObjectTable {
            keys: HashMap::new(),
            key_of: Vec::new(),
            mirror: Vec::new(),
            taken: Vec::new(),
            seen: Vec::new(),
            free: Vec::new(),
            dirty: Vec::new(),
            view: 0,
            buffer: table_buffer(device, capacity * OBJECT_FLOATS as u64 * 4),
            capacity,
            written: 0,
        }
    }

    /// A view begins: the slots it takes are told apart from those of the views before.
    pub fn begin_view(&mut self) {
        self.view += 1;
    }

    /// Frees the slots not drawn in the last [`KEPT_FRAMES`] frames (the editor draws its
    /// views as frames of their own, each with its items). (One taken again at once is
    /// safe: what the GPU still draws of the frames before reads its record before the new
    /// one is written, writes being queued after them.)
    pub fn forget_unseen(&mut self, frame: u64) {
        for s in 0..self.key_of.len() {
            if let Some(k) = self.key_of[s]
                && self.seen[s] + KEPT_FRAMES <= frame
            {
                self.keys.remove(&k);
                self.key_of[s] = None;
                self.free.push(s as u32);
            }
        }
    }

    /// The slot of the item with `id` and mesh `mesh` (an address), drawn in `frame`: the one
    /// it had, or a free one.
    pub fn slot(&mut self, id: u32, mesh: usize, frame: u64) -> u32 {
        let mut n = 0;
        loop {
            let key = (id, mesh, n);
            match self.keys.get(&key) {
                Some(&s) if self.taken[s as usize] == self.view => n += 1,
                Some(&s) => {
                    self.taken[s as usize] = self.view;
                    self.seen[s as usize] = frame;
                    return s;
                }
                None => {
                    let s = match self.free.pop() {
                        Some(s) => s,
                        None => {
                            self.key_of.push(None);
                            self.taken.push(0);
                            self.seen.push(0);
                            self.mirror.extend_from_slice(&[f32::NAN; OBJECT_FLOATS]);
                            (self.key_of.len() - 1) as u32
                        }
                    };
                    let i = s as usize;
                    self.keys.insert(key, s);
                    self.key_of[i] = Some(key);
                    self.taken[i] = self.view;
                    self.seen[i] = frame;
                    // Never equal to a record (NaN isn't equal to itself): written.
                    self.mirror[i * OBJECT_FLOATS..(i + 1) * OBJECT_FLOATS].fill(f32::NAN);
                    return s;
                }
            }
        }
    }

    /// Slot `s`'s record as the GPU has it (or will, once written).
    pub fn record(&self, s: u32) -> &[f32] {
        let i = s as usize * OBJECT_FLOATS;
        &self.mirror[i..i + OBJECT_FLOATS]
    }

    /// Makes slot `s`'s record `r`: written to the GPU at the next upload if it changed.
    pub fn set(&mut self, s: u32, r: &Record) {
        let i = s as usize * OBJECT_FLOATS;
        let old = &mut self.mirror[i..i + OBJECT_FLOATS];
        // Compared bit for bit: a NaN in a record is the same as before if it was before.
        if bytemuck::cast_slice::<f32, u32>(old) != bytemuck::cast_slice::<f32, u32>(r) {
            old.copy_from_slice(r);
            self.dirty.push(s);
        }
    }

    /// Writes the changed records (all of them into a grown buffer). True if the buffer was
    /// made again (its bind group must be too).
    pub fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) -> bool {
        let n = self.key_of.len() as u64;
        let floats = OBJECT_FLOATS as u64 * 4;
        if n > self.capacity {
            self.capacity = n.next_power_of_two();
            self.buffer = table_buffer(device, self.capacity * floats);
            self.dirty.clear();
            // Freed slots' records are written too (NaN): nothing draws them.
            queue.write_buffer(&self.buffer, 0, util::f32s(&self.mirror));
            self.written += n as u32;
            return true;
        }
        if self.dirty.is_empty() {
            return false;
        }
        self.dirty.sort_unstable();
        self.dirty.dedup();
        self.written += self.dirty.len() as u32;
        // Runs of slots side by side written together.
        let mut k = 0;
        while k < self.dirty.len() {
            let first = self.dirty[k];
            let mut last = first;
            while k + 1 < self.dirty.len() && self.dirty[k + 1] == last + 1 {
                k += 1;
                last = self.dirty[k];
            }
            k += 1;
            let (a, b) = (
                first as usize * OBJECT_FLOATS,
                (last as usize + 1) * OBJECT_FLOATS,
            );
            queue.write_buffer(
                &self.buffer,
                u64::from(first) * floats,
                util::f32s(&self.mirror[a..b]),
            );
        }
        self.dirty.clear();
        false
    }

    /// Slots there are (in use or free): as many records as the buffer holds in use.
    pub fn slots(&self) -> u32 {
        self.key_of.len() as u32
    }

    /// The records written since this was last asked.
    pub fn take_written(&mut self) -> u32 {
        std::mem::take(&mut self.written)
    }

    /// Slots in use.
    #[cfg(test)]
    pub fn used(&self) -> usize {
        self.keys.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(v: f32) -> Record {
        [v; OBJECT_FLOATS]
    }

    /// An item keeps its slot from view to view and frame to frame; its record is written
    /// only when it changes; one not drawn for a frame gives its slot back.
    #[test]
    fn slots_are_kept_and_only_changes_written() {
        let Some((device, queue, _gpu)) = crate::tests::device() else {
            return;
        };
        let mut t = ObjectTable::new(&device);
        let frame = |t: &mut ObjectTable, f: u64, items: &[(u32, usize, f32)]| -> Vec<u32> {
            t.forget_unseen(f);
            t.begin_view();
            let slots: Vec<u32> = items
                .iter()
                .map(|&(id, mesh, v)| {
                    let s = t.slot(id, mesh, f);
                    t.set(s, &record(v));
                    s
                })
                .collect();
            t.upload(&device, &queue);
            slots
        };
        let a = frame(&mut t, 1, &[(1, 10, 1.0), (2, 10, 2.0), (2, 10, 3.0)]);
        assert_eq!(a, vec![0, 1, 2], "the same id and mesh twice: two slots");
        assert_eq!(t.take_written(), 3);
        // The same again, in another order: the same slots, nothing written.
        let b = frame(&mut t, 2, &[(2, 10, 2.0), (2, 10, 3.0), (1, 10, 1.0)]);
        assert_eq!(b, vec![1, 2, 0]);
        assert_eq!(t.take_written(), 0);
        // One moved: only its record written.
        let c = frame(&mut t, 3, &[(1, 10, 5.0), (2, 10, 2.0), (2, 10, 3.0)]);
        assert_eq!(c, vec![0, 1, 2]);
        assert_eq!(t.take_written(), 1);
        assert_eq!(t.record(0)[0], 5.0);
        // 1 gone for a while: its slot given to a new item.
        for f in 4..3 + KEPT_FRAMES {
            frame(&mut t, f, &[(2, 10, 2.0), (2, 10, 3.0)]);
        }
        let f = 3 + KEPT_FRAMES;
        let d = frame(&mut t, f, &[(2, 10, 2.0), (2, 10, 3.0), (7, 11, 9.0)]);
        assert_eq!(d, vec![1, 2, 0], "the freed slot taken again");
        assert_eq!(t.used(), 3);
        // More than the buffer holds: grown, every record written; still read back right.
        let many: Vec<(u32, usize, f32)> = (0..300).map(|i| (100 + i, 1, i as f32)).collect();
        let e = frame(&mut t, f + 1, &many);
        assert!(t.capacity >= 303);
        let s = e[299];
        let got = crate::tests::read_buffer(
            &device,
            &queue,
            &t.buffer,
            u64::from(s) * OBJECT_FLOATS as u64 * 4,
            OBJECT_FLOATS as u64 * 4,
        );
        assert_eq!(bytemuck::cast_slice::<u8, f32>(&got), &record(299.0)[..]);
    }
}
