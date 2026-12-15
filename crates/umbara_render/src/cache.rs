//! What the GPU keeps between frames: meshes, textures and materials, each by key, dropped
//! when unused for a while.

use std::collections::HashMap;
use std::sync::Arc;

use umbara_assets::identity::{Same, all_same};
use umbara_assets::{ImageData, MeshData, TextureFilter, TextureImport, TextureWrap};

use crate::types::{Material, Shading, Surface, Texture, sampler_key};
use crate::util;

/// Unused this many frames: dropped.
const KEEP: u64 = 600;

/// What a mesh's triangles are told apart by.
fn triangles_hash(indices: &[u32]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    indices.hash(&mut h);
    h.finish()
}

pub(crate) struct GpuMesh {
    source: Same<MeshData>,
    /// The mesh's revision uploaded (skinned meshes change in place).
    revision: u64,
    vertex_count: usize,
    /// Its triangles as uploaded (a hash): a mesh changed in place with as many vertices and
    /// indices may join them differently.
    triangles: u64,
    /// Where its vertices and indices are in the mesh arena ([`crate::arena`]).
    pub slot: crate::arena::Slot,
    /// Its indices (three a triangle).
    pub count: u32,
    /// Its meshlets in the meshlet pool: a mesh whose vertices stay put (not skinned, no
    /// morph targets, never changed in place) drawn in parts by the GPU's culling.
    pub meshlets: Option<crate::meshlets::MeshletRange>,
    /// Its triangles' edges, each once (as lines), for the Wireframe debug view: made when
    /// it's first shown.
    pub edges: Option<(wgpu::Buffer, u32)>,
    last_used: u64,
    /// A level of detail (`key@L`) drawing its mesh's vertices (`key`'s, the same ones):
    /// only its indices are its own.
    shares: bool,
    /// Levels of detail drawing its vertices.
    sharers: u32,
}

/// The mesh a level of detail's key (`key@L`) simplifies.
fn lod_base(key: &str) -> Option<&str> {
    key.rsplit_once('@')
        .filter(|(_, l)| !l.is_empty() && l.bytes().all(|b| b.is_ascii_digit()))
        .map(|(b, _)| b)
}

struct GpuTexture {
    /// The image uploaded; a render texture's own number.
    source: TextureSource,
    /// The largest levels left out of it (see [`skipped_levels`]).
    reduction: u32,
    view: wgpu::TextureView,
    last_used: u64,
}

/// Where a texture's image came from.
enum TextureSource {
    Image(Same<ImageData>),
    External(usize),
}

pub(crate) struct GpuMaterial {
    /// The textures' images, to see when one changes.
    sources: Vec<Option<Same<ImageData>>>,
    pub group: wgpu::BindGroup,
    _buffers: Vec<wgpu::Buffer>,
    last_used: u64,
}

/// Position, normal (16 bits a component, signed and normalised), UV, tangent (as the
/// normal, its sign in the fourth), colour (8 bits a channel, linear), second UV, and the
/// skin's four joints and their weights (8 bits each; zero without a skin). The shaders read
/// the normal as three floats: the fourth component is left.
pub(crate) const VERTEX_STRIDE: u64 = 60;

pub(crate) fn vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    const ATTRS: [wgpu::VertexAttribute; 8] = wgpu::vertex_attr_array![
        0 => Float32x3, 1 => Snorm16x4, 2 => Float32x2, 3 => Snorm16x4, 4 => Unorm8x4,
        5 => Float32x2, 6 => Uint16x4, 7 => Unorm8x4
    ];
    wgpu::VertexBufferLayout {
        array_stride: VERTEX_STRIDE,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &ATTRS,
    }
}

/// The instance list: each instance's object (its slot in the objects buffer), as a vertex
/// attribute stepped per instance. A draw's `first_instance` picks its run of the list.
pub(crate) const INSTANCE_STRIDE: u64 = 4;

pub(crate) fn instance_layout() -> wgpu::VertexBufferLayout<'static> {
    const ATTRS: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![8 => Uint32];
    wgpu::VertexBufferLayout {
        array_stride: INSTANCE_STRIDE,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &ATTRS,
    }
}

/// A mesh's vertices as the GPU reads them ([`vertex_layout`]).
pub(crate) fn pack_vertices(mesh: &MeshData) -> Vec<u8> {
    let mut v: Vec<u8> = Vec::with_capacity(mesh.positions.len() * VERTEX_STRIDE as usize);
    let floats = |v: &mut Vec<u8>, f: &[f32]| {
        for x in f {
            v.extend_from_slice(&x.to_le_bytes());
        }
    };
    let snorm = |v: &mut Vec<u8>, f: &[f32]| {
        for k in 0..4 {
            let x = f.get(k).copied().unwrap_or(0.0);
            let x = if x.is_finite() {
                x.clamp(-1.0, 1.0)
            } else {
                0.0
            };
            v.extend_from_slice(&((x * 32767.0).round() as i16).to_le_bytes());
        }
    };
    for i in 0..mesh.positions.len() {
        floats(&mut v, &mesh.positions[i]);
        snorm(&mut v, mesh.normals.get(i).unwrap_or(&[0.0, 1.0, 0.0]));
        floats(&mut v, mesh.uvs.get(i).unwrap_or(&[0.0, 0.0]));
        snorm(
            &mut v,
            mesh.tangents.get(i).unwrap_or(&[1.0, 0.0, 0.0, 1.0]),
        );
        v.extend(
            mesh.color(i)
                .map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8),
        );
        floats(&mut v, &mesh.uv1(i));
        match (mesh.joints.get(i), mesh.weights.get(i)) {
            (Some(j), Some(w)) => {
                for x in j {
                    v.extend_from_slice(&x.to_le_bytes());
                }
                v.extend(w.map(|w| (w.clamp(0.0, 1.0) * 255.0).round() as u8));
            }
            _ => v.extend_from_slice(&[0; 12]),
        }
    }
    v
}

