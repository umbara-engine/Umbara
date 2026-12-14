//! A planar reflection's blur, after its view is drawn (see `shaders/planar.wgsl`): softer the
//! higher above the mirror what it reflects is.

use crate::types::View;
use crate::util;

pub(crate) struct PlanarPipelines {
    down: wgpu::ComputePipeline,
    blur: wgpu::ComputePipeline,
}

pub(crate) struct PlanarTextures {
    size: [u32; 2],
    levels: u32,
    mips: wgpu::Texture,
    mips_view: wgpu::TextureView,
    level_views: Vec<wgpu::TextureView>,
    out_view: wgpu::TextureView,
    params: wgpu::Buffer,
}

impl PlanarTextures {
    pub fn new(device: &wgpu::Device, size: [u32; 2]) -> PlanarTextures {
        let levels = (32 - size[0].max(size[1]).max(1).leading_zeros()).clamp(1, 8);
        let mips = util::texture(
            device,
            "planar reflection levels",
            size,
            1,
            levels,
            util::HDR_FORMAT,
            wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST,
        );
        let level_views = (0..levels)
            .map(|l| {
                mips.create_view(&wgpu::TextureViewDescriptor {
                    base_mip_level: l,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let out = util::storage(device, "planar reflection blurred", size, util::HDR_FORMAT);
        PlanarTextures {
            size,
            levels,
            mips_view: util::view(&mips),
            mips,
            level_views,
            out_view: util::view(&out),
            params: util::uniform(device, "planar reflection params", 192),
        }
    }

    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    /// The blurred reflection.
    pub fn out(&self) -> &wgpu::TextureView {
        &self.out_view
    }
}

impl PlanarPipelines {
    pub fn new(device: &wgpu::Device) -> PlanarPipelines {
        let blur = util::module(
            device,
            "planar blur",
            &[include_str!("shaders/planar.wgsl")],
        );
        let down = util::module(
            device,
            "planar down",
            &[include_str!("shaders/planar_down.wgsl")],
        );
        PlanarPipelines {
            down: util::compute(device, &down, "cs_down"),
            blur: util::compute(device, &blur, "cs_blur"),
        }
    }

    /// Blurs the mirror's image (`color` and `depth`, drawn from `view`, its size `t`'s) by
    /// `blur` meters for each meter above the plane, into `t.out()`.
    #[allow(clippy::too_many_arguments)]
    pub fn run(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        t: &PlanarTextures,
        view: &View,
        blur: f32,
        color: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        sampler: &wgpu::Sampler,
    ) {
        let [w, h] = t.size;
        let mut d: Vec<f32> = Vec::with_capacity(48);
        d.extend_from_slice(&view.proj.inverse().to_cols_array());
        d.extend_from_slice(&view.view.inverse().to_cols_array());
        d.extend_from_slice(&view.clip_plane.to_array());
        d.extend_from_slice(&[w as f32, h as f32, 1.0 / w as f32, 1.0 / h as f32]);
        // the widest: a twelfth of the image's height
        d.extend_from_slice(&[
            blur.max(0.0),
            view.proj.y_axis.y,
            h as f32 / 12.0,
            t.levels as f32,
        ]);
        d.extend_from_slice(&[if view.orthographic { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0]);
        queue.write_buffer(&t.params, 0, util::f32s(&d));
        encoder.copy_texture_to_texture(
            color.texture().as_image_copy(),
            t.mips.as_image_copy(),
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        let res = util::tex;
        for l in 1..t.levels as usize {
            let g = util::bind_at(
                device,
                &self.down.get_bind_group_layout(0),
                &[(0, res(&t.level_views[l - 1])), (1, res(&t.level_views[l]))],
            );
            let (lw, lh) = ((w >> l).max(1), (h >> l).max(1));
            util::dispatch(
                encoder,
                &self.down,
                &[&g],
                [util::groups(lw, 8), util::groups(lh, 8), 1],
            );
        }
        let g = util::bind_at(
            device,
            &self.blur.get_bind_group_layout(0),
            &[
                (0, t.params.as_entire_binding()),
                (1, res(depth)),
                (2, res(&t.mips_view)),
                (3, wgpu::BindingResource::Sampler(sampler)),
                (4, res(&t.out_view)),
            ],
        );
        util::dispatch(
            encoder,
            &self.blur,
            &[&g],
            [util::groups(w, 8), util::groups(h, 8), 1],
        );
    }
}
