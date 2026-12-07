//! DittoSR's frame generation: images between the frame drawn last and the one before it, from
//! both and the motion the renderer wrote (see `shaders/framegen.wgsl` for the passes). A game
//! at 30 frames a second can show 60 this way (one image between each two), or 90 or 120 (two
//! or three), a frame later than it would.

use crate::timer::GpuTimer;
use crate::util;

const SHADER: &str = include_str!("shaders/framegen.wgsl");

pub(crate) struct FrameGenPipelines {
    field: wgpu::ComputePipeline,
    splat: wgpu::ComputePipeline,
    splat_motion: wgpu::ComputePipeline,
    warp: wgpu::ComputePipeline,
    sampler: wgpu::Sampler,
}

/// What the main camera saw of the frame just drawn: its depth and motion, and how its depth
/// reads as distance.
pub(crate) struct FrameGenInput<'a> {
    pub depth: &'a wgpu::TextureView,
    pub velocity: &'a wgpu::TextureView,
    pub near: f32,
    pub far: f32,
    pub orthographic: bool,
}

/// An image made between two frames, and what it was made at.
struct Output {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    srgb: wgpu::TextureView,
    /// Its constants (its `t`): one buffer each, as they're all made in one submission.
    params: wgpu::Buffer,
}

/// The most images made between two frames (4x: three).
pub(crate) const MAX_IMAGES: usize = 3;

/// A target's frame generation: the frame before (its image and motion field) and the images
/// made between it and the latest.
pub(crate) struct FrameGenState {
    size: [u32; 2],
    field_size: [u32; 2],
    field: [wgpu::TextureView; 2],
    /// Of each 3x3 of the field: the farthest's motion, the nearest distance and the farthest.
    around: [wgpu::TextureView; 2],
    /// The splat: a key a field texel, and the motion that won it.
    splat: wgpu::Buffer,
    mid: wgpu::TextureView,
    prev: wgpu::Texture,
    prev_view: wgpu::TextureView,
    /// The images made, as many as were last asked for at most (made as they're first needed).
    outs: Vec<Output>,
    /// Constants for the frame's own passes (the field's).
    params: wgpu::Buffer,
    /// How many images the latest frame made (0: none, the first frame).
    made: usize,
    /// Changes when its images do (made again, or more of them): for whoever shows them.
    serial: u64,
    /// Which field is the latest frame's.
    slot: usize,
    /// Frames kept so far (the first has nothing before it).
    frames: u64,
    timer: Option<Option<GpuTimer>>,
}

impl FrameGenState {
    pub fn new(device: &wgpu::Device, size: [u32; 2], field_size: [u32; 2]) -> FrameGenState {
        let st = |label, format| util::view(&util::storage(device, label, field_size, format));
        let hdr = util::HDR_FORMAT;
        let prev = color(
            device,
            size,
            "frame generation previous",
            wgpu::TextureUsages::COPY_DST,
        );
        FrameGenState {
            size,
            field_size,
            field: [
                st("frame generation field a", hdr),
                st("frame generation field b", hdr),
            ],
            around: [
                st("frame generation around a", hdr),
                st("frame generation around b", hdr),
            ],
            splat: util::storage_buffer(
                device,
                "frame generation splat",
                u64::from(field_size[0]) * u64::from(field_size[1]) * 4,
            ),
            mid: st("frame generation motion at t", hdr),
            prev_view: util::view(&prev),
            prev,
            outs: Vec::new(),
            params: util::uniform(device, "frame generation", 64),
            made: 0,
            serial: next_serial(),
            slot: 0,
            frames: 0,
            timer: None,
        }
    }

    pub fn fits(&self, size: [u32; 2], field_size: [u32; 2]) -> bool {
        self.size == size && self.field_size == field_size
    }

    /// The `i`th image the latest frame made (0 the earliest), when it made that many: as
    /// stored (sRGB-encoded bytes), seen as those bytes, and seen as sRGB.
    pub fn output(
        &self,
        i: usize,
    ) -> Option<(&wgpu::Texture, &wgpu::TextureView, &wgpu::TextureView)> {
        if i >= self.made {
            return None;
        }
        let o = self.outs.get(i)?;
        Some((&o.texture, &o.view, &o.srgb))
    }

    /// How many images the latest frame made.
    pub fn made(&self) -> usize {
        self.made
    }

    /// Forgets the frame before: the next frame kept makes nothing (frames went by without
    /// being kept).
    pub fn forget(&mut self) {
        self.frames = 0;
        self.made = 0;
    }

    /// Changes when its images do: made again, or more of them.
    pub fn serial(&self) -> u64 {
        self.serial
    }

    /// At least `n` images to make into.
    fn ensure_outputs(&mut self, device: &wgpu::Device, n: usize) {
        if self.outs.len() < n {
            self.serial = next_serial();
        }
        while self.outs.len() < n {
            let texture = color(
                device,
                self.size,
                "frame generation output",
                wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
            );
            self.outs.push(Output {
                view: util::view(&texture),
                // (Sampled only: an sRGB view can't be written by a shader.)
                srgb: texture.create_view(&wgpu::TextureViewDescriptor {
                    format: Some(crate::COLOR_FORMAT),
                    usage: Some(wgpu::TextureUsages::TEXTURE_BINDING),
                    ..Default::default()
                }),
                texture,
                params: util::uniform(device, "frame generation image", 64),
            });
        }
    }

