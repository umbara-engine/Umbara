//! Screen-space subsurface scattering. Surfaces light goes under (a material's Subsurface)
//! draw their diffuse light apart in the opaque pass, with how far it spreads and the colour
//! it takes there; two full-screen passes spread it as it would under them (a Gaussian a
//! channel, wider in the colour's channels, kept to its own surface by depth) and add it to
//! the scene. Only views with such surfaces in sight pay for it; without (the setting off, or
//! MSAA), they're lit with their light wrapped round instead (see `subsurface_direct`).

use glam::Mat4;

use crate::util;

/// The light to spread (RGB) and how far (A); the colour it takes (RGB).
pub(crate) const LIGHT_FORMAT: wgpu::TextureFormat = util::HDR_FORMAT;
pub(crate) const PROFILE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// A full spread's width (a Gaussian's, meters) in the channel its colour fills.
pub(crate) const RADIUS: f32 = 0.012;

pub(crate) struct SubsurfaceTextures {
    size: [u32; 2],
    pub light: wgpu::TextureView,
    pub profile: wgpu::TextureView,
    across: wgpu::TextureView,
    params: [wgpu::Buffer; 2],
}

impl SubsurfaceTextures {
    pub fn new(device: &wgpu::Device, size: [u32; 2]) -> SubsurfaceTextures {
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let t =
            |label, format| util::view(&util::texture(device, label, size, 1, 1, format, usage));
        SubsurfaceTextures {
            size,
            light: t("subsurface light", LIGHT_FORMAT),
            profile: t("subsurface profile", PROFILE_FORMAT),
            across: t("subsurface across", LIGHT_FORMAT),
            params: [
                util::uniform(device, "subsurface across", PARAMS_SIZE),
                util::uniform(device, "subsurface down", PARAMS_SIZE),
            ],
        }
    }

    pub fn fits(&self, size: [u32; 2]) -> bool {
        self.size == size
    }
}

const PARAMS_SIZE: u64 = 28 * 4;

pub(crate) struct Subsurface {
    across: wgpu::RenderPipeline,
    down: wgpu::RenderPipeline,
}

impl Subsurface {
    pub fn new(device: &wgpu::Device) -> Subsurface {
        let module = util::module(
            device,
            "subsurface",
            &[util::FULLSCREEN_VS, include_str!("shaders/subsurface.wgsl")],
        );
        let add = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        };
        Subsurface {
            across: util::fullscreen(device, &module, "fs_across", LIGHT_FORMAT, None),
            down: util::fullscreen(device, &module, "fs_down", util::HDR_FORMAT, Some(add)),
        }
    }

    /// Spreads `t`'s light and adds it to `color`. `proj`: the camera's projection (its
    /// jitter in or not: a pixel's worth either way).
    #[allow(clippy::too_many_arguments)]
    pub fn run(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        t: &SubsurfaceTextures,
        depth: &wgpu::TextureView,
        color: &wgpu::TextureView,
        proj: Mat4,
        orthographic: bool,
    ) {
        let [w, h] = t.size.map(|v| v.max(1) as f32);
        let per_meter = proj.y_axis.y * h * 0.5;
        for (i, dir) in [[1.0, 0.0], [0.0, 1.0]].into_iter().enumerate() {
            let mut data = proj.inverse().to_cols_array().to_vec();
            data.extend_from_slice(&[w, h, 1.0 / w, 1.0 / h]);
            data.extend_from_slice(&[dir[0], dir[1], per_meter, f32::from(u8::from(orthographic))]);
            data.extend_from_slice(&[RADIUS, 40.0, 0.0, 0.0]);
            queue.write_buffer(&t.params[i], 0, util::f32s(&data));
        }
        let group = |pipeline: &wgpu::RenderPipeline, i: usize, light: &wgpu::TextureView| {
            util::bind(
                device,
                &pipeline.get_bind_group_layout(0),
                &[
                    t.params[i].as_entire_binding(),
                    util::tex(depth),
                    util::tex(light),
                    util::tex(&t.profile),
                ],
            )
        };
        let g = group(&self.across, 0, &t.light);
        util::draw_fullscreen(
            encoder,
            &self.across,
            &[&g],
            &t.across,
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            None,
        );
        let g = group(&self.down, 1, &t.across);
        util::draw_fullscreen(encoder, &self.down, &[&g], color, wgpu::LoadOp::Load, None);
    }
}
