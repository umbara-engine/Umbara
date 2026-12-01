//! Impostors: a model captured from many directions into two atlases (its colour and its
//! normals), for the `builtin:impostor` shader to show far away as one card facing the camera.
//!
//! The directions are a grid of latitudes (from straight below to straight above) by
//! longitudes (round the vertical). View `lat * longitudes + lon` takes cell `index % columns`,
//! `index / columns` of the atlas, drawn inside a two-pixel border that stays empty so views
//! never bleed into each other. Each view looks at the model's centre along
//! [`capture_direction`], with the card's axes ([`card_axes`]) as its right and up: the same
//! the shader turns the card to.

use std::collections::HashMap;
use std::sync::Arc;

use glam::{Mat4, Vec3};
use umbara_assets::{ImageData, MeshData};

use crate::util;

/// What a view leaves empty around it, in pixels.
const BORDER: u32 = 2;

/// A part of the model: a mesh where it is in the model, and what its material shows.
#[derive(Clone)]
pub struct ImpostorPart {
    pub mesh: Arc<MeshData>,
    /// From the mesh to the model's own space.
    pub matrix: Mat4,
    /// Linear base colour.
    pub color: [f32; 4],
    pub base_map: Option<Arc<ImageData>>,
    pub normal_map: Option<Arc<ImageData>>,
    pub normal_scale: f32,
    /// Cutout: alpha below this is a hole. `None`: opaque.
    pub cutoff: Option<f32>,
    pub double_sided: bool,
}

/// How views share an atlas: a square grid of square cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AtlasLayout {
    pub resolution: u32,
    pub latitudes: u32,
    pub longitudes: u32,
    pub columns: u32,
    pub rows: u32,
    /// A cell's side, in pixels (the view inside it: four fewer).
    pub tile: u32,
}

impl AtlasLayout {
    pub fn new(resolution: u32, latitudes: u32, longitudes: u32) -> AtlasLayout {
        let views = latitudes.max(1) * longitudes.max(1);
        let columns = (views as f32).sqrt().ceil().max(1.0) as u32;
        let rows = views.div_ceil(columns);
        AtlasLayout {
            resolution,
            latitudes,
            longitudes,
            columns,
            rows,
            tile: resolution / columns.max(rows),
        }
    }

    pub fn views(&self) -> u32 {
        self.latitudes * self.longitudes
    }

    /// The pixels of the atlas the views take (0 to 1).
    pub fn occupancy(&self) -> f32 {
        let used = f64::from(self.views()) * f64::from(self.tile).powi(2);
        (used / f64::from(self.resolution).powi(2)) as f32
    }

    /// A view's cell: its top left corner, in pixels.
    pub fn cell(&self, view: u32) -> [u32; 2] {
        [
            (view % self.columns) * self.tile,
            (view / self.columns) * self.tile,
        ]
    }

    /// What's wrong with it, if anything.
    pub fn check(&self) -> Result<(), String> {
        if !(1..=32).contains(&self.latitudes) || !(2..=64).contains(&self.longitudes) {
            return Err("latitudes go from 1 to 32 and longitudes from 2 to 64".to_owned());
        }
        if !self.resolution.is_power_of_two() || !(256..=8192).contains(&self.resolution) {
            return Err("the atlas' size is a power of two from 256 to 8192".to_owned());
        }
        if self.tile < 16 + 2 * BORDER {
            return Err(format!(
                "each view would be {} pixels: make the atlas bigger or the views fewer",
                self.tile.saturating_sub(2 * BORDER)
            ));
        }
        Ok(())
    }
}

/// The direction (unit, from the model's centre) view (`lat`, `lon`) is captured from. One
/// latitude: round the horizon only (for what's seen from the ground: each view gets more of
/// the atlas).
pub fn capture_direction(lat: u32, lon: u32, latitudes: u32, longitudes: u32) -> Vec3 {
    let yaw = lon as f32 * std::f32::consts::TAU / longitudes.max(1) as f32;
    let pitch = if latitudes <= 1 {
        0.0
    } else {
        let t = lat as f32 / (latitudes - 1) as f32;
        (t - 0.5) * std::f32::consts::PI
    };
    Vec3::new(
        yaw.sin() * pitch.cos(),
        pitch.sin(),
        yaw.cos() * pitch.cos(),
    )
}

