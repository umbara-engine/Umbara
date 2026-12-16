//! Per-pixel realtime global illumination (`shaders/restir.wgsl`): ReSTIR GI over a
//! world-space radiance cache, traced through the scene's objects ([`crate::hwrt`] where the
//! GPU has ray-tracing hardware, the compute shaders' hierarchy elsewhere), at half the
//! view's resolution, after the prepass. Its light reaches the forward pass through the
//! binding realtime global illumination's probes take ([`PerPixelGi::grid`] says which it
//! is): what has no lightmap takes it as its ambient light.
//!
//! The radiance cache is the renderer's ([`GiCache`]), shared by every view: the forward
//! pass reads it where a view has no per-pixel light (glass, which has what's behind it on
//! screen; reflection probes' captures), and so do ray-traced reflections where they land.

use glam::Vec3;

use crate::pathtrace::GpuBvh;
use crate::types::View;
use crate::util;

/// The cache's cells (as the shader's `GI_CELLS`).
const CELLS: u64 = 262_144;
/// Bytes a cell takes (`CacheCell`).
const CELL_SIZE: u64 = 48;
/// Where the cells start in the cache's buffer, after their keys, and where the light the
/// views' GI makes starts, after them (bytes; as gi_cache.wgsl's `GI_CELLS_AT`, `GI_OUT_AT`).
const CELLS_AT: u64 = CELLS * 8;
const OUT_AT: u64 = CELLS_AT + CELLS * CELL_SIZE;

/// Per-pixel GI's cache of the scene's light, the renderer's: every view tracing per-pixel GI
/// adds to it, in one buffer with the light the last of them made for its forward pass.
pub(crate) struct GiCache {
    buffer: wgpu::Buffer,
    /// Bytes the views' light has room for.
    room: u64,
    /// Where cells' sizes are measured from: the eye of the biggest view tracing per-pixel GI
    /// lately (each view measuring from its own would make every place's cells again).
    eye: Vec3,
    /// That view's pixels, and how many runs of other views since it last ran.
    owner: u64,
    since: u32,
    /// The cache's frames: one each time the view measuring the cells runs (every view's
    /// passes count the cells' age in these, not in their own frames, which start again with
    /// a view and run at their own pace).
    frame: u32,
    /// What a view with no per-pixel GI of its own binds in the probes' grid's place.
    grid: wgpu::Buffer,
}

impl GiCache {
    pub fn new(device: &wgpu::Device) -> GiCache {
        GiCache {
            buffer: cache_buffer(device, 16),
            room: 16,
            eye: Vec3::ZERO,
            owner: 0,
            since: 0,
            frame: 0,
            grid: util::uniform(device, "gi cache grid", 32),
        }
    }

    /// Room for the light of a view of `size` (half its pixels), the cells kept.
    pub fn fit(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, size: [u32; 2]) {
        let [w, h] = half(size);
        let bytes = u64::from(w) * u64::from(h) * 16;
        if bytes <= self.room {
            return;
        }
        let buffer = cache_buffer(device, bytes);
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(&self.buffer, 0, &buffer, 0, OUT_AT);
        queue.submit([encoder.finish()]);
        self.buffer = buffer;
        self.room = bytes;
    }

    /// What the forward pass binds in the probes' data's place: the cache, then the light.
    pub fn buffer(&self) -> &wgpu::Buffer {
        &self.buffer
    }

    /// What a view with no per-pixel GI of its own (a reflection probe's capture) binds in the
    /// probes' grid's place: no light of its own, the cache's eye, the strength made negative.
    pub fn grid(&self, queue: &wgpu::Queue, intensity: f32) -> &wgpu::Buffer {
        let e = self.eye;
        let g = [0.0, 0.0, 0.0, 0.0, e.x, e.y, e.z, -intensity.max(1e-4)];
        queue.write_buffer(&self.grid, 0, util::f32s(&g));
        &self.grid
    }

