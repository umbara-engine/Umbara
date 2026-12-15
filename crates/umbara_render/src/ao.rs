//! Ambient occlusion from the prepass's depth and normals: CORTAO (prepass, main pass,
//! filter, and optionally a denoise: a separable blur that keeps edges, weighted by depth and
//! normals) or GTAO (main pass, denoise). The result multiplies ambient light in the forward
//! pass. At half resolution it's worked out on a quarter of the pixels and brought back up
//! to full by depth.

use crate::types::{AmbientOcclusion, Post, Quality, View};
use crate::util;

const LUT: &[u8] = include_bytes!("shaders/cortao/24x24x16x16_R16_UINT.bin");

pub(crate) struct AoPipelines {
    prepass: wgpu::ComputePipeline,
    mip: wgpu::ComputePipeline,
    main: wgpu::ComputePipeline,
    filter: wgpu::ComputePipeline,
    gtao: wgpu::ComputePipeline,
    denoise: wgpu::ComputePipeline,
    /// CORTAO's denoise, across then down.
    blur_x: wgpu::ComputePipeline,
    blur_y: wgpu::ComputePipeline,
    /// Half resolution brought up to full.
    upsample: wgpu::ComputePipeline,
    lut: wgpu::TextureView,
}

pub(crate) struct AoTextures {
    /// The view's size, and the size it's worked out at (half of it, or the same).
    full: [u32; 2],
    size: [u32; 2],
    packed: wgpu::Texture,
    mips: u32,
    raw: wgpu::TextureView,
    out: wgpu::TextureView,
    params: Vec<wgpu::Buffer>,
    frame: u32,
    /// At half resolution: the result brought up to full.
    up: Option<wgpu::TextureView>,
}

impl AoTextures {
    pub fn new(device: &wgpu::Device, full: [u32; 2], half: bool) -> AoTextures {
        let size = if half {
            [full[0].div_ceil(2).max(1), full[1].div_ceil(2).max(1)]
        } else {
            full
        };
        let mips =
            ((size[0].min(size[1]).max(1) as f32).log2().floor() as i32 - 5).clamp(1, 8) as u32;
        let usage = wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING;
        let packed = util::texture(
            device,
            "ao packed",
            size,
            1,
            mips,
            wgpu::TextureFormat::R32Uint,
            usage,
        );
        AoTextures {
            full,
            size,
            packed,
            mips,
            raw: util::view(&util::storage(device, "ao raw", size, util::HDR_FORMAT)),
            out: util::view(&util::storage(device, "ao", size, util::HDR_FORMAT)),
            params: (0..9)
                .map(|_| util::uniform(device, "ao params", 256))
                .collect(),
            frame: 0,
            up: half.then(|| util::view(&util::storage(device, "ao full", full, util::HDR_FORMAT))),
        }
    }

    /// Made for a view of `full` size, at half of it or not.
    pub fn fits(&self, full: [u32; 2], half: bool) -> bool {
        self.full == full && self.up.is_some() == half
    }

    pub fn output(&self) -> &wgpu::TextureView {
        self.up.as_ref().unwrap_or(&self.out)
    }

    fn mip_view(&self, mip: u32) -> wgpu::TextureView {
        self.packed.create_view(&wgpu::TextureViewDescriptor {
            base_mip_level: mip,
            mip_level_count: Some(1),
            ..Default::default()
        })
    }
}

