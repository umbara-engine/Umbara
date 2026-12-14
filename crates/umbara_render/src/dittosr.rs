//! DittoSR 0.7.1 ([`crate::DITTOSR_VERSION`]), the temporal upscaler: rebuilds the output resolution from jittered frames
//! rendered at a lower one (see `shaders/dittosr.wgsl` for the passes).

use crate::types::View;
use crate::util;

const SHADER: &str = include_str!("shaders/dittosr.wgsl");

/// The settings DittoSR was tuned with, derived for a ratio (output / internal width) and a
/// sharpness (0 soft, 0.6 as reconstructed, 1 sharpened). Returns the constants in the
/// shader's order, up to (not including) the jitter and the frame's own values.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Tuning {
    pub width: f32,
    pub share_far: f32,
    pub frame_weight: f32,
    pub history_sharpen: f32,
    pub anti_shimmer: f32,
    pub sharpen_mode: f32,
    pub fused_sharpen: f32,
}

impl Tuning {
    pub fn new(ratio: f32, sharpness: f32) -> Tuning {
        let lo = ((ratio - 1.5) / 0.5).clamp(0.0, 1.0);
        let hr = (ratio - 2.0).clamp(0.0, 1.0);
        let r15 = ((ratio - 1.0) / 0.5).clamp(0.0, 1.0);
        // CAS at the default sharpness changes little: skipped, the upscale writes the output.
        let sharpen_mode = if (sharpness - 0.6).abs() < 0.005 {
            2.0
        } else {
            0.0
        };
        Tuning {
            width: 0.8 * (0.875 + 0.125 * lo),
            share_far: 0.2 * (1.0 - 0.5 * hr),
            frame_weight: 2.0 * (0.5 + 0.5 * r15),
            history_sharpen: 0.03 + 0.02 * hr,
            anti_shimmer: (0.6 - 0.15 * hr).min(0.9),
            sharpen_mode,
            fused_sharpen: if sharpen_mode == 0.0 && ratio <= 2.55 {
                1.0
            } else {
                0.0
            },
        }
    }
}

pub(crate) struct DittoPipelines {
    convert: wgpu::ComputePipeline,
    motion: wgpu::ComputePipeline,
    upscale: wgpu::ComputePipeline,
    sharpen: wgpu::ComputePipeline,
    sampler: wgpu::Sampler,
}

/// A view's DittoSR state: this frame's and the last frame's of each texture.
pub(crate) struct DittoTextures {
    internal: [u32; 2],
    output: [u32; 2],
    mda: [wgpu::TextureView; 2],
    motion: [wgpu::TextureView; 2],
    history: [wgpu::TextureView; 2],
    stab: [wgpu::TextureView; 2],
    out: wgpu::TextureView,
    state: wgpu::Buffer,
    params: wgpu::Buffer,
    frame: u64,
}

impl DittoTextures {
    pub fn new(device: &wgpu::Device, internal: [u32; 2], output: [u32; 2]) -> DittoTextures {
        let st = |label, size, format| util::view(&util::storage(device, label, size, format));
        let hdr = util::HDR_FORMAT;
        let state = util::storage_buffer(device, "dittosr state", 16);
        DittoTextures {
            internal,
            output,
            mda: [
                st("dittosr motion a", internal, hdr),
                st("dittosr motion b", internal, hdr),
            ],
            motion: [
                st(
                    "dittosr checks a",
                    internal,
                    wgpu::TextureFormat::Rgba8Unorm,
                ),
                st(
                    "dittosr checks b",
                    internal,
                    wgpu::TextureFormat::Rgba8Unorm,
                ),
            ],
            history: [
                st("dittosr history a", output, hdr),
                st("dittosr history b", output, hdr),
            ],
            stab: [
                st("dittosr stability a", output, hdr),
                st("dittosr stability b", output, hdr),
            ],
            out: st("dittosr output", output, hdr),
            state,
            params: util::uniform(device, "dittosr", 144),
            frame: 0,
        }
    }

    /// The upscaled scene (linear HDR, output size).
    /// Starts again from the next frame alone (a camera cut: what came before is elsewhere).
    pub fn restart(&mut self) {
        self.frame = 0;
    }

    pub fn output(&self) -> &wgpu::TextureView {
        &self.out
    }
}