pub(crate) struct Caches {
    pub meshes: HashMap<String, GpuMesh>,
    /// Every mesh's vertices and indices, in shared buffers.
    pub arena: crate::arena::MeshArena,
    pub meshlets: crate::meshlets::MeshletPool,
    textures: HashMap<String, GpuTexture>,
    pub materials: HashMap<String, GpuMaterial>,
    samplers: HashMap<(TextureFilter, TextureWrap, u8, bool), wgpu::Sampler>,
    pub material_layout: wgpu::BindGroupLayout,
    white: wgpu::TextureView,
    flat_normal: wgpu::TextureView,
    black: wgpu::TextureView,
    /// 0.5, linear.
    gray: wgpu::TextureView,
    frame: u64,
    /// The texture quality: how many of their largest levels textures with mipmaps leave out
    /// (see [`Caches::set_texture_reduction`]).
    reduction: u32,
}

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn pixel(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    rgba: [u8; 4],
    srgb: bool,
) -> wgpu::TextureView {
    let format = if srgb {
        wgpu::TextureFormat::Rgba8UnormSrgb
    } else {
        wgpu::TextureFormat::Rgba8Unorm
    };
    let t = util::texture(
        device,
        "pixel",
        [1, 1],
        1,
        1,
        format,
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
    );
    queue.write_texture(
        t.as_image_copy(),
        &rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4),
            rows_per_image: Some(1),
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    util::view(&t)
}

