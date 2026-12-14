//! Baking occlusion culling's visibility on the GPU: from each point given, which boxes
//! (occludees) can be seen past the triangles given (occluders).
//!
//! From each point the occluders' depth is drawn in the six directions of a cube, and a
//! pyramid of it made, each level keeping the farthest depth of four below. A box is seen in
//! a direction when its nearest point is no farther than the farthest occluder over the
//! pixels it covers (read at the level where that's at most two by two): a test that never
//! hides what shows, as a box's corners are. Boxes reaching behind the point are seen.

use glam::{Mat4, Vec3};

/// The depth drawn in each direction: its side, in pixels.
pub const DEFAULT_RESOLUTION: u32 = 256;

/// How many points are baked before their results are read back.
const POINTS_PER_BATCH: usize = 32;

/// Each face's uniform: the view and projection, the point's slot in the batch, the sets'
/// words, the side in pixels and the pyramid's levels (padded to 256 bytes, the dynamic
/// offsets' alignment).
const FACE_STRIDE: u64 = 256;

const SHADER: &str = "
struct Face {
    view_proj: mat4x4<f32>,
    slot: u32,
    words: u32,
    side: u32,
    levels: u32,
};
struct Box { lo: vec4<f32>, hi: vec4<f32> };

@group(0) @binding(0) var<uniform> face: Face;

@vertex
fn vs_depth(@location(0) p: vec3<f32>) -> @builtin(position) vec4<f32> {
    return face.view_proj * vec4<f32>(p, 1.0);
}

// The pyramid's first level: the depth as it was drawn.
@group(1) @binding(0) var depth: texture_depth_2d;
@group(1) @binding(1) var first: texture_storage_2d<r32float, write>;

@compute @workgroup_size(8, 8)
fn cs_first(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= face.side || id.y >= face.side) {
        return;
    }
    let d = textureLoad(depth, vec2<i32>(id.xy), 0);
    textureStore(first, vec2<i32>(id.xy), vec4<f32>(d, 0.0, 0.0, 0.0));
}

// Each next level: the farthest of four.
@group(1) @binding(0) var below: texture_2d<f32>;
@group(1) @binding(1) var next: texture_storage_2d<r32float, write>;

@compute @workgroup_size(8, 8)
fn cs_down(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(next);
    if (id.x >= size.x || id.y >= size.y) {
        return;
    }
    let p = vec2<i32>(id.xy) * 2;
    let a = textureLoad(below, p, 0).r;
    let b = textureLoad(below, p + vec2<i32>(1, 0), 0).r;
    let c = textureLoad(below, p + vec2<i32>(0, 1), 0).r;
    let d = textureLoad(below, p + vec2<i32>(1, 1), 0).r;
    textureStore(next, vec2<i32>(id.xy), vec4<f32>(max(max(a, b), max(c, d)), 0.0, 0.0, 0.0));
}

// The boxes against the pyramid.
@group(1) @binding(0) var pyramid: texture_2d<f32>;
@group(1) @binding(1) var<storage, read> boxes: array<Box>;
@group(1) @binding(2) var<storage, read_write> seen: array<atomic<u32>>;

fn mark(i: u32) {
    atomicOr(&seen[face.slot * face.words + i / 32u], 1u << (i % 32u));
}

