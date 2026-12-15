//! Realtime global illumination per pixel, after DDGI (Majercik and others, 2019): a grid
//! of probes over the scene, traced every frame against its hierarchy (no ray-tracing
//! hardware: compute shaders, `shaders/ddgi.wgsl`), each keeping the light arriving at it
//! (spherical harmonics) and how far it sees each way (an octahedral map of distances). Every
//! pixel is lit by the eight probes round it, weighted so that light doesn't come through
//! walls (`shaders/ddgi_sample.wgsl`). Light bounces once more each frame, through the grid
//! itself. The grid covers the scene (its hierarchy's box) or a GI volume's box, its probes
//! `spacing` apart.

use glam::Vec3;

use crate::pathtrace::GpuBvh;
use crate::util;

/// Texels a side of each probe's map of distances.
/// What a shader samples realtime GI with: the probes (`ddgi_sample.wgsl`), and per-pixel
/// GI's cache (`gi_cache.wgsl`, read from the same buffer when per pixel).
pub(crate) const SAMPLE: &str = concat!(
    include_str!("shaders/gi_cache.wgsl"),
    include_str!("shaders/ddgi_sample.wgsl")
);

pub const DEPTH: u32 = 8;
/// Probes at most.
pub const MAX_PROBES: u32 = 32_768;

/// What a view's realtime global illumination is: probes `spacing` meters apart, their light
/// `intensity` strong, `keep` of each frame's light carried to the next (0 to 1: higher,
/// smoother and slower to follow changes). `update`: this view traces them once more.
/// `bounds`: the box the grid fills (a GI volume's: lowest and highest corners); none, the
/// scene's. `per_pixel`: no probes, but each pixel's own light, traced ([`crate::restir`]):
/// by every view of the scene but captures of it (which take the sky's light then).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RealtimeGi {
    pub spacing: f32,
    pub intensity: f32,
    pub keep: f32,
    pub update: bool,
    pub bounds: Option<(Vec3, Vec3)>,
    pub per_pixel: bool,
}

/// The probes of a grid over a box: the first probe's place, and how many along each axis
/// (at most [`MAX_PROBES`] in all: further apart if they'd be more).
pub fn grid(lo: Vec3, hi: Vec3, spacing: f32) -> (Vec3, f32, [u32; 3]) {
    let size = (hi - lo).max(Vec3::splat(1e-3));
    let mut s = spacing.max(0.1);
    loop {
        let n = (size / s).ceil().as_uvec3() + glam::UVec3::splat(2);
        let n = n.min(glam::UVec3::splat(128));
        if n.x * n.y * n.z <= MAX_PROBES || s > 1e6 {
            let span = (n - glam::UVec3::ONE).as_vec3() * s;
            let origin = (lo + hi) * 0.5 - span * 0.5;
            return (origin, s, [n.x, n.y, n.z]);
        }
        s *= 1.25;
    }
}

/// The grid to trace: `new` (over the scene's box now), or `old` where they're as many probes
/// as far apart and it's moved less than half that: something at the scene's edge moving
/// (where ray-tracing hardware has the scene up to date every frame), which made again
/// would start the probes over from dark each time.
fn settled(old: (Vec3, f32, [u32; 3]), new: (Vec3, f32, [u32; 3])) -> (Vec3, f32, [u32; 3]) {
    let near = (new.0 - old.0).abs().max_element() < new.1 * 0.5;
    if new.1 == old.1 && new.2 == old.2 && near {
        old
    } else {
        new
    }
}

pub(crate) struct Ddgi {
    update: wgpu::ComputePipeline,
    grid: wgpu::Buffer,
    params: wgpu::Buffer,
    /// Each probe's light, then each probe's distances: this frame's and last frame's,
    /// taking turns.
    data: [wgpu::Buffer; 2],
    /// Which of the two the last trace wrote (what's shown).
    current: usize,
    /// What the grid is now (its first probe, spacing, counts) and how many frames it's
    /// been traced.
    pub shape: (Vec3, f32, [u32; 3]),
    frames: u32,
    bvh_group: Option<(u64, wgpu::BindGroup)>,
}

impl Ddgi {
    pub fn new(device: &wgpu::Device) -> Ddgi {
        let module = crate::hwrt::module(
            device,
            "realtime global illumination",
            &[
                include_str!("shaders/structs.wgsl"),
                include_str!("shaders/rt.wgsl"),
                SAMPLE,
                include_str!("shaders/ddgi.wgsl"),
            ],
        );
        let empty = |label| util::storage_buffer(device, label, 16);
        Ddgi {
            update: util::compute(device, &module, "cs_update"),
            grid: util::uniform(device, "ddgi grid", 32),
            params: util::uniform(device, "ddgi params", 32),
            data: [empty("ddgi probes"), empty("ddgi probes")],
            current: 0,
            shape: (Vec3::ZERO, 0.0, [0; 3]),
            frames: 0,
            bvh_group: None,
        }
    }