impl Caches {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Caches {
        let material_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("material"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(PARAMS_SIZE as u64),
                    },
                    count: None,
                },
                texture_entry(1),
                texture_entry(2),
                texture_entry(3),
                texture_entry(4),
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                // Standard's layers map: its fifth texture (the view's eleven make sixteen,
                // all WebGPU allows a stage).
                texture_entry(6),
            ],
        });
        Caches {
            meshes: HashMap::new(),
            arena: crate::arena::MeshArena::new(device),
            meshlets: crate::meshlets::MeshletPool::new(device),
            textures: HashMap::new(),
            materials: HashMap::new(),
            samplers: HashMap::new(),
            material_layout,
            white: pixel(device, queue, [255; 4], true),
            flat_normal: pixel(device, queue, [128, 128, 255, 255], false),
            black: pixel(device, queue, [0, 0, 0, 255], true),
            gray: pixel(device, queue, [128, 128, 128, 255], false),
            frame: 0,
            reduction: 0,
        }
    }

    /// The texture quality: how many of their largest levels textures with mipmaps leave out
    /// (0 to 3: full size to an eighth).
    pub fn texture_reduction(&self) -> u32 {
        self.reduction
    }

    /// Sets [`Caches::texture_reduction`]. A change uploads textures again as they're next
    /// drawn, and makes the materials holding the old ones again.
    pub fn set_texture_reduction(&mut self, reduction: u32) {
        let reduction = reduction.min(3);
        if reduction == self.reduction {
            return;
        }
        self.reduction = reduction;
        self.textures
            .retain(|_, t| matches!(t.source, TextureSource::External(_)));
        self.materials.clear();
    }

    pub fn begin_frame(&mut self, frame: u64) {
        self.frame = frame;
    }

    /// Drops what hasn't been used for a while. (A mesh is used whenever a level of detail
    /// drawing its vertices is, so it's never dropped before them.)
    pub fn sweep(&mut self) {
        let f = self.frame;
        let old: Vec<String> = self
            .meshes
            .iter()
            .filter(|(_, m)| f - m.last_used >= KEEP)
            .map(|(k, _)| k.clone())
            .collect();
        for k in old {
            self.drop_mesh(&k);
        }
        self.textures.retain(|_, t| f - t.last_used < KEEP);
        self.materials.retain(|_, m| f - m.last_used < KEEP);
    }

    /// A mesh let go: its room given back, and the levels of detail drawing its vertices
    /// with it.
    fn drop_mesh(&mut self, key: &str) {
        let Some(m) = self.meshes.remove(key) else {
            return;
        };
        self.arena.free(m.slot);
        if let Some(r) = m.meshlets {
            self.meshlets.free(r);
        }
        if m.shares
            && let Some(b) = lod_base(key).and_then(|b| self.meshes.get_mut(b))
        {
            b.sharers = b.sharers.saturating_sub(1);
        }
        if m.sharers > 0 {
            self.drop_sharers(key);
        }
    }

    /// The levels of detail drawing `key`'s vertices let go (they're written again when next
    /// drawn).
    fn drop_sharers(&mut self, key: &str) {
        let lods: Vec<String> = self
            .meshes
            .iter()
            .filter(|(k, m)| m.shares && lod_base(k) == Some(key))
            .map(|(k, _)| k.clone())
            .collect();
        for k in lods {
            self.drop_mesh(&k);
        }
        if let Some(m) = self.meshes.get_mut(key) {
            m.sharers = 0;
        }
    }

    /// Where a level of detail (`key@L`) can draw its mesh's vertices: that mesh uploaded
    /// (as it is, put) with the same vertices.
    fn shared_slot(&self, key: &str, mesh: &MeshData) -> Option<crate::arena::Slot> {
        let b = self.meshes.get(lod_base(key)?)?;
        if b.shares || b.revision != 0 || mesh.revision != 0 || !mesh.morphs.is_empty() {
            return None;
        }
        let base = b.source.get()?;
        (b.vertex_count == mesh.positions.len() && base.same_vertices(mesh)).then_some(b.slot)
    }

    pub fn mesh(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        key: &str,
        mesh: &Arc<MeshData>,
    ) {
        let frame = self.frame;
        if let Some(m) = self.meshes.get_mut(key) {
            if m.source.is(mesh) && m.revision == mesh.revision {
                m.last_used = frame;
                // Its vertices' mesh kept while it's drawn.
                if m.shares
                    && let Some(b) = lod_base(key).and_then(|b| self.meshes.get_mut(b))
                {
                    b.last_used = frame;
                }
                return;
            }
            // The same vertices moved (a skinned mesh posed again): written over.
            if !m.shares
                && m.vertex_count == mesh.positions.len()
                && m.count as usize == mesh.indices.len()
                && !mesh.positions.is_empty()
            {
                let triangles = triangles_hash(&mesh.indices);
                let indices = (triangles != m.triangles)
                    .then(|| bytemuck::cast_slice::<u32, u8>(&mesh.indices));
                self.arena
                    .write(queue, m.slot, &pack_vertices(mesh), indices);
                if indices.is_some() {
                    m.triangles = triangles;
                    m.edges = None;
                }
                m.source = Same::of(mesh);
                m.revision = mesh.revision;
                m.last_used = frame;
                // Moved: its meshlets' bounds no longer hold. (New ones for a mesh that stays
                // put: a terrain tile sculpted, say.)
                if let Some(r) = m.meshlets.take() {
                    self.meshlets.free(r);
                }
                if mesh.revision == 0
                    && !mesh.is_skinned()
                    && !mesh.has_morphs()
                    && mesh.meshlets_fit()
                {
                    m.meshlets = self.meshlets.add(device, queue, &mesh.meshlets);
                }
                // Its levels of detail drew the old vertices.
                if m.sharers > 0 {
                    self.drop_sharers(key);
                }
                return;
            }
        }
        // Changed in size (or new): its old room given back, new room found.
        self.drop_mesh(key);
        let meshlets =
            (mesh.revision == 0 && !mesh.is_skinned() && !mesh.has_morphs() && mesh.meshlets_fit())
                .then(|| self.meshlets.add(device, queue, &mesh.meshlets))
                .flatten();
        let indices = mesh.indices.len() as u32;
        // A level of detail: its mesh's vertices drawn, if they can be.
        let shared = self
            .shared_slot(key, mesh)
            .and_then(|s| self.arena.alloc_indices(device, queue, s, indices));
        let slot = match shared {
            Some(slot) => {
                self.arena
                    .write(queue, slot, &[], Some(bytemuck::cast_slice(&mesh.indices)));
                if let Some(b) = lod_base(key).and_then(|b| self.meshes.get_mut(b)) {
                    b.sharers += 1;
                }
                slot
            }
            None => {
                let slot = self
                    .arena
                    .alloc(device, queue, mesh.positions.len() as u32, indices);
                let v = pack_vertices(mesh);
                self.arena
                    .write(queue, slot, &v, Some(bytemuck::cast_slice(&mesh.indices)));
                slot
            }
        };
        self.meshes.insert(
            key.to_owned(),
            GpuMesh {
                source: Same::of(mesh),
                revision: mesh.revision,
                vertex_count: mesh.positions.len(),
                triangles: triangles_hash(&mesh.indices),
                slot,
                count: mesh.indices.len() as u32,
                meshlets,
                edges: None,
                last_used: frame,
                shares: shared.is_some(),
                sharers: 0,
            },
        );
    }

    /// The mesh's edges as lines (see [`GpuMesh::edges`]), made if they aren't yet.
    pub fn mesh_edges(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        key: &str,
        mesh: &MeshData,
    ) {
        let Some(m) = self.meshes.get_mut(key) else {
            return;
        };
        if m.edges.is_some() {
            return;
        }
        let lines = edge_lines(&mesh.indices);
        let bytes: &[u8] = bytemuck::cast_slice(&lines);
        let b = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("edges"),
            size: (bytes.len() as u64).max(4),
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        if !bytes.is_empty() {
            queue.write_buffer(&b, 0, bytes);
        }
        m.edges = Some((b, lines.len() as u32));
    }

    fn sampler(&mut self, device: &wgpu::Device, import: &TextureImport) -> wgpu::Sampler {
        let key = sampler_key(import);
        self.samplers
            .entry(key)
            .or_insert_with(|| {
                let (filter, wrap, aniso, mips) = key;
                let address = match wrap {
                    TextureWrap::Repeat => wgpu::AddressMode::Repeat,
                    TextureWrap::Clamp => wgpu::AddressMode::ClampToEdge,
                    TextureWrap::Mirror => wgpu::AddressMode::MirrorRepeat,
                };
                let (mag, mip) = match filter {
                    TextureFilter::Point => {
                        (wgpu::FilterMode::Nearest, wgpu::MipmapFilterMode::Nearest)
                    }
                    TextureFilter::Bilinear => {
                        (wgpu::FilterMode::Linear, wgpu::MipmapFilterMode::Nearest)
                    }
                    TextureFilter::Trilinear => {
                        (wgpu::FilterMode::Linear, wgpu::MipmapFilterMode::Linear)
                    }
                };
                // Anisotropy needs linear filtering everywhere.
                let aniso = if filter == TextureFilter::Trilinear && mips {
                    u16::from(aniso.max(1))
                } else {
                    1
                };
                device.create_sampler(&wgpu::SamplerDescriptor {
                    label: Some("material"),
                    address_mode_u: address,
                    address_mode_v: address,
                    address_mode_w: address,
                    mag_filter: mag,
                    min_filter: mag,
                    mipmap_filter: mip,
                    anisotropy_clamp: aniso,
                    ..Default::default()
                })
            })
            .clone()
    }

    /// `t` on the GPU: at the texture quality (`reduced`: a material's or a particle's), or
    /// at its full size (a lightmap, the sky).
    fn texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        t: &Texture,
        reduced: bool,
    ) -> wgpu::TextureView {
        let frame = self.frame;
        let reduction = if reduced {
            skipped_levels(&t.image, &t.import, self.reduction)
        } else {
            0
        };
        if let Some(g) = self.textures.get_mut(&t.key)
            && match &g.source {
                TextureSource::External(_) => true,
                TextureSource::Image(s) => s.is(&t.image) && g.reduction == reduction,
            }
        {
            g.last_used = frame;
            return g.view.clone();
        }
        let view = upload(device, queue, &t.image, &t.import, reduction);
        self.textures.insert(
            t.key.clone(),
            GpuTexture {
                source: TextureSource::Image(Same::of(&t.image)),
                reduction,
                view: view.clone(),
                last_used: frame,
            },
        );
        view
    }

    /// Makes `key` the image `view` (a render texture, `id` telling one from another), for
    /// materials whose textures have that key.
    pub fn external_texture(&mut self, key: &str, view: &wgpu::TextureView, id: usize) {
        let changed = self
            .textures
            .get(key)
            .is_none_or(|g| !matches!(g.source, TextureSource::External(i) if i == id));
        self.textures.insert(
            key.to_owned(),
            GpuTexture {
                source: TextureSource::External(id),
                reduction: 0,
                view: view.clone(),
                last_used: self.frame,
            },
        );
        if changed {
            // Their bind groups hold the old image.
            self.materials.clear();
        }
    }

    /// The material's bind group, made (or made again, if a texture changed). A project
    /// shader's material needs its shader's `layout` (none: it isn't made).
    pub fn material(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        m: &Material,
        layout: Option<&wgpu::BindGroupLayout>,
    ) {
        if let Some(c) = &m.custom {
            if let Some(layout) = layout {
                self.custom_material(device, queue, m, c, layout);
            }
            return;
        }
        let maps = [
            &m.base_map,
            &m.mask_map,
            &m.normal_map,
            &m.emission_map,
            &m.layers_map,
        ];
        let images: Vec<Option<&Arc<ImageData>>> =
            maps.iter().map(|t| t.as_ref().map(|t| &t.image)).collect();
        let frame = self.frame;
        if let Some(g) = self.materials.get_mut(&m.key)
            && all_same(&g.sources, &images)
        {
            g.last_used = frame;
            for t in maps.iter().copied().flatten() {
                if let Some(x) = self.textures.get_mut(&t.key) {
                    x.last_used = frame;
                }
            }
            return;
        }
        let mut views = Vec::with_capacity(maps.len());
        for (i, t) in maps.iter().enumerate() {
            views.push(match t {
                Some(t) => self.texture(device, queue, t, true),
                None if i == 2 => self.flat_normal.clone(),
                None if i == 3 => self.black.clone(),
                None => self.white.clone(),
            });
        }
        let import = m
            .base_map
            .as_ref()
            .or(m.mask_map.as_ref())
            .or(m.normal_map.as_ref())
            .map(|t| t.import)
            .unwrap_or_default();
        let sampler = self.sampler(device, &import);
        let mut maps_bits = 0u32;
        for (i, t) in maps.iter().enumerate() {
            if t.is_some() {
                maps_bits |= 1 << i;
            }
        }
        let bytes = engine_params(m, maps_bits);
        let params = util::uniform(device, "material", bytes.len() as u64);
        queue.write_buffer(&params, 0, &bytes);
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("material"),
            layout: &self.material_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&views[0]),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&views[1]),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&views[2]),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&views[3]),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(&views[4]),
                },
            ],
        });
        self.materials.insert(
            m.key.clone(),
            GpuMaterial {
                sources: images.iter().map(|i| i.map(Same::of)).collect(),
                group,
                _buffers: vec![params],
                last_used: frame,
            },
        );
    }

    /// A project shader's material: the engine's settings, the properties, the textures (or
    /// their defaults) and a sampler, as its shader's layout has them.
    fn custom_material(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        m: &Material,
        c: &crate::custom::CustomMaterial,
        layout: &wgpu::BindGroupLayout,
    ) {
        let images: Vec<Option<&Arc<ImageData>>> = c
            .textures
            .iter()
            .map(|t| t.as_ref().map(|t| &t.image))
            .collect();
        let frame = self.frame;
        if let Some(g) = self.materials.get_mut(&m.key)
            && all_same(&g.sources, &images)
        {
            g.last_used = frame;
            for t in c.textures.iter().flatten() {
                if let Some(x) = self.textures.get_mut(&t.key) {
                    x.last_used = frame;
                }
            }
            return;
        }
        let mut views = Vec::with_capacity(c.textures.len());
        for (i, t) in c.textures.iter().enumerate() {
            use umbara_assets::shader::TextureDefault as D;
            views.push(match t {
                Some(t) => self.texture(device, queue, t, true),
                None => match crate::custom::default_texture(&c.shader, i) {
                    D::White => self.white.clone(),
                    D::Black => self.black.clone(),
                    D::Gray => self.gray.clone(),
                    D::Normal => self.flat_normal.clone(),
                },
            });
        }
        let import = c
            .textures
            .iter()
            .flatten()
            .map(|t| t.import)
            .next()
            .unwrap_or_default();
        let sampler = self.sampler(device, &import);
        let engine = engine_params(m, 0);
        let params = util::uniform(device, "material", engine.len() as u64);
        queue.write_buffer(&params, 0, &engine);
        let props = util::uniform(device, "material properties", c.props.len().max(16) as u64);
        queue.write_buffer(&props, 0, &c.props);
        let mut entries = vec![
            wgpu::BindGroupEntry {
                binding: 0,
                resource: params.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: props.as_entire_binding(),
            },
        ];
        for (i, v) in views.iter().enumerate() {
            entries.push(wgpu::BindGroupEntry {
                binding: 2 + i as u32,
                resource: wgpu::BindingResource::TextureView(v),
            });
        }
        entries.push(wgpu::BindGroupEntry {
            binding: 2 + views.len() as u32,
            resource: wgpu::BindingResource::Sampler(&sampler),
        });
        // Each texture's own sampler, as its import says (a default's: the default import).
        let own: Vec<wgpu::Sampler> = c
            .textures
            .iter()
            .map(|t| {
                let import = t.as_ref().map(|t| t.import).unwrap_or_default();
                self.sampler(device, &import)
            })
            .collect();
        for (i, s) in own.iter().enumerate() {
            entries.push(wgpu::BindGroupEntry {
                binding: 3 + (views.len() + i) as u32,
                resource: wgpu::BindingResource::Sampler(s),
            });
        }
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("custom material"),
            layout,
            entries: &entries,
        });
        self.materials.insert(
            m.key.clone(),
            GpuMaterial {
                sources: images.iter().map(|i| i.map(Same::of)).collect(),
                group,
                _buffers: vec![params, props],
                last_used: frame,
            },
        );
    }

    /// An image for a texture the renderer uses itself (the sky's HDRI, the lightmap), at its
    /// full size.
    pub fn plain_texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        t: &Texture,
    ) -> wgpu::TextureView {
        self.texture(device, queue, t, false)
    }

    /// A picture drawn in the scene outside a material (a particle system's, a decal's), at
    /// the texture quality, as materials' are: the same image as a material's map is then the
    /// same upload, not one at each size taking the other's place every frame.
    pub fn scene_texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        t: &Texture,
    ) -> wgpu::TextureView {
        self.texture(device, queue, t, true)
    }

    /// How `t` is sampled, as its import settings say (filtering, wrapping).
    pub fn texture_sampler(&mut self, device: &wgpu::Device, t: &Texture) -> wgpu::Sampler {
        self.sampler(device, &t.import)
    }
}

