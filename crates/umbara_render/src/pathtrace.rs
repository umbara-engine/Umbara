//! The path traced reference view (the Scene view's *Path Traced* shading): what the scene
//! looks like with light bouncing all round it, traced on the GPU against the scene's
//! hierarchy ([`crate::bvh`]), one path a pixel a frame, averaged while nothing changes. A
//! reference to compare the real-time image with, not a way to draw games.

use std::hash::{Hash, Hasher};

use glam::Mat4;

use crate::bvh::SceneBvh;
use crate::types::View;
use crate::util;

/// Paths averaged at most: then it stops tracing, the image as good as it gets.
pub const MAX_SAMPLES: u32 = 4096;

/// The hierarchy on the GPU: nodes, triangles, materials (each at least one, for bindings).
/// Each pipeline tracing rays binds them in its own group 1.
pub(crate) struct GpuBvh {
    pub signature: u64,
    pub nodes: u32,
    /// The box round all of it.
    pub bounds: (glam::Vec3, glam::Vec3),
    buffers: [wgpu::Buffer; 3],
}

impl GpuBvh {
    /// Its buffers bound for a pipeline's group 1 (`layout`).
    pub fn group(&self, device: &wgpu::Device, layout: &wgpu::BindGroupLayout) -> wgpu::BindGroup {
        util::bind(
            device,
            layout,
            &[
                self.buffers[0].as_entire_binding(),
                self.buffers[1].as_entire_binding(),
                self.buffers[2].as_entire_binding(),
            ],
        )
    }
}

pub(crate) struct PathTracer {
    trace: wgpu::ComputePipeline,
    resolve: wgpu::RenderPipeline,
    params: wgpu::Buffer,
    resolve_params: wgpu::Buffer,
    /// The hierarchy bound, for the one it was bound for.
    bvh_group: Option<(u64, wgpu::BindGroup)>,
    accum: Option<(wgpu::Buffer, [u32; 2])>,
    /// What the paths so far were traced for, and how many there are.
    key: u64,
    pub samples: u32,
}

impl PathTracer {
    pub fn new(device: &wgpu::Device) -> PathTracer {
        let source = [
            include_str!("shaders/structs.wgsl"),
            include_str!("shaders/rt.wgsl"),
            util::FULLSCREEN_VS,
            include_str!("shaders/pathtrace.wgsl"),
        ];
        let module = util::module(device, "path tracer", &source);
        PathTracer {
            trace: util::compute(device, &module, "cs_trace"),
            resolve: util::fullscreen(device, &module, "fs_resolve", util::HDR_FORMAT, None),
            params: util::uniform(device, "path tracer", 112),
            resolve_params: util::uniform(device, "path tracer resolve", 16),
            bvh_group: None,
            accum: None,
            key: 0,
            samples: 0,
        }
    }

    /// One more path a pixel of `view` (`size` pixels, its lights in `lights`, `count` of
    /// them), averaged with those before unless something changed, drawn into `out`.
    #[allow(clippy::too_many_arguments)]
    pub fn run(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        view: &View,
        bvh: &GpuBvh,
        size: [u32; 2],
        lights: (&wgpu::Buffer, u32, &[f32]),
        sky: (&wgpu::TextureView, &wgpu::Sampler),
        out: &wgpu::TextureView,
    ) {
        let signature = bvh.signature;
        if self.bvh_group.as_ref().is_none_or(|g| g.0 != signature) {
            let g = bvh.group(device, &self.trace.get_bind_group_layout(1));
            self.bvh_group = Some((signature, g));
        }
        let Some((_, bvh_group)) = &self.bvh_group else {
            return;
        };
        let pixels = u64::from(size[0]) * u64::from(size[1]);
        if self.accum.as_ref().is_none_or(|a| a.1 != size) {
            self.accum = Some((
                util::storage_buffer(device, "path tracer image", pixels * 16),
                size,
            ));
            self.samples = 0;
        }
        let Some((accum, _)) = &self.accum else {
            return;
        };
        // Started again when the view, the scene or its lights change.
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for v in view.view_proj().to_cols_array() {
            v.to_bits().hash(&mut h);
        }
        signature.hash(&mut h);
        for v in lights.2 {
            v.to_bits().hash(&mut h);
        }
        size.hash(&mut h);
        let key = h.finish();
        if key != self.key {
            self.key = key;
            self.samples = 0;
        }
        if self.samples < MAX_SAMPLES {
            let inv: Mat4 = view.view_proj().inverse();
            let mut p = inv.to_cols_array().to_vec();
            p.extend_from_slice(&[
                view.eye.x,
                view.eye.y,
                view.eye.z,
                self.samples as f32,
                size[0] as f32,
                size[1] as f32,
                lights.1 as f32,
                bvh.nodes as f32,
                1.0,
                (self.samples % 65_536) as f32,
                4.0,
                0.0,
            ]);
            queue.write_buffer(&self.params, 0, util::f32s(&p));
            let g = util::bind_at(
                device,
                &self.trace.get_bind_group_layout(0),
                &[
                    (0, self.params.as_entire_binding()),
                    (1, accum.as_entire_binding()),
                    (2, lights.0.as_entire_binding()),
                    (3, util::tex(sky.0)),
                    (4, wgpu::BindingResource::Sampler(sky.1)),
                ],
            );
            util::dispatch(
                encoder,
                &self.trace,
                &[&g, bvh_group],
                [util::groups(size[0], 8), util::groups(size[1], 8), 1],
            );
            self.samples += 1;
        }
        queue.write_buffer(
            &self.resolve_params,
            0,
            util::f32s(&[size[0] as f32, size[1] as f32, 0.0, 0.0]),
        );
        let g = util::bind_at(
            device,
            &self.resolve.get_bind_group_layout(0),
            &[
                (5, accum.as_entire_binding()),
                (6, self.resolve_params.as_entire_binding()),
            ],
        );
        util::draw_fullscreen(
            encoder,
            &self.resolve,
            &[&g],
            out,
            wgpu::LoadOp::Clear(wgpu::Color::BLACK),
            None,
        );
    }
}

/// The hierarchy written to the GPU.
pub(crate) fn upload_bvh(device: &wgpu::Device, queue: &wgpu::Queue, bvh: &SceneBvh) -> GpuBvh {
    let buffer = |label: &str, mut data: Vec<f32>, width: usize| {
        if data.is_empty() {
            data = vec![0.0; width];
        }
        let b = util::storage_buffer(device, label, (data.len() * 4) as u64);
        queue.write_buffer(&b, 0, util::f32s(&data));
        b
    };
    let bounds = bvh
        .nodes
        .first()
        .map_or((glam::Vec3::ZERO, glam::Vec3::ZERO), |n| {
            (
                glam::Vec3::new(n[0], n[1], n[2]),
                glam::Vec3::new(n[4], n[5], n[6]),
            )
        });
    GpuBvh {
        signature: bvh.signature,
        nodes: bvh.nodes.len() as u32,
        bounds,
        buffers: [
            buffer(
                "bvh nodes",
                bvh.nodes.iter().flatten().copied().collect(),
                8,
            ),
            buffer(
                "bvh triangles",
                bvh.triangles.iter().flatten().copied().collect(),
                12,
            ),
            buffer(
                "bvh materials",
                bvh.materials.iter().flatten().copied().collect(),
                8,
            ),
        ],
    }
}
