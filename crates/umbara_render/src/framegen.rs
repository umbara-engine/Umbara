//! DittoSR's frame generation: an image between the frame drawn last and the one before it,
//! from both and the motion the renderer wrote (see `shaders/framegen.wgsl` for the passes). A
//! game at 30 frames a second can show 60 this way, a frame later than it would.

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

/// A target's frame generation: the frame before (its image and motion field) and the image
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
    out: wgpu::Texture,
    out_view: wgpu::TextureView,
    out_srgb: wgpu::TextureView,
    params: wgpu::Buffer,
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
        let color = |label, usage| {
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
        };
        let prev = color("frame generation previous", wgpu::TextureUsages::COPY_DST);
        let out = color(
            "frame generation output",
            wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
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
            out_view: util::view(&out),
            // (Sampled only: an sRGB view can't be written by a shader.)
            out_srgb: out.create_view(&wgpu::TextureViewDescriptor {
                format: Some(crate::COLOR_FORMAT),
                usage: Some(wgpu::TextureUsages::TEXTURE_BINDING),
                ..Default::default()
            }),
            out,
            params: util::uniform(device, "frame generation", 64),
            slot: 0,
            frames: 0,
            timer: None,
        }
    }

    pub fn fits(&self, size: [u32; 2], field_size: [u32; 2]) -> bool {
        self.size == size && self.field_size == field_size
    }

    /// The image generated last: as stored (sRGB-encoded bytes) and seen as sRGB.
    pub fn output(&self) -> (&wgpu::Texture, &wgpu::TextureView, &wgpu::TextureView) {
        (&self.out, &self.out_view, &self.out_srgb)
    }

    /// The GPU's time for the latest measured generation, in milliseconds, and each pass's.
    pub fn gpu_times(&self) -> (Option<f32>, &[(&'static str, f32)]) {
        match self.timer.as_ref().and_then(Option::as_ref) {
            Some(t) => (t.last_ms, &t.last_passes),
            None => (None, &[]),
        }
    }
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
    /// when there's one before it, makes the image at `t` between the two (0 the one before, 1
    /// this one). Returns whether it made one.
    #[allow(clippy::too_many_arguments)]
    pub fn run(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        s: &mut FrameGenState,
        color: &wgpu::Texture,
        color_view: &wgpu::TextureView,
        input: &FrameGenInput<'_>,
        t: f32,
    ) -> bool {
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
        #[rustfmt::skip]
        let consts: [f32; 16] = [
            w as f32, h as f32, 1.0 / w as f32, 1.0 / h as f32,
            fw as f32, fh as f32, 1.0 / fw as f32, 1.0 / fh as f32,
            input.near, input.far, if input.orthographic { 1.0 } else { 0.0 }, t,
            if generate { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0,
        ];
        queue.write_buffer(&s.params, 0, util::f32s(&consts));
        let cur = s.slot;
        let prev = 1 - cur;
        let res = util::tex;
        let params = || s.params.as_entire_binding();

        let g = util::bind_at(
            device,
            &self.field.get_bind_group_layout(0),
            &[
                (0, params()),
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
        if generate {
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
                    (11, res(&s.out_view)),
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
        generate
    }
}