impl AoPipelines {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> AoPipelines {
        let module = util::module(
            device,
            "ambient occlusion",
            &[include_str!("shaders/ao.wgsl"), crate::noise::WGSL],
        );
        let lut = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("cortao lut"),
            size: wgpu::Extent3d {
                width: 24,
                height: 24,
                depth_or_array_layers: 16,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: wgpu::TextureFormat::R16Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            lut.as_image_copy(),
            LUT,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(24 * 2),
                rows_per_image: Some(24),
            },
            wgpu::Extent3d {
                width: 24,
                height: 24,
                depth_or_array_layers: 16,
            },
        );
        AoPipelines {
            prepass: util::compute(device, &module, "cs_cortao_prepass"),
            mip: util::compute(device, &module, "cs_cortao_mip"),
            main: util::compute(device, &module, "cs_cortao_main"),
            filter: util::compute(device, &module, "cs_cortao_filter"),
            gtao: util::compute(device, &module, "cs_gtao"),
            denoise: util::compute(device, &module, "cs_gtao_denoise"),
            blur_x: util::compute(device, &module, "cs_cortao_blur_x"),
            blur_y: util::compute(device, &module, "cs_cortao_blur_y"),
            upsample: util::compute(device, &module, "cs_upsample"),
            lut: util::view(&lut),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn run(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        t: &mut AoTextures,
        q: &Quality,
        post: &Post,
        view: &View,
        depth: &wgpu::TextureView,
        normals: &wgpu::TextureView,
        noise: &wgpu::TextureView,
        temporal: bool,
    ) {
        t.frame = t.frame.wrapping_add(1);
        let [w, h] = t.size;
        let scale = if t.up.is_some() { 2.0 } else { 1.0 };
        let proj = view.proj;
        let inv = proj.inverse();
        let p = proj.to_cols_array_2d();
        let ip = inv.to_cols_array_2d();
        let (near, far) = (view.near.max(0.01), view.far);
        let ortho = view.orthographic;
        let (depth_scale, depth_offset) = if ortho {
            (far - near, near)
        } else {
            ((near - far) / (near * far), 1.0 / near)
        };
        let seed = if temporal {
            t.frame.wrapping_mul(2_654_435_761)
        } else {
            12345
        };
        let level = q.ambient_occlusion_quality.min(2) as usize;
        let max_apparent = ip[1][1] * 0.2 * 2.0;
        let samples = match q.ambient_occlusion {
            AmbientOcclusion::Gtao => [1.0, 2.0, 3.0][level],
            _ => [6.0, 12.0, 24.0][level],
        };
        let steps = [4.0, 6.0, 8.0][level];
        let mut data: Vec<f32> = Vec::with_capacity(64);
        data.extend_from_slice(&proj.to_cols_array());
        data.extend_from_slice(&inv.to_cols_array());
        let base = |data: &mut Vec<f32>, mip_level: f32| {
            data.extend_from_slice(&[w as f32, h as f32, 1.0 / w as f32, mip_level]);
            data.extend_from_slice(&[
                post.ao_radius.max(0.01),
                post.ao_intensity.max(0.0),
                seed_param(seed),
                t.mips as f32,
            ]);
            data.extend_from_slice(&[
                2.0 * ip[0][0],
                -2.0 * ip[1][1],
                -ip[0][0] + ip[3][0],
                ip[1][1] + ip[3][1],
            ]);
            data.extend_from_slice(&[
                0.5 * p[0][0],
                -0.5 * p[1][1],
                -0.5 + 0.5 * p[2][0],
                -0.5 - 0.5 * p[2][1],
            ]);
            data.extend_from_slice(&[
                ip[0][0] / w as f32 * std::f32::consts::SQRT_2,
                max_apparent / (max_apparent * max_apparent + 1.0).sqrt(),
                (p[1][1] * h as f32 * 0.5).log2() - 4.0,
                0.25,
            ]);
            data.extend_from_slice(&[0.5, 0.0, depth_scale, depth_offset]);
            data.extend_from_slice(&[512.0, 128.0, samples, steps]);
            // The blue noise's frame: still without temporal blending (no frames to add up).
            let frame = if temporal {
                (t.frame % 4096) as f32
            } else {
                0.0
            };
            data.extend_from_slice(&[if ortho { 1.0 } else { 0.0 }, scale, frame, 0.0]);
        };
        // A uniform per pass, so each mip pass can carry its level.
        for (i, buf) in t.params.iter().enumerate() {
            let mut d = data.clone();
            base(&mut d, i as f32);
            // `size.w` is the mip level for the mip passes; `size.zw` stays 1/size otherwise.
            if i == 0 {
                d[35] = 1.0 / h as f32;
            }
            queue.write_buffer(buf, 0, util::f32s(&d));
        }
        let groups = [util::groups(w, 8), util::groups(h, 8), 1];
        let res = util::tex;
        match q.ambient_occlusion {
            AmbientOcclusion::Gtao => {
                let g = util::bind_at(
                    device,
                    &self.gtao.get_bind_group_layout(0),
                    &[
                        (0, t.params[0].as_entire_binding()),
                        (1, res(depth)),
                        (2, res(normals)),
                        (7, res(&t.raw)),
                        (11, res(noise)),
                    ],
                );
                util::dispatch(encoder, &self.gtao, &[&g], groups);
                let g = util::bind_at(
                    device,
                    &self.denoise.get_bind_group_layout(0),
                    &[
                        (0, t.params[0].as_entire_binding()),
                        (1, res(depth)),
                        (8, res(&t.raw)),
                        (10, res(&t.out)),
                    ],
                );
                util::dispatch(encoder, &self.denoise, &[&g], groups);
            }
            _ => {
                let mip0 = t.mip_view(0);
                let g = util::bind_at(
                    device,
                    &self.prepass.get_bind_group_layout(0),
                    &[
                        (0, t.params[0].as_entire_binding()),
                        (1, res(depth)),
                        (2, res(normals)),
                        (3, res(&mip0)),
                    ],
                );
                util::dispatch(encoder, &self.prepass, &[&g], groups);
                for mip in 1..t.mips {
                    let dst = t.mip_view(mip);
                    let below = t.mip_view(mip - 1);
                    let size = [(w >> mip).max(1), (h >> mip).max(1)];
                    let g = util::bind_at(
                        device,
                        &self.mip.get_bind_group_layout(0),
                        &[
                            (0, t.params[mip as usize].as_entire_binding()),
                            (3, res(&dst)),
                            (4, res(&below)),
                        ],
                    );
                    util::dispatch(
                        encoder,
                        &self.mip,
                        &[&g],
                        [util::groups(size[0], 8), util::groups(size[1], 8), 1],
                    );
                }
                let all = util::view(&t.packed);
                let g = util::bind_at(
                    device,
                    &self.main.get_bind_group_layout(0),
                    &[
                        (0, t.params[0].as_entire_binding()),
                        (2, res(normals)),
                        (5, res(&all)),
                        (6, res(&self.lut)),
                        (7, res(&t.raw)),
                        (11, res(noise)),
                    ],
                );
                util::dispatch(encoder, &self.main, &[&g], groups);
                let g = util::bind_at(
                    device,
                    &self.filter.get_bind_group_layout(0),
                    &[
                        (0, t.params[0].as_entire_binding()),
                        (5, res(&all)),
                        (8, res(&t.raw)),
                        (10, res(&t.out)),
                    ],
                );
                util::dispatch(
                    encoder,
                    &self.filter,
                    &[&g],
                    [
                        util::groups(w.div_ceil(2), 8),
                        util::groups(h.div_ceil(2), 8),
                        1,
                    ],
                );
                if post.ao_denoise {
                    // Across into `raw` (free once filtered), then down back into `out`.
                    for (pipeline, from, to) in [
                        (&self.blur_x, &t.out, &t.raw),
                        (&self.blur_y, &t.raw, &t.out),
                    ] {
                        let g = util::bind_at(
                            device,
                            &pipeline.get_bind_group_layout(0),
                            &[
                                (0, t.params[0].as_entire_binding()),
                                (1, res(depth)),
                                (2, res(normals)),
                                (8, res(from)),
                                (10, res(to)),
                            ],
                        );
                        util::dispatch(encoder, pipeline, &[&g], groups);
                    }
                }
            }
        }
        if let Some(up) = &t.up {
            let g = util::bind_at(
                device,
                &self.upsample.get_bind_group_layout(0),
                &[
                    (0, t.params[0].as_entire_binding()),
                    (1, res(depth)),
                    (8, res(&t.out)),
                    (10, res(up)),
                ],
            );
            let [fw, fh] = t.full;
            util::dispatch(
                encoder,
                &self.upsample,
                &[&g],
                [util::groups(fw, 8), util::groups(fh, 8), 1],
            );
        }
    }
}

/// The random seed as the shaders take it (a float): its low 24 bits, which a float holds
/// exactly (above 2^24 its lowest bits, which pick each mip's texel, would be lost).
fn seed_param(seed: u32) -> f32 {
    (seed & 0xFF_FFFF) as f32
}

#[cfg(test)]
mod seed_tests {
    use super::seed_param;

    /// Each frame's seed reaches the shaders with its low bits (each mip's texel) as they
    /// are, so the texels picked change from frame to frame.
    #[test]
    fn seeds_keep_their_low_bits() {
        let mut picks = std::collections::HashSet::new();
        for frame in 0..64u32 {
            let seed = frame.wrapping_mul(2_654_435_761);
            let back = seed_param(seed) as u32;
            assert_eq!(back & 0xFF_FFFF, seed & 0xFF_FFFF);
            picks.insert((back >> 2) & 0x3f);
        }
        assert!(picks.len() > 16, "{}", picks.len());
    }
}