    /// Whether a view of `pixels` with its eye at `eye` measures the cells (taking them over
    /// when it's the biggest, or the one that did hasn't run in a while).
    fn claim(&mut self, pixels: u64, eye: Vec3) -> bool {
        if pixels >= self.owner || self.since > 4 {
            self.owner = pixels;
            self.since = 0;
            self.eye = eye;
            true
        } else {
            self.since += 1;
            false
        }
    }
}

fn cache_buffer(device: &wgpu::Device, light: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("gi cache"),
        size: OUT_AT + light,
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_DST
            | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    })
}

pub(crate) struct RestirPipelines {
    cache: wgpu::ComputePipeline,
    trace: wgpu::ComputePipeline,
    temporal: wgpu::ComputePipeline,
    spatial: wgpu::ComputePipeline,
    accumulate: wgpu::ComputePipeline,
    filter: wgpu::ComputePipeline,
}

/// A view's per-pixel GI: its images and reservoirs, and what the forward pass is told.
pub(crate) struct PerPixelGi {
    /// The view's size (the GI's is half of it).
    size: [u32; 2],
    init: [wgpu::TextureView; 2],
    /// Each GI pixel's surface: this frame's and last frame's, in turn.
    surf: [wgpu::TextureView; 2],
    /// The reservoirs kept for the next frame, in turn (two images each).
    res: [[wgpu::TextureView; 2]; 2],
    light: wgpu::TextureView,
    hist: [wgpu::TextureView; 2],
    blur: [wgpu::TextureView; 2],
    /// What the forward pass is told in the probes' grid's place.
    grid: wgpu::Buffer,
    params: wgpu::Buffer,
    steps: [wgpu::Buffer; 3],
    frame: u32,
    current: usize,
    kept: bool,
    /// The scene's hierarchy bound for the passes tracing rays (cache, trace, spatial: each
    /// pipeline's own layout), made again when it changes.
    bvh_groups: Option<(u64, [wgpu::BindGroup; 3])>,
}

impl PerPixelGi {
    pub fn new(device: &wgpu::Device, size: [u32; 2]) -> PerPixelGi {
        let half = half(size);
        let usage = wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING;
        let make =
            |label, format| util::view(&util::texture(device, label, half, 1, 1, format, usage));
        let uint = wgpu::TextureFormat::Rgba32Uint;
        let hdr = util::HDR_FORMAT;
        // The blur's three passes: each its step (1, 2, 4 GI pixels), the last one marked;
        // the same every frame, so written once.
        let step = |i: usize| {
            use wgpu::util::DeviceExt;
            let s = [(1u32 << i) as f32, if i == 2 { 1.0 } else { 0.0 }, 0.0, 0.0];
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("per-pixel gi blur step"),
                contents: util::f32s(&s),
                usage: wgpu::BufferUsages::UNIFORM,
            })
        };
        PerPixelGi {
            size,
            init: [make("gi samples", uint), make("gi samples", uint)],
            surf: [make("gi surfaces", uint), make("gi surfaces", uint)],
            res: [
                [make("gi reservoirs", uint), make("gi reservoirs", uint)],
                [make("gi reservoirs", uint), make("gi reservoirs", uint)],
            ],
            light: make("gi light", hdr),
            hist: [make("gi frames", hdr), make("gi frames", hdr)],
            blur: [make("gi blur", hdr), make("gi blur", hdr)],
            grid: util::uniform(device, "per-pixel gi grid", 32),
            params: util::uniform(device, "per-pixel gi params", 320),
            steps: [step(0), step(1), step(2)],
            frame: 0,
            current: 0,
            kept: false,
            bvh_groups: None,
        }
    }

    pub fn fits(&self, size: [u32; 2]) -> bool {
        self.size == size
    }

    /// What the forward pass binds in the probes' grid's place: the GI's size, the cache's
    /// eye, and its strength made negative (which tells it this is per pixel).
    pub fn grid(&self) -> &wgpu::Buffer {
        &self.grid
    }
}

/// Half `size`, rounded up.
fn half(size: [u32; 2]) -> [u32; 2] {
    [size[0].div_ceil(2).max(1), size[1].div_ceil(2).max(1)]
}

