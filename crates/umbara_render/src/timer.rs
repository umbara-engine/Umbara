//! How long the GPU took to draw a view, and each of its passes: timestamps around and between
//! its work, read back without waiting (a frame or two later). Needs the device's timestamp
//! queries inside encoders.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

const IDLE: u8 = 0;
const SUBMITTED: u8 = 1;
const MAPPING: u8 = 2;
const READY: u8 = 3;

/// Timestamps a frame can take: its start, its passes', its end.
const MAX_STAMPS: u32 = 96;

struct Slot {
    buffer: wgpu::Buffer,
    state: Arc<AtomicU8>,
    /// What the work before each timestamp after the first was (its last is "Other").
    labels: Vec<&'static str>,
}

pub(crate) struct GpuTimer {
    set: wgpu::QuerySet,
    resolve: wgpu::Buffer,
    slots: Vec<Slot>,
    /// The slot this frame's measure goes to, between `begin` and `end`.
    current: Option<usize>,
    /// Timestamps taken this frame, and what each closed.
    stamps: u32,
    labels: Vec<&'static str>,
    period_ns: f32,
    /// The latest measure, in milliseconds: the whole frame's, and each pass's (passes of the
    /// same name, of several views, summed).
    pub last_ms: Option<f32>,
    pub last_passes: Vec<(&'static str, f32)>,
}

impl GpuTimer {
    /// A timer, if the device can take timestamps inside command encoders.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Option<GpuTimer> {
        let need =
            wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;
        if !device.features().contains(need) {
            return None;
        }
        let bytes = u64::from(MAX_STAMPS) * 8;
        Some(GpuTimer {
            set: device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("gpu timer"),
                ty: wgpu::QueryType::Timestamp,
                count: MAX_STAMPS,
            }),
            resolve: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("gpu timer resolve"),
                size: bytes,
                usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }),
            slots: (0..3)
                .map(|_| Slot {
                    buffer: device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("gpu timer results"),
                        size: bytes,
                        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    }),
                    state: Arc::new(AtomicU8::new(IDLE)),
                    labels: Vec::new(),
                })
                .collect(),
            current: None,
            stamps: 0,
            labels: Vec::new(),
            period_ns: queue.get_timestamp_period(),
            last_ms: None,
            last_passes: Vec::new(),
        })
    }

    /// Before the view's work: reads what came back, and starts a measure if a slot is free.
    pub fn begin(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let _ = device.poll(wgpu::PollType::Poll);
        for s in &mut self.slots {
            if s.state.load(Ordering::Acquire) != READY {
                continue;
            }
            if let Ok(data) = s.buffer.slice(..).get_mapped_range() {
                let t: Vec<u64> = data
                    .as_chunks::<8>()
                    .0
                    .iter()
                    .take(s.labels.len() + 1)
                    .map(|b| u64::from_le_bytes(*b))
                    .collect();
                if let (Some(&a), Some(&b)) = (t.first(), t.last())
                    && b > a
                {
                    let period = self.period_ns;
                    let ms = |d: u64| d as f32 * period / 1_000_000.0;
                    self.last_ms = Some(ms(b - a));
                    self.last_passes = passes(&t, &s.labels, ms);
                }
            }
            s.buffer.unmap();
            s.state.store(IDLE, Ordering::Release);
        }
        self.current = self
            .slots
            .iter()
            .position(|s| s.state.load(Ordering::Acquire) == IDLE);
        self.stamps = 0;
        self.labels.clear();
        let _ = queue;
    }

    /// In a view's `encoder`, before its work: the frame's first timestamp, or (for a view
    /// after another) the GPU's wait for it since the last (the CPU preparing it).
    pub fn view_start(&mut self, encoder: &mut wgpu::CommandEncoder) {
        if self.current.is_none() {
            return;
        }
        if self.stamps == 0 {
            encoder.write_timestamp(&self.set, 0);
            self.stamps = 1;
        } else {
            self.mark(encoder, "Idle (Waiting for the CPU)");
        }
    }

    /// In `encoder`, after a pass: the work since the last mark was `label`.
    pub fn mark(&mut self, encoder: &mut wgpu::CommandEncoder, label: &'static str) {
        // The last timestamp is kept for `end`; none before a view started.
        if self.current.is_none() || self.stamps == 0 || self.stamps + 1 >= MAX_STAMPS {
            return;
        }
        encoder.write_timestamp(&self.set, self.stamps);
        self.stamps += 1;
        self.labels.push(label);
    }

    /// After the view's work: the last timestamp, then the results on their way back.
    pub fn end(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let Some(i) = self.current.take() else {
            return;
        };
        // Nothing drawn: nothing measured.
        if self.stamps == 0 {
            return;
        }
        let mut e = device.create_command_encoder(&Default::default());
        e.write_timestamp(&self.set, self.stamps);
        self.labels.push("Other");
        let n = self.stamps + 1;
        e.resolve_query_set(&self.set, 0..n, &self.resolve, 0);
        e.copy_buffer_to_buffer(&self.resolve, 0, &self.slots[i].buffer, 0, u64::from(n) * 8);
        queue.submit([e.finish()]);
        let s = &mut self.slots[i];
        s.labels = std::mem::take(&mut self.labels);
        s.state.store(SUBMITTED, Ordering::Release);
        s.state.store(MAPPING, Ordering::Release);
        let state = s.state.clone();
        s.buffer.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            state.store(if r.is_ok() { READY } else { IDLE }, Ordering::Release);
        });
    }
}

/// Each label's time from the timestamps (`t[k + 1] - t[k]` is `labels[k]`'s), the same label
/// summed, in the order labels first came.
fn passes(t: &[u64], labels: &[&'static str], ms: impl Fn(u64) -> f32) -> Vec<(&'static str, f32)> {
    let mut out: Vec<(&'static str, f32)> = Vec::new();
    for (k, label) in labels.iter().enumerate() {
        let (Some(&a), Some(&b)) = (t.get(k), t.get(k + 1)) else {
            break;
        };
        let d = ms(b.saturating_sub(a));
        match out.iter_mut().find(|(n, _)| n == label) {
            Some((_, v)) => *v += d,
            None => out.push((label, d)),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passes_are_the_time_between_their_marks() {
        let t = [100, 150, 250, 260, 400];
        let labels = ["Shadows", "Opaque", "Shadows", "Other"];
        let p = passes(&t, &labels, |d| d as f32);
        assert_eq!(p, [("Shadows", 60.0), ("Opaque", 100.0), ("Other", 140.0)]);
    }
}