/// The engine's part of a material's uniform (`MaterialParams`): its colours and numbers (for
/// Standard), tiling, cutoff and flags (for every shader).
fn engine_params(m: &Material, maps_bits: u32) -> Vec<u8> {
    let mut flags = 0u32;
    if m.specular_highlights {
        flags |= 1;
    }
    if m.reflections {
        flags |= 2;
    }
    if m.shading == Shading::Unlit {
        flags |= 4;
    }
    match m.surface {
        Surface::Opaque => {}
        Surface::Cutout => flags |= 8,
        Surface::Transparent => flags |= 16,
        Surface::Fade => flags |= 32,
        Surface::Additive => flags |= 128,
    }
    if m.normal_map.as_ref().is_some_and(|t| {
        t.image
            .bc
            .as_ref()
            .is_some_and(|b| b.format == umbara_assets::BcFormat::Bc5)
    }) {
        flags |= 64;
    }
    if !m.vertex_colors {
        flags |= 256;
    }
    if m.vertex_emission && m.vertex_colors {
        flags |= 1024;
    }
    let sss = m.subsurface.filter(|_| m.shading == Shading::Standard);
    if sss.is_some() {
        flags |= 512;
    }
    // Standard's layers (a project shader's material has none).
    let standard = m.shading == Shading::Standard && m.custom.is_none();
    let layers = if standard {
        m.layers
    } else {
        crate::Layers::default()
    };
    flags |= layers.flags();
    let mut data: Vec<f32> = Vec::with_capacity(PARAMS_SIZE / 4);
    data.extend_from_slice(&m.base_color);
    data.extend_from_slice(&[m.emission[0], m.emission[1], m.emission[2], m.normal_scale]);
    data.extend_from_slice(&[m.metallic, m.smoothness, m.occlusion, m.cutoff]);
    data.extend_from_slice(&[m.tiling[0], m.tiling[1], m.offset[0], m.offset[1]]);
    let mut bytes = util::f32s(&data).to_vec();
    bytes.extend_from_slice(bytemuck::cast_slice(&[maps_bits, flags, 0u32, 0u32]));
    let s = sss.unwrap_or(crate::Subsurface {
        color: [0.0; 3],
        spread: 0.0,
        thickness: 1.0,
    });
    let [r, g, b] = s.color;
    let more = [r, g, b, s.spread, s.thickness, 0.0, 0.0, 0.0];
    bytes.extend_from_slice(util::f32s(&more));
    bytes.extend_from_slice(util::f32s(&layers.params()));
    debug_assert_eq!(bytes.len(), PARAMS_SIZE);
    bytes
}

