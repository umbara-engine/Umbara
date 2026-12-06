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

/// The scene for rays on the GPU, each pipeline tracing them binding it in its own group 1:
/// the hierarchy (nodes, triangles, materials; each at least one, for bindings) the shaders
/// walk, or where the device has ray queries its objects for the hardware ([`crate::hwrt`]).
pub(crate) struct GpuBvh {
    /// What it was made from ([`crate::bvh::signature`]): bindings of it made again, and
    /// what was traced through it started again, when it changes.
    pub signature: u64,
    /// Whether it fitted the GPU's buffers (if not: nothing in it, nothing met).
    pub fits: bool,
    /// How many nodes the hierarchy has (the hardware's: how many objects).
    pub nodes: u32,
    /// The box round all of it.
    pub bounds: (glam::Vec3, glam::Vec3),
    rays: Rays,
}

enum Rays {
    Walked([wgpu::Buffer; 3]),
    Hardware(Box<crate::hwrt::HwScene>),
}

impl GpuBvh {
    fn unfit(self) -> GpuBvh {
        GpuBvh {
            fits: false,
            ..self
        }
    }

    /// Bound for a pipeline's group 1 (`layout`).
    pub fn group(&self, device: &wgpu::Device, layout: &wgpu::BindGroupLayout) -> wgpu::BindGroup {
        match &self.rays {
            Rays::Walked(b) => util::bind_at(
                device,
                layout,
                &[
                    (0, b[0].as_entire_binding()),
                    (1, b[1].as_entire_binding()),
                    (2, b[2].as_entire_binding()),
                ],
            ),
            Rays::Hardware(hw) => util::bind_at(device, layout, &hw.entries()),
        }
    }

    /// The hardware's scene, if it's that.
    #[cfg(test)]
    pub(crate) fn hardware(&self) -> Option<&crate::hwrt::HwScene> {
        match &self.rays {
            Rays::Hardware(hw) => Some(hw),
            Rays::Walked(_) => None,
        }
    }
}

/// `have` made again from `items` where they changed since (by their signature): with ray
/// queries, its objects where they are now (meshes not seen before built), else the hierarchy
/// over all their triangles built (on the CPU) and written again.
pub(crate) fn refresh(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    have: &mut Option<GpuBvh>,
    items: &[crate::types::DrawItem],
) {
    let signature = crate::bvh::signature(items);
    if have.as_ref().is_some_and(|b| b.signature == signature) {
        return;
    }
    if !crate::hwrt::enabled(device) {
        *have = Some(upload_bvh(device, queue, &crate::bvh::build(items)));
        return;
    }
    let mut hw = match have.take() {
        Some(GpuBvh {
            rays: Rays::Hardware(hw),
            ..
        }) => hw,
        _ => Box::new(crate::hwrt::HwScene::new(device)),
    };
    let fits = hw.update(device, queue, items);
    *have = Some(GpuBvh {
        signature,
        fits,
        nodes: hw.count,
        bounds: hw.bounds,
        rays: Rays::Hardware(hw),
    });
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

/// Whether an image of `size` pixels, four floats each, fits in one of `device`'s buffers.
pub(crate) fn accum_fits(device: &wgpu::Device, size: [u32; 2]) -> bool {
    let l = device.limits();
    let most = l.max_storage_buffer_binding_size.min(l.max_buffer_size);
    u64::from(size[0]) * u64::from(size[1]) * 16 <= most
}

impl PathTracer {
    pub fn new(device: &wgpu::Device) -> PathTracer {
        let source = [
            include_str!("shaders/structs.wgsl"),
            include_str!("shaders/rt.wgsl"),
            util::FULLSCREEN_VS,
            include_str!("shaders/pathtrace.wgsl"),
        ];
        let module = crate::hwrt::module(device, "path tracer", &source);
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
        // An image bigger than the GPU's buffers hold (4K on a GPU of default limits): left
        // as it's lit, untraced, as a hierarchy too big is.
        if !accum_fits(device, size) {
            return;
        }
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

/// The hierarchy written to the GPU, for shaders that walk it (devices without ray queries:
/// with them, [`refresh`] makes their scene); empty (not [`GpuBvh::fits`]) if a buffer of it
/// would be bigger than the GPU binds, rather than failing.
pub(crate) fn upload_bvh(device: &wgpu::Device, queue: &wgpu::Queue, bvh: &SceneBvh) -> GpuBvh {
    let limits = device.limits();
    let most = limits
        .max_storage_buffer_binding_size
        .min(limits.max_buffer_size);
    let fits = [
        bvh.nodes.len() * 8,
        bvh.triangles.len() * 12,
        bvh.materials.len() * 8,
    ]
    .into_iter()
    .all(|floats| (floats as u64) * 4 <= most);
    if !fits {
        return upload_bvh(
            device,
            queue,
            &SceneBvh {
                signature: bvh.signature,
                ..SceneBvh::default()
            },
        )
        .unfit();
    }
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
        fits: true,
        nodes: bvh.nodes.len() as u32,
        bounds,
        rays: Rays::Walked([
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
        ]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A hierarchy too big for what the GPU binds is left empty (nothing met, the path
    /// traced view not traced), not a failed buffer that ends the program.
    #[test]
    fn hierarchies_too_big_for_the_gpu_are_left_out() {
        let _gpu = crate::tests::gpu_lock();
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
            return;
        };
        let small = wgpu::DeviceDescriptor {
            required_limits: wgpu::Limits {
                max_storage_buffer_binding_size: 16 * 1024,
                ..Default::default()
            },
            ..Default::default()
        };
        let Ok((device, queue)) = pollster::block_on(adapter.request_device(&small)) else {
            return;
        };
        let upload = |items: &[crate::types::DrawItem]| {
            upload_bvh(&device, &queue, &crate::bvh::build(items))
        };
        let few = upload(&crate::bvh::tests::cubes(4));
        assert!(few.fits && few.nodes > 0);
        // 600 cubes' 7200 triangles: 345 KB. Kept by what it was built from, so it isn't
        // built again each frame.
        let cubes = crate::bvh::tests::cubes(600);
        let many = upload(&cubes);
        assert!(!many.fits && many.nodes == 0);
        assert_eq!(many.signature, crate::bvh::signature(&cubes)); // Its image too: 32 x 32 pixels' 16 KB fit, 64 x 64's don't.
        assert!(accum_fits(&device, [32, 32]));
        assert!(!accum_fits(&device, [64, 64]));
    }
}
