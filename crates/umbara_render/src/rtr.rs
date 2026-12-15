//! Ray-traced reflections, after the opaque pass (see `shaders/rtr.wgsl`): each shiny
//! pixel's reflection traced through the scene's hierarchy for rays ([`crate::bvh`]), its
//! frames added up, then into the picture where screen-space reflections would go.

use glam::Mat4;

use crate::pathtrace::GpuBvh;
use crate::types::View;
use crate::util;

pub(crate) struct RtrPipelines {
    trace: wgpu::ComputePipeline,
    resolve: wgpu::ComputePipeline,
}

/// A view's targets and what its frames before were.
pub(crate) struct RtrTextures {
    size: [u32; 2],
    _trace: wgpu::Texture,
    trace_view: wgpu::TextureView,
    history: [wgpu::TextureView; 2],
    out: wgpu::Texture,
    out_view: wgpu::TextureView,
    params: wgpu::Buffer,
    frame: u32,
    /// Which history this frame writes.
    current: usize,
    /// What the frames kept were traced for: the camera (its view and projection) and the
    /// settings. Changed, they're thrown away.
    made: Option<(Mat4, Mat4, u64)>,
    bvh_group: Option<(u64, wgpu::BindGroup)>,
}

impl RtrTextures {
    pub fn new(device: &wgpu::Device, size: [u32; 2]) -> RtrTextures {
        let usage = wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING;
        let make = |label| util::texture(device, label, size, 1, 1, util::HDR_FORMAT, usage);
        let trace = make("rtr trace");
        let history = [
            util::view(&make("rtr history")),
            util::view(&make("rtr history")),
        ];
        let out = util::texture(
            device,
            "rtr out",
            size,
            1,
            1,
            util::HDR_FORMAT,
            usage | wgpu::TextureUsages::COPY_SRC,
        );
        RtrTextures {
            size,
            trace_view: util::view(&trace),
            _trace: trace,
            history,
            out_view: util::view(&out),
            out,
            params: util::uniform(device, "rtr params", 320),
            frame: 0,
            current: 0,
            made: None,
            bvh_group: None,
        }
    }

    /// Whether they're the size of `size`.
    pub fn fits(&self, size: [u32; 2]) -> bool {
        self.size == size
    }
}

/// What a ray-traced reflection pass reads besides the view's targets.
pub(crate) struct RtrScene<'a> {
    pub bvh: &'a GpuBvh,
    /// The lights (the clusters' buffer, in the world) and how many.
    pub lights: (&'a wgpu::Buffer, u32),
    /// Realtime global illumination's grid and probes (the empty grid without it).
    pub ddgi: (&'a wgpu::Buffer, &'a wgpu::Buffer),
    /// The sky's reflections (a cube with its blurred mips) and a sampler for it.
    pub sky: (&'a wgpu::TextureView, &'a wgpu::Sampler),
    /// Blue noise, for each pixel's ray.
    pub noise: &'a wgpu::TextureView,
}

/// The view's targets the pass reads and writes.
pub(crate) struct RtrTargets<'a> {
    pub depth: &'a wgpu::TextureView,
    pub normals: &'a wgpu::TextureView,
    pub color: &'a wgpu::TextureView,
    pub weight: &'a wgpu::TextureView,
    pub env: &'a wgpu::TextureView,
}

impl RtrPipelines {
    pub fn new(device: &wgpu::Device) -> RtrPipelines {
        let module = crate::hwrt::module(
            device,
            "ray-traced reflections",
            &[
                include_str!("shaders/structs.wgsl"),
                include_str!("shaders/rt.wgsl"),
                include_str!("shaders/ddgi_sample.wgsl"),
                include_str!("shaders/rtr.wgsl"),
                crate::noise::WGSL,
            ],
        );
        RtrPipelines {
            trace: util::compute(device, &module, "cs_trace"),
            resolve: util::compute(device, &module, "cs_resolve"),
        }
    }