/// The size of the engine's part of a material's uniform (`MaterialParams`), in bytes.
pub(crate) const PARAMS_SIZE: usize = 112 + crate::layers::PARAMS_FLOATS * 4;

/// A texture on the GPU, with its mips: block-compressed if it came so (and the GPU reads
/// it), RGBA otherwise; sRGB for colours, linear for data.
///
/// `skip` of its largest levels are left out (see [`skipped_levels`]): its next is its size.
pub(crate) fn upload(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    image: &ImageData,
    import: &TextureImport,
    skip: u32,
) -> wgpu::TextureView {
    if let Some(bc) = &image.bc {
        if device
            .features()
            .contains(wgpu::Features::TEXTURE_COMPRESSION_BC)
        {
            let levels = bc_levels(bc, import);
            return util::view(&bc_texture(
                device,
                queue,
                [image.width, image.height],
                bc,
                levels,
                skip as usize,
            ));
        }
        return upload(device, queue, &image.decoded(), import, skip);
    }
    let (w, h) = (image.width.max(1), image.height.max(1));
    if image.is_hdr() {
        return util::view(&hdr_texture(device, queue, image));
    }
    let ok = image.rgba.len() as u64 == u64::from(w) * u64::from(h) * 4;
    let mips = if ok && import.mipmaps {
        // A colour picture's averaged as the eye sees it; data (normals, masks) as it is.
        image.mips_for(import.kind)
    } else {
        Vec::new()
    };
    // The levels sent: from the largest the texture quality keeps.
    let skip = (skip as usize).min(mips.len());
    let levels: Vec<&ImageData> = std::iter::once(image)
        .chain(mips.iter())
        .skip(skip)
        .collect();
    let (w, h) = match levels.first() {
        Some(l) if skip > 0 => (l.width.max(1), l.height.max(1)),
        _ => (w, h),
    };
    let format = if import.srgb() {
        wgpu::TextureFormat::Rgba8UnormSrgb
    } else {
        wgpu::TextureFormat::Rgba8Unorm
    };
    let texture = util::texture(
        device,
        "image",
        [w, h],
        1,
        levels.len().max(1) as u32,
        format,
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
    );
    if ok {
        for (level, img) in levels.iter().enumerate() {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: level as u32,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &img.rgba,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(img.width * 4),
                    rows_per_image: Some(img.height),
                },
                wgpu::Extent3d {
                    width: img.width,
                    height: img.height,
                    depth_or_array_layers: 1,
                },
            );
        }
    }
    util::view(&texture)
}