    /// The GPU's time for the latest measured generation, in milliseconds, and each pass's.
    pub fn gpu_times(&self) -> (Option<f32>, &[(&'static str, f32)]) {
        match self.timer.as_ref().and_then(Option::as_ref) {
            Some(t) => (t.last_ms, &t.last_passes),
            None => (None, &[]),
        }
    }
}

fn next_serial() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SERIAL: AtomicU64 = AtomicU64::new(1);
    SERIAL.fetch_add(1, Ordering::Relaxed)
}

/// A colour image of the target's size, as its own is stored (sRGB-encoded bytes).
fn color(
    device: &wgpu::Device,
    size: [u32; 2],
    label: &'static str,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size[0].max(1),
            height: size[1].max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: usage | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[crate::COLOR_FORMAT],
    })
}

impl FrameGenPipelines {
    pub fn new(device: &wgpu::Device) -> FrameGenPipelines {
        let module = util::module(device, "frame generation", &[SHADER]);
        FrameGenPipelines {
            field: util::compute(device, &module, "cs_field"),
            splat: util::compute(device, &module, "cs_splat"),
            splat_motion: util::compute(device, &module, "cs_splat_motion"),
            warp: util::compute(device, &module, "cs_warp"),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("frame generation linear"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
        }
    }

    /// Keeps the frame just drawn (`color`, sRGB-encoded bytes, and the camera's `input`) and,
    /// when there's one before it, makes an image between the two at each of `ts` (0 the one
    /// before, 1 this one), all in one submission. Returns how many it made.
    #[allow(clippy::too_many_arguments)]
    pub fn run(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        s: &mut FrameGenState,
        color: &wgpu::Texture,
        color_view: &wgpu::TextureView,
        input: &FrameGenInput<'_>,
        ts: &[f32],
    ) -> usize {
        let ts = &ts[..ts.len().min(MAX_IMAGES)];
        s.ensure_outputs(device, ts.len());
        let mut timer = s
            .timer
            .take()
            .unwrap_or_else(|| GpuTimer::new(device, queue));
        if let Some(tm) = timer.as_mut() {
            tm.begin(device, queue);
        }
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("frame generation"),
        });
        if let Some(tm) = timer.as_mut() {
            tm.view_start(&mut encoder);
        }
        let [w, h] = s.size;
        let [fw, fh] = s.field_size;
        let generate = s.frames > 0;
        let consts = |t: f32| -> [f32; 16] {
            #[rustfmt::skip]
            let c = [
                w as f32, h as f32, 1.0 / w as f32, 1.0 / h as f32,
                fw as f32, fh as f32, 1.0 / fw as f32, 1.0 / fh as f32,
                input.near, input.far, if input.orthographic { 1.0 } else { 0.0 }, t,
                if generate { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0,
            ];
            c
        };
        queue.write_buffer(&s.params, 0, util::f32s(&consts(0.5)));
        let cur = s.slot;
        let prev = 1 - cur;
        let res = util::tex;

        let g = util::bind_at(
            device,
            &self.field.get_bind_group_layout(0),
            &[
                (0, s.params.as_entire_binding()),
                (2, res(input.depth)),
                (3, res(input.velocity)),
                (4, res(&s.field[cur])),
                (6, res(&s.around[cur])),
            ],
        );
        let groups = [util::groups(fw, 8), util::groups(fh, 8), 1];
        util::dispatch(&mut encoder, &self.field, &[&g], groups);
        if let Some(tm) = timer.as_mut() {
            tm.mark(&mut encoder, "Motion Field");
        }
        let made = if generate { ts.len() } else { 0 };
        // Each image in turn: the splat and the motion at its `t` are reused by the next.
        for (&t, out) in ts.iter().zip(&s.outs).take(made) {
            queue.write_buffer(&out.params, 0, util::f32s(&consts(t.clamp(0.0, 1.0))));
            let params = || out.params.as_entire_binding();
            encoder.clear_buffer(&s.splat, 0, None);
            let g = util::bind_at(
                device,
                &self.splat.get_bind_group_layout(0),
                &[
                    (0, params()),
                    (5, res(&s.field[cur])),
                    (12, s.splat.as_entire_binding()),
                ],
            );
            util::dispatch(&mut encoder, &self.splat, &[&g], groups);
            let g = util::bind_at(
                device,
                &self.splat_motion.get_bind_group_layout(0),
                &[
                    (0, params()),
                    (5, res(&s.field[cur])),
                    (12, s.splat.as_entire_binding()),
                    (13, res(&s.mid)),
                ],
            );
            util::dispatch(&mut encoder, &self.splat_motion, &[&g], groups);
            if let Some(tm) = timer.as_mut() {
                tm.mark(&mut encoder, "Splat");
            }
            let g = util::bind_at(
                device,
                &self.warp.get_bind_group_layout(0),
                &[
                    (0, params()),
                    (1, wgpu::BindingResource::Sampler(&self.sampler)),
                    (5, res(&s.field[cur])),
                    (7, res(&s.around[cur])),
                    (8, res(&s.field[prev])),
                    (9, res(&s.prev_view)),
                    (10, res(color_view)),
                    (11, res(&out.view)),
                    (14, s.splat.as_entire_binding()),
                    (15, res(&s.mid)),
                    (16, res(&s.around[prev])),
                ],
            );
            util::dispatch(
                &mut encoder,
                &self.warp,
                &[&g],
                [util::groups(w, 8), util::groups(h, 8), 1],
            );
            if let Some(tm) = timer.as_mut() {
                tm.mark(&mut encoder, "Warp");
            }
        }
        // This frame is the next one's frame before.
        encoder.copy_texture_to_texture(
            color.as_image_copy(),
            s.prev.as_image_copy(),
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        queue.submit([encoder.finish()]);
        if let Some(tm) = timer.as_mut() {
            tm.end(device, queue);
        }
        s.timer = Some(timer);
        s.slot = prev;
        s.frames += 1;
        s.made = made;
        made
    }
}
