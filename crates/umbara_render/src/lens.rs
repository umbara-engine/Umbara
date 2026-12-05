//! The lens pass: depth of field and motion blur, on the lit HDR image before bloom and the
//! composite (see `shaders/lens.wgsl`).

use crate::types::{Post, View};
use crate::util;

pub(crate) struct LensPipeline {
    pipeline: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
}

/// What a camera keeps for it: its output image and parameters.
#[derive(Default)]
pub(crate) struct LensTextures {
    out: Option<(wgpu::TextureView, [u32; 2])>,
    params: Option<wgpu::Buffer>,
}

/// Whether depth of field blurs anything.
fn dof_on(p: &Post) -> bool {
    if p.dof_physical {
        p.dof_radius > 0.0
    } else {
        p.dof_radius > 0.0 || p.dof_near_radius > 0.0
    }
}

impl LensPipeline {
    pub fn new(device: &wgpu::Device) -> LensPipeline {
        let module = util::module(
            device,
            "lens",
            &[util::FULLSCREEN_VS, include_str!("shaders/lens.wgsl")],
        );
        LensPipeline {
            pipeline: util::fullscreen(device, &module, "fs_lens", util::HDR_FORMAT, None),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("lens"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                ..Default::default()
            }),
        }
    }

    /// Whether the post-processing asks for it.
    pub fn wanted(post: &Post) -> bool {
        dof_on(post) || post.motion_blur > 0.0
    }

    /// `scene` (`size` pixels) through the lens: a new image.
    #[allow(clippy::too_many_arguments)]
    pub fn run(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        t: &mut LensTextures,
        scene: &wgpu::TextureView,
        size: [u32; 2],
        depth: &wgpu::TextureView,
        velocity: &wgpu::TextureView,
        view: &View,
    ) -> wgpu::TextureView {
        if t.out.as_ref().is_none_or(|o| o.1 != size) {
            t.out = Some((
                util::view(&util::target(device, "lens", size, util::HDR_FORMAT)),
                size,
            ));
        }
        let params = t
            .params
            .get_or_insert_with(|| util::uniform(device, "lens params", 64));
        let p = &view.post;
        // Blurs given at 1080 lines: as wide on any screen.
        let px = size[1] as f32 / 1080.0;
        let mode = match (dof_on(p), p.dof_physical) {
            (false, _) => 0.0,
            (true, false) => 1.0,
            (true, true) => 2.0,
        };
        let focus = p.dof_focus_distance.max(0.01);
        let transition = |t: f32| if t > 0.0 { t } else { focus.max(1.0) };
        // A lens: its focal length and aperture's width (meters), and pixels to a meter of
        // its sensor (24 mm tall).
        let focal = (focal_length(view) / 1000.0).max(1e-3);
        let opening = focal / p.dof_aperture.max(0.1);
        let data = [
            view.near,
            view.far,
            if view.orthographic { 1.0 } else { 0.0 },
            p.motion_blur.clamp(0.0, 1.0),
            focus,
            p.dof_focus_range.max(0.0),
            p.dof_samples.clamp(4, 128) as f32,
            mode,
            transition(p.dof_near_transition),
            transition(p.dof_far_transition),
            p.dof_near_radius.max(0.0) * px,
            p.dof_radius.max(0.0) * px,
            opening,
            focal,
            size[1] as f32 / 0.024,
            p.dof_radius.max(0.0) * px,
        ];
        queue.write_buffer(params, 0, util::f32s(&data));
        let Some((out, _)) = &t.out else {
            return scene.clone();
        };
        let g = util::bind_at(
            device,
            &self.pipeline.get_bind_group_layout(0),
            &[
                (0, wgpu::BindingResource::TextureView(scene)),
                (1, wgpu::BindingResource::TextureView(depth)),
                (2, wgpu::BindingResource::TextureView(velocity)),
                (3, wgpu::BindingResource::Sampler(&self.sampler)),
                (4, params.as_entire_binding()),
            ],
        );
        util::draw_fullscreen(
            encoder,
            &self.pipeline,
            &[&g],
            out,
            wgpu::LoadOp::Clear(wgpu::Color::BLACK),
            None,
        );
        out.clone()
    }
}

/// The view's lens's focal length (millimeters): the post-processing's, or with none (0) the
/// one its field of view gives on a 24 mm tall sensor.
pub(crate) fn focal_length(view: &View) -> f32 {
    if view.post.dof_focal_length > 0.0 {
        view.post.dof_focal_length
    } else {
        12.0 * view.proj.y_axis.y.abs()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Mat4;

    /// With no focal length of its own, the lens is the one the view's field of view gives
    /// on a 24 mm tall sensor: 85 mm for a view 16 degrees tall; zoomed in, longer.
    #[test]
    fn a_lens_without_a_focal_length_takes_the_cameras() {
        let fov = 2.0 * (12.0f32 / 85.0).atan();
        let proj = glam::camera::rh::proj::directx::perspective(fov, 16.0 / 9.0, 0.1, 100.0);
        let mut view = View::new(Mat4::IDENTITY, proj, false, 0.1, 100.0);
        view.post.dof_focal_length = 0.0;
        assert!(
            (focal_length(&view) - 85.0).abs() < 0.01,
            "{}",
            focal_length(&view)
        );
        view.proj = glam::camera::rh::proj::directx::perspective(fov * 0.5, 16.0 / 9.0, 0.1, 100.0);
        assert!(focal_length(&view) > 160.0, "{}", focal_length(&view));
        view.post.dof_focal_length = 35.0;
        assert!((focal_length(&view) - 35.0).abs() < 1e-4);
    }
}