/// An HDR image as half floats, its values kept (the sky reads its full size).
fn hdr_texture(device: &wgpu::Device, queue: &wgpu::Queue, image: &ImageData) -> wgpu::Texture {
    let (w, h) = (image.width.max(1), image.height.max(1));
    let texture = util::texture(
        device,
        "image (hdr)",
        [w, h],
        1,
        1,
        wgpu::TextureFormat::Rgba16Float,
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
    );
    if image.hdr.len() as u64 == u64::from(w) * u64::from(h) * 4 {
        let bytes: &[u8] = bytemuck::cast_slice(&image.hdr);
        queue.write_texture(
            texture.as_image_copy(),
            bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 8),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
    }
    texture
}

/// How many of an image's largest levels the texture quality leaves out (`reduction`, 0 to
/// 3): none without mipmaps (the interface's pictures), in a lookup table or an HDR image;
/// no more than it has levels below; a compressed image's only while its size stays whole
/// blocks of 4 (as the GPU takes them).
pub(crate) fn skipped_levels(image: &ImageData, import: &TextureImport, reduction: u32) -> u32 {
    use umbara_assets::material::TextureKind;
    if reduction == 0 || !import.mipmaps || import.kind == TextureKind::Lookup || image.is_hdr() {
        return 0;
    }
    let below = match &image.bc {
        Some(bc) => bc.levels.len().saturating_sub(1) as u32,
        None => image.mip_levels().saturating_sub(1),
    };
    let mut skip = 0;
    while skip < reduction.min(below) {
        let (w, h) = (image.width >> (skip + 1), image.height >> (skip + 1));
        if w == 0 || h == 0 || (image.bc.is_some() && (w % 4 != 0 || h % 4 != 0)) {
            break;
        }
        skip += 1;
    }
    skip
}

/// How many of a compressed image's levels go to the GPU: all its mips, or (its import
/// settings wanting none, as an uncompressed one gets) its full size only.
fn bc_levels(bc: &umbara_assets::BcImage, import: &TextureImport) -> usize {
    if import.mipmaps {
        bc.levels.len().max(1)
    } else {
        1
    }
}

