//! Volumetric fog on a grid of froxels lined up with the camera (`froxels.wgsl`): screen
//! tiles by slices of view depth up to the fog's distance. Each frame fills it with fog and
//! the light it scatters (`volumetric.wgsl`: the sun through its cascades and cookie, the
//! sky, the point and spot lights of the light clusters through their shadows), at another
//! point in each froxel blended with last frame's grid reprojected; then adds it up along
//! the view and lays it over the image by each pixel's depth (`fog_composite.wgsl`), after
//! transparent objects, before post-processing.
//!
//! The grids are 3D textures (`Rgba16Float`) written as storage by compute passes, which
//! WebGPU allows without extra features.

use glam::Mat4;

use crate::types::{Post, View};
use crate::util;

/// The format of the froxel grids.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The share of last frame's grid kept where it saw the same place.
const HISTORY: f32 = 0.9;
/// The size of the fog's parameters (see `FogParams` in `froxels.wgsl`).
const PARAMS_SIZE: u64 = 4 * 16 * 4 + 5 * 16;

pub(crate) struct VolumetricPipelines {
    inject: wgpu::ComputePipeline,
    inject_layout: wgpu::BindGroupLayout,
    integrate: wgpu::ComputePipeline,
    composite: wgpu::RenderPipeline,
}

/// What a view's froxel grid was last frame, for reprojecting it.
#[derive(Clone, Copy)]
struct Previous {
    view: Mat4,
    proj: Mat4,
    slices: [f32; 2],
    frame: u64,
}

/// A view's froxel grids and parameters.
pub(crate) struct VolumetricTextures {
    /// Froxels across, down and deep.
    grid: [u32; 3],
    internal: [u32; 2],
    /// Each froxel's fog and light: this frame's and last frame's, in turn.
    scatter: [wgpu::TextureView; 2],
    /// Which of them this frame fills.
    current: usize,
    /// Their sums along the view.
    integrated: wgpu::TextureView,
    params: wgpu::Buffer,
    previous: Option<Previous>,
}

/// The froxel grid for a view of `internal` size at the fog's quality (`Post::fog_steps`:
/// 16 Low, 32 Medium, 64 High): Low 16-pixel tiles and 32 slices, Medium 16 and 64, High 8
/// and 64.
pub(crate) fn grid_size(internal: [u32; 2], steps: u32) -> [u32; 3] {
    let (tile, slices) = match steps {
        0..=16 => (16, 32),
        17..=32 => (16, 64),
        _ => (8, 64),
    };
    [
        internal[0].div_ceil(tile).max(1),
        internal[1].div_ceil(tile).max(1),
        slices,
    ]
}

fn grid_texture(device: &wgpu::Device, label: &str, grid: [u32; 3]) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: grid[0],
                height: grid[1],
                depth_or_array_layers: grid[2],
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: FORMAT,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

impl VolumetricTextures {
    pub fn new(device: &wgpu::Device, internal: [u32; 2], steps: u32) -> VolumetricTextures {
        let grid = grid_size(internal, steps);
        VolumetricTextures {
            grid,
            internal,
            scatter: [
                grid_texture(device, "volumetric fog froxels", grid),
                grid_texture(device, "volumetric fog froxels", grid),
            ],
            current: 0,
            integrated: grid_texture(device, "volumetric fog sums", grid),
            params: util::uniform(device, "volumetric params", PARAMS_SIZE),
            previous: None,
        }
    }

    /// Made for a view of `internal` size at this quality.
    pub fn fits(&self, internal: [u32; 2], steps: u32) -> bool {
        self.internal == internal && self.grid == grid_size(internal, steps)
    }

    /// Last frame's grid isn't carried over (the camera cut elsewhere).
    pub fn restart(&mut self) {
        self.previous = None;
    }
}

/// Whether `post` asks for volumetric fog.
pub(crate) fn wanted(post: &Post) -> bool {
    post.fog_density > 0.0 && post.fog_distance > 0.0
}

/// The view depths the slices span for `view`: from its near plane (the camera's plane for
/// an orthographic one that reaches behind it) to the fog's distance.
fn slices(view: &View) -> [f32; 2] {
    let near = view.near.max(0.0);
    [near, view.post.fog_distance.max(near + 1.0)]
}

/// From `view`'s view space to `prev`'s, worked out in double precision (far from the
/// world's origin, single precision would shake it).
fn reprojection(view: Mat4, prev: Mat4) -> Mat4 {
    (prev.as_dmat4() * view.as_dmat4().inverse()).as_mat4()
}

