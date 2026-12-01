//! Weighted blended order-independent transparency (McGuire and Bavoil, 2013): transparent
//! surfaces are drawn in any order into two images, their weighted colours added up and the
//! light they let through multiplied, then laid over the scene in one pass. Additive surfaces
//! are order-independent already: they're drawn as before, after it.

use crate::util;

/// What the transparent surfaces add up to (RGBA, half floats) and what of the scene shows
/// through them (one channel).
pub(crate) const ACCUM_FORMAT: wgpu::TextureFormat = util::HDR_FORMAT;
pub(crate) const REVEAL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;

pub(crate) struct OitTextures {
    size: [u32; 2],
    pub accum: wgpu::TextureView,
    pub reveal: wgpu::TextureView,
}

impl OitTextures {
    pub fn new(device: &wgpu::Device, size: [u32; 2]) -> OitTextures {
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let accum = util::texture(device, "oit accum", size, 1, 1, ACCUM_FORMAT, usage);
        let reveal = util::texture(device, "oit reveal", size, 1, 1, REVEAL_FORMAT, usage);
        OitTextures {
            size,
            accum: util::view(&accum),
            reveal: util::view(&reveal),
        }
    }

    pub fn fits(&self, size: [u32; 2]) -> bool {
        self.size == size
    }
}

/// The accumulation pass's blends: added up, and multiplied by what each lets through.
pub(crate) fn targets() -> Vec<Option<wgpu::ColorTargetState>> {
    let add = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    };
    let through = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Zero,
        dst_factor: wgpu::BlendFactor::OneMinusSrc,
        operation: wgpu::BlendOperation::Add,
    };
    vec![
        Some(wgpu::ColorTargetState {
            format: ACCUM_FORMAT,
            blend: Some(wgpu::BlendState {
                color: add,
                alpha: add,
            }),
            write_mask: wgpu::ColorWrites::ALL,
        }),
        Some(wgpu::ColorTargetState {
            format: REVEAL_FORMAT,
            blend: Some(wgpu::BlendState {
                color: through,
                alpha: through,
            }),
            write_mask: wgpu::ColorWrites::ALL,
        }),
    ]
}

pub(crate) struct OitComposite {
    pipeline: wgpu::RenderPipeline,
}

impl OitComposite {
    pub fn new(device: &wgpu::Device) -> OitComposite {
        let module = util::module(
            device,
            "oit composite",
            &[
                util::FULLSCREEN_VS,
                include_str!("shaders/oit_composite.wgsl"),
            ],
        );
        let over = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::SrcAlpha,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        };
        OitComposite {
            pipeline: util::fullscreen(
                device,
                &module,
                "fs_composite",
                util::HDR_FORMAT,
                Some(over),
            ),
        }
    }

    /// Lays `t`'s transparent surfaces over `color`.
    pub fn run(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        t: &OitTextures,
        color: &wgpu::TextureView,
    ) {
        let g = util::bind(
            device,
            &self.pipeline.get_bind_group_layout(0),
            &[util::tex(&t.accum), util::tex(&t.reveal)],
        );
        util::draw_fullscreen(
            encoder,
            &self.pipeline,
            &[&g],
            color,
            wgpu::LoadOp::Load,
            None,
        );
    }
}
