//! Screenshots: a scene drawn as the game shows it (its cameras and its interface) at any
//! size, read back as an image.

use umbara_assets::{AssetCache, AssetSource, ImageData};
use umbara_render::{COLOR_FORMAT, Renderer, Target, wgpu};
use umbara_scene::Scene;
use umbara_scene::settings::GraphicsSettings;

use crate::frame::{self, FrameInput, FrameState};
use crate::ui::{self, UiPainter, UiState};

/// The scene's cameras at `size` pixels and its interface over them, as RGBA. Drawn a few
/// times first, so temporal effects (anti-aliasing, exposure) settle. `None` when nothing
/// could be read back.
#[allow(clippy::too_many_arguments)]
pub fn capture(
    renderer: &mut Renderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &Scene,
    src: &dyn AssetSource,
    cache: &mut AssetCache,
    graphics: &GraphicsSettings,
    size: [u32; 2],
) -> Option<ImageData> {
    capture_at(
        renderer, device, queue, scene, src, cache, graphics, size, 0.0,
    )
}

/// [`capture`] at `time` seconds of the game: what shaders that move with time show then.
#[allow(clippy::too_many_arguments)]
pub fn capture_at(
    renderer: &mut Renderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &Scene,
    src: &dyn AssetSource,
    cache: &mut AssetCache,
    graphics: &GraphicsSettings,
    size: [u32; 2],
    time: f32,
) -> Option<ImageData> {
    let size = [size[0].max(1), size[1].max(1)];
    let mut target = Target::new(device, size);
    // The last of the frames drawn is at `time`.
    let mut state = FrameState::at((time - 8.0 / 60.0).max(0.0));
    for _ in 0..8 {
        let cams = frame::cameras(
            scene,
            src,
            cache,
            &mut state,
            graphics,
            FrameInput {
                size,
                dt: 1.0 / 60.0,
            },
            &|_| false,
        );
        frame::draw(renderer, &mut target, &mut state, &cams);
    }
    let items = ui::layout(scene, [size[0] as f32, size[1] as f32], &UiState::default());
    if !items.is_empty() {
        let mut painter = UiPainter::new(device, COLOR_FORMAT);
        painter.paint(
            device,
            queue,
            target.srgb_view(),
            size,
            &items,
            src,
            cache,
            Some(target.texture()),
        );
    }
    renderer.read_pixels(&target)
}

/// The interface of `scene` alone, laid out on a `size` screen over a plain `background`
/// (linear RGBA): to look at a layout without drawing the world.
#[allow(clippy::too_many_arguments)]
pub fn capture_ui(
    renderer: &mut Renderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &Scene,
    src: &dyn AssetSource,
    cache: &mut AssetCache,
    size: [u32; 2],
    background: [f32; 4],
) -> Option<ImageData> {
    let size = [size[0].max(1), size[1].max(1)];
    let target = Target::new(device, size);
    let mut painter = UiPainter::new(device, COLOR_FORMAT);
    let [r, g, b, a] = background.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8);
    painter.paint_with(device, queue, target.srgb_view(), size, |p, screen| {
        p.rect_filled(
            screen,
            0.0,
            egui::Color32::from_rgba_unmultiplied(r, g, b, a),
        );
    });
    let items = ui::layout(scene, [size[0] as f32, size[1] as f32], &UiState::default());
    painter.paint(
        device,
        queue,
        target.srgb_view(),
        size,
        &items,
        src,
        cache,
        Some(target.texture()),
    );
    renderer.read_pixels(&target)
}

/// A size `scale` times `size`, kept within what a GPU texture can hold (`max` a side).
pub fn scaled(size: [u32; 2], scale: f32, max: u32) -> [u32; 2] {
    let s = |v: u32| ((v as f32 * scale).round() as u32).max(1);
    let (w, h) = (s(size[0]), s(size[1]));
    let fit = (max as f32 / w.max(h) as f32).min(1.0);
    [
        ((w as f32 * fit) as u32).max(1),
        ((h as f32 * fit) as u32).max(1),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaled_sizes_stay_within_the_gpus_limit() {
        assert_eq!(scaled([1920, 1080], 2.0, 8192), [3840, 2160]);
        assert_eq!(scaled([1920, 1080], 0.5, 8192), [960, 540]);
        assert_eq!(scaled([1920, 1080], 8.0, 8192), [8192, 4608]);
    }
}