/// What the pass reads besides its own.
pub(crate) struct GiInput<'a> {
    pub bvh: &'a GpuBvh,
    /// The lights (the clusters' buffer, in the world) and how many.
    pub lights: (&'a wgpu::Buffer, u32),
    /// The sky's reflections (a cube with its blurred mips) and a sampler for it.
    pub sky: (&'a wgpu::TextureView, &'a wgpu::Sampler),
    pub depth: &'a wgpu::TextureView,
    pub normals: &'a wgpu::TextureView,
    pub velocity: &'a wgpu::TextureView,
    pub noise: &'a wgpu::TextureView,
    /// How strong its light is.
    pub intensity: f32,
    /// Whether rays are traced by the GPU's ray-tracing hardware (cheaper: every cache cell
    /// sends a ray each frame; otherwise a quarter of them).
    pub hardware: bool,
}

impl RestirPipelines {
    pub fn new(device: &wgpu::Device) -> RestirPipelines {
        let module = crate::hwrt::module(
            device,
            "per-pixel gi",
            &[
                include_str!("shaders/structs.wgsl"),
                include_str!("shaders/rt.wgsl"),
                include_str!("shaders/gi_cache.wgsl"),
                include_str!("shaders/restir.wgsl"),
                crate::noise::WGSL,
            ],
        );
        RestirPipelines {
            cache: util::compute(device, &module, "cs_cache"),
            trace: util::compute(device, &module, "cs_trace"),
            temporal: util::compute(device, &module, "cs_temporal"),
            spatial: util::compute(device, &module, "cs_spatial"),
            accumulate: util::compute(device, &module, "cs_accumulate"),
            filter: util::compute(device, &module, "cs_filter"),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn run(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        t: &mut PerPixelGi,
        cache: &mut GiCache,
        view: &View,
        input: &GiInput<'_>,
    ) {
        t.frame = t.frame.wrapping_add(1);
        let [w, h] = half(t.size);
        let keep = t.kept && !view.cut;
        t.kept = true;
        let eye = view.eye;
        let owner = cache.claim(u64::from(t.size[0]) * u64::from(t.size[1]), eye);
        if owner {
            cache.frame = cache.frame.wrapping_add(1);
        }
        let at = cache.eye;
        let mut d: Vec<f32> = Vec::with_capacity(80);
        d.extend_from_slice(&view.proj.inverse().to_cols_array());
        d.extend_from_slice(&view.view.inverse().to_cols_array());
        d.extend_from_slice(&view.view.to_cols_array());
        d.extend_from_slice(&[w as f32, h as f32, t.size[0] as f32, t.size[1] as f32]);
        d.extend_from_slice(&[
            input.lights.1 as f32,
            input.bvh.nodes as f32,
            view.environment.ambient_intensity.max(0.0),
            // Frames as the shader counts them: as a float, exact to 2^24.
            (t.frame % (1 << 24)) as f32,
        ]);
        d.extend_from_slice(&[eye.x, eye.y, eye.z, if keep { 1.0 } else { 0.0 }]);
        // The cache's frame, its bits as they are (the shader reads them back as a whole u32).
        let cache_frame = f32::from_bits(cache.frame);
        d.extend_from_slice(&[
            20.0,
            24.0,
            cache_frame,
            if input.hardware { 1.0 } else { 4.0 },
        ]);
        d.extend_from_slice(&[if view.orthographic { 1.0 } else { 0.0 }, 12.0, 40.0, 0.0]);
        d.extend_from_slice(&[at.x, at.y, at.z, 0.0]);
        queue.write_buffer(&t.params, 0, util::f32s(&d));
        // The forward pass: the GI's size, the cache's eye, and its strength made negative.
        let grid = [
            w as f32,
            h as f32,
            0.0,
            0.0,
            at.x,
            at.y,
            at.z,
            -input.intensity.max(1e-4),
        ];
        queue.write_buffer(&t.grid, 0, util::f32s(&grid));
        if view.cut && owner {
            // A cut: nothing of what the cache held (its cells all free).
            encoder.clear_buffer(&cache.buffer, 0, Some(CELLS_AT));
        }
        let part = |offset: u64, size: u64| {
            wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &cache.buffer,
                offset,
                size: wgpu::BufferSize::new(size),
            })
        };
        if t.bvh_groups
            .as_ref()
            .is_none_or(|g| g.0 != input.bvh.signature)
        {
            let g = [&self.cache, &self.trace, &self.spatial]
                .map(|p| input.bvh.group(device, &p.get_bind_group_layout(1)));
            t.bvh_groups = Some((input.bvh.signature, g));
        }
        let Some((_, [bvh_cache, bvh_trace, bvh_spatial])) = &t.bvh_groups else {
            return;
        };
        let res = util::tex;
        let groups = [util::groups(w, 8), util::groups(h, 8), 1];
        let (cur, prev) = (t.current, 1 - t.current);
        t.current = prev;
        let sky = [
            (5, res(input.sky.0)),
            (6, wgpu::BindingResource::Sampler(input.sky.1)),
            (7, input.lights.0.as_entire_binding()),
            (8, part(0, CELLS_AT)),
            (9, part(CELLS_AT, CELLS * CELL_SIZE)),
        ];
        let bind = |p: &wgpu::ComputePipeline, more: &[(u32, wgpu::BindingResource<'_>)]| {
            let mut all = vec![(0, t.params.as_entire_binding())];
            all.extend_from_slice(more);
            util::bind_at(device, &p.get_bind_group_layout(0), &all)
        };
        let group = bind(&self.cache, &sky);
        let cells = CELLS.div_ceil(64) as u32;
        util::dispatch(encoder, &self.cache, &[&group, bvh_cache], [cells, 1, 1]);
        let mut trace = sky.to_vec();
        trace.extend([
            (1, res(input.depth)),
            (2, res(input.normals)),
            (4, res(input.noise)),
            (10, res(&t.init[0])),
            (11, res(&t.init[1])),
            (12, res(&t.surf[cur])),
        ]);
        let group = bind(&self.trace, &trace);
        util::dispatch(encoder, &self.trace, &[&group, bvh_trace], groups);
        let group = bind(
            &self.temporal,
            &[
                (3, res(input.velocity)),
                (13, res(&t.init[0])),
                (14, res(&t.init[1])),
                (15, res(&t.surf[cur])),
                (16, res(&t.res[prev][0])),
                (17, res(&t.res[prev][1])),
                (18, res(&t.surf[prev])),
                (19, res(&t.res[cur][0])),
                (20, res(&t.res[cur][1])),
            ],
        );
        util::dispatch(encoder, &self.temporal, &[&group], groups);
        let group = bind(
            &self.spatial,
            &[
                (4, res(input.noise)),
                (15, res(&t.surf[cur])),
                (21, res(&t.res[cur][0])),
                (22, res(&t.res[cur][1])),
                (23, res(&t.light)),
            ],
        );
        util::dispatch(encoder, &self.spatial, &[&group, bvh_spatial], groups);
        let group = bind(
            &self.accumulate,
            &[
                (3, res(input.velocity)),
                (15, res(&t.surf[cur])),
                (18, res(&t.surf[prev])),
                (24, res(&t.light)),
                (25, res(&t.hist[prev])),
                (26, res(&t.hist[cur])),
            ],
        );
        util::dispatch(encoder, &self.accumulate, &[&group], groups);
        // The blur: from the frames added up, through its two images in turn, into what the
        // forward pass reads.
        let sources = [&t.hist[cur], &t.blur[0], &t.blur[1]];
        for (i, source) in sources.into_iter().enumerate() {
            // (The last writes only what the forward pass reads.)
            let group = bind(
                &self.filter,
                &[
                    (15, res(&t.surf[cur])),
                    (27, res(source)),
                    (28, res(&t.blur[i % 2])),
                    (29, t.steps[i].as_entire_binding()),
                    (30, part(OUT_AT, u64::from(w) * u64::from(h) * 16)),
                ],
            );
            util::dispatch(encoder, &self.filter, &[&group], groups);
        }
    }
}