    /// The grid as the shaders read it (`DdgiGrid`), its light `intensity` strong.
    pub fn grid_buffer(&self) -> &wgpu::Buffer {
        &self.grid
    }

    /// The probes' light and distances as last traced.
    pub fn shown(&self) -> &wgpu::Buffer {
        &self.data[self.current]
    }

    /// Traces the probes once more (the grid over `bounds`, `gi.spacing` apart), their
    /// lights in `lights` (`count` of them).
    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        gi: &RealtimeGi,
        bvh: &GpuBvh,
        bounds: (Vec3, Vec3),
        lights: (&wgpu::Buffer, u32),
        sky: (&wgpu::TextureView, &wgpu::Sampler),
    ) {
        let shape = settled(self.shape, grid(bounds.0, bounds.1, gi.spacing));
        let [nx, ny, nz] = shape.2;
        let total = nx * ny * nz;
        if shape != self.shape {
            let make = |label, bytes: u64| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(label),
                    size: bytes.max(16),
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            };
            let bytes = u64::from(total) * (27 * 4 + u64::from(DEPTH * DEPTH) * 8);
            self.data = [make("ddgi probes", bytes), make("ddgi probes", bytes)];
            self.shape = shape;
            self.frames = 0;
        }
        queue.write_buffer(
            &self.grid,
            0,
            util::f32s(&[
                shape.0.x,
                shape.0.y,
                shape.0.z,
                shape.1,
                nx as f32,
                ny as f32,
                nz as f32,
                gi.intensity.max(0.0),
            ]),
        );
        let keep = if self.frames == 0 {
            0.0
        } else {
            gi.keep.clamp(0.0, 0.995)
        };
        queue.write_buffer(
            &self.params,
            0,
            util::f32s(&[
                lights.1 as f32,
                bvh.nodes as f32,
                (self.frames % 65_536) as f32,
                keep,
                1.0,
                0.0,
                0.0,
                0.0,
            ]),
        );
        if self.bvh_group.as_ref().is_none_or(|g| g.0 != bvh.signature) {
            let g = bvh.group(device, &self.update.get_bind_group_layout(1));
            self.bvh_group = Some((bvh.signature, g));
        }
        let Some((_, bvh_group)) = &self.bvh_group else {
            return;
        };
        let (read, write) = (self.current, 1 - self.current);
        let g = util::bind_at(
            device,
            &self.update.get_bind_group_layout(0),
            &[
                (0, self.grid.as_entire_binding()),
                (1, self.params.as_entire_binding()),
                (2, self.data[read].as_entire_binding()),
                (4, self.data[write].as_entire_binding()),
                (6, lights.0.as_entire_binding()),
                (7, util::tex(sky.0)),
                (8, wgpu::BindingResource::Sampler(sky.1)),
            ],
        );
        let groups = [total.min(65_535), total.div_ceil(65_535), 1];
        util::dispatch(encoder, &self.update, &[&g, bvh_group], groups);
        self.current = write;
        self.frames += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The grid covers the box, its probes `spacing` apart, centred; never more than the
    /// most probes (further apart then).
    #[test]
    fn grids_cover_their_box() {
        let (origin, s, n) = grid(Vec3::ZERO, Vec3::new(10.0, 4.0, 10.0), 2.0);
        assert_eq!(s, 2.0);
        assert_eq!(n, [7, 4, 7]);
        let far = origin + (glam::UVec3::from(n) - glam::UVec3::ONE).as_vec3() * s;
        assert!(origin.cmple(Vec3::ZERO).all() && far.cmpge(Vec3::new(10.0, 4.0, 10.0)).all());
        let (_, s, n) = grid(Vec3::ZERO, Vec3::splat(1000.0), 1.0);
        assert!(n[0] * n[1] * n[2] <= MAX_PROBES && s > 1.0, "{s} {n:?}");
    }

    /// A box that moves a little (something far off moving) keeps its grid, its probes'
    /// light with it; one that moves further, or grows past it, has a new one.
    #[test]
    fn grids_stay_while_their_box_moves_a_little() {
        let at = |lo: Vec3, hi: Vec3| grid(lo, hi, 2.0);
        let old = at(Vec3::ZERO, Vec3::new(10.0, 4.0, 10.0));
        let d = Vec3::new(0.3, -0.1, 0.2);
        let nudged = at(d, Vec3::new(10.0, 4.0, 10.0) + d);
        assert_ne!(nudged, old);
        assert_eq!(settled(old, nudged), old);
        let moved = at(Vec3::splat(3.0), Vec3::new(13.0, 7.0, 13.0));
        assert_eq!(settled(old, moved), moved);
        let grown = at(Vec3::ZERO, Vec3::new(14.0, 4.0, 10.0));
        assert_eq!(settled(old, grown), grown);
    }
}