    /// Traces this frame's reflections, adds up the frames', and writes the reflected scene
    /// back into `color`.
    #[allow(clippy::too_many_arguments)]
    pub fn run(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        t: &mut RtrTextures,
        view: &View,
        scene: &RtrScene<'_>,
        targets: &RtrTargets<'_>,
    ) {
        t.frame = t.frame.wrapping_add(1);
        let [w, h] = t.size;
        let post = &view.post;
        // The frames before are kept while the camera and the settings stay.
        let key = {
            use std::hash::{Hash, Hasher};
            let mut s = std::collections::hash_map::DefaultHasher::new();
            for v in [
                post.ssr_distance,
                post.ssr_max_roughness,
                post.ssr_intensity,
            ] {
                v.to_bits().hash(&mut s);
            }
            s.finish()
        };
        let camera = view.view_proj();
        let keep = t
            .made
            .is_some_and(|(_, v, k)| k == key && moved_little(v, view.view));
        let prev = t.made.map_or(camera, |(m, _, _)| m);
        t.made = Some((camera, view.view, key));
        let mut d: Vec<f32> = Vec::with_capacity(80);
        d.extend_from_slice(&view.proj.inverse().to_cols_array());
        d.extend_from_slice(&view.view.inverse().to_cols_array());
        d.extend_from_slice(&prev.to_cols_array());
        d.extend_from_slice(&[w as f32, h as f32, 1.0 / w as f32, 1.0 / h as f32]);
        d.extend_from_slice(&[
            post.ssr_distance.max(1.0),
            post.ssr_intensity.max(0.0),
            post.ssr_max_roughness.clamp(0.01, 1.0),
            (t.frame % 4096) as f32,
        ]);
        d.extend_from_slice(&[
            scene.lights.1 as f32,
            scene.bvh.nodes as f32,
            view.environment.ambient_intensity.max(0.0),
            if view.orthographic { 1.0 } else { 0.0 },
        ]);
        d.extend_from_slice(&[0.5, 0.9, if keep { 1.0 } else { 0.0 }, 0.0]);
        queue.write_buffer(&t.params, 0, util::f32s(&d));
        if t.bvh_group
            .as_ref()
            .is_none_or(|g| g.0 != scene.bvh.signature)
        {
            let g = scene
                .bvh
                .group(device, &self.trace.get_bind_group_layout(1));
            t.bvh_group = Some((scene.bvh.signature, g));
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
                (1, res(targets.depth)),
                (2, res(targets.normals)),
                (3, res(targets.weight)),
                (5, res(&t.trace_view)),
                (6, scene.lights.0.as_entire_binding()),
                (7, scene.ddgi.0.as_entire_binding()),
                (8, scene.ddgi.1.as_entire_binding()),
                (9, res(scene.sky.0)),
                (10, wgpu::BindingResource::Sampler(scene.sky.1)),
                (16, res(scene.noise)),
            ],
        );
        util::dispatch(encoder, &self.trace, &[&trace, bvh_group], groups);
        let (read, write) = (1 - t.current, t.current);
        t.current = 1 - t.current;
        let resolve = util::bind_at(
            device,
            &self.resolve.get_bind_group_layout(0),
            &[
                (0, t.params.as_entire_binding()),
                (1, res(targets.depth)),
                (3, res(targets.weight)),
                (4, res(targets.env)),
                (11, res(&t.trace_view)),
                (12, res(&t.history[read])),
                (13, res(&t.history[write])),
                (14, res(targets.color)),
                (15, res(&t.out_view)),
            ],
        );
        util::dispatch(encoder, &self.resolve, &[&resolve], groups);
        encoder.copy_texture_to_texture(
            t.out.as_image_copy(),
            wgpu::TexelCopyTextureInfo {
                texture: targets.color.texture(),
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
    }
}

/// Whether the camera moved little enough between two frames (their view matrices) to keep
/// the frames before: less than a meter and a half, and about 35 degrees (a cut moves more).
fn moved_little(a: Mat4, b: Mat4) -> bool {
    let (ea, eb) = (a.inverse().w_axis.truncate(), b.inverse().w_axis.truncate());
    let (fa, fb) = (a.row(2).truncate(), b.row(2).truncate());
    ea.distance(eb) < 1.5 && fa.dot(fb) > 0.82
}