@compute @workgroup_size(64)
fn cs_test(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if (i >= arrayLength(&boxes)) {
        return;
    }
    let b = boxes[i];
    var lo = vec3<f32>(1.0e9);
    var hi = vec3<f32>(-1.0e9);
    var behind = 0u;
    // How many corners are outside each of the view's planes (left, right, bottom, top,
    // near, far): all eight outside one, the box isn't in this direction.
    var outside = array<u32, 6>(0u, 0u, 0u, 0u, 0u, 0u);
    for (var c = 0u; c < 8u; c = c + 1u) {
        let p = vec3<f32>(
            select(b.lo.x, b.hi.x, (c & 1u) != 0u),
            select(b.lo.y, b.hi.y, (c & 2u) != 0u),
            select(b.lo.z, b.hi.z, (c & 4u) != 0u),
        );
        let clip = face.view_proj * vec4<f32>(p, 1.0);
        outside[0] = outside[0] + select(0u, 1u, clip.x < -clip.w);
        outside[1] = outside[1] + select(0u, 1u, clip.x > clip.w);
        outside[2] = outside[2] + select(0u, 1u, clip.y < -clip.w);
        outside[3] = outside[3] + select(0u, 1u, clip.y > clip.w);
        outside[4] = outside[4] + select(0u, 1u, clip.z < 0.0);
        outside[5] = outside[5] + select(0u, 1u, clip.z > clip.w);
        if (clip.w <= 1.0e-4) {
            behind = behind + 1u;
        } else {
            let ndc = clip.xyz / clip.w;
            lo = min(lo, ndc);
            hi = max(hi, ndc);
        }
    }
    for (var k = 0u; k < 6u; k = k + 1u) {
        if (outside[k] == 8u) {
            return;
        }
    }
    // In view and reaching round to behind the point (the point's in it, or nearly): seen.
    if (behind > 0u) {
        mark(i);
        return;
    }
    let side = f32(face.side);
    // Pixels, from the top left (y down).
    let r0 = clamp((vec2<f32>(lo.x, -hi.y) * 0.5 + 0.5) * side, vec2<f32>(0.0), vec2<f32>(side - 1.0));
    let r1 = clamp((vec2<f32>(hi.x, -lo.y) * 0.5 + 0.5) * side, vec2<f32>(0.0), vec2<f32>(side - 1.0));
    let extent = max(r1.x - r0.x, r1.y - r0.y);
    let level = min(u32(ceil(log2(max(extent, 1.0)))), face.levels - 1u);
    let scale = 1.0 / f32(1u << level);
    let last = (face.side >> level) - 1u;
    let a = min(vec2<u32>(r0 * scale), vec2<u32>(last));
    let z = min(vec2<u32>(r1 * scale), vec2<u32>(last));
    var far = 0.0;
    for (var y = a.y; y <= z.y; y = y + 1u) {
        for (var x = a.x; x <= z.x; x = x + 1u) {
            far = max(far, textureLoad(pyramid, vec2<i32>(i32(x), i32(y)), i32(level)).r);
        }
    }
    if (max(lo.z, 0.0) <= far + 1.0e-6) {
        mark(i);
    }
}
";

/// The six directions a point looks in, with their up.
const FACES: [(Vec3, Vec3); 6] = [
    (Vec3::X, Vec3::Y),
    (Vec3::NEG_X, Vec3::Y),
    (Vec3::Y, Vec3::Z),
    (Vec3::NEG_Y, Vec3::Z),
    (Vec3::Z, Vec3::Y),
    (Vec3::NEG_Z, Vec3::Y),
];

/// What to bake: the occluders' triangles (in the world), the occludees' boxes (in the
/// world), the points to look from, and how near and far they see.
pub struct BakeInput<'a> {
    pub positions: &'a [[f32; 3]],
    pub indices: &'a [u32],
    pub boxes: &'a [(Vec3, Vec3)],
    pub points: &'a [Vec3],
    pub near: f32,
    pub far: f32,
    /// Each direction's side in pixels (a power of two, 16 to 2048).
    pub resolution: u32,
}

pub use umbara_assets::occlusion::seen;