impl DittoPipelines {
    pub fn new(device: &wgpu::Device, _queue: &wgpu::Queue) -> DittoPipelines {
        let module = util::module(device, "dittosr", &[SHADER]);
        DittoPipelines {
            convert: util::compute(device, &module, "cs_convert"),
            motion: util::compute(device, &module, "cs_motion"),
            upscale: util::compute(device, &module, "cs_upscale"),
            sharpen: util::compute(device, &module, "cs_sharpen"),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("dittosr linear"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
        }
    }

    /// Upscales `color` (jittered by `jitter` internal pixels) into `t.output()`.
    #[allow(clippy::too_many_arguments)]
    pub fn run(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        t: &mut DittoTextures,
        color: &wgpu::TextureView,
        depth: &wgpu::TextureView,
        velocity: &wgpu::TextureView,
        jitter: [f32; 2],
        sharpness: f32,
        _view: &View,
    ) {
        let [rw, rh] = t.internal;
        let [ow, oh] = t.output;
        let ratio = ow as f32 / rw as f32;
        let k = Tuning::new(ratio, sharpness);
        let reset = t.frame == 0;
        let cur = (t.frame % 2) as usize;
        let prev = 1 - cur;
        #[rustfmt::skip]
        let consts: [f32; 36] = [
            rw as f32, rh as f32, ow as f32, oh as f32,
            1.0 / rw as f32, 1.0 / rh as f32, 1.0 / ow as f32, 1.0 / oh as f32,
            jitter[0], jitter[1], ratio, k.width,
            0.1, 0.05, if reset { 1.0 } else { 0.0 }, 3.0, // alpha rest, confidence, reset, gamma rest
            1.0, 0.34, 1.5, 0.15, // react, stability step, motion gamma, motion share
            0.0, k.anti_shimmer, sharpness.clamp(0.0, 1.0), 1.0, // motion min/max, anti-shimmer, sharpness, change scale
            k.share_far, 3.0, 1.5, k.frame_weight, // shares far and near, near while moving, frame weight
            0.5, k.history_sharpen, k.fused_sharpen, k.sharpen_mode, // auto reactive
            0.25, 2.0, 0.15, cur as f32, // slow ramp (0.25 to 2 pixels a frame), slow share, exposure slot
        ];
        queue.write_buffer(&t.params, 0, util::f32s(&consts));
        if reset {
            queue.write_buffer(&t.state, 0, util::f32s(&[1.0, 1.0, 0.0, 0.0]));
        }
        let res = util::tex;
        let sampler = wgpu::BindingResource::Sampler(&self.sampler);
        let params = || t.params.as_entire_binding();
        let state = || t.state.as_entire_binding();

        let g = util::bind_at(
            device,
            &self.convert.get_bind_group_layout(0),
            &[
                (0, params()),
                (1, sampler.clone()),
                (2, res(depth)),
                (3, res(velocity)),
                (4, res(color)),
                (5, res(&t.history[prev])),
                (6, state()),
                (8, res(&t.mda[cur])),
            ],
        );
        util::dispatch(
            encoder,
            &self.convert,
            &[&g],
            [util::groups(rw, 8).max(2), util::groups(rh, 8) + 1, 1],
        );

        let g = util::bind_at(
            device,
            &self.motion.get_bind_group_layout(0),
            &[
                (0, params()),
                (1, sampler.clone()),
                (4, res(color)),
                (7, state()),
                (9, res(&t.mda[cur])),
                (10, res(&t.mda[prev])),
                (11, res(&t.motion[prev])),
                (12, res(&t.motion[cur])),
            ],
        );
        util::dispatch(
            encoder,
            &self.motion,
            &[&g],
            [util::groups(rw, 8), util::groups(rh, 8), 1],
        );

        let g = util::bind_at(
            device,
            &self.upscale.get_bind_group_layout(0),
            &[
                (0, params()),
                (1, sampler.clone()),
                (4, res(color)),
                (5, res(&t.history[prev])),
                (7, state()),
                (9, res(&t.mda[cur])),
                (13, res(&t.motion[cur])),
                (14, res(&t.stab[prev])),
                (15, res(&t.history[cur])),
                (16, res(&t.stab[cur])),
                (17, res(&t.out)),
            ],
        );
        util::dispatch(
            encoder,
            &self.upscale,
            &[&g],
            [util::groups(ow, 16), util::groups(oh, 8), 1],
        );

        if k.fused_sharpen <= 0.0 && k.sharpen_mode < 1.5 {
            let g = util::bind_at(
                device,
                &self.sharpen.get_bind_group_layout(0),
                &[
                    (0, params()),
                    (1, sampler),
                    (4, res(color)),
                    (7, state()),
                    (9, res(&t.mda[cur])),
                    (17, res(&t.out)),
                    (18, res(&t.history[cur])),
                    (19, res(&t.stab[cur])),
                ],
            );
            util::dispatch(
                encoder,
                &self.sharpen,
                &[&g],
                [util::groups(ow, 8), util::groups(oh, 8), 1],
            );
        }
        t.frame += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tuning_follows_the_ratio() {
        let at_1 = Tuning::new(1.0, 0.6);
        let at_2 = Tuning::new(2.0, 0.6);
        let at_3 = Tuning::new(3.0, 1.0);
        assert!(at_1.width < at_2.width, "a narrower Gaussian at low ratios");
        assert_eq!(at_1.frame_weight, 1.0, "half the frame weight at 1x");
        assert_eq!(at_2.frame_weight, 2.0);
        assert_eq!(
            at_1.sharpen_mode, 2.0,
            "the default sharpness needs no pass"
        );
        assert_eq!(
            at_3.fused_sharpen, 0.0,
            "above 2.55x the sharpening runs as its own pass"
        );
        assert_eq!(Tuning::new(2.0, 1.0).fused_sharpen, 1.0);
        assert!(at_3.share_far < at_2.share_far);
    }
}