/// The card's right and up seen from direction `d` (unit): right stays level, so the card
/// doesn't roll, and is defined straight above and below too.
pub fn card_axes(d: Vec3) -> (Vec3, Vec3) {
    let yaw = d.x.atan2(d.z);
    let right = Vec3::new(yaw.cos(), 0.0, -yaw.sin());
    let up = d.cross(right).normalize_or(Vec3::Y);
    (right, up)
}

/// What a capture made.
#[derive(Clone, Debug)]
pub struct ImpostorBake {
    /// The views' colours (sRGB), transparent where the model isn't.
    pub color: ImageData,
    /// The views' normals in the model's space, as `n * 0.5 + 0.5`.
    pub normals: ImageData,
    /// The middle of the model's bounds, and how far from it its farthest vertex is: the
    /// card's centre and half its side.
    pub center: Vec3,
    pub radius: f32,
    pub layout: AtlasLayout,
    /// The share of the atlas' pixels the model covers (0 to 1).
    pub coverage: f32,
}

/// Where `parts` are, together: their centre and radius.
pub fn bounds(parts: &[ImpostorPart]) -> Option<(Vec3, f32)> {
    let mut lo = Vec3::splat(f32::MAX);
    let mut hi = Vec3::splat(f32::MIN);
    let points = |p: &ImpostorPart| {
        let m = p.matrix;
        p.mesh
            .positions
            .iter()
            .map(move |v| m.transform_point3(Vec3::from(*v)))
            .collect::<Vec<_>>()
    };
    let all: Vec<Vec3> = parts.iter().flat_map(points).collect();
    for v in &all {
        lo = lo.min(*v);
        hi = hi.max(*v);
    }
    if all.is_empty() {
        return None;
    }
    let center = (lo + hi) * 0.5;
    let radius = all
        .iter()
        .map(|v| v.distance(center))
        .fold(0.0f32, f32::max);
    (radius > 1e-5).then_some((center, radius * 1.02))
}

