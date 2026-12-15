//! Screen-space contact shadows of up to four lights: a short march towards each over the
//! depth image from each pixel, each light's result in a channel. It multiplies that light in
//! the forward pass, on top of its shadow maps, for the small shadows they're too coarse to
//! catch.

use glam::{Mat4, Vec3};

use crate::util;

/// Steps along each pixel's ray.
const STEPS: f32 = 16.0;

pub(crate) struct ContactPipeline {
    pipeline: wgpu::ComputePipeline,
}

/// A view's contact shadows image (at its internal size) and parameters.
pub(crate) struct ContactTextures {
    size: [u32; 2],
    out: wgpu::TextureView,
    params: wgpu::Buffer,
}

impl ContactTextures {
    pub fn new(device: &wgpu::Device, size: [u32; 2]) -> ContactTextures {
        ContactTextures {
            size,
            out: util::view(&util::storage(
                device,
                "contact shadows",
                size,
                util::HDR_FORMAT,
            )),
            params: util::uniform(device, "contact params", 64 * 2 + 16 * 10),
        }
    }

    pub fn output(&self) -> &wgpu::TextureView {
        &self.out
    }
}

/// A light whose contact shadows are traced (one of a channel).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ContactLight {
    /// Directional: where it shines (world space); otherwise where it is.
    pub directional: bool,
    pub direction: Vec3,
    pub position: Vec3,
    pub range: f32,
    /// How far the rays go (meters; 0: none, the channel only for its traced shadows).
    pub length: f32,
    pub strength: f32,
    /// The sun whose shadows are traced ([`crate::rtshadow`]): they're in its channel too.
    pub traced: bool,
    /// Its disc's angular diameter (radians; 0: hard shadows), for its traced shadows.
    pub size: f32,
}

/// What a contact shadows pass needs from the view.
pub(crate) struct ContactInput<'a> {
    pub proj: Mat4,
    pub view: Mat4,
    /// Up to four, each in its channel.
    pub lights: &'a [ContactLight],
    pub frame: u64,
    pub jitter: bool,
    pub depth: &'a wgpu::TextureView,
    /// Blue noise, for where each pixel's steps start.
    pub noise: &'a wgpu::TextureView,
    /// The traced sun's visibility (red), multiplied into its light's channel (white when
    /// none is traced).
    pub sun: &'a wgpu::TextureView,
}

impl ContactPipeline {
    pub fn new(device: &wgpu::Device) -> ContactPipeline {
        let module = util::module(
            device,
            "contact",
            &[include_str!("shaders/contact.wgsl"), crate::noise::WGSL],
        );
        ContactPipeline {
            pipeline: util::compute(device, &module, "cs_contact"),
        }
    }

    pub fn run(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        t: &ContactTextures,
        input: &ContactInput<'_>,
    ) {
        let [w, h] = t.size;
        let mut params: Vec<f32> = Vec::with_capacity(72);
        params.extend(input.proj.to_cols_array());
        params.extend(input.proj.inverse().to_cols_array());
        let mut kinds = [0.0f32; 4];
        let mut ranges = [0.0f32; 4];
        let mut strengths = [0.0f32; 4];
        for k in 0..4 {
            let Some(l) = input.lights.get(k) else {
                params.extend([0.0; 4]);
                continue;
            };
            let length = l.length.max(0.01);
            let v = if l.directional {
                input
                    .view
                    .transform_vector3(-l.direction.normalize_or(Vec3::NEG_Y))
                    .normalize_or(Vec3::Y)
            } else {
                input.view.transform_point3(l.position)
            };
            params.extend([v.x, v.y, v.z, length]);
            kinds[k] = if l.length <= 0.0 {
                0.0
            } else if l.directional {
                1.0
            } else {
                2.0
            };
            ranges[k] = l.range.max(0.0);
            strengths[k] = l.strength.clamp(0.0, 1.0);
        }
        params.extend(kinds);
        params.extend(ranges);
        params.extend(strengths);
        params.extend([STEPS, 0.0, 0.0, (input.frame % 4096) as f32]);
        params.extend([w as f32, h as f32, 1.0 / w as f32, 1.0 / h as f32]);
        // The traced sun's channel, plus one (0: none).
        let traced = input
            .lights
            .iter()
            .take(4)
            .position(|l| l.traced)
            .map_or(0.0, |c| c as f32 + 1.0);
        params.extend([if input.jitter { 1.0 } else { 0.0 }, traced, 0.0, 0.0]);
        queue.write_buffer(&t.params, 0, util::f32s(&params));
        let group = util::bind(
            device,
            &self.pipeline.get_bind_group_layout(0),
            &[
                t.params.as_entire_binding(),
                util::tex(input.depth),
                util::tex(&t.out),
                util::tex(input.noise),
                util::tex(input.sun),
            ],
        );
        util::dispatch(
            encoder,
            &self.pipeline,
            &[&group],
            [util::groups(w, 8), util::groups(h, 8), 1],
        );
    }
}
