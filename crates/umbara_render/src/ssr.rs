//! Screen-space reflections, after the opaque pass (see `shaders/ssr.wgsl`).

use crate::types::View;
use crate::util;

pub(crate) struct SsrPipelines {
    pipeline: wgpu::ComputePipeline,
}

pub(crate) struct SsrTextures {
    size: [u32; 2],
    out: wgpu::Texture,
    out_view: wgpu::TextureView,
    params: wgpu::Buffer,
    frame: u32,
}

impl SsrTextures {
    pub fn new(device: &wgpu::Device, size: [u32; 2]) -> SsrTextures {
        let out = util::texture(
            device,
            "ssr",
            size,
            1,
            1,
            util::HDR_FORMAT,
            wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
        );
        SsrTextures {
            size,
            out_view: util::view(&out),
            out,
            params: util::uniform(device, "ssr params", 192),
            frame: 0,
        }
    }
}

impl SsrPipelines {
    pub fn new(device: &wgpu::Device) -> SsrPipelines {
        let module = util::module(
            device,
            "ssr",
            &[include_str!("shaders/ssr.wgsl"), crate::noise::WGSL],
        );
        SsrPipelines {
            pipeline: util::compute(device, &module, "cs_ssr"),
        }
    }

    /// Traces reflections and writes the reflected scene back into `color`.
    #[allow(clippy::too_many_arguments)]
    pub fn run(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        t: &mut SsrTextures,
        view: &View,
        depth: &wgpu::TextureView,
        normals: &wgpu::TextureView,
        color: &wgpu::TextureView,
        weight: &wgpu::TextureView,
        env: &wgpu::TextureView,
        noise: &wgpu::TextureView,
    ) {
        t.frame = t.frame.wrapping_add(1);
        let [w, h] = t.size;
        let post = &view.post;
        let mut d: Vec<f32> = Vec::with_capacity(44);
        d.extend_from_slice(&view.proj.to_cols_array());
        d.extend_from_slice(&view.proj.inverse().to_cols_array());
        d.extend_from_slice(&[w as f32, h as f32, 1.0 / w as f32, 1.0 / h as f32]);
        d.extend_from_slice(&[
            post.ssr_distance.max(1.0),
            post.ssr_thickness.max(0.01),
            post.ssr_intensity.max(0.0),
            post.ssr_steps.clamp(4, 256) as f32,
        ]);
        d.extend_from_slice(&[
            (t.frame % 4096) as f32,
            if view.orthographic { 1.0 } else { 0.0 },
            if view.quality.anti_aliasing == crate::types::AntiAliasing::Taa {
                1.0
            } else {
                0.0
            },
            0.0,
        ]);
        // Blur: the roughest surface reflecting, taps (more with more steps), and the widest
        // blur (pixels, 48 at 1080 lines).
        let taps = (post.ssr_steps / 4).clamp(4, 16) as f32;
        let widest = post.ssr_blur.clamp(0.0, 1.0) * 48.0 * h as f32 / 1080.0;
        d.extend_from_slice(&[post.ssr_max_roughness.clamp(0.01, 1.0), taps, widest, 0.0]);
        queue.write_buffer(&t.params, 0, util::f32s(&d));
        let res = util::tex;
        let g = util::bind_at(
            device,
            &self.pipeline.get_bind_group_layout(0),
            &[
                (0, t.params.as_entire_binding()),
                (1, res(depth)),
                (2, res(normals)),
                (3, res(color)),
                (4, res(weight)),
                (5, res(env)),
                (6, res(&t.out_view)),
                (7, res(noise)),
            ],
        );
        util::dispatch(
            encoder,
            &self.pipeline,
            &[&g],
            [util::groups(w, 8), util::groups(h, 8), 1],
        );
        let _ = color;
        encoder.copy_texture_to_texture(
            t.out.as_image_copy(),
            wgpu::TexelCopyTextureInfo {
                texture: color.texture(),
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
