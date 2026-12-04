//! God rays: the sun's light streaming across the screen around what's in front of it (a
//! screen-space effect, see `shaders/godrays.wgsl`), after the scene and its fog, before the
//! temporal resolve. Cheaper than volumetric fog's shafts, and with no fog needed.

use glam::{Vec2, Vec4};

use crate::types::{LightKind, Post, View};
use crate::util;

pub(crate) struct GodRaysPipelines {
    rays: wgpu::ComputePipeline,
    composite: wgpu::RenderPipeline,
}

/// A view's shafts (an image half its internal size) and parameters.
pub(crate) struct GodRaysTextures {
    size: [u32; 2],
    full: [u32; 2],
    view: wgpu::TextureView,
    params: wgpu::Buffer,
    tint: wgpu::Buffer,
    frame: u32,
}

impl GodRaysTextures {
    pub fn new(device: &wgpu::Device, internal: [u32; 2]) -> GodRaysTextures {
        let size = half(internal);
        let image = util::texture(
            device,
            "god rays",
            size,
            1,
            1,
            util::HDR_FORMAT,
            wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        GodRaysTextures {
            size,
            full: internal,
            view: util::view(&image),
            params: util::uniform(device, "god rays params", 48),
            tint: util::uniform(device, "god rays tint", 16),
            frame: 0,
        }
    }

    /// Made for a view of `internal` size.
    pub fn fits(&self, internal: [u32; 2]) -> bool {
        self.full == internal
    }
}

fn half(size: [u32; 2]) -> [u32; 2] {
    [size[0].div_ceil(2).max(1), size[1].div_ceil(2).max(1)]
}

/// Whether `post` asks for god rays.
pub(crate) fn wanted(post: &Post) -> bool {
    post.godrays_intensity > 0.0 && post.godrays_length > 0.0
}

/// Where the sun (the first directional light) is on screen, from the top left (0 to 1), and
/// how much its shafts show: all of it on screen, fading out as it goes past the edges.
/// `None` without a sun, or with it behind the camera.
pub(crate) fn sun_on_screen(view: &View) -> Option<(Vec2, f32)> {
    let sun = view
        .lights
        .iter()
        .find(|l| l.kind == LightKind::Directional)?;
    let towards = -sun.direction.normalize_or_zero();
    if towards == glam::Vec3::ZERO {
        return None;
    }
    let clip = view.proj * view.view * Vec4::from((view.eye + towards * view.far.max(1.0), 1.0));
    if clip.w <= 1e-6 {
        return None;
    }
    let ndc = clip.truncate().truncate() / clip.w;
    let out = ndc.x.abs().max(ndc.y.abs());
    let fade = 1.0 - smoothstep(1.0, 1.8, out);
    // Looking away from it, it's the far side's shafts: none.
    let facing = smoothstep(0.0, 0.25, view.forward.dot(towards));
    let fade = fade * facing;
    (fade > 0.0).then(|| (Vec2::new(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5), fade))
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl GodRaysPipelines {
    pub fn new(device: &wgpu::Device) -> GodRaysPipelines {
        let rays = util::module(device, "god rays", &[include_str!("shaders/godrays.wgsl")]);
        let composite = util::module(
            device,
            "god rays composite",
            &[
                util::FULLSCREEN_VS,
                include_str!("shaders/godrays_composite.wgsl"),
            ],
        );
        // Added to what's there; the image's own alpha kept.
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
        GodRaysPipelines {
            rays: util::compute(device, &rays, "cs_rays"),
            composite: util::fullscreen(
                device,
                &composite,
                "fs_composite",
                util::HDR_FORMAT,
                Some(add),
            ),
        }
    }

    /// Gathers the sun's shafts into `t`'s image, then adds them to `color` (the scene, HDR).
    /// Nothing when the sun isn't anywhere near the screen.
    #[allow(clippy::too_many_arguments)]
    pub fn run(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        t: &mut GodRaysTextures,
        view: &View,
        depth: &wgpu::TextureView,
        color: &wgpu::TextureView,
        sampler: &wgpu::Sampler,
    ) {
        let Some((sun, fade)) = sun_on_screen(view) else {
            return;
        };
        t.frame = t.frame.wrapping_add(1);
        let post = &view.post;
        let [w, h] = t.size;
        let params = [
            sun.x,
            sun.y,
            fade,
            post.godrays_samples.clamp(8, 256) as f32,
            post.godrays_threshold.max(0.0),
            post.godrays_length.clamp(0.0, 1.0),
            post.godrays_decay.clamp(0.0, 1.0),
            (t.frame % 64) as f32 * 7.0,
            w as f32,
            h as f32,
            t.full[0] as f32,
            t.full[1] as f32,
        ];
        queue.write_buffer(&t.params, 0, util::f32s(&params));
        let tint = post.godrays_tint * post.godrays_intensity.max(0.0);
        queue.write_buffer(&t.tint, 0, util::f32s(&[tint.x, tint.y, tint.z, 0.0]));
        let g = util::bind_at(
            device,
            &self.rays.get_bind_group_layout(0),
            &[
                (0, t.params.as_entire_binding()),
                (1, util::tex(color)),
                (2, util::tex(depth)),
                (3, util::tex(&t.view)),
            ],
        );
        util::dispatch(
            encoder,
            &self.rays,
            &[&g],
            [util::groups(w, 8), util::groups(h, 8), 1],
        );
        let g = util::bind(
            device,
            &self.composite.get_bind_group_layout(0),
            &[
                t.tint.as_entire_binding(),
                util::tex(&t.view),
                wgpu::BindingResource::Sampler(sampler),
            ],
        );
        util::draw_fullscreen(
            encoder,
            &self.composite,
            &[&g],
            color,
            wgpu::LoadOp::Load,
            None,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Light;
    use glam::{Mat4, Vec3};

    fn view_towards(sun_dir: Vec3) -> View {
        let proj = glam::camera::rh::proj::directx::perspective(1.0, 1.0, 0.1, 100.0);
        let mut v = View::new(Mat4::IDENTITY, proj, false, 0.1, 100.0);
        v.lights.push(Light {
            kind: LightKind::Directional,
            position: Vec3::ZERO,
            direction: sun_dir,
            color: Vec3::ONE,
            range: 0.0,
            inner_cos: 1.0,
            outer_cos: 1.0,
            right: Vec3::X,
            size: glam::Vec2::ZERO,
            shadow: None,
            layers: u8::MAX,
            cookie: None,
        });
        v
    }

    /// The sun ahead is in the middle of the screen, fully; behind the camera, nowhere; far
    /// off to the side, faded out.
    #[test]
    fn the_sun_is_found_on_screen() {
        let Some((at, fade)) = sun_on_screen(&view_towards(Vec3::Z)) else {
            unreachable!("ahead");
        };
        assert!((at - Vec2::splat(0.5)).length() < 1e-3, "{at}");
        assert!((fade - 1.0).abs() < 1e-4);
        assert!(
            sun_on_screen(&view_towards(Vec3::NEG_Z)).is_none(),
            "behind"
        );
        // Up and to the right on screen: higher (less y), further right.
        let Some((at, _)) = sun_on_screen(&view_towards(Vec3::new(-0.3, -0.3, 1.0))) else {
            unreachable!("ahead");
        };
        assert!(at.x > 0.6 && at.y < 0.4, "{at}");
        let side = sun_on_screen(&view_towards(Vec3::new(-1.0, 0.0, 0.25)));
        assert!(side.is_none_or(|(_, f)| f < 0.5), "{side:?}");
    }
}