/// Captures `parts` into atlases of `layout` (blocking until the GPU is done: the editor's).
pub fn bake(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    parts: &[ImpostorPart],
    layout: AtlasLayout,
) -> Result<ImpostorBake, String> {
    layout.check()?;
    if layout.resolution > device.limits().max_texture_dimension_2d {
        return Err(format!(
            "this GPU's textures are at most {} pixels across",
            device.limits().max_texture_dimension_2d
        ));
    }
    let (center, radius) = bounds(parts).ok_or("there's nothing to capture: no meshes")?;
    let res = layout.resolution;
    // Each view's projection and view, looking at the centre from its direction.
    let mut views = Vec::with_capacity(layout.views() as usize * 16);
    for lat in 0..layout.latitudes {
        for lon in 0..layout.longitudes {
            let d = capture_direction(lat, lon, layout.latitudes, layout.longitudes);
            let (_, up) = card_axes(d);
            let view = glam::camera::rh::view::look_at_mat4(center + d * radius * 3.0, center, up);
            let proj = glam::camera::rh::proj::directx::orthographic(
                -radius,
                radius,
                -radius,
                radius,
                radius,
                radius * 5.0,
            );
            views.extend_from_slice(&(proj * view).to_cols_array());
        }
    }
    let views_buf = buffer(
        device,
        queue,
        "impostor views",
        bytemuck::cast_slice(&views),
        wgpu::BufferUsages::STORAGE,
    );
    let frag = wgpu::ShaderStages::FRAGMENT;
    let view_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("impostor views"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    });
    let tex = |binding| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: frag,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    let part_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("impostor part"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | frag,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            tex(1),
            tex(2),
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: frag,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    });
    let module = util::module(
        device,
        "impostor bake",
        &[include_str!("shaders/impostor_bake.wgsl")],
    );
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("impostor bake"),
        bind_group_layouts: &[Some(&view_layout), Some(&part_layout)],
        immediate_size: 0,
    });
    let color_format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let normal_format = wgpu::TextureFormat::Rgba8Unorm;
    let attributes =
        wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x2, 3 => Float32x4];
    let pipeline = |cull: Option<wgpu::Face>| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("impostor bake"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_bake"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: 48,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &attributes,
                })],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: cull,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: util::DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_bake"),
                compilation_options: Default::default(),
                targets: &[Some(color_format.into()), Some(normal_format.into())],
            }),
            multiview_mask: None,
            cache: None,
        })
    };
    let one_sided = pipeline(Some(wgpu::Face::Back));
    let two_sided = pipeline(None);
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("impostor bake"),
        address_mode_u: wgpu::AddressMode::Repeat,
        address_mode_v: wgpu::AddressMode::Repeat,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        anisotropy_clamp: 8,
        ..Default::default()
    });
    let white = Arc::new(solid([255, 255, 255, 255]));
    let flat = Arc::new(solid([128, 128, 255, 255]));
    // Each image once, however many parts show it.
    let mut textures: HashMap<(usize, bool), wgpu::TextureView> = HashMap::new();
    let mut upload = |img: &Arc<ImageData>, srgb: bool| -> wgpu::TextureView {
        textures
            .entry((Arc::as_ptr(img) as usize, srgb))
            .or_insert_with(|| upload_image(device, queue, &img.decoded(), srgb))
            .clone()
    };
    struct Draw {
        vertices: wgpu::Buffer,
        indices: wgpu::Buffer,
        count: u32,
        group: wgpu::BindGroup,
        two_sided: bool,
    }
    let mut draws = Vec::new();
    for p in parts {
        let m = &p.mesh;
        if m.indices.is_empty() {
            continue;
        }
        let mut vertex = Vec::with_capacity(m.positions.len() * 12);
        for (i, pos) in m.positions.iter().enumerate() {
            vertex.extend_from_slice(pos);
            vertex.extend_from_slice(m.normals.get(i).unwrap_or(&[0.0, 1.0, 0.0]));
            vertex.extend_from_slice(m.uvs.get(i).unwrap_or(&[0.0, 0.0]));
            vertex.extend_from_slice(m.tangents.get(i).unwrap_or(&[1.0, 0.0, 0.0, 1.0]));
        }
        let mut uniform = Vec::with_capacity(40);
        uniform.extend_from_slice(&p.matrix.to_cols_array());
        uniform.extend_from_slice(&p.matrix.inverse().transpose().to_cols_array());
        uniform.extend_from_slice(&p.color);
        uniform.extend_from_slice(&[
            p.cutoff.unwrap_or(-1.0),
            p.normal_scale,
            if p.normal_map.is_some() { 1.0 } else { 0.0 },
            0.0,
        ]);
        let params = buffer(
            device,
            queue,
            "impostor part",
            bytemuck::cast_slice(&uniform),
            wgpu::BufferUsages::UNIFORM,
        );
        let base = upload(p.base_map.as_ref().unwrap_or(&white), true);
        let normal = upload(p.normal_map.as_ref().unwrap_or(&flat), false);
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("impostor part"),
            layout: &part_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&base),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&normal),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });
        draws.push(Draw {
            vertices: buffer(
                device,
                queue,
                "impostor mesh",
                bytemuck::cast_slice(&vertex),
                wgpu::BufferUsages::VERTEX,
            ),
            indices: buffer(
                device,
                queue,
                "impostor mesh",
                bytemuck::cast_slice(&m.indices),
                wgpu::BufferUsages::INDEX,
            ),
            count: m.indices.len() as u32,
            group,
            two_sided: p.double_sided,
        });
    }
    let view_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("impostor views"),
        layout: &view_layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: views_buf.as_entire_binding(),
        }],
    });
    let color = util::target(device, "impostor color", [res, res], color_format);
    let normals = util::target(device, "impostor normals", [res, res], normal_format);
    let depth = util::target(device, "impostor depth", [res, res], util::DEPTH_FORMAT);
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let clear = |view| wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        };
        let color_view = util::view(&color);
        let normal_view = util::view(&normals);
        let depth_view = util::view(&depth);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("impostor bake"),
            color_attachments: &[Some(clear(&color_view)), Some(clear(&normal_view))],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, &view_group, &[]);
        let inner = layout.tile - 2 * BORDER;
        for v in 0..layout.views() {
            let [x, y] = layout.cell(v);
            let (x, y) = (x + BORDER, y + BORDER);
            pass.set_viewport(x as f32, y as f32, inner as f32, inner as f32, 0.0, 1.0);
            pass.set_scissor_rect(x, y, inner, inner);
            for d in &draws {
                pass.set_pipeline(if d.two_sided { &two_sided } else { &one_sided });
                pass.set_bind_group(1, &d.group, &[]);
                pass.set_vertex_buffer(0, d.vertices.slice(..));
                pass.set_index_buffer(d.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..d.count, 0, v..v + 1);
            }
        }
    }
    queue.submit([encoder.finish()]);
    let color = read_back(device, queue, &color, res)?;
    let normals = read_back(device, queue, &normals, res)?;
    let covered = color
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[3] >= 128)
        .count();
    let coverage = covered as f32 / (res as f32 * res as f32);
    Ok(ImpostorBake {
        color,
        normals,
        center,
        radius,
        layout,
        coverage,
    })
}