/// For each point, the set of boxes seen from it (bit `i` of word `i / 32`). `progress` is
/// told the points done and the whole, and stops the bake when it returns false.
pub fn bake(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    input: &BakeInput,
    progress: &mut dyn FnMut(usize, usize) -> bool,
) -> Result<Vec<Vec<u32>>, String> {
    let side = input.resolution;
    if !side.is_power_of_two() || !(16..=2048).contains(&side) {
        return Err("the resolution is a power of two from 16 to 2048".to_owned());
    }
    let words = input.boxes.len().div_ceil(32).max(1);
    let levels = side.trailing_zeros() + 1;
    if input.boxes.is_empty() {
        return Ok(vec![vec![0; words]; input.points.len()]);
    }
    use wgpu::util::DeviceExt;
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("occlusion bake"),
        source: wgpu::ShaderSource::Wgsl(SHADER.into()),
    });
    let face_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("occlusion bake face"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: true,
                min_binding_size: wgpu::BufferSize::new(80),
            },
            count: None,
        }],
    });
    let storage_out = |binding| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format: wgpu::TextureFormat::R32Float,
            view_dimension: wgpu::TextureViewDimension::D2,
        },
        count: None,
    };
    let texture_in = |binding, sample_type| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Texture {
            sample_type,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    let buffer = |binding, read_only| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    let first_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("occlusion bake first"),
        entries: &[
            texture_in(0, wgpu::TextureSampleType::Depth),
            storage_out(1),
        ],
    });
    let float = wgpu::TextureSampleType::Float { filterable: false };
    let down_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("occlusion bake down"),
        entries: &[texture_in(0, float), storage_out(1)],
    });
    let test_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("occlusion bake test"),
        entries: &[texture_in(0, float), buffer(1, true), buffer(2, false)],
    });
    let pipeline_layout = |second: Option<&wgpu::BindGroupLayout>| {
        device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&face_layout), second],
            immediate_size: 0,
        })
    };
    let compute = |layout: &wgpu::BindGroupLayout, entry: &str| {
        device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(entry),
            layout: Some(&pipeline_layout(Some(layout))),
            module: &module,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            cache: None,
        })
    };
    let first_pipeline = compute(&first_layout, "cs_first");
    let down_pipeline = compute(&down_layout, "cs_down");
    let test_pipeline = compute(&test_layout, "cs_test");
    let depth_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("occlusion bake depth"),
        layout: Some(&pipeline_layout(None)),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_depth"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: 12,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x3],
            })],
        },
        // Both sides: an occluder is solid whichever way it's seen.
        primitive: wgpu::PrimitiveState {
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: None,
        multiview_mask: None,
        cache: None,
    });

    let depth = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("occlusion bake depth"),
        size: wgpu::Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let depth_view = depth.create_view(&Default::default());
    let pyramid = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("occlusion bake pyramid"),
        size: wgpu::Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: 1,
        },
        mip_level_count: levels,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R32Float,
        usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let level_view = |level: u32| {
        pyramid.create_view(&wgpu::TextureViewDescriptor {
            base_mip_level: level,
            mip_level_count: Some(1),
            ..Default::default()
        })
    };
    let level_views: Vec<wgpu::TextureView> = (0..levels).map(level_view).collect();
    let pyramid_view = pyramid.create_view(&Default::default());

    let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("occluders"),
        contents: if input.positions.is_empty() {
            &[0; 12]
        } else {
            bytemuck::cast_slice(input.positions)
        },
        usage: wgpu::BufferUsages::VERTEX,
    });
    let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("occluders"),
        contents: if input.indices.is_empty() {
            &[0; 4]
        } else {
            bytemuck::cast_slice(input.indices)
        },
        usage: wgpu::BufferUsages::INDEX,
    });
    let box_data: Vec<[f32; 8]> = input
        .boxes
        .iter()
        .map(|(lo, hi)| [lo.x, lo.y, lo.z, 0.0, hi.x, hi.y, hi.z, 0.0])
        .collect();
    let boxes = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("occludees"),
        contents: bytemuck::cast_slice(&box_data),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let seen_size = (POINTS_PER_BATCH * words * 4) as u64;
    let seen_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("occlusion bake seen"),
        size: seen_size,
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("occlusion bake readback"),
        size: seen_size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let faces = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("occlusion bake faces"),
        size: FACE_STRIDE * (POINTS_PER_BATCH * 6) as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let face_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &face_layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &faces,
                offset: 0,
                size: wgpu::BufferSize::new(80),
            }),
        }],
    });
    let first_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &first_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&depth_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&level_views[0]),
            },
        ],
    });
    let down_groups: Vec<wgpu::BindGroup> = level_views
        .windows(2)
        .map(|pair| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &down_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&pair[0]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&pair[1]),
                    },
                ],
            })
        })
        .collect();
    let test_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &test_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&pyramid_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: boxes.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: seen_buffer.as_entire_binding(),
            },
        ],
    });

    let proj = glam::camera::rh::proj::directx::perspective(
        std::f32::consts::FRAC_PI_2,
        1.0,
        input.near,
        input.far,
    );
    let groups = |n: u32| n.div_ceil(8);
    let mut out = Vec::with_capacity(input.points.len());
    for (b, batch) in input.points.chunks(POINTS_PER_BATCH).enumerate() {
        if !progress(b * POINTS_PER_BATCH, input.points.len()) {
            return Err("cancelled".to_owned());
        }
        // Each face's uniform.
        let mut uniforms = vec![0u8; (FACE_STRIDE as usize) * batch.len() * 6];
        for (k, p) in batch.iter().enumerate() {
            for (f, (dir, up)) in FACES.iter().enumerate() {
                let view_proj: Mat4 = proj * glam::camera::rh::view::look_to_mat4(*p, *dir, *up);
                let at = (k * 6 + f) * FACE_STRIDE as usize;
                let mut face = [0u8; 80];
                face[..64].copy_from_slice(bytemuck::cast_slice(&view_proj.to_cols_array()));
                let rest = [k as u32, words as u32, side, levels];
                face[64..].copy_from_slice(bytemuck::cast_slice(&rest));
                if let Some(dst) = uniforms.get_mut(at..at + 80) {
                    dst.copy_from_slice(&face);
                }
            }
        }
        queue.write_buffer(&faces, 0, &uniforms);
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.clear_buffer(&seen_buffer, 0, None);
        for slot in 0..batch.len() * 6 {
            let offset = [(slot as u64 * FACE_STRIDE) as u32];
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("occlusion bake depth"),
                    color_attachments: &[],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Clear(1.0),
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                if !input.indices.is_empty() {
                    pass.set_pipeline(&depth_pipeline);
                    pass.set_bind_group(0, &face_group, &offset);
                    pass.set_vertex_buffer(0, vertices.slice(..));
                    pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..input.indices.len() as u32, 0, 0..1);
                }
            }
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&first_pipeline);
            pass.set_bind_group(0, &face_group, &offset);
            pass.set_bind_group(1, &first_group, &[]);
            pass.dispatch_workgroups(groups(side), groups(side), 1);
            pass.set_pipeline(&down_pipeline);
            pass.set_bind_group(0, &face_group, &offset);
            for (level, group) in down_groups.iter().enumerate() {
                let size = (side >> (level + 1)).max(1);
                pass.set_bind_group(1, group, &[]);
                pass.dispatch_workgroups(groups(size), groups(size), 1);
            }
            pass.set_pipeline(&test_pipeline);
            pass.set_bind_group(0, &face_group, &offset);
            pass.set_bind_group(1, &test_group, &[]);
            pass.dispatch_workgroups((input.boxes.len() as u32).div_ceil(64), 1, 1);
        }
        encoder.copy_buffer_to_buffer(&seen_buffer, 0, &readback, 0, seen_size);
        let submitted = queue.submit([encoder.finish()]);
        readback.map_async(wgpu::MapMode::Read, .., |_| {});
        // Its own work only: run beside the editor, the device takes the editor's frames too.
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submitted),
                timeout: Some(std::time::Duration::from_secs(120)),
            })
            .map_err(|e| e.to_string())?;
        {
            let data = readback
                .get_mapped_range(..)
                .map_err(|e| format!("the results couldn't be read: {e:?}"))?;
            let all: &[u32] = bytemuck::cast_slice(&data);
            for k in 0..batch.len() {
                out.push(
                    all.get(k * words..(k + 1) * words)
                        .unwrap_or_default()
                        .to_vec(),
                );
            }
        }
        readback.unmap();
    }
    progress(input.points.len(), input.points.len());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A wall hides what's behind it, not what's in front or beside it, nor itself; nothing
    /// in the way, everything's seen; a box round the point is seen.
    #[test]
    fn what_a_wall_hides_is_not_seen() {
        let Some((device, queue, _gpu)) = crate::tests::device() else {
            return;
        };
        // A wall 4 wide and 4 tall at z = -5, facing the point at the origin.
        let positions = [
            [-2.0, -2.0, -5.0],
            [2.0, -2.0, -5.0],
            [2.0, 2.0, -5.0],
            [-2.0, 2.0, -5.0],
        ];
        let indices = [0, 1, 2, 0, 2, 3];
        let unit = |c: Vec3| (c - Vec3::splat(0.25), c + Vec3::splat(0.25));
        let boxes = [
            unit(Vec3::new(0.0, 0.0, -10.0)), // behind the wall
            unit(Vec3::new(0.0, 0.0, -3.0)),  // in front of it
            unit(Vec3::new(8.0, 0.0, -10.0)), // beside it
            unit(Vec3::new(0.0, 0.0, 10.0)),  // the other way
            (Vec3::new(-2.0, -2.0, -5.1), Vec3::new(2.0, 2.0, -4.9)), // the wall itself
            unit(Vec3::ZERO),                 // round the point
        ];
        let input = BakeInput {
            positions: &positions,
            indices: &indices,
            boxes: &boxes,
            points: &[Vec3::ZERO],
            near: 0.05,
            far: 1000.0,
            resolution: 64,
        };
        let sets = bake(&device, &queue, &input, &mut |_, _| true);
        let Ok(sets) = sets else {
            unreachable!("{:?}", sets.err());
        };
        let set = &sets[0];
        let got: Vec<bool> = (0..boxes.len()).map(|i| seen(set, i)).collect();
        assert_eq!(got, [false, true, true, true, true, true]);
        // Without the wall, everything.
        let open = BakeInput {
            indices: &[],
            ..input
        };
        let Ok(sets) = bake(&device, &queue, &open, &mut |_, _| true) else {
            unreachable!("baked");
        };
        assert!((0..boxes.len()).all(|i| seen(&sets[0], i)));
    }
}