/// The fog's parameters, as `FogParams` in `froxels.wgsl` has them.
fn params(t: &VolumetricTextures, view: &View, frame: u64) -> Vec<f32> {
    let post = &view.post;
    let [near, far] = slices(view);
    let previous = t.previous.filter(|p| p.frame + 1 == frame);
    let prev = previous.unwrap_or(Previous {
        view: view.view,
        proj: view.proj,
        slices: [near, far],
        frame,
    });
    let mut p = Vec::with_capacity(PARAMS_SIZE as usize / 4);
    p.extend_from_slice(&view.proj.inverse().to_cols_array());
    p.extend_from_slice(&view.view.inverse().to_cols_array());
    p.extend_from_slice(&reprojection(view.view, prev.view).to_cols_array());
    p.extend_from_slice(&prev.proj.to_cols_array());
    let tint = post.fog_tint;
    p.extend_from_slice(&[
        t.grid[0] as f32,
        t.grid[1] as f32,
        t.grid[2] as f32,
        if previous.is_some() { 1.0 } else { 0.0 },
        near,
        far,
        prev.slices[0],
        prev.slices[1],
        post.fog_density.max(0.0),
        post.fog_height,
        post.fog_falloff.max(0.0),
        post.fog_anisotropy.clamp(-0.95, 0.95),
        tint.x,
        tint.y,
        tint.z,
        post.fog_ambient.max(0.0),
        post.fog_local_lights.max(0.0),
        (frame % 4096) as f32,
        HISTORY,
        0.0,
    ]);
    p
}

impl VolumetricPipelines {
    pub fn new(device: &wgpu::Device, view_layout: &wgpu::BindGroupLayout) -> Self {
        let froxels = include_str!("shaders/froxels.wgsl");
        let inject_module = util::module(
            device,
            "volumetric fog",
            &[
                util::STRUCTS,
                util::VIEW,
                froxels,
                include_str!("shaders/volumetric.wgsl"),
                crate::noise::WGSL,
            ],
        );
        let compute = wgpu::ShaderStages::COMPUTE;
        let inject_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("volumetric fog"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: compute,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: compute,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D3,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: compute,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: FORMAT,
                        view_dimension: wgpu::TextureViewDimension::D3,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: compute,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("volumetric fog"),
            bind_group_layouts: &[Some(view_layout), Some(&inject_layout)],
            immediate_size: 0,
        });
        let inject = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("volumetric fog"),
            layout: Some(&layout),
            module: &inject_module,
            entry_point: Some("cs_inject"),
            compilation_options: Default::default(),
            cache: None,
        });
        let composite_module = util::module(
            device,
            "fog composite",
            &[froxels, include_str!("shaders/fog_composite.wgsl")],
        );
        let integrate = util::compute(device, &composite_module, "cs_integrate");
        // What's there × the fog's alpha (what gets through), plus its colour (scattered light);
        // the image's own alpha kept.
        let blend = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::SrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        };
        let composite = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("fog composite"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &composite_module,
                entry_point: Some("vs_composite"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &composite_module,
                entry_point: Some("fs_composite"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: util::HDR_FORMAT,
                    blend: Some(blend),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        VolumetricPipelines {
            inject,
            inject_layout,
            integrate,
            composite,
        }
    }

    /// Fills `t`'s grid for `view` (last frame's carried over when it was drawn then), adds
    /// it up, and lays it over `color` (the scene, HDR) by `depth`.
    #[allow(clippy::too_many_arguments)]
    pub fn run(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        t: &mut VolumetricTextures,
        view_group: &wgpu::BindGroup,
        depth: &wgpu::TextureView,
        color: &wgpu::TextureView,
        sampler: &wgpu::Sampler,
        view: &View,
        frame: u64,
        noise: &wgpu::TextureView,
    ) {
        queue.write_buffer(&t.params, 0, util::f32s(&params(t, view, frame)));
        let [gx, gy, gz] = t.grid;
        let (now, before) = (t.current, 1 - t.current);
        let inject_group = util::bind(
            device,
            &self.inject_layout,
            &[
                t.params.as_entire_binding(),
                util::tex(&t.scatter[before]),
                util::tex(&t.scatter[now]),
                util::tex(noise),
            ],
        );
        util::dispatch(
            encoder,
            &self.inject,
            &[view_group, &inject_group],
            [
                util::groups(gx, 4),
                util::groups(gy, 4),
                util::groups(gz, 4),
            ],
        );
        let integrate_group = util::bind_at(
            device,
            &self.integrate.get_bind_group_layout(0),
            &[
                (0, t.params.as_entire_binding()),
                (3, util::tex(&t.scatter[now])),
                (4, util::tex(&t.integrated)),
            ],
        );
        util::dispatch(
            encoder,
            &self.integrate,
            &[&integrate_group],
            [util::groups(gx, 8), util::groups(gy, 8), 1],
        );
        let group = util::bind_at(
            device,
            &self.composite.get_bind_group_layout(0),
            &[
                (0, t.params.as_entire_binding()),
                (1, util::tex(depth)),
                (2, wgpu::BindingResource::Sampler(sampler)),
                (3, util::tex(&t.integrated)),
            ],
        );
        util::draw_fullscreen(
            encoder,
            &self.composite,
            &[&group],
            color,
            wgpu::LoadOp::Load,
            None,
        );
        t.current = before;
        t.previous = Some(Previous {
            view: view.view,
            proj: view.proj,
            slices: slices(view),
            frame,
        });
    }
}