/// A block-compressed image's `levels` on the GPU, from level `first` (its size `size`
/// halved as many times).
fn bc_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    size: [u32; 2],
    bc: &umbara_assets::BcImage,
    levels: usize,
    first: usize,
) -> wgpu::Texture {
    let levels = levels.clamp(1, bc.levels.len().max(1));
    let first = first.min(levels - 1);
    let levels = levels - first;
    let (width, height) = ((size[0] >> first).max(1), (size[1] >> first).max(1));
    use umbara_assets::BcFormat;
    let format = match (bc.format, bc.linear) {
        (BcFormat::Bc1, false) => wgpu::TextureFormat::Bc1RgbaUnormSrgb,
        (BcFormat::Bc1, true) => wgpu::TextureFormat::Bc1RgbaUnorm,
        (BcFormat::Bc3, false) => wgpu::TextureFormat::Bc3RgbaUnormSrgb,
        (BcFormat::Bc3, true) => wgpu::TextureFormat::Bc3RgbaUnorm,
        (BcFormat::Bc5, _) => wgpu::TextureFormat::Bc5RgUnorm,
        (BcFormat::Bc7, false) => wgpu::TextureFormat::Bc7RgbaUnormSrgb,
        (BcFormat::Bc7, true) => wgpu::TextureFormat::Bc7RgbaUnorm,
        (BcFormat::Bc6h, _) => wgpu::TextureFormat::Bc6hRgbUfloat,
    };
    let texture = util::texture(
        device,
        "image (compressed)",
        [width, height],
        1,
        levels as u32,
        format,
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
    );
    for (level, data) in bc.levels.iter().skip(first).take(levels).enumerate() {
        let (w, h) = ((width >> level).max(1), (height >> level).max(1));
        let (bw, bh) = (w.div_ceil(4), h.div_ceil(4));
        if data.len() < (bw * bh * bc.block_bytes()) as usize {
            break;
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: level as u32,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bw * bc.block_bytes()),
                rows_per_image: Some(bh),
            },
            wgpu::Extent3d {
                width: bw * 4,
                height: bh * 4,
                depth_or_array_layers: 1,
            },
        );
    }
    texture
}
/// Triangles' edges as pairs of indices, each edge once (in the order they first come).
pub(crate) fn edge_lines(indices: &[u32]) -> Vec<u32> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for t in indices.as_chunks::<3>().0 {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            if seen.insert((a.min(b), a.max(b))) {
                out.extend([a, b]);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    /// A normal map's or mask's smaller levels average its values as they are, a colour
    /// picture's as the eye sees them (through the sRGB curve), as the texture's format reads
    /// them.
    #[test]
    fn data_textures_mip_as_they_are_read() {
        use umbara_assets::material::TextureKind;
        let Some((device, queue, _gpu)) = crate::tests::device() else {
            return;
        };
        // Half black, half white: its last level is their mean.
        let image = ImageData {
            width: 2,
            height: 1,
            rgba: vec![0, 0, 0, 255, 255, 255, 255, 255],
            ..Default::default()
        };
        let last = |kind: TextureKind| {
            let import = TextureImport {
                kind,
                ..Default::default()
            };
            let view = upload(&device, &queue, &image, &import, 0);
            let texture = view.texture();
            assert_eq!(texture.mip_level_count(), 2);
            let mut levels = image.mips_for(kind);
            let Some(l) = levels.pop() else {
                unreachable!("a level below")
            };
            l.rgba[0]
        };
        let (color, data) = (last(TextureKind::Color), last(TextureKind::Data));
        assert_eq!(data, 128, "the mean of 0 and 255");
        assert!(color > 180, "brighter as the eye's mean: {color}");
        assert_eq!(
            image.mips_for(TextureKind::Color)[0].rgba,
            image.mips()[0].rgba
        );
    }

    use super::*;

    /// A mesh changed in place with as many vertices and indices but joined otherwise (a
    /// reimport, an edited procedural mesh) is drawn with its new triangles.
    #[test]
    fn meshes_changed_in_place_take_their_new_triangles() {
        let Some((device, queue, _gpu)) = crate::tests::device() else {
            return;
        };
        let mut caches = Caches::new(&device, &queue);
        let quad = |indices: Vec<u32>| {
            Arc::new(MeshData::new(
                vec![[0.0; 3], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]],
                None,
                None,
                indices,
            ))
        };
        let a = quad(vec![0, 1, 2, 0, 2, 3]);
        caches.mesh(&device, &queue, "quad", &a);
        let b = quad(vec![0, 1, 3, 1, 2, 3]);
        caches.mesh(&device, &queue, "quad", &b);
        let m = &caches.meshes["quad"];
        assert_eq!(
            m.triangles,
            triangles_hash(&b.indices),
            "its indices written too"
        );
        assert!(m.edges.is_none());
    }

    /// Meshes share the arena's pages; one that changes size moves to new room (its old room
    /// given back), and one dropped from the cache gives its room back.
    #[test]
    fn meshes_take_and_give_back_arena_room() {
        let Some((device, queue, _gpu)) = crate::tests::device() else {
            return;
        };
        let mut caches = Caches::new(&device, &queue);
        let strip = |n: u32| {
            Arc::new(MeshData::new(
                (0..n).map(|i| [i as f32, 0.0, 0.0]).collect(),
                None,
                None,
                (0..n - 2).flat_map(|i| [i, i + 1, i + 2]).collect(),
            ))
        };
        caches.mesh(&device, &queue, "a", &strip(10));
        caches.mesh(&device, &queue, "b", &strip(20));
        let (a, b) = (caches.meshes["a"].slot, caches.meshes["b"].slot);
        assert_eq!((a.page, b.page), (0, 0), "one page shared");
        assert_eq!((b.first_vertex, b.first_index), (10, 24));
        assert_eq!(caches.arena.used(), (30, 24 + 54));
        // Grown: moved past b, a's old room free.
        caches.mesh(&device, &queue, "a", &strip(12));
        let a2 = caches.meshes["a"].slot;
        assert_eq!((a2.first_vertex, a2.vertex_count), (30, 12));
        assert_eq!(caches.arena.used(), (32, 30 + 54));
        // Unused long enough: dropped, its room free.
        caches.begin_frame(KEEP + 1);
        caches.mesh(&device, &queue, "b", &strip(20));
        caches.sweep();
        assert!(!caches.meshes.contains_key("a"));
        assert_eq!(caches.arena.used(), (20, 54));
    }

    /// A vertex in 60 bytes: its normal and tangent 16 bits a component, as near as that
    /// holds them (the tangent's sign exactly).
    #[test]
    fn vertices_keep_normals_in_sixteen_bits() {
        let len = (0.3f32 * 0.3 + 0.5 * 0.5 + 0.81 * 0.81).sqrt();
        let n = [0.3 / len, -0.5 / len, 0.81 / len];
        let mut mesh = MeshData::new(vec![[1.0, 2.0, 3.0]], Some(vec![n]), None, Vec::new());
        mesh.tangents = vec![[0.0, 0.0, 1.0, -1.0]];
        let v = pack_vertices(&mesh);
        assert_eq!(v.len() as u64, VERTEX_STRIDE);
        let snorm = |at: usize| -> Vec<f32> {
            (0..4)
                .map(|k| {
                    f32::from(i16::from_le_bytes([v[at + 2 * k], v[at + 2 * k + 1]])) / 32767.0
                })
                .collect()
        };
        let normal = snorm(12);
        for k in 0..3 {
            assert!((normal[k] - n[k]).abs() < 1e-4, "{normal:?}");
        }
        assert_eq!(snorm(28), vec![0.0, 0.0, 1.0, -1.0]);
    }

    /// A level of detail draws its mesh's vertices: only its indices take room. Its mesh is
    /// kept while it's drawn; a mesh changed lets its levels go (written again when drawn),
    /// and a level with other vertices has its own.
    #[test]
    fn levels_of_detail_draw_their_mesh_vertices() {
        let Some((device, queue, _gpu)) = crate::tests::device() else {
            return;
        };
        let mut caches = Caches::new(&device, &queue);
        let Some(ball) = umbara_assets::mesh::builtin("sphere") else {
            unreachable!("a built-in sphere")
        };
        let lod = Arc::new(ball.lod(1));
        let (v, i) = (ball.positions.len() as u32, ball.indices.len() as u32);
        caches.mesh(&device, &queue, "ball", &ball);
        caches.mesh(&device, &queue, "ball@1", &lod);
        let (b, l) = (caches.meshes["ball"].slot, caches.meshes["ball@1"].slot);
        assert_eq!(
            (l.page, l.first_vertex),
            (b.page, b.first_vertex),
            "its vertices"
        );
        assert_eq!(
            caches.arena.used(),
            (u64::from(v), u64::from(i) + lod.indices.len() as u64),
            "only its indices added"
        );
        assert_eq!(caches.meshes["ball"].sharers, 1);
        // Only the level drawn for a while: its mesh kept with it.
        caches.begin_frame(KEEP + 1);
        caches.mesh(&device, &queue, "ball@1", &lod);
        caches.sweep();
        assert!(caches.meshes.contains_key("ball"));
        // The mesh changed: the level let go with its old vertices, then drawn again.
        let mut moved = (*ball).clone();
        moved.positions.push([0.0; 3]);
        caches.mesh(&device, &queue, "ball", &Arc::new(moved));
        assert!(!caches.meshes.contains_key("ball@1"));
        caches.mesh(&device, &queue, "ball@1", &lod);
        let l = caches.meshes["ball@1"].slot;
        assert_eq!(l.vertex_count, v, "other vertices: its own");
        // Both gone: all the room back.
        caches.begin_frame(3 * KEEP);
        caches.sweep();
        assert_eq!(caches.arena.used(), (0, 0));
    }

    /// The texture quality leaves out an image's largest levels: as many as it asks while
    /// there are levels below, none without mipmaps, in a lookup table or an HDR image, and a
    /// compressed image's only while its size stays whole blocks.
    #[test]
    fn texture_quality_leaves_out_the_largest_levels() {
        use umbara_assets::material::TextureKind;
        let image = |w: u32, h: u32| ImageData {
            width: w,
            height: h,
            rgba: vec![255; (w * h * 4) as usize],
            ..Default::default()
        };
        let import = TextureImport::default();
        let big = image(256, 128);
        assert_eq!(skipped_levels(&big, &import, 0), 0);
        assert_eq!(skipped_levels(&big, &import, 3), 3);
        assert_eq!(
            skipped_levels(&image(2, 2), &import, 3),
            1,
            "only 1×1 below"
        );
        let flat = TextureImport {
            mipmaps: false,
            ..Default::default()
        };
        assert_eq!(
            skipped_levels(&big, &flat, 3),
            0,
            "the interface's pictures"
        );
        let lut = TextureImport {
            kind: TextureKind::Lookup,
            ..Default::default()
        };
        assert_eq!(skipped_levels(&big, &lut, 3), 0);
        // 40×40 in blocks: 20×20 is whole blocks of 4, 10×10 isn't, so it stops at one.
        let bc = ImageData {
            width: 40,
            height: 40,
            bc: Some(Arc::new(umbara_assets::BcImage {
                levels: vec![vec![0; 800], vec![0; 200], vec![0; 72], vec![0; 32]],
                ..Default::default()
            })),
            ..Default::default()
        };
        assert_eq!(skipped_levels(&bc, &import, 3), 1);
    }

    /// Uploaded at a lower quality, a texture is as much smaller, with as many fewer levels;
    /// changing the quality drops the textures (and the materials holding them) to upload
    /// again.
    #[test]
    fn textures_upload_smaller_at_a_lower_quality() {
        let Some((device, queue, _gpu)) = crate::tests::device() else {
            return;
        };
        let image = ImageData {
            width: 64,
            height: 32,
            rgba: vec![200; 64 * 32 * 4],
            ..Default::default()
        };
        let import = TextureImport::default();
        let full = upload(&device, &queue, &image, &import, 0);
        let quarter = upload(&device, &queue, &image, &import, 2);
        let (f, q) = (full.texture(), quarter.texture());
        assert_eq!((f.width(), f.height(), f.mip_level_count()), (64, 32, 7));
        assert_eq!((q.width(), q.height(), q.mip_level_count()), (16, 8, 5));
        let mut caches = Caches::new(&device, &queue);
        let t = Texture {
            key: "t".to_owned(),
            image: Arc::new(image),
            import,
        };
        let view = caches.texture(&device, &queue, &t, true);
        assert_eq!(view.texture().width(), 64);
        caches.set_texture_reduction(1);
        assert!(caches.textures.is_empty(), "to upload again");
        let view = caches.texture(&device, &queue, &t, true);
        assert_eq!(view.texture().width(), 32);
        // A particle's or decal's picture: the material's upload, not one at its full size.
        let view = caches.scene_texture(&device, &queue, &t);
        assert_eq!(view.texture().width(), 32);
        assert_eq!(caches.texture_reduction(), 1);
        assert_eq!(
            caches.plain_texture(&device, &queue, &t).texture().width(),
            64,
            "the sky's"
        );
    }

    /// A compressed texture without mips (pixel art, an interface's) is uploaded without
    /// them, as it is uncompressed in the editor.
    #[test]
    fn compressed_textures_keep_their_mips_as_their_settings_say() {
        let bc = umbara_assets::BcImage {
            levels: vec![vec![0; 128], vec![0; 32], vec![0; 8]],
            ..Default::default()
        };
        let mut import = TextureImport::default();
        assert_eq!(bc_levels(&bc, &import), 3);
        import.mipmaps = false;
        assert_eq!(bc_levels(&bc, &import), 1);
    }
}
