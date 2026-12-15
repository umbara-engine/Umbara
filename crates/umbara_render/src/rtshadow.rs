//! Ray-traced shadows of the sun (`shaders/rtshadow.wgsl`): after the prepass, a ray from
//! every pixel towards a point of the sun's disc, through the scene's objects on the GPU's
//! ray-tracing hardware; the frames added up (reprojected by the pixels' motion, kept within
//! what each neighbourhood shows now) and blurred as wide as each pixel's penumbra. What
//! comes out is the sun's visibility, which the contact shadows' pass multiplies into the
//! sun's channel: the forward pass reads it there, with no image of its own.
//!
//! What rays don't meet (skinned and transparent objects, shadow-only casters, impostors'
//! cards) still casts into the sun's cascades, which then hold nothing else
//! ([`crate::lighting::plan`]).

use glam::Vec3;

use crate::pathtrace::GpuBvh;
use crate::types::View;
use crate::util;

/// The most frames added up (more: smoother penumbras, slower to follow what moves).
const FRAMES: f32 = 12.0;
/// The widest blur's step, in pixels (its 5 × 5 taps that far apart).
const WIDEST: f32 = 4.0;

pub(crate) struct RtShadowPipelines {
    trace: wgpu::ComputePipeline,
    temporal: wgpu::ComputePipeline,
    filter: wgpu::ComputePipeline,
}

/// A view's images: this frame's rays, the frames added up (two, in turn) and the result.
pub(crate) struct RtShadowTextures {
    size: [u32; 2],
    raw: wgpu::TextureView,
    history: [wgpu::TextureView; 2],
    out: wgpu::TextureView,
    params: wgpu::Buffer,
    frame: u32,
    current: usize,
    /// Whether the frames before were made (none yet after a new size).
    kept: bool,
    bvh_group: Option<(u64, wgpu::BindGroup)>,
}

impl RtShadowTextures {
    pub fn new(device: &wgpu::Device, size: [u32; 2]) -> RtShadowTextures {
        let usage = wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING;
        let make = |label| {
            util::view(&util::texture(
                device,
                label,
                size,
                1,
                1,
                util::HDR_FORMAT,
                usage,
            ))
        };
        RtShadowTextures {
            size,
            raw: make("sun rays"),
            history: [make("sun shadow frames"), make("sun shadow frames")],
            out: make("sun shadow"),
            params: util::uniform(device, "sun shadow params", 192),
            frame: 0,
            current: 0,
            kept: false,
            bvh_group: None,
        }
    }

    pub fn fits(&self, size: [u32; 2]) -> bool {
        self.size == size
    }

    /// The sun's visibility, 0 to 1 (in its red).
    pub fn output(&self) -> &wgpu::TextureView {
        &self.out
    }
}

/// The sun as the pass traces it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TracedSun {
    /// Where its light goes.
    pub direction: Vec3,
    /// Its disc's angular diameter, in radians (0: hard shadows).
    pub size: f32,
}

/// What the pass reads besides its own images.
pub(crate) struct RtShadowInput<'a> {
    pub sun: TracedSun,
    pub bvh: &'a GpuBvh,
    pub depth: &'a wgpu::TextureView,
    pub normals: &'a wgpu::TextureView,
    pub velocity: &'a wgpu::TextureView,
    pub noise: &'a wgpu::TextureView,
}

impl RtShadowPipelines {
    pub fn new(device: &wgpu::Device) -> RtShadowPipelines {
        let module = crate::hwrt::module(
            device,
            "ray-traced shadows",
            &[
                include_str!("shaders/structs.wgsl"),
                include_str!("shaders/rt.wgsl"),
                include_str!("shaders/rtshadow.wgsl"),
                crate::noise::WGSL,
            ],
        );
        RtShadowPipelines {
            trace: util::compute(device, &module, "cs_trace"),
            temporal: util::compute(device, &module, "cs_temporal"),
            filter: util::compute(device, &module, "cs_filter"),
        }
    }

    pub fn run(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        t: &mut RtShadowTextures,
        view: &View,
        input: &RtShadowInput<'_>,
    ) {
        let sun = input.sun;
        t.frame = t.frame.wrapping_add(1);
        let [w, h] = t.size;
        let keep = t.kept && !view.cut;
        t.kept = true;
        let towards = -sun.direction.normalize_or(Vec3::NEG_Y);
        let radius = (sun.size.max(0.0) * 0.5).min(0.5).tan();
        let mut d: Vec<f32> = Vec::with_capacity(48);
        d.extend_from_slice(&view.proj.inverse().to_cols_array());
        d.extend_from_slice(&view.view.inverse().to_cols_array());
        d.extend_from_slice(&[w as f32, h as f32, 1.0 / w as f32, 1.0 / h as f32]);
        d.extend_from_slice(&[towards.x, towards.y, towards.z, radius]);
        d.extend_from_slice(&[
            input.bvh.nodes as f32,
            (t.frame % 4096) as f32,
            if keep { 1.0 } else { 0.0 },
            if view.orthographic { 1.0 } else { 0.0 },
        ]);
        // Pixels a unit spans at unit distance: half the image's height times the
        // projection's vertical scale.
        let span = view.proj.y_axis.y.abs() * h as f32 * 0.5;
        d.extend_from_slice(&[span, WIDEST, FRAMES, 0.0]);
        queue.write_buffer(&t.params, 0, util::f32s(&d));
        if t.bvh_group
            .as_ref()
            .is_none_or(|g| g.0 != input.bvh.signature)
        {
            let g = input
                .bvh
                .group(device, &self.trace.get_bind_group_layout(1));
            t.bvh_group = Some((input.bvh.signature, g));
        }
        let Some((_, bvh_group)) = &t.bvh_group else {
            return;
        };
        let res = util::tex;
        let groups = [util::groups(w, 8), util::groups(h, 8), 1];
        let trace = util::bind_at(
            device,
            &self.trace.get_bind_group_layout(0),
            &[
                (0, t.params.as_entire_binding()),
                (1, res(input.depth)),
                (2, res(input.normals)),
                (4, res(input.noise)),
                (5, res(&t.raw)),
            ],
        );
        util::dispatch(encoder, &self.trace, &[&trace, bvh_group], groups);
        let (read, write) = (1 - t.current, t.current);
        t.current = 1 - t.current;
        let temporal = util::bind_at(
            device,
            &self.temporal.get_bind_group_layout(0),
            &[
                (0, t.params.as_entire_binding()),
                (1, res(input.depth)),
                (3, res(input.velocity)),
                (6, res(&t.raw)),
                (7, res(&t.history[read])),
                (8, res(&t.history[write])),
            ],
        );
        util::dispatch(encoder, &self.temporal, &[&temporal], groups);
        let filter = util::bind_at(
            device,
            &self.filter.get_bind_group_layout(0),
            &[
                (0, t.params.as_entire_binding()),
                (2, res(input.normals)),
                (9, res(&t.history[write])),
                (10, res(&t.out)),
            ],
        );
        util::dispatch(encoder, &self.filter, &[&filter], groups);
    }
}