fn solid(rgba: [u8; 4]) -> ImageData {
    ImageData {
        width: 1,
        height: 1,
        rgba: rgba.to_vec(),
        bc: None,
        hdr: Vec::new(),
    }
}

fn buffer(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    data: &[u8],
    usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
    let mut padded = data.to_vec();
    padded.resize(padded.len().next_multiple_of(16).max(16), 0);
    let b = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: padded.len() as u64,
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&b, 0, &padded);
    b
}

/// An image with its mipmaps on the GPU (sRGB or linear).
fn upload_image(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    img: &ImageData,
    srgb: bool,
) -> wgpu::TextureView {
    let levels: Vec<ImageData> = std::iter::once(img.clone()).chain(img.mips()).collect();
    let format = if srgb {
        wgpu::TextureFormat::Rgba8UnormSrgb
    } else {
        wgpu::TextureFormat::Rgba8Unorm
    };
    let texture = util::texture(
        device,
        "impostor source",
        [img.width, img.height],
        1,
        levels.len() as u32,
        format,
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
    );
    for (mip, level) in levels.iter().enumerate() {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: mip as u32,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &level.rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(level.width * 4),
                rows_per_image: Some(level.height),
            },
            wgpu::Extent3d {
                width: level.width,
                height: level.height,
                depth_or_array_layers: 1,
            },
        );
    }
    util::view(&texture)
}

/// A square target's pixels, back on the CPU.
fn read_back(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    size: u32,
) -> Result<ImageData, String> {
    let row = size * 4;
    let out = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("impostor readback"),
        size: u64::from(row) * u64::from(size),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &out,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(size),
            },
        },
        wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([encoder.finish()]);
    out.map_async(wgpu::MapMode::Read, .., |_| {});
    device
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(std::time::Duration::from_secs(30)),
        })
        .map_err(|e| e.to_string())?;
    let data = out
        .get_mapped_range(..)
        .map_err(|e| format!("the atlas couldn't be read: {e:?}"))?;
    Ok(ImageData {
        width: size,
        height: size,
        rgba: data.to_vec(),
        bc: None,
        hdr: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directions_and_axes_agree_with_the_shader() {
        // Lon 0 at the equator looks from +Z; right is +X and up +Y, as a camera there sees.
        let d = capture_direction(1, 0, 3, 4);
        assert!(d.distance(Vec3::Z) < 1e-5, "{d}");
        let (r, u) = card_axes(d);
        assert!(r.distance(Vec3::X) < 1e-5 && u.distance(Vec3::Y) < 1e-5);
        // A quarter turn: from +X, right is -Z.
        let (r, _) = card_axes(capture_direction(1, 1, 3, 4));
        assert!(r.distance(Vec3::NEG_Z) < 1e-5, "{r}");
        // Straight above, the axes are still defined (and level).
        let top = capture_direction(2, 0, 3, 4);
        assert!(top.distance(Vec3::Y) < 1e-5);
        let (r, u) = card_axes(top);
        assert!(r.y.abs() < 1e-5 && u.is_finite() && u.length() > 0.99);
        // The atlas: 12 views in 4 columns of 64 pixels.
        let l = AtlasLayout::new(256, 3, 4);
        assert_eq!((l.columns, l.rows, l.tile), (4, 3, 64));
        assert_eq!(l.cell(5), [64, 64]);
        assert!(l.check().is_ok());
        assert!(
            AtlasLayout::new(256, 32, 64).check().is_err(),
            "too small views"
        );
        assert!(
            AtlasLayout::new(300, 3, 4).check().is_err(),
            "not a power of two"
        );
        // One latitude: round the horizon, the views a quarter of the atlas' side each.
        for lon in 0..16 {
            assert!(capture_direction(0, lon, 1, 16).y.abs() < 1e-6);
        }
        let l = AtlasLayout::new(1024, 1, 16);
        assert_eq!((l.columns, l.rows, l.tile), (4, 4, 256));
        assert!(l.check().is_ok());
        assert!(AtlasLayout::new(1024, 0, 16).check().is_err());
    }

    /// A red cube captured: each view has it in the middle, in its colour, with the normal
    /// facing that view, and an empty border.
    #[test]
    fn a_cube_is_captured_from_every_side() {
        let Some((device, queue, _gpu)) = crate::tests::device() else {
            return;
        };
        let Some(cube) = umbara_assets::mesh::builtin("cube") else {
            unreachable!("the cube is built in");
        };
        let part = ImpostorPart {
            mesh: cube,
            matrix: Mat4::from_translation(Vec3::new(0.0, 2.0, 0.0)),
            color: [1.0, 0.0, 0.0, 1.0],
            base_map: None,
            normal_map: None,
            normal_scale: 1.0,
            cutoff: None,
            double_sided: false,
        };
        let layout = AtlasLayout::new(256, 3, 4);
        let baked = bake(&device, &queue, &[part], layout);
        let Ok(b) = baked else {
            unreachable!("{:?}", baked.err());
        };
        assert!(b.center.distance(Vec3::new(0.0, 2.0, 0.0)) < 1e-4);
        assert!(
            (b.radius - 3f32.sqrt() * 0.5 * 1.02).abs() < 1e-3,
            "{}",
            b.radius
        );
        assert!(b.coverage > 0.1 && b.coverage < 0.6, "{}", b.coverage);
        let px = |img: &ImageData, x: u32, y: u32| {
            let i = ((y * img.width + x) * 4) as usize;
            [
                img.rgba[i],
                img.rgba[i + 1],
                img.rgba[i + 2],
                img.rgba[i + 3],
            ]
        };
        for view in 0..layout.views() {
            let [x, y] = layout.cell(view);
            let mid = (x + layout.tile / 2, y + layout.tile / 2);
            let c = px(&b.color, mid.0, mid.1);
            assert!(c[0] > 240 && c[1] < 10 && c[3] == 255, "view {view}: {c:?}");
            assert_eq!(px(&b.color, x, y)[3], 0, "view {view}: the border is empty");
            // The normal seen in the middle points back at the view (more or less: a face).
            let n = px(&b.normals, mid.0, mid.1);
            let n = Vec3::new(n[0] as f32, n[1] as f32, n[2] as f32) / 127.5 - 1.0;
            let d = capture_direction(view / 4, view % 4, 3, 4);
            assert!(n.dot(d) > 0.5, "view {view}: {n} from {d}");
        }
    }
}
