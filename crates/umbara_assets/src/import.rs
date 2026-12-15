//! Reading asset files: images (PNG, JPEG…) and models: glTF (`.gltf` with its files, or
//! `.glb`), FBX (binary or ASCII) and OBJ (with its `.mtl`). FBX and OBJ go through ufbx, which
//! turns them Y-up and in meters, as glTF is.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use glam::{Mat4, Quat, Vec3};

use serde::{Deserialize, Serialize};

use crate::{TextureFilter, TextureWrap};

use crate::material::{MaterialData, SurfaceMode, TextureKind};
use crate::mesh::{ImageData, MeshData};

/// An image file, decoded to RGBA; `.hdr` and `.exr` ones (and floating-point `.dds`, 32-bit
/// `.psd`) keep their high dynamic range. Of a Photoshop file, its merged image.
pub fn load_image(path: &Path) -> Result<ImageData, String> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if ext == "dds" {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        return decode_dds(&bytes).map_err(|e| format!("{}: {e}", path.display()));
    }
    if ext == "cube" {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        return crate::lut::parse_cube(&text).map_err(|e| format!("{}: {e}", path.display()));
    }
    if ext == "svg" {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        return crate::svg::decode(&bytes).map_err(|e| format!("{}: {e}", path.display()));
    }
    if ext == "psd" || ext == "psb" {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        return crate::psd::decode(&bytes)
            .map(from_dynamic)
            .map_err(|e| format!("{}: {e}", path.display()));
    }
    if ext == "tga" {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        if crate::tga::is_color_mapped(&bytes) {
            return crate::tga::decode(&bytes)
                .map(from_dynamic)
                .map_err(|e| format!("{}: {e}", path.display()));
        }
    }
    if ext == "tif" || ext == "tiff" {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        // Its fourth channel, its meaning unspecified: alpha.
        let as_alpha = crate::tiff::extra_sample_as_alpha(&bytes);
        let img = image::load_from_memory_with_format(
            as_alpha.as_deref().unwrap_or(&bytes),
            image::ImageFormat::Tiff,
        )
        .map_err(|e| format!("{}: {e}", path.display()))?;
        return Ok(from_dynamic(img));
    }
    let img = image::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(from_dynamic(img))
}

/// Whether `bytes` are a DDS file.
pub fn is_dds(bytes: &[u8]) -> bool {
    bytes.starts_with(b"DDS ")
}

/// A DDS file's first image (of a cube map or array, the first face), its top level decoded:
/// floating-point formats (BC6H, half and full floats) as HDR, the rest as 8-bit RGBA.
pub fn decode_dds(bytes: &[u8]) -> Result<ImageData, String> {
    use image_dds::ImageFormat as F;
    let dds = image_dds::ddsfile::Dds::read(std::io::Cursor::new(bytes))
        .map_err(|e| format!("not a DDS file ({e})"))?;
    let surface = image_dds::Surface::from_dds(&dds).map_err(|e| e.to_string())?;
    let hdr = matches!(
        surface.image_format,
        F::BC6hRgbUfloat
            | F::BC6hRgbSfloat
            | F::Rgba16Float
            | F::Rgba32Float
            | F::R16Float
            | F::Rg16Float
            | F::R32Float
            | F::Rg32Float
            | F::Rgb32Float
    );
    if hdr {
        let f = surface
            .decode_layers_mipmaps_rgbaf32(0..1, 0..1)
            .map_err(|e| e.to_string())?;
        return Ok(ImageData::from_hdr(f.width, f.height, &f.data));
    }
    let s = surface
        .decode_layers_mipmaps_rgba8(0..1, 0..1)
        .map_err(|e| e.to_string())?;
    Ok(ImageData {
        width: s.width,
        height: s.height,
        rgba: s.data,
        bc: None,
        hdr: Vec::new(),
    })
}

/// A decoded image as [`ImageData`]: floating-point ones as HDR, the rest as 8-bit RGBA.
pub fn from_dynamic(img: image::DynamicImage) -> ImageData {
    use image::DynamicImage as D;
    if matches!(img, D::ImageRgb32F(_) | D::ImageRgba32F(_)) {
        let f = img.to_rgba32f();
        return ImageData::from_hdr(f.width(), f.height(), f.as_raw());
    }
    let rgba = img.to_rgba8();
    ImageData {
        width: rgba.width(),
        height: rgba.height(),
        rgba: rgba.into_raw(),
        bc: None,
        hdr: Vec::new(),
    }
}

/// A model: its meshes (one per glTF primitive, or per FBX/OBJ material), images and node
/// tree.
#[derive(Debug, Default)]
pub struct ModelData {
    pub meshes: Vec<ModelMesh>,
    pub images: Vec<Arc<ImageData>>,
    /// What each image holds (colour, normals, a mask), for how it's sampled.
    pub image_kinds: Vec<TextureKind>,
    pub nodes: Vec<ModelNode>,
    /// The nodes of the model's scene, at the top.
    pub roots: Vec<usize>,
    /// Skeletons skinned meshes move with.
    pub skins: Vec<ModelSkin>,
    /// Animations of the model's nodes (its bones, for characters).
    pub animations: Vec<ModelAnimation>,
    /// The files it was read from besides its own (a glTF's buffers and images, an OBJ's
    /// materials, an FBX's textures): when one changes, the model is imported again.
    pub sources: Vec<PathBuf>,
    /// How each image is sampled, as the file says (glTF's samplers); missing: smooth and
    /// repeating.
    pub image_samplers: Vec<(TextureFilter, TextureWrap)>,
    /// What didn't come in as the file has it (an image that couldn't be read, lines and
    /// points left out), to tell when it's imported.
    pub warnings: Vec<String>,
}

/// A skeleton: the nodes that are its bones, and where each was when the mesh was bound to
/// it (the inverse of its global matrix then).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelSkin {
    pub name: String,
    pub joints: Vec<usize>,
    pub inverse_bind: Vec<Mat4>,
}

/// An animation in a model file: keys for its nodes' positions, rotations and scales.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelAnimation {
    pub name: String,
    pub channels: Vec<ModelChannel>,
}

/// One node's position, rotation or scale over time.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelChannel {
    pub node: usize,
    pub property: ChannelProperty,
    /// Seconds.
    pub times: Vec<f32>,
    /// A value per time: x, y, z (and w for rotations, a quaternion).
    pub values: Vec<[f32; 4]>,
    /// Held until the next key rather than interpolated.
    pub step: bool,
}

impl ModelChannel {
    /// Its value at `t` seconds: the keys around it mixed (rotations along the shorter way),
    /// or held (stepped), the first before its first key and the last after its last.
    pub fn sample(&self, t: f32) -> [f32; 4] {
        let Some(&first) = self.values.first() else {
            return [0.0, 0.0, 0.0, 1.0];
        };
        let Some(i) = self.times.iter().position(|&k| k > t) else {
            return *self.values.last().unwrap_or(&first);
        };
        if i == 0 {
            return first;
        }
        let (a, b) = (self.values[i - 1], self.values[i]);
        if self.step {
            return a;
        }
        let (ta, tb) = (self.times[i - 1], self.times[i]);
        let f = if tb > ta { (t - ta) / (tb - ta) } else { 0.0 };
        if self.property == ChannelProperty::Rotation {
            return Quat::from_array(a).slerp(Quat::from_array(b), f).to_array();
        }
        std::array::from_fn(|k| a[k] + (b[k] - a[k]) * f)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelProperty {
    Translation,
    Rotation,
    Scale,
    /// The weight of morph target N of the node's meshes (values' first number).
    Weight(u16),
}

impl ModelAnimation {
    /// `start` to `end` seconds of it, from 0, under `name`: each channel's keys in between,
    /// and its values at both ends (so it starts and ends exactly there).
    pub fn cut(&self, name: &str, start: f32, end: f32) -> ModelAnimation {
        let (start, end) = (start.max(0.0), end.max(start.max(0.0)));
        let channels = self
            .channels
            .iter()
            .map(|c| {
                let mut times = vec![0.0];
                let mut values = vec![c.sample(start)];
                for (t, v) in c.times.iter().zip(&c.values) {
                    if *t > start && *t < end {
                        times.push(t - start);
                        values.push(*v);
                    }
                }
                if end > start {
                    times.push(end - start);
                    values.push(c.sample(end));
                }
                ModelChannel {
                    node: c.node,
                    property: c.property,
                    times,
                    values,
                    step: c.step,
                }
            })
            .collect();
        ModelAnimation {
            name: name.to_owned(),
            channels,
        }
    }

    /// How long it lasts: its last key.
    pub fn length(&self) -> f32 {
        self.channels
            .iter()
            .filter_map(|c| c.times.last())
            .fold(0.0, |a, &b| a.max(b))
    }
}

#[derive(Debug)]
pub struct ModelMesh {
    pub name: String,
    pub data: Arc<MeshData>,
    /// The material's base colour (linear RGBA, as glTF stores it).
    pub color: [f32; 4],
    /// Its base colour texture, an index into `images`.
    pub texture: Option<usize>,
    /// The rest of its material.
    pub material: ModelMaterial,
}

/// A model mesh's material beyond its colour, as the file has it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelMaterial {
    /// Its name in the file (`Material N` for an unnamed glTF one).
    pub name: String,
    /// A material of the project in its place (the model's import settings remap it).
    pub remap: Option<String>,
    pub metallic: f32,
    pub roughness: f32,
    /// Linear light.
    pub emission: [f32; 3],
    /// Indices into the model's images.
    pub normal_map: Option<usize>,
    pub normal_scale: f32,
    /// Made from the file's metallic/roughness and occlusion maps: R metallic, G occlusion,
    /// A smoothness.
    pub mask_map: Option<usize>,
    pub emission_map: Option<usize>,
    pub surface: SurfaceMode,
    pub cutoff: f32,
    pub double_sided: bool,
    /// Not lit (glTF's `KHR_materials_unlit`): the Unlit shader.
    pub unlit: bool,
    /// Its textures' coordinates, scaled then moved (glTF's `KHR_texture_transform`).
    pub tiling: [f32; 2],
    pub offset: [f32; 2],
    /// Standard's optional layers, as glTF's `KHR_materials_*` extensions have them.
    pub layers: ModelLayers,
    /// Made from the file's clearcoat, clearcoat roughness, transmission and thickness maps:
    /// R clearcoat, G clearcoat smoothness, B transmission, A thickness.
    pub layers_map: Option<usize>,
}

/// A model material's optional layers (each `None` when off), in linear light.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelLayers {
    /// Strength and smoothness (`KHR_materials_clearcoat`; its roughness map baked into the
    /// layers map, the smoothness then 1).
    pub clearcoat: Option<[f32; 2]>,
    /// Colour and roughness (`KHR_materials_sheen`).
    pub sheen: Option<([f32; 3], f32)>,
    /// Strength and rotation, in radians from the tangent towards the bitangent
    /// (`KHR_materials_anisotropy`).
    pub anisotropy: Option<[f32; 2]>,
    /// `KHR_materials_transmission`, with `KHR_materials_volume`.
    pub transmission: Option<ModelTransmission>,
    /// Strength and colour (`KHR_materials_specular`).
    pub specular: Option<(f32, [f32; 3])>,
    /// Index of refraction (`KHR_materials_ior`).
    pub ior: f32,
}

impl Default for ModelLayers {
    fn default() -> Self {
        ModelLayers {
            clearcoat: None,
            sheen: None,
            anisotropy: None,
            transmission: None,
            specular: None,
            ior: 1.5,
        }
    }
}

/// How much light goes through a model's material, and the volume under it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelTransmission {
    pub amount: f32,
    /// In meters, at the model's size (0: a thin sheet).
    pub thickness: f32,
    /// The colour white light takes going `attenuation_distance` through it (`None`: it
    /// doesn't change).
    pub attenuation_color: [f32; 3],
    pub attenuation_distance: Option<f32>,
}

impl Default for ModelTransmission {
    fn default() -> Self {
        ModelTransmission {
            amount: 1.0,
            thickness: 0.0,
            attenuation_color: [1.0; 3],
            attenuation_distance: None,
        }
    }
}

impl Default for ModelMaterial {
    fn default() -> Self {
        ModelMaterial {
            name: String::new(),
            remap: None,
            metallic: 0.0,
            roughness: 0.6,
            emission: [0.0; 3],
            normal_map: None,
            normal_scale: 1.0,
            mask_map: None,
            emission_map: None,
            surface: SurfaceMode::Opaque,
            cutoff: 0.5,
            // One-sided, whatever the file says (exporters, Blender's FBX and glTF alike, mark
            // most materials double-sided): the material's Inspector turns it on.
            double_sided: false,
            unlit: false,
            tiling: [1.0, 1.0],
            offset: [0.0, 0.0],
            layers: ModelLayers::default(),
            layers_map: None,
        }
    }
}

fn to_srgb(c: f32) -> f32 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.max(0.0).powf(1.0 / 2.4) - 0.055
    }
}

/// How a model is imported, kept in its `.meta`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelImport {
    /// Multiplies the model's size (once in meters): its meshes and its nodes' positions.
    pub scale: f32,
    pub normals: NormalsImport,
    /// The model's own materials and textures; off, its meshes take the default material.
    pub materials: bool,
    /// Which way the model looks in its file: it's turned to look along -Z, the engine's
    /// forward, as it's placed.
    pub forward: ModelForward,
    /// Nodes (by their path from the model's top, `Armature/Hips/Gun`) that are placed
    /// switched off: a kit's spare parts, a variant's pieces.
    pub hidden: Vec<String>,
    /// Clips cut from its animations: each a part of one, under a name of its own (added
    /// after the file's own, so theirs keep their numbers).
    pub clips: Vec<ModelClip>,
    /// Its nodes' uniform scales put into their meshes (and their children's positions), the
    /// nodes left at 1: a model whose file scales its parts (100 from Blender's centimeters)
    /// gives meshes of their real size, to use on their own. Not for skinned or animated
    /// models, which keep their nodes as they are.
    pub bake_scale: bool,
    /// Its top nodes moved together so they stand at the model's origin (one top node: at
    /// it), their animation too: a kit's piece saved away from the origin sits on the entity
    /// it's placed as.
    pub root_at_origin: bool,
    /// The file's materials (by name) a material of the project (its GUID) replaces: where
    /// the file's lack their textures, or to share one across models.
    pub remap: std::collections::BTreeMap<String, String>,
}

impl Default for ModelImport {
    fn default() -> Self {
        ModelImport {
            scale: 1.0,
            normals: NormalsImport::Import,
            materials: true,
            forward: ModelForward::NegZ,
            hidden: Vec::new(),
            clips: Vec::new(),
            remap: std::collections::BTreeMap::new(),
            bake_scale: false,
            root_at_origin: false,
        }
    }
}

/// The way a model looks in its file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModelForward {
    /// -Z: as the engine's forward (as it is).
    #[default]
    NegZ,
    /// +Z (as many characters are exported): turned round.
    PosZ,
    /// +X: turned a quarter left.
    PosX,
    /// -X: turned a quarter right.
    NegX,
}

impl ModelForward {
    pub const ALL: [ModelForward; 4] = [
        ModelForward::NegZ,
        ModelForward::PosZ,
        ModelForward::PosX,
        ModelForward::NegX,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ModelForward::NegZ => "-Z (as is)",
            ModelForward::PosZ => "+Z (turn round)",
            ModelForward::PosX => "+X",
            ModelForward::NegX => "-X",
        }
    }

    /// The turn that brings it to look along -Z.
    pub fn turn(self) -> Quat {
        match self {
            ModelForward::NegZ => Quat::IDENTITY,
            ModelForward::PosZ => Quat::from_rotation_y(std::f32::consts::PI),
            ModelForward::PosX => Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
            ModelForward::NegX => Quat::from_rotation_y(-std::f32::consts::FRAC_PI_2),
        }
    }
}

/// A clip cut from one of the model's animations: `start` to `end` seconds of `source` (its
/// name), as an animation named `name`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelClip {
    pub name: String,
    pub source: String,
    pub start: f32,
    pub end: f32,
}

/// Where a model's normals come from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum NormalsImport {
    /// As the file has them (calculated smooth where it has none).
    #[default]
    Import,
    /// Calculated, smooth across shared vertices.
    Smooth,
    /// Calculated per triangle: faceted.
    Flat,
}

impl ModelData {
    /// Node `n`'s path from the model's top: names, `/`-separated.
    pub fn node_path(&self, n: usize) -> String {
        self.path_with(&self.node_parents(), n)
    }

    /// Every node's path ([`Self::node_path`]), worked out together.
    pub fn node_paths(&self) -> Vec<String> {
        let parents = self.node_parents();
        (0..self.nodes.len())
            .map(|n| self.path_with(&parents, n))
            .collect()
    }

    /// Each node's parent (the last that names it as a child).
    fn node_parents(&self) -> Vec<Option<usize>> {
        let mut parent = vec![None; self.nodes.len()];
        for (i, node) in self.nodes.iter().enumerate() {
            for &c in &node.children {
                if let Some(p) = parent.get_mut(c) {
                    *p = Some(i);
                }
            }
        }
        parent
    }

    fn path_with(&self, parent: &[Option<usize>], n: usize) -> String {
        let mut names = Vec::new();
        let mut at = Some(n);
        while let Some(i) = at {
            let Some(node) = self.nodes.get(i) else {
                break;
            };
            names.push(node.name.as_str());
            at = parent[i];
            if names.len() > self.nodes.len() {
                break;
            }
        }
        names.reverse();
        names.join("/")
    }

    /// Warns of each material that's cut out or see-through (alpha MASK or BLEND) but drawn
    /// with a base colour picture that has no transparency (a JPEG, say: such files often
    /// bring their cutout as a picture of its own), so nothing would be cut away. Not of one
    /// remapped to a material of the project, which may take its cutout from elsewhere.
    fn tell_opaque_cutouts(&mut self) {
        let mut opaque: Vec<Option<bool>> = vec![None; self.images.len()];
        let mut told: Vec<&str> = Vec::new();
        for m in &self.meshes {
            let mat = &m.material;
            if mat.remap.is_some()
                || mat.surface == SurfaceMode::Opaque
                || m.color[3] < 1.0
                || told.contains(&mat.name.as_str())
            {
                continue;
            }
            let Some(i) = m.texture.filter(|&i| i < self.images.len()) else {
                continue;
            };
            let img = &self.images[i];
            let is_opaque = *opaque[i].get_or_insert_with(|| {
                !img.rgba.is_empty() && img.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255)
            });
            if !is_opaque {
                continue;
            }
            told.push(&mat.name);
            let (what, so) = if mat.surface == SurfaceMode::Cutout {
                ("cut out (alpha MASK)", "nothing is cut away")
            } else {
                ("see-through (alpha BLEND)", "it shows opaque")
            };
            self.warnings.push(format!(
                "material \"{}\" is {what}, but its base colour picture has no transparency: \
                 {so}. Its cutout may be a picture of its own: remap the material to one that \
                 uses it",
                mat.name
            ));
        }
    }

    /// The model with `settings` applied.
    /// Its meshes' triangles in the order the GPU draws them fastest (big ones in meshlets):
    /// see [`MeshData::optimize_triangles`].
    fn optimize_triangles(&mut self) {
        for m in &mut self.meshes {
            Arc::make_mut(&mut m.data).optimize_triangles();
        }
    }

    pub fn with_import(mut self, settings: &ModelImport) -> ModelData {
        if *settings == ModelImport::default() {
            self.tell_opaque_cutouts();
            self.optimize_triangles();
            return self;
        }
        // Turned to look along -Z: its top nodes, and their animation.
        let turn = settings.forward.turn();
        if turn != Quat::IDENTITY {
            let roots = self.roots.clone();
            for &r in &roots {
                if let Some(n) = self.nodes.get_mut(r) {
                    n.position = turn * n.position;
                    n.rotation = turn * n.rotation;
                }
            }
            for a in &mut self.animations {
                for c in a.channels.iter_mut().filter(|c| roots.contains(&c.node)) {
                    match c.property {
                        ChannelProperty::Translation => {
                            for v in &mut c.values {
                                let p = turn * Vec3::new(v[0], v[1], v[2]);
                                *v = [p.x, p.y, p.z, v[3]];
                            }
                        }
                        ChannelProperty::Rotation => {
                            for v in &mut c.values {
                                *v = (turn * Quat::from_array(*v)).to_array();
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        for (n, path) in self.node_paths().into_iter().enumerate() {
            self.nodes[n].hidden = settings.hidden.contains(&path) || self.nodes[n].hidden;
        }
        for m in &mut self.meshes {
            m.material.remap = settings
                .remap
                .get(&m.material.name)
                .filter(|r| !r.is_empty())
                .cloned();
        }
        self.tell_opaque_cutouts();
        // Clips cut from the animations (from the file's own, as they were).
        let cut: Vec<ModelAnimation> = settings
            .clips
            .iter()
            .filter_map(|c| {
                let source = self.animations.iter().find(|a| a.name == c.source)?;
                Some(source.cut(&c.name, c.start, c.end))
            })
            .collect();
        self.animations.extend(cut);
        let scale = if settings.scale.is_finite() && settings.scale > 0.0 {
            settings.scale
        } else {
            1.0
        };
        // At its own size with its own normals, a mesh stays as it was read (made again it
        // would come out the same, its tangents worked out again for nothing).
        let remade = scale != 1.0 || settings.normals != NormalsImport::Import;
        for m in &mut self.meshes {
            if !settings.materials {
                m.color = [1.0; 4];
                m.texture = None;
                m.material = ModelMaterial::default();
            }
            // Thickness is a length: at the size the model comes in.
            if let Some(t) = &mut m.material.layers.transmission {
                t.thickness *= scale;
                if let Some(d) = &mut t.attenuation_distance {
                    *d *= scale;
                }
            }
            if !remade {
                continue;
            }
            let d = &*m.data;
            let scaled = |p: &[f32; 3]| p.map(|c| c * scale);
            fn some<T>(v: Vec<T>) -> Option<Vec<T>> {
                (!v.is_empty()).then_some(v)
            }
            let data = match settings.normals {
                NormalsImport::Import => MeshData::with_tangents(
                    d.positions.iter().map(scaled).collect(),
                    Some(d.normals.clone()),
                    Some(d.uvs.clone()),
                    Some(d.tangents.clone()),
                    d.indices.clone(),
                )
                .with_colors(some(d.colors.clone()))
                .with_uv1(some(d.uvs1.clone()))
                .with_skin(some(d.joints.clone()), some(d.weights.clone())),
                NormalsImport::Smooth => MeshData::new(
                    d.positions.iter().map(scaled).collect(),
                    None,
                    Some(d.uvs.clone()),
                    d.indices.clone(),
                )
                .with_colors(some(d.colors.clone()))
                .with_uv1(some(d.uvs1.clone()))
                .with_skin(some(d.joints.clone()), some(d.weights.clone())),
                NormalsImport::Flat => {
                    // Every triangle its own vertices: their normals are the triangle's.
                    let corners: Vec<usize> = d.indices.iter().map(|&i| i as usize).collect();
                    let positions = corners.iter().map(|&i| scaled(&d.positions[i])).collect();
                    let uvs = corners.iter().map(|&i| d.uvs[i]).collect();
                    let colors = (!d.colors.is_empty())
                        .then(|| corners.iter().map(|&i| d.color(i)).collect());
                    let uvs1 =
                        (!d.uvs1.is_empty()).then(|| corners.iter().map(|&i| d.uv1(i)).collect());
                    let joints = d
                        .is_skinned()
                        .then(|| corners.iter().map(|&i| d.joints[i]).collect());
                    let weights = d
                        .is_skinned()
                        .then(|| corners.iter().map(|&i| d.weights[i]).collect());
                    MeshData::new(
                        positions,
                        None,
                        Some(uvs),
                        (0..d.indices.len() as u32).collect(),
                    )
                    .with_colors(colors)
                    .with_uv1(uvs1)
                    .with_skin(joints, weights)
                }
            };
            // Its morph targets: moves scaled as the mesh is, per corner for flat normals.
            let data = if d.morphs.is_empty() {
                data
            } else {
                let flat = settings.normals == NormalsImport::Flat;
                let morphs = d
                    .morphs
                    .iter()
                    .map(|t| {
                        let per = |v: &Vec<[f32; 3]>, k: f32| -> Vec<[f32; 3]> {
                            if v.is_empty() {
                                return Vec::new();
                            }
                            let at = |i: usize| v[i].map(|c| c * k);
                            if flat {
                                d.indices.iter().map(|&i| at(i as usize)).collect()
                            } else {
                                (0..v.len()).map(at).collect()
                            }
                        };
                        crate::mesh::MorphTarget {
                            name: t.name.clone(),
                            positions: per(&t.positions, scale),
                            normals: if flat {
                                Vec::new()
                            } else {
                                per(&t.normals, 1.0)
                            },
                        }
                    })
                    .collect();
                data.with_morphs(morphs, d.morph_weights.clone())
            };
            m.data = Arc::new(data);
        }
        self.optimize_triangles();
        if !settings.materials {
            self.images.clear();
            self.image_kinds.clear();
        }
        for n in &mut self.nodes {
            n.position *= scale;
        }
        // Bones bound where they stood, scaled: the inverse binds' translations scale too.
        for s in &mut self.skins {
            for m in &mut s.inverse_bind {
                m.w_axis.x *= scale;
                m.w_axis.y *= scale;
                m.w_axis.z *= scale;
            }
        }
        for a in &mut self.animations {
            for c in &mut a.channels {
                if c.property == ChannelProperty::Translation {
                    for v in &mut c.values {
                        for x in v.iter_mut().take(3) {
                            *x *= scale;
                        }
                    }
                }
            }
        }
        if settings.root_at_origin {
            self.roots_to_origin();
        }
        if settings.bake_scale && self.skins.is_empty() && self.animations.is_empty() {
            self.bake_node_scales();
        }
        self
    }

    /// Where its top nodes stand on average: how far from its origin the model is drawn.
    pub fn roots_offset(&self) -> Vec3 {
        let at: Vec<Vec3> = self
            .roots
            .iter()
            .filter_map(|&r| self.nodes.get(r).map(|n| n.position))
            .collect();
        if at.is_empty() {
            return Vec3::ZERO;
        }
        at.iter().sum::<Vec3>() / at.len() as f32
    }

    /// Its top nodes (and their animation) moved by as much as puts them at its origin.
    fn roots_to_origin(&mut self) {
        let by = self.roots_offset();
        if by == Vec3::ZERO {
            return;
        }
        let roots = self.roots.clone();
        for &r in &roots {
            if let Some(n) = self.nodes.get_mut(r) {
                n.position -= by;
            }
        }
        for a in &mut self.animations {
            for c in a
                .channels
                .iter_mut()
                .filter(|c| roots.contains(&c.node) && c.property == ChannelProperty::Translation)
            {
                for v in &mut c.values {
                    for (x, d) in v.iter_mut().zip(by.to_array()) {
                        *x -= d;
                    }
                }
            }
        }
    }

    /// Each node's uniform scale (times its parents') into its meshes and its children's
    /// positions; the node at scale 1. A non-uniform (or mirroring) scale stays on its node,
    /// its parents' going into its meshes. A mesh used at two sizes is copied.
    fn bake_node_scales(&mut self) {
        let uniform = |s: Vec3| -> Option<f32> {
            let m = s.x.abs().max(s.y.abs()).max(s.z.abs()).max(1e-12);
            ((s.x - s.y).abs() <= m * 1e-4 && (s.x - s.z).abs() <= m * 1e-4 && s.x > 0.0)
                .then_some(s.x)
        };
        let originals: Vec<Arc<MeshData>> = self.meshes.iter().map(|m| m.data.clone()).collect();
        // The factor each mesh was scaled by (a copy made for another).
        let mut done: HashMap<(usize, u32), usize> = HashMap::new();
        let mut todo: Vec<(usize, f32)> = self.roots.iter().map(|&r| (r, 1.0)).collect();
        // Each node once: a file whose nodes loop (or share a child) isn't followed round.
        let mut seen = vec![false; self.nodes.len()];
        while let Some((n, inherited)) = todo.pop() {
            if seen.get(n).is_none_or(|s| *s) {
                continue;
            }
            seen[n] = true;
            let Some(node) = self.nodes.get_mut(n) else {
                continue;
            };
            node.position *= inherited;
            let k = match uniform(node.scale) {
                Some(s) => {
                    node.scale = Vec3::ONE;
                    inherited * s
                }
                None => inherited,
            };
            let children = node.children.clone();
            let meshes = node.meshes.clone();
            let mut placed = Vec::with_capacity(meshes.len());
            for mi in meshes {
                let key = (mi, k.to_bits());
                let at = match done.get(&key) {
                    Some(&at) => at,
                    None => {
                        let scaled = Arc::new(scale_mesh(&originals[mi], k));
                        let at = if done.keys().any(|(m, _)| *m == mi) {
                            let o = &self.meshes[mi];
                            let copy = ModelMesh {
                                name: o.name.clone(),
                                data: scaled,
                                color: o.color,
                                texture: o.texture,
                                material: o.material.clone(),
                            };
                            self.meshes.push(copy);
                            self.meshes.len() - 1
                        } else {
                            self.meshes[mi].data = scaled;
                            mi
                        };
                        done.insert(key, at);
                        at
                    }
                };
                placed.push(at);
            }
            self.nodes[n].meshes = placed;
            todo.extend(children.into_iter().map(|c| (c, k)));
        }
    }
}

/// `d` `k` times its size (its morph targets' moves too).
fn scale_mesh(d: &MeshData, k: f32) -> MeshData {
    let mut m = d.clone();
    if k == 1.0 {
        return m;
    }
    for p in &mut m.positions {
        *p = p.map(|c| c * k);
    }
    for t in &mut m.morphs {
        for p in &mut t.positions {
            *p = p.map(|c| c * k);
        }
    }
    let (a, b) = (m.min * k, m.max * k);
    m.min = a.min(b);
    m.max = a.max(b);
    m
}

impl ModelMesh {
    /// Its material, as a material asset would hold it; textures as `GUID#tN` of the model
    /// `guid`.
    pub fn material(&self, guid: &str) -> MaterialData {
        let t = |i: Option<usize>| i.map(|i| format!("{guid}#t{i}")).unwrap_or_default();
        let m = &self.material;
        let peak = m.emission.iter().fold(0.0f32, |a, &b| a.max(b));
        let (emission, intensity) = if peak > 1.0 {
            (m.emission.map(|c| to_srgb(c / peak)), peak)
        } else {
            (m.emission.map(to_srgb), 1.0)
        };
        use crate::shader::PropertyValue as V;
        let mut out = MaterialData {
            surface: m.surface,
            cutoff: m.cutoff,
            double_sided: m.double_sided,
            tiling: m.tiling,
            offset: m.offset,
            ..Default::default()
        };
        if m.unlit {
            out.shader = crate::shader::UNLIT.to_owned();
        }
        let c = self.color;
        out.set(
            "base_color",
            V::Color([to_srgb(c[0]), to_srgb(c[1]), to_srgb(c[2]), c[3]]),
        );
        out.set("base_map", V::Texture(t(self.texture)));
        out.set("mask_map", V::Texture(t(m.mask_map)));
        out.set("metallic", V::Float(m.metallic));
        out.set("smoothness", V::Float(1.0 - m.roughness));
        out.set("normal_map", V::Texture(t(m.normal_map)));
        out.set("normal_scale", V::Float(m.normal_scale));
        out.set(
            "emission",
            V::Color([emission[0], emission[1], emission[2], 1.0]),
        );
        out.set("emission_intensity", V::Float(intensity));
        out.set("emission_map", V::Texture(t(m.emission_map)));
        let colour = |c: [f32; 3]| V::Color([to_srgb(c[0]), to_srgb(c[1]), to_srgb(c[2]), 1.0]);
        let l = &m.layers;
        if let Some([strength, smoothness]) = l.clearcoat {
            out.set("clearcoat", V::Bool(true));
            out.set("clearcoat_strength", V::Float(strength));
            out.set("clearcoat_smoothness", V::Float(smoothness));
        }
        if let Some((color, roughness)) = l.sheen {
            out.set("sheen", V::Bool(true));
            out.set("sheen_color", colour(color));
            out.set("sheen_roughness", V::Float(roughness));
        }
        if let Some([strength, rotation]) = l.anisotropy {
            out.set("anisotropy", V::Bool(true));
            out.set("anisotropy_strength", V::Float(strength));
            // A direction and its opposite stretch highlights alike.
            out.set(
                "anisotropy_rotation",
                V::Float(rotation.to_degrees().rem_euclid(180.0)),
            );
        }
        if let Some(tr) = l.transmission {
            out.set("transmission", V::Bool(true));
            out.set("transmission_amount", V::Float(tr.amount));
            out.set("transmission_thickness", V::Float(tr.thickness));
            if let Some(d) = tr.attenuation_distance {
                out.set("attenuation_color", colour(tr.attenuation_color));
                out.set("attenuation_distance", V::Float(d));
            }
        }
        if let Some((strength, color)) = l.specular {
            out.set("specular", V::Bool(true));
            out.set("specular_strength", V::Float(strength));
            out.set("specular_color", colour(color));
        }
        if l.ior != 1.5 {
            out.set("ior", V::Float(l.ior));
        }
        if m.layers_map.is_some() {
            out.set("layers_map", V::Texture(t(m.layers_map)));
        }
        out
    }
}

/// `img` scaled down so its longer side is at most `max` (0: as it is).
pub fn fit_size(img: ImageData, max: u32) -> ImageData {
    let side = img.width.max(img.height);
    if max == 0
        || side <= max
        || img.bc.is_some()
        || img.rgba.len() != (img.width * img.height * 4) as usize
    {
        return img;
    }
    let scale = max as f32 / side as f32;
    let (w, h) = (
        ((img.width as f32 * scale).round() as u32).max(1),
        ((img.height as f32 * scale).round() as u32).max(1),
    );
    if img.is_hdr() {
        let Some(src) = image::Rgba32FImage::from_raw(img.width, img.height, img.hdr_f32()) else {
            return img;
        };
        let out = image::imageops::resize(&src, w, h, image::imageops::FilterType::Triangle);
        return ImageData::from_hdr(w, h, out.as_raw());
    }
    let Some(src) = image::RgbaImage::from_raw(img.width, img.height, img.rgba.clone()) else {
        return img;
    };
    let out = image::imageops::resize(&src, w, h, image::imageops::FilterType::Triangle);
    ImageData {
        width: w,
        height: h,
        rgba: out.into_raw(),
        bc: None,
        hdr: Vec::new(),
    }
}

/// `img` at `w` × `h` (scaled if it's another size); `None` if it has no pixels to scale.
fn sized_as(img: &ImageData, w: u32, h: u32) -> Option<std::borrow::Cow<'_, ImageData>> {
    let n = (w as usize) * (h as usize);
    if img.width == w && img.height == h && img.rgba.len() == n * 4 {
        return Some(std::borrow::Cow::Borrowed(img));
    }
    let src = image::RgbaImage::from_raw(img.width, img.height, img.rgba.clone())?;
    let out = image::imageops::resize(&src, w, h, image::imageops::FilterType::Triangle);
    Some(std::borrow::Cow::Owned(ImageData {
        width: w,
        height: h,
        rgba: out.into_raw(),
        bc: None,
        hdr: Vec::new(),
    }))
}

/// A layers map (R clearcoat, G clearcoat smoothness, B transmission, A thickness) from glTF's
/// clearcoat (R), clearcoat roughness (G), transmission (R) and thickness (G) textures, any of
/// which may be missing (white in its place). The first there gives the size; the others are
/// scaled to it. The clearcoat roughness factor is baked in as the mask's is (`coat_rough`):
/// the material's clearcoat smoothness is then 1.
fn layers_from_gltf(maps: [Option<&ImageData>; 4], coat_rough: f32) -> Option<ImageData> {
    let base = maps.iter().flatten().next()?;
    let (w, h) = (base.width, base.height);
    let n = (w * h) as usize;
    let sized = maps.map(|m| m.and_then(|i| sized_as(i, w, h)));
    let channel = |m: usize, c: usize, p: usize| sized[m].as_deref().map(|i| i.rgba[p * 4 + c]);
    let mut rgba = vec![0u8; n * 4];
    for p in 0..n {
        rgba[p * 4] = channel(0, 0, p).unwrap_or(255);
        rgba[p * 4 + 1] = channel(1, 1, p).map_or(255, |r| {
            255 - (f32::from(r) * coat_rough.clamp(0.0, 1.0)).round() as u8
        });
        rgba[p * 4 + 2] = channel(2, 0, p).unwrap_or(255);
        rgba[p * 4 + 3] = channel(3, 1, p).unwrap_or(255);
    }
    Some(ImageData {
        width: w,
        height: h,
        rgba,
        bc: None,
        hdr: Vec::new(),
    })
}

/// glTF's optional layers of a material, from its `KHR_materials_*` extensions (read from the
/// file's JSON: the `gltf` crate has no reader for most of them). `image_of` gives a texture
/// index's image; the four maps the layers map is made of are returned beside them
/// (clearcoat, clearcoat roughness, transmission, thickness).
fn gltf_layers(
    mat: &gltf::Material<'_>,
    image_of: impl Fn(u64) -> Option<usize>,
) -> (ModelLayers, [Option<usize>; 4], f32) {
    use gltf::json::Value;
    let ext = |name: &str| mat.extension_value(name);
    let num = |v: &Value, key: &str, default: f32| {
        v.get(key)
            .and_then(Value::as_f64)
            .map_or(default, |f| f as f32)
            .max(0.0)
    };
    let rgb = |v: &Value, key: &str| {
        let mut c = [1.0f32; 3];
        if let Some(a) = v.get(key).and_then(Value::as_array) {
            for (o, x) in c.iter_mut().zip(a) {
                *o = x.as_f64().map_or(1.0, |f| (f as f32).clamp(0.0, 1.0));
            }
        }
        c
    };
    let map = |v: &Value, key: &str| {
        v.get(key)
            .and_then(|t| t.get("index"))
            .and_then(Value::as_u64)
            .and_then(&image_of)
    };
    let mut l = ModelLayers::default();
    let mut maps = [None; 4];
    let mut coat_rough = 0.0;
    if let Some(c) = ext("KHR_materials_clearcoat")
        && num(c, "clearcoatFactor", 0.0) > 0.0
    {
        coat_rough = num(c, "clearcoatRoughnessFactor", 0.0).min(1.0);
        maps[0] = map(c, "clearcoatTexture");
        maps[1] = map(c, "clearcoatRoughnessTexture");
        let smoothness = if maps[1].is_some() {
            1.0
        } else {
            1.0 - coat_rough
        };
        l.clearcoat = Some([num(c, "clearcoatFactor", 0.0).min(1.0), smoothness]);
    }
    if let Some(s) = ext("KHR_materials_sheen") {
        let mut color = rgb(s, "sheenColorFactor");
        if s.get("sheenColorFactor").is_none() {
            color = [0.0; 3];
        }
        if color.iter().any(|&c| c > 0.0) {
            l.sheen = Some((color, num(s, "sheenRoughnessFactor", 0.0).min(1.0)));
        }
    }
    if let Some(a) = ext("KHR_materials_anisotropy")
        && num(a, "anisotropyStrength", 0.0) > 0.0
    {
        let rotation = a
            .get("anisotropyRotation")
            .and_then(Value::as_f64)
            .map_or(0.0, |r| r as f32);
        l.anisotropy = Some([num(a, "anisotropyStrength", 0.0).min(1.0), rotation]);
    }
    if let Some(t) = ext("KHR_materials_transmission")
        && num(t, "transmissionFactor", 0.0) > 0.0
    {
        maps[2] = map(t, "transmissionTexture");
        let mut tr = ModelTransmission {
            amount: num(t, "transmissionFactor", 0.0).min(1.0),
            ..Default::default()
        };
        if let Some(v) = ext("KHR_materials_volume") {
            tr.thickness = num(v, "thicknessFactor", 0.0);
            if tr.thickness > 0.0 {
                maps[3] = map(v, "thicknessTexture");
            }
            let d = num(v, "attenuationDistance", f32::INFINITY);
            if d.is_finite() && d > 0.0 {
                tr.attenuation_color = rgb(v, "attenuationColor");
                tr.attenuation_distance = Some(d);
            }
        }
        l.transmission = Some(tr);
    }
    if let Some(i) = ext("KHR_materials_ior") {
        // 0 is glTF's "infinite": as strong as Standard goes.
        let ior = num(i, "ior", 1.5);
        l.ior = if ior == 0.0 { 3.0 } else { ior.clamp(1.0, 3.0) };
    }
    if let Some(s) = ext("KHR_materials_specular") {
        l.specular = Some((
            num(s, "specularFactor", 1.0).min(1.0),
            rgb(s, "specularColorFactor"),
        ));
    } else if l.ior != 1.5 && l.transmission.is_none() {
        // The index of refraction sets the reflectance through Specular.
        l.specular = Some((1.0, [1.0; 3]));
    }
    (l, maps, coat_rough)
}

/// A mask map (R metallic, G occlusion, A smoothness) from glTF's metallic/roughness texture
/// (B metallic, G roughness) and occlusion texture (R), either of which may be missing. The
/// first gives the size; the other is scaled to it.
///
/// glTF's roughness is its factor times the texture's; the material's smoothness multiplies
/// the map's instead, so the factor is baked into the map (`rough`), and the material's
/// smoothness is then 1. With no metallic/roughness texture the map's smoothness is 1, and
/// the material's carries the factor.
fn mask_from_gltf(mr: Option<&ImageData>, ao: Option<&ImageData>, rough: f32) -> Option<ImageData> {
    let base = mr.or(ao)?;
    let (w, h) = (base.width, base.height);
    let n = (w * h) as usize;
    let mr = mr.and_then(|i| sized_as(i, w, h));
    let ao = ao.and_then(|i| sized_as(i, w, h));
    let (mr, ao) = (mr.as_deref(), ao.as_deref());
    let mut rgba = vec![0u8; n * 4];
    for p in 0..n {
        let (metal, smooth) = mr.map_or((255, 255), |i| {
            let r = f32::from(i.rgba[p * 4 + 1]) * rough.clamp(0.0, 1.0);
            (i.rgba[p * 4 + 2], 255 - r.round() as u8)
        });
        let occ = ao.map_or(255, |i| i.rgba[p * 4]);
        rgba[p * 4] = metal;
        rgba[p * 4 + 1] = occ;
        rgba[p * 4 + 2] = 0;
        rgba[p * 4 + 3] = smooth;
    }
    Some(ImageData {
        width: w,
        height: h,
        rgba,
        bc: None,
        hdr: Vec::new(),
    })
}

#[derive(Debug)]
pub struct ModelNode {
    pub name: String,
    pub position: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
    /// Indices into the model's meshes.
    pub meshes: Vec<usize>,
    pub children: Vec<usize>,
    /// A light the node carries (glTF's `KHR_lights_punctual`).
    pub light: Option<ModelLight>,
    /// A camera the node carries.
    pub camera: Option<ModelCamera>,
    /// The skeleton its meshes are skinned to (an index into the model's skins).
    pub skin: Option<usize>,
    /// Placed switched off (its import settings hide it: a kit's spare parts; or its file
    /// does, a collider's shape alone).
    pub hidden: bool,
    /// The collider placing it adds (a model saved by the engine says, in its extras).
    pub collider: Option<crate::model_file::NodeCollider>,
}

/// A light in a model file, in the file's units. Like the node, it shines along its -Z.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelLight {
    pub kind: ModelLightKind,
    /// Linear RGB.
    pub color: [f32; 3],
    /// Lux for directional lights, candela for the others.
    pub intensity: f32,
    /// Where it stops reaching (meters), if the file says.
    pub range: Option<f32>,
    /// Spot lights: the cone's inner and outer half angles (radians).
    pub inner_cone: f32,
    pub outer_cone: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModelLightKind {
    Directional,
    Point,
    Spot,
}

/// A camera in a model file. Like the node, it looks along its -Z.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelCamera {
    pub orthographic: bool,
    /// Perspective: the vertical field of view (radians).
    pub yfov: f32,
    /// Orthographic: half the view's height (meters).
    pub half_height: f32,
    pub near: f32,
    /// `None`: as far as the engine likes.
    pub far: Option<f32>,
}

/// Reads a model file (glTF, GLB, FBX, OBJ or Blender's) and everything it refers to.
pub fn load_model(path: &Path) -> Result<ModelData, String> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "fbx" | "obj" => load_ufbx(path),
        "blend" => load_blend(path),
        _ => load_gltf(path),
    }
}

/// A `.blend` file: exported by Blender as GLB (to a temporary file), then read as glTF.
fn load_blend(path: &Path) -> Result<ModelData, String> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let glb = std::env::temp_dir().join(format!(
        "umbara-blend-{}-{stamp}-{:?}.glb",
        std::process::id(),
        std::thread::current().id()
    ));
    let glb = PathBuf::from(glb.to_string_lossy().replace(['(', ')'], ""));
    let result = crate::blender::to_glb(path, &glb)
        .map_err(|e| format!("{}: {e}", path.display()))
        .and_then(|()| load_gltf(&glb));
    let _ = std::fs::remove_file(&glb);
    result
}

fn load_gltf(path: &Path) -> Result<ModelData, String> {
    use gltf::accessor::DataType;
    let at = |e: String| format!("{}: {e}", path.display());
    let bytes = std::fs::read(path).map_err(|e| at(e.to_string()))?;
    let (doc, blob) = crate::gltf_io::open(&bytes).map_err(at)?;
    let dir = path.parent().unwrap_or(Path::new("."));
    let mut buffers = crate::gltf_io::buffers(&doc, dir, blob).map_err(at)?;
    crate::gltf_io::decode_meshopt(&doc, &mut buffers).map_err(at)?;
    let file = path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let mut warnings = Vec::new();
    // An image that can't be read: white in its place, not a model that fails.
    let images: Vec<ImageData> = doc
        .images()
        .map(|i| match crate::gltf_io::image(&i, dir, &buffers) {
            Ok(img) => img,
            Err(e) => {
                let name = i
                    .name()
                    .map_or_else(|| format!("{}", i.index()), str::to_owned);
                warnings.push(format!(
                    "{file}: image {name} can't be read ({e}): white instead"
                ));
                ImageData {
                    width: 1,
                    height: 1,
                    rgba: vec![255; 4],
                    bc: None,
                    hdr: Vec::new(),
                }
            }
        })
        .collect();
    // Each image as its first texture samples it.
    let mut image_samplers = vec![(TextureFilter::default(), TextureWrap::default()); images.len()];
    let mut sampled = vec![false; images.len()];
    for t in doc.textures() {
        let i = t.source().index();
        if let Some(done) = sampled.get_mut(i)
            && !*done
        {
            *done = true;
            image_samplers[i] = crate::gltf_io::sampler(&t.sampler());
        }
    }
    // The files beside it that it names (not embedded data).
    let mut sources: Vec<PathBuf> = Vec::new();
    for b in doc.buffers() {
        if let gltf::buffer::Source::Uri(uri) = b.source()
            && !uri.starts_with("data:")
        {
            sources.push(dir.join(percent_decoded(uri)));
        }
    }
    for i in doc.images() {
        if let gltf::image::Source::Uri { uri, .. } = i.source()
            && !uri.starts_with("data:")
        {
            sources.push(dir.join(percent_decoded(uri)));
        }
    }
    let mut model = ModelData {
        image_kinds: vec![TextureKind::Color; images.len()],
        images: images.into_iter().map(Arc::new).collect(),
        image_samplers,
        sources,
        ..Default::default()
    };
    let images = &model.images.clone();
    // Mask maps made from (metallic/roughness, occlusion) pairs, once each.
    let mut masks: HashMap<(Option<usize>, Option<usize>, u32), usize> = HashMap::new();
    let mut layer_maps: HashMap<([Option<usize>; 4], u32), usize> = HashMap::new();
    // glTF meshes → our meshes, one per primitive: where each glTF mesh's start.
    let mut first_of_mesh = Vec::new();
    for mesh in doc.meshes() {
        first_of_mesh.push(model.meshes.len());
        let base_name = mesh
            .name()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Mesh {}", mesh.index()));
        let count = mesh.primitives().len();
        for prim in mesh.primitives() {
            let reader = prim.reader(|b| buffers.get(b.index()).map(|d| &d.0[..]));
            // Quantized attributes (KHR_mesh_quantization) are read here; floats by the
            // crate's reader (which also takes sparse accessors).
            let quantized =
                |s: gltf::Semantic| prim.get(&s).filter(|a| a.data_type() != DataType::F32);
            let positions: Option<Vec<[f32; 3]>> = match quantized(gltf::Semantic::Positions) {
                Some(a) => crate::gltf_io::floats::<3>(&a, &buffers),
                None => reader.read_positions().map(|p| p.collect()),
            };
            let Some(positions) = positions else {
                continue;
            };
            let normals: Option<Vec<[f32; 3]>> = match quantized(gltf::Semantic::Normals) {
                Some(a) => crate::gltf_io::floats::<3>(&a, &buffers),
                None => reader.read_normals().map(|n| n.collect()),
            };
            let uv = |set: u32| -> Option<Vec<[f32; 2]>> {
                match quantized(gltf::Semantic::TexCoords(set)) {
                    Some(a) => crate::gltf_io::floats::<2>(&a, &buffers),
                    None => reader.read_tex_coords(set).map(|t| t.into_f32().collect()),
                }
            };
            let (uvs, uvs1) = (uv(0), uv(1));
            // Morph targets, named as the mesh's extras say (glTF's `targetNames`).
            let names: Vec<String> = mesh
                .extras()
                .as_ref()
                .and_then(|r| gltf::json::deserialize::from_str::<gltf::json::Value>(r.get()).ok())
                .and_then(|v| {
                    v.get("targetNames")?.as_array().map(|a| {
                        a.iter()
                            .map(|n| n.as_str().unwrap_or("").to_owned())
                            .collect()
                    })
                })
                .unwrap_or_default();
            let morphs: Vec<crate::mesh::MorphTarget> = reader
                .read_morph_targets()
                .enumerate()
                .map(|(i, (p, nr, _))| crate::mesh::MorphTarget {
                    name: names
                        .get(i)
                        .filter(|n| !n.is_empty())
                        .cloned()
                        .unwrap_or_else(|| format!("Shape {i}")),
                    positions: p.map_or_else(|| vec![[0.0; 3]; positions.len()], |p| p.collect()),
                    normals: nr.map(|n| n.collect()).unwrap_or_default(),
                })
                .collect();
            let morph_weights = mesh.weights().map(<[f32]>::to_vec).unwrap_or_default();
            let colors = reader.read_colors(0).map(|c| c.into_rgba_f32().collect());
            let joints = reader.read_joints(0).map(|j| j.into_u16().collect());
            let weights = reader.read_weights(0).map(|w| w.into_f32().collect());
            let indices = match reader.read_indices() {
                Some(i) => i.into_u32().collect(),
                None => (0..positions.len() as u32).collect(),
            };
            // Strips and fans as triangles; points and lines left out (and told).
            let Some(indices) = crate::gltf_io::triangles(prim.mode(), indices) else {
                warnings.push(format!(
                    "{file}: {} has {:?}, which aren't drawn: left out",
                    mesh.name().unwrap_or("a mesh"),
                    prim.mode()
                ));
                continue;
            };
            let pbr = prim.material().pbr_metallic_roughness();
            let name = if count > 1 {
                format!("{base_name} {}", prim.index())
            } else {
                base_name.clone()
            };
            let mat = prim.material();
            let file_images = images.len();
            let image_of = |t: Option<gltf::texture::Texture<'_>>| {
                t.map(|t| t.source().index()).filter(|&i| i < file_images)
            };
            let mr = image_of(pbr.metallic_roughness_texture().map(|t| t.texture()));
            let ao = image_of(mat.occlusion_texture().map(|t| t.texture()));
            // The roughness factor is baked into the map when the map has roughness (see
            // `mask_from_gltf`): one map per factor.
            let rough = pbr.roughness_factor();
            let mask = match (mr, ao) {
                (None, None) => None,
                _ => {
                    let key = (mr, ao, mr.map_or(0, |_| rough.to_bits()));
                    if let Some(&i) = masks.get(&key) {
                        Some(i)
                    } else {
                        let made = mask_from_gltf(
                            mr.and_then(|i| images.get(i)).map(|a| a.as_ref()),
                            ao.and_then(|i| images.get(i)).map(|a| a.as_ref()),
                            rough,
                        );
                        made.map(|img| {
                            model.images.push(Arc::new(img));
                            model.image_kinds.push(TextureKind::Data);
                            model.image_samplers.push(
                                model
                                    .image_samplers
                                    .get(mr.or(ao).unwrap_or(0))
                                    .copied()
                                    .unwrap_or_default(),
                            );
                            masks.insert(key, model.images.len() - 1);
                            model.images.len() - 1
                        })
                    }
                }
            };
            let normal = mat.normal_texture();
            let normal_map = normal
                .as_ref()
                .map(|n| n.texture().source().index())
                .filter(|&i| i < model.images.len());
            if let Some(i) = normal_map
                && let Some(k) = model.image_kinds.get_mut(i)
            {
                *k = TextureKind::NormalMap;
            }
            let (layers, maps, coat_rough) = gltf_layers(&mat, |t| {
                image_of(doc.textures().nth(usize::try_from(t).ok()?))
            });
            let layers_map = if maps.iter().all(Option::is_none) {
                None
            } else {
                let key = (maps, maps[1].map_or(0, |_| coat_rough.to_bits()));
                if let Some(&i) = layer_maps.get(&key) {
                    Some(i)
                } else {
                    let made = layers_from_gltf(
                        maps.map(|m| m.and_then(|i| images.get(i)).map(|a| a.as_ref())),
                        coat_rough,
                    );
                    made.map(|img| {
                        let first = maps.iter().flatten().next().copied().unwrap_or(0);
                        model.images.push(Arc::new(img));
                        model.image_kinds.push(TextureKind::Data);
                        model
                            .image_samplers
                            .push(model.image_samplers.get(first).copied().unwrap_or_default());
                        layer_maps.insert(key, model.images.len() - 1);
                        model.images.len() - 1
                    })
                }
            };
            let strength = mat.emissive_strength().unwrap_or(1.0);
            // One transform for every texture: the base colour's (rotation aside).
            let (tiling, offset) = pbr
                .base_color_texture()
                .and_then(|t| t.texture_transform())
                .map_or(([1.0, 1.0], [0.0, 0.0]), |x| (x.scale(), x.offset()));
            let (surface, cutoff) = match mat.alpha_mode() {
                gltf::material::AlphaMode::Opaque => (SurfaceMode::Opaque, 0.5),
                gltf::material::AlphaMode::Mask => {
                    (SurfaceMode::Cutout, mat.alpha_cutoff().unwrap_or(0.5))
                }
                gltf::material::AlphaMode::Blend => (SurfaceMode::Transparent, 0.5),
            };
            model.meshes.push(ModelMesh {
                name,
                data: Arc::new(
                    MeshData::new(positions, normals, uvs, indices)
                        .with_colors(colors)
                        .with_uv1(uvs1)
                        .with_skin(joints, weights)
                        .with_morphs(morphs, morph_weights),
                ),
                color: pbr.base_color_factor(),
                texture: pbr
                    .base_color_texture()
                    .map(|t| t.texture().source().index())
                    .filter(|&i| i < model.images.len()),
                material: ModelMaterial {
                    name: mat.name().map_or_else(
                        || {
                            mat.index()
                                .map_or_else(|| "Default".to_owned(), |i| format!("Material {i}"))
                        },
                        str::to_owned,
                    ),
                    remap: None,
                    metallic: pbr.metallic_factor(),
                    // Baked into the mask map when it has the roughness texture.
                    roughness: if mr.is_some() && mask.is_some() {
                        0.0
                    } else {
                        rough
                    },
                    emission: mat.emissive_factor().map(|c| c * strength),
                    normal_map,
                    normal_scale: normal.as_ref().map_or(1.0, |n| n.scale()),
                    mask_map: mask,
                    emission_map: image_of(mat.emissive_texture().map(|t| t.texture())),
                    surface,
                    cutoff,
                    double_sided: false,
                    unlit: mat.unlit(),
                    tiling,
                    offset,
                    layers,
                    layers_map,
                },
            });
        }
    }
    first_of_mesh.push(model.meshes.len());
    for node in doc.nodes() {
        let (t, r, s) = node.transform().decomposed();
        let extras = node
            .extras()
            .as_ref()
            .and_then(|r| gltf::json::deserialize::from_str::<gltf::json::Value>(r.get()).ok());
        let meshes = node
            .mesh()
            .map(|m| {
                let start = first_of_mesh.get(m.index()).copied().unwrap_or(0);
                let end = first_of_mesh.get(m.index() + 1).copied().unwrap_or(start);
                (start..end).collect()
            })
            .unwrap_or_default();
        model.nodes.push(ModelNode {
            name: node
                .name()
                .map(str::to_owned)
                .unwrap_or_else(|| format!("Node {}", node.index())),
            position: Vec3::from(t),
            rotation: Quat::from_array(r),
            scale: Vec3::from(s),
            meshes,
            children: node.children().map(|c| c.index()).collect(),
            light: node.light().map(gltf_light),
            camera: node.camera().map(gltf_camera),
            skin: node.skin().map(|s| s.index()),
            hidden: extras
                .as_ref()
                .and_then(|v| v.get("hidden"))
                .and_then(|h| h.as_bool())
                .unwrap_or(false),
            collider: node
                .extras()
                .as_ref()
                .and_then(|r| crate::model_file::NodeCollider::from_extras(r.get())),
        });
    }
    let buffer = |b: gltf::Buffer<'_>| buffers.get(b.index()).map(|d| &d.0[..]);
    for skin in doc.skins() {
        let joints: Vec<usize> = skin.joints().map(|j| j.index()).collect();
        let reader = skin.reader(buffer);
        let mut inverse_bind: Vec<Mat4> = reader
            .read_inverse_bind_matrices()
            .map(|m| m.map(|c| Mat4::from_cols_array_2d(&c)).collect())
            .unwrap_or_default();
        inverse_bind.resize(joints.len(), Mat4::IDENTITY);
        model.skins.push(ModelSkin {
            name: skin.name().unwrap_or("Skin").to_owned(),
            joints,
            inverse_bind,
        });
    }
    for anim in doc.animations() {
        let mut channels = Vec::new();
        for channel in anim.channels() {
            use gltf::animation::util::ReadOutputs;
            let reader = channel.reader(buffer);
            let Some(times) = reader.read_inputs() else {
                continue;
            };
            let times: Vec<f32> = times.collect();
            let (property, values): (ChannelProperty, Vec<[f32; 4]>) = match reader.read_outputs() {
                Some(ReadOutputs::Translations(t)) => (
                    ChannelProperty::Translation,
                    t.map(|v| [v[0], v[1], v[2], 0.0]).collect(),
                ),
                Some(ReadOutputs::Rotations(r)) => {
                    (ChannelProperty::Rotation, r.into_f32().collect())
                }
                Some(ReadOutputs::Scales(s)) => (
                    ChannelProperty::Scale,
                    s.map(|v| [v[0], v[1], v[2], 0.0]).collect(),
                ),
                // Morph weights: a channel per target, each key's first number.
                Some(ReadOutputs::MorphTargetWeights(w)) => {
                    let w: Vec<f32> = w.into_f32().collect();
                    let targets = channel
                        .target()
                        .node()
                        .mesh()
                        .and_then(|m| m.primitives().next())
                        .map_or(0, |p| p.morph_targets().len());
                    let cubic = channel.sampler().interpolation()
                        == gltf::animation::Interpolation::CubicSpline;
                    let per_key = if cubic { targets * 3 } else { targets };
                    if targets == 0 || per_key == 0 || w.len() != times.len() * per_key {
                        continue;
                    }
                    for t in 0..targets {
                        let values: Vec<[f32; 4]> = (0..times.len())
                            .map(|k| {
                                let at = k * per_key + if cubic { targets + t } else { t };
                                [w[at], 0.0, 0.0, 0.0]
                            })
                            .collect();
                        channels.push(ModelChannel {
                            node: channel.target().node().index(),
                            property: ChannelProperty::Weight(t as u16),
                            times: times.clone(),
                            values,
                            step: channel.sampler().interpolation()
                                == gltf::animation::Interpolation::Step,
                        });
                    }
                    continue;
                }
                _ => continue,
            };
            let sampler = channel.sampler();
            let cubic = sampler.interpolation() == gltf::animation::Interpolation::CubicSpline;
            // Cubic splines keep (in tangent, value, out tangent) per key: the values.
            let values: Vec<[f32; 4]> = if cubic {
                values.chunks(3).filter_map(|c| c.get(1).copied()).collect()
            } else {
                values
            };
            if values.len() != times.len() || times.is_empty() {
                continue;
            }
            channels.push(ModelChannel {
                node: channel.target().node().index(),
                property,
                times,
                values,
                step: sampler.interpolation() == gltf::animation::Interpolation::Step,
            });
        }
        model.animations.push(ModelAnimation {
            name: anim
                .name()
                .map_or_else(|| format!("Animation {}", anim.index()), str::to_owned),
            channels,
        });
    }
    model.roots = doc
        .default_scene()
        .or_else(|| doc.scenes().next())
        .map(|s| s.nodes().map(|n| n.index()).collect())
        .unwrap_or_else(|| {
            // No scene: the nodes nobody has as a child (none uses `warnings` here).
            let children: std::collections::HashSet<usize> = model
                .nodes
                .iter()
                .flat_map(|n| n.children.clone())
                .collect();
            (0..model.nodes.len())
                .filter(|i| !children.contains(i))
                .collect()
        });
    model.warnings = warnings;
    Ok(model)
}

/// A URI's `%XX` escapes decoded (a glTF's file names may have spaces as `%20`).
pub(crate) fn percent_decoded(uri: &str) -> String {
    let bytes = uri.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(h) = uri.get(i + 1..i + 3)
            && let Ok(v) = u8::from_str_radix(h, 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn gltf_light(l: gltf::khr_lights_punctual::Light<'_>) -> ModelLight {
    use gltf::khr_lights_punctual::Kind;
    let (kind, inner_cone, outer_cone) = match l.kind() {
        Kind::Directional => (ModelLightKind::Directional, 0.0, 0.0),
        Kind::Point => (ModelLightKind::Point, 0.0, 0.0),
        Kind::Spot {
            inner_cone_angle,
            outer_cone_angle,
        } => (ModelLightKind::Spot, inner_cone_angle, outer_cone_angle),
    };
    ModelLight {
        kind,
        color: l.color(),
        intensity: l.intensity(),
        range: l.range(),
        inner_cone,
        outer_cone,
    }
}

fn gltf_camera(c: gltf::Camera<'_>) -> ModelCamera {
    match c.projection() {
        gltf::camera::Projection::Perspective(p) => ModelCamera {
            orthographic: false,
            yfov: p.yfov(),
            half_height: 5.0,
            near: p.znear(),
            far: p.zfar(),
        },
        gltf::camera::Projection::Orthographic(o) => ModelCamera {
            orthographic: true,
            yfov: 60f32.to_radians(),
            half_height: o.ymag(),
            near: o.znear(),
            far: Some(o.zfar()),
        },
    }
}

/// An FBX or OBJ file through ufbx: Y-up, in meters, geometry transforms baked in. Each
/// mesh is split by material; textures come from the file (embedded) or next to it.
fn load_ufbx(path: &Path) -> Result<ModelData, String> {
    let opts = ufbx::LoadOpts {
        target_axes: ufbx::CoordinateAxes::right_handed_y_up(),
        target_unit_meters: 1.0,
        space_conversion: ufbx::SpaceConversion::ModifyGeometry,
        geometry_transform_handling: ufbx::GeometryTransformHandling::ModifyGeometry,
        generate_missing_normals: true,
        load_external_files: true,
        ignore_missing_external_files: true,
        // Lights and cameras along their -Z, as the engine's (and glTF's) are.
        target_light_axes: ufbx::CoordinateAxes::right_handed_y_up(),
        target_camera_axes: ufbx::CoordinateAxes::right_handed_y_up(),
        ..Default::default()
    };
    let scene = ufbx::load_file(&path.to_string_lossy(), opts)
        .map_err(|e| format!("{}: {}", path.display(), e.description))?;
    let dir = path.parent().unwrap_or(Path::new("."));
    let mut finder = TextureFinder::new(dir);
    let mut model = ModelData::default();
    let mut sources: Vec<PathBuf> = Vec::new();
    // An OBJ's material libraries.
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("obj"))
        && let Ok(text) = std::fs::read_to_string(path)
    {
        for line in text.lines() {
            if let Some(name) = line.trim().strip_prefix("mtllib ") {
                sources.push(dir.join(name.trim()));
            }
        }
    }
    // Textures by their index in the file, read once.
    let mut textures: HashMap<u32, Option<usize>> = HashMap::new();
    // Each ufbx mesh → our meshes, one per material: the range they took.
    let mut mesh_ranges: Vec<std::ops::Range<usize>> = Vec::new();
    // Skinned meshes' skeletons, by the mesh's index.
    let mut mesh_skins: HashMap<u32, usize> = HashMap::new();
    let root_id = scene.root_node.element.typed_id;
    let index_of = |id: u32| -> Option<usize> {
        match id.cmp(&root_id) {
            std::cmp::Ordering::Equal => None,
            std::cmp::Ordering::Less => Some(id as usize),
            std::cmp::Ordering::Greater => Some(id as usize - 1),
        }
    };
    for mesh in scene.meshes.iter() {
        let start = model.meshes.len();
        // Its skeleton: a bone per cluster, bound by the cluster's geometry-to-bone matrix.
        let deformer = mesh.skin_deformers.first().map(|d| &**d);
        if let Some(d) = deformer {
            mesh_skins.insert(mesh.element.typed_id, model.skins.len());
            model.skins.push(ModelSkin {
                name: if d.element.name.is_empty() {
                    "Skin".to_owned()
                } else {
                    d.element.name.to_string()
                },
                joints: d
                    .clusters
                    .iter()
                    .map(|c| {
                        c.bone_node
                            .as_ref()
                            .and_then(|b| index_of(b.element.typed_id))
                            .unwrap_or(usize::MAX)
                    })
                    .collect(),
                inverse_bind: d
                    .clusters
                    .iter()
                    .map(|c| ufbx_matrix(&c.geometry_to_bone))
                    .collect(),
            });
        }
        let base_name = if mesh.element.name.is_empty() {
            format!("Mesh {}", mesh.element.typed_id)
        } else {
            mesh.element.name.to_string()
        };
        let parts: Vec<(Vec<u32>, Option<&ufbx::Material>)> = if mesh.material_parts.is_empty() {
            vec![((0..mesh.faces.len() as u32).collect(), None)]
        } else {
            mesh.material_parts
                .iter()
                .map(|p| {
                    (
                        p.face_indices.to_vec(),
                        mesh.materials.get(p.index as usize).map(|m| &**m),
                    )
                })
                .collect()
        };
        let count = parts.len();
        let mut tri = vec![0u32; mesh.max_face_triangles * 3];
        for (part_index, (faces, material)) in parts.into_iter().enumerate() {
            let mut vertices = Vertices::default();
            for fi in faces {
                let Some(&face) = mesh.faces.get(fi as usize) else {
                    continue;
                };
                let n = mesh.triangulate_face(&mut tri, face) as usize;
                for &i in tri.iter().take(n * 3) {
                    let i = i as usize;
                    let p = mesh.vertex_position[i];
                    let nr = if mesh.vertex_normal.exists {
                        let n = mesh.vertex_normal[i];
                        [n.x as f32, n.y as f32, n.z as f32]
                    } else {
                        [0.0, 1.0, 0.0]
                    };
                    // ufbx's V goes up; images' rows go down.
                    let uv = if mesh.vertex_uv.exists {
                        let t = mesh.vertex_uv[i];
                        [t.x as f32, 1.0 - t.y as f32]
                    } else {
                        [0.0, 0.0]
                    };
                    let color = if mesh.vertex_color.exists {
                        let c = mesh.vertex_color[i];
                        [c.x as f32, c.y as f32, c.z as f32, c.w as f32]
                    } else {
                        [1.0; 4]
                    };
                    let uv1 = match mesh.uv_sets.get(1) {
                        Some(set) if set.vertex_uv.exists => {
                            let t = set.vertex_uv[i];
                            [t.x as f32, 1.0 - t.y as f32]
                        }
                        _ => uv,
                    };
                    // Its four strongest bones.
                    let (mut bones, mut weights) = ([0u16; 4], [0f32; 4]);
                    if let Some(d) = deformer
                        && let Some(&v) = mesh.vertex_indices.get(i)
                        && let Some(sv) = d.vertices.get(v as usize)
                    {
                        let begin = sv.weight_begin as usize;
                        let mut ws: Vec<(u32, f32)> = (begin..begin + sv.num_weights as usize)
                            .filter_map(|k| d.weights.get(k))
                            .map(|w| (w.cluster_index, w.weight as f32))
                            .collect();
                        ws.sort_by(|a, b| b.1.total_cmp(&a.1));
                        for (k, (c, w)) in ws.into_iter().take(4).enumerate() {
                            bones[k] = c as u16;
                            weights[k] = w;
                        }
                    }
                    vertices.push(
                        [p.x as f32, p.y as f32, p.z as f32],
                        nr,
                        uv,
                        color,
                        uv1,
                        (bones, weights),
                    );
                }
            }
            if vertices.indices.is_empty() {
                continue;
            }
            let mut normal_map = None;
            let mut emission_color = [0.0f32; 3];
            if let Some(m) = material {
                let map = m
                    .pbr
                    .normal_map
                    .texture
                    .as_ref()
                    .or(m.fbx.normal_map.texture.as_ref())
                    .map(|t| &**t);
                normal_map = map.and_then(|t| {
                    *textures.entry(t.element.typed_id).or_insert_with(|| {
                        ufbx_texture(t, &mut finder, &mut sources).map(|img| {
                            model.images.push(Arc::new(img));
                            model.image_kinds.push(TextureKind::NormalMap);
                            model.images.len() - 1
                        })
                    })
                });
                let e = &m.fbx.emission_color;
                let f = if m.fbx.emission_factor.has_value {
                    m.fbx.emission_factor.value_vec4.x as f32
                } else {
                    1.0
                };
                if e.has_value {
                    emission_color = [
                        e.value_vec4.x as f32 * f,
                        e.value_vec4.y as f32 * f,
                        e.value_vec4.z as f32 * f,
                    ];
                }
            }
            let (color, texture) = match material {
                Some(m) => {
                    let (map, color) = material_color(m);
                    let texture = map.and_then(|t| {
                        *textures.entry(t.element.typed_id).or_insert_with(|| {
                            ufbx_texture(t, &mut finder, &mut sources).map(|img| {
                                model.images.push(Arc::new(img));
                                model.image_kinds.push(TextureKind::Color);
                                model.images.len() - 1
                            })
                        })
                    });
                    (color, texture)
                }
                None => ([1.0, 1.0, 1.0, 1.0], None),
            };
            let name = match (material, count > 1) {
                (Some(m), true) if !m.element.name.is_empty() => {
                    format!("{base_name} {}", m.element.name)
                }
                (_, true) => format!("{base_name} {part_index}"),
                _ => base_name.clone(),
            };
            // The rest of its material: metal and roughness (values and maps, packed into a
            // mask map with occlusion), emission's map, opacity, two sides, unlit.
            let mut look = ModelMaterial {
                name: material
                    .map(|m| m.element.name.to_string())
                    .unwrap_or_default(),
                normal_map,
                emission: emission_color,
                ..Default::default()
            };
            let mut color = color;
            if let Some(m) = material {
                let value = |map: &ufbx::MaterialMap| {
                    (map.has_value && !map.feature_disabled).then_some(map.value_vec4.x as f32)
                };
                let glossy = m.features.roughness_as_glossiness.enabled;
                // Blender's FBX keeps metal as the reflection factor, and opacity as one
                // less the transparency factor.
                let blender = m.shader_type == ufbx::ShaderType::BlenderPhong
                    || matches!(
                        scene.metadata.exporter,
                        ufbx::Exporter::BlenderBinary | ufbx::Exporter::BlenderAscii
                    );
                let metal_value = if blender {
                    value(&m.fbx.reflection_factor)
                } else {
                    value(&m.pbr.metalness)
                };
                if let Some(v) = metal_value {
                    look.metallic = v.clamp(0.0, 1.0);
                }
                if let Some(v) = value(&m.pbr.roughness) {
                    look.roughness = if glossy { 1.0 - v } else { v }.clamp(0.0, 1.0);
                } else if let Some(g) = value(&m.pbr.glossiness) {
                    look.roughness = (1.0 - g).clamp(0.0, 1.0);
                }
                let mut image = |t: Option<&ufbx::Texture>, kind: TextureKind| -> Option<usize> {
                    let t = t?;
                    *textures.entry(t.element.typed_id).or_insert_with(|| {
                        ufbx_texture(t, &mut finder, &mut sources).map(|img| {
                            model.images.push(Arc::new(img));
                            model.image_kinds.push(kind);
                            model.images.len() - 1
                        })
                    })
                };
                fn tex(map: &ufbx::MaterialMap) -> Option<&ufbx::Texture> {
                    map.texture.as_deref()
                }
                let metal = image(tex(&m.pbr.metalness), TextureKind::Data);
                let rough_map = tex(&m.pbr.roughness).or(tex(&m.pbr.glossiness));
                let rough_is_gloss = glossy || tex(&m.pbr.roughness).is_none();
                let rough = image(rough_map, TextureKind::Data);
                let ao = image(tex(&m.pbr.ambient_occlusion), TextureKind::Data);
                look.emission_map = image(
                    tex(&m.pbr.emission_color).or(tex(&m.fbx.emission_color)),
                    TextureKind::Color,
                );
                if metal.is_some() || rough.is_some() || ao.is_some() {
                    let get = |i: Option<usize>| i.and_then(|i| model.images.get(i)).cloned();
                    if let Some(mask) = mask_from_maps(
                        get(metal).as_deref(),
                        get(rough).as_deref(),
                        rough_is_gloss && rough.is_some(),
                        get(ao).as_deref(),
                    ) {
                        model.images.push(Arc::new(mask));
                        model.image_kinds.push(TextureKind::Data);
                        look.mask_map = Some(model.images.len() - 1);
                        // The map holds them; the factors don't scale them down (smoothness
                        // is 1 - roughness and multiplies the map's: roughness 0).
                        if metal.is_some() {
                            look.metallic = 1.0;
                        }
                        if rough.is_some() {
                            look.roughness = 0.0;
                        }
                    }
                }
                if look.emission_map.is_some() && look.emission == [0.0; 3] {
                    look.emission = [1.0; 3];
                }
                // See-through: its opacity under 1, or an opacity map. A classic (Phong,
                // Lambert) material without a PBR opacity (3ds Max's, Maya's) keeps it as its
                // transparency: its factor times its colour's (glass: 0.47 white, 0.53 opaque).
                let classic = || {
                    let factor = value(&m.fbx.transparency_factor)?;
                    let tc = &m.fbx.transparency_color;
                    let colour = if tc.has_value && !tc.feature_disabled {
                        ((tc.value_vec4.x + tc.value_vec4.y + tc.value_vec4.z) / 3.0) as f32
                    } else {
                        1.0
                    };
                    Some(1.0 - factor * colour)
                };
                let opacity = if blender {
                    value(&m.fbx.transparency_factor).map(|t| 1.0 - t)
                } else {
                    value(&m.pbr.opacity).or_else(classic)
                }
                .unwrap_or(1.0);
                if opacity < 0.999 || tex(&m.pbr.opacity).is_some() {
                    look.surface = SurfaceMode::Transparent;
                    color[3] = opacity.clamp(0.0, 1.0);
                }
                look.unlit = m.features.unlit.enabled;
            }
            model.meshes.push(ModelMesh {
                name,
                data: Arc::new(
                    MeshData::new(
                        vertices.positions,
                        Some(vertices.normals),
                        Some(vertices.uvs),
                        vertices.indices,
                    )
                    .with_colors(mesh.vertex_color.exists.then_some(vertices.colors))
                    .with_uv1((mesh.uv_sets.len() > 1).then_some(vertices.uvs1))
                    .with_skin(
                        deformer.map(|_| vertices.joints),
                        deformer.map(|_| vertices.weights),
                    ),
                ),
                color,
                texture,
                material: look,
            });
        }
        mesh_ranges.push(start..model.meshes.len());
    }
    // Nodes: every one but ufbx's own root, whose children are the model's top.
    for node in scene.nodes.iter() {
        if node.element.typed_id == root_id {
            continue;
        }
        let t = &node.local_transform;
        let meshes = node
            .mesh
            .as_ref()
            .and_then(|m| mesh_ranges.get(m.element.typed_id as usize).cloned())
            .map(|r| r.collect())
            .unwrap_or_default();
        model.nodes.push(ModelNode {
            name: if node.element.name.is_empty() {
                format!("Node {}", node.element.typed_id)
            } else {
                node.element.name.to_string()
            },
            position: Vec3::new(
                t.translation.x as f32,
                t.translation.y as f32,
                t.translation.z as f32,
            ),
            rotation: Quat::from_xyzw(
                t.rotation.x as f32,
                t.rotation.y as f32,
                t.rotation.z as f32,
                t.rotation.w as f32,
            )
            .normalize(),
            scale: Vec3::new(t.scale.x as f32, t.scale.y as f32, t.scale.z as f32),
            meshes,
            children: node
                .children
                .iter()
                .filter_map(|c| index_of(c.element.typed_id))
                .collect(),
            light: node.light.as_ref().map(|l| fbx_light(l)),
            camera: node.camera.as_ref().map(|c| fbx_camera(c)),
            skin: node
                .mesh
                .as_ref()
                .and_then(|m| mesh_skins.get(&m.element.typed_id).copied()),
            hidden: false,
            collider: None,
        });
    }
    // Animations: each stack baked to keys per node.
    for stack in scene.anim_stacks.iter() {
        let Ok(baked) = ufbx::bake_anim(&scene, &stack.anim, ufbx::BakeOpts::default()) else {
            continue;
        };
        let begin = baked.playback_time_begin;
        let mut channels = Vec::new();
        for bn in baked.nodes.iter() {
            let Some(node) = index_of(bn.typed_id) else {
                continue;
            };
            let t = |k: f64| (k - begin).max(0.0) as f32;
            let vec3 = |keys: &[ufbx::BakedVec3], property| ModelChannel {
                node,
                property,
                times: keys.iter().map(|k| t(k.time)).collect(),
                values: keys
                    .iter()
                    .map(|k| [k.value.x as f32, k.value.y as f32, k.value.z as f32, 0.0])
                    .collect(),
                step: false,
            };
            if !bn.translation_keys.is_empty() {
                channels.push(vec3(&bn.translation_keys, ChannelProperty::Translation));
            }
            if !bn.rotation_keys.is_empty() {
                channels.push(ModelChannel {
                    node,
                    property: ChannelProperty::Rotation,
                    times: bn.rotation_keys.iter().map(|k| t(k.time)).collect(),
                    values: bn
                        .rotation_keys
                        .iter()
                        .map(|k| {
                            let q = k.value;
                            [q.x as f32, q.y as f32, q.z as f32, q.w as f32]
                        })
                        .collect(),
                    step: false,
                });
            }
            if !bn.scale_keys.is_empty() {
                channels.push(vec3(&bn.scale_keys, ChannelProperty::Scale));
            }
        }
        if channels.is_empty() {
            continue;
        }
        model.animations.push(ModelAnimation {
            name: if stack.element.name.is_empty() {
                format!("Animation {}", model.animations.len())
            } else {
                stack.element.name.to_string()
            },
            channels,
        });
    }
    model.roots = scene
        .root_node
        .children
        .iter()
        .filter_map(|c| index_of(c.element.typed_id))
        .collect();
    sources.sort();
    sources.dedup();
    model.sources = sources;
    Ok(model)
}

/// Triangle corners made into indexed vertices: equal corners are shared.
#[derive(Default)]
struct Vertices {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    colors: Vec<[f32; 4]>,
    uvs1: Vec<[f32; 2]>,
    joints: Vec<[u16; 4]>,
    weights: Vec<[f32; 4]>,
    indices: Vec<u32>,
    seen: HashMap<[u32; 22], u32>,
}

impl Vertices {
    fn push(
        &mut self,
        p: [f32; 3],
        n: [f32; 3],
        uv: [f32; 2],
        color: [f32; 4],
        uv1: [f32; 2],
        (bones, weights): ([u16; 4], [f32; 4]),
    ) {
        let mut key = [0u32; 22];
        for (k, v) in key.iter_mut().zip(
            p.iter()
                .chain(&n)
                .chain(&uv)
                .chain(&color)
                .chain(&uv1)
                .chain(&weights),
        ) {
            *k = v.to_bits();
        }
        for (k, b) in key[18..].iter_mut().zip(bones) {
            *k = u32::from(b);
        }
        let next = self.positions.len() as u32;
        let index = *self.seen.entry(key).or_insert(next);
        if index == next {
            self.positions.push(p);
            self.normals.push(n);
            self.uvs.push(uv);
            self.colors.push(color);
            self.uvs1.push(uv1);
            self.joints.push(bones);
            self.weights.push(weights);
        }
        self.indices.push(index);
    }
}

/// A ufbx affine matrix as a 4×4 one.
fn ufbx_matrix(m: &ufbx::Matrix) -> Mat4 {
    Mat4::from_cols_array(&[
        m.m00 as f32,
        m.m10 as f32,
        m.m20 as f32,
        0.0,
        m.m01 as f32,
        m.m11 as f32,
        m.m21 as f32,
        0.0,
        m.m02 as f32,
        m.m12 as f32,
        m.m22 as f32,
        0.0,
        m.m03 as f32,
        m.m13 as f32,
        m.m23 as f32,
        1.0,
    ])
}

/// A material's base colour (and its texture): the PBR one if it has it, else the classic
/// diffuse colour.
/// An FBX light as a model's light: its intensity (1 is FBX's 100%) in the units the
/// engine's lights count (see `ModelLight`), its cone's full angles halved.
fn fbx_light(l: &ufbx::Light) -> ModelLight {
    let kind = match l.type_ {
        ufbx::LightType::Directional => ModelLightKind::Directional,
        ufbx::LightType::Spot => ModelLightKind::Spot,
        _ => ModelLightKind::Point,
    };
    let half = |deg: f64| (deg as f32 * 0.5).to_radians();
    ModelLight {
        kind,
        color: [l.color.x as f32, l.color.y as f32, l.color.z as f32],
        // 683 lumens a watt: what the engine divides a file's light by.
        intensity: l.intensity as f32 * 683.0,
        range: None,
        inner_cone: half(l.inner_angle).max(0.0),
        outer_cone: half(l.outer_angle).max(half(l.inner_angle)).max(0.01),
    }
}

/// An FBX camera as a model's camera.
fn fbx_camera(c: &ufbx::Camera) -> ModelCamera {
    let ortho = c.projection_mode == ufbx::ProjectionMode::Orthographic;
    ModelCamera {
        orthographic: ortho,
        yfov: (c.field_of_view_deg.y as f32)
            .clamp(1.0, 179.0)
            .to_radians(),
        half_height: (c.orthographic_size.y as f32 * 0.5).max(0.01),
        near: (c.near_plane as f32).max(0.001),
        far: (c.far_plane > c.near_plane).then_some(c.far_plane as f32),
    }
}

/// A mask map (R metallic, G occlusion, A smoothness) from separate greyscale maps (their
/// red channel): metal, roughness (or glossiness when `glossy`) and occlusion. The first
/// map there gives the size; maps of another size are scaled to it.
fn mask_from_maps(
    metal: Option<&ImageData>,
    rough: Option<&ImageData>,
    glossy: bool,
    ao: Option<&ImageData>,
) -> Option<ImageData> {
    let base = metal.or(rough).or(ao)?;
    let (w, h) = (base.width, base.height);
    let n = (w * h) as usize;
    let metal = metal.and_then(|i| sized_as(i, w, h));
    let rough = rough.and_then(|i| sized_as(i, w, h));
    let ao = ao.and_then(|i| sized_as(i, w, h));
    let (metal, rough, ao) = (metal.as_deref(), rough.as_deref(), ao.as_deref());
    let mut rgba = vec![0u8; n * 4];
    for p in 0..n {
        let r = |i: Option<&ImageData>, d: u8| i.map_or(d, |i| i.rgba[p * 4]);
        let smooth = match rough {
            Some(_) if glossy => r(rough, 128),
            Some(_) => 255 - r(rough, 128),
            None => 255,
        };
        rgba[p * 4] = r(metal, 255);
        rgba[p * 4 + 1] = r(ao, 255);
        rgba[p * 4 + 3] = smooth;
    }
    Some(ImageData {
        width: w,
        height: h,
        rgba,
        bc: None,
        hdr: Vec::new(),
    })
}

fn material_color(m: &ufbx::Material) -> (Option<&ufbx::Texture>, [f32; 4]) {
    let map = if m.pbr.base_color.has_value {
        &m.pbr.base_color
    } else {
        &m.fbx.diffuse_color
    };
    let c = map.value_vec4;
    let color = if map.has_value {
        [c.x as f32, c.y as f32, c.z as f32, 1.0]
    } else {
        [1.0, 1.0, 1.0, 1.0]
    };
    let texture = m
        .pbr
        .base_color
        .texture
        .as_ref()
        .or(m.fbx.diffuse_color.texture.as_ref())
        .map(|t| &**t);
    (texture, color)
}

/// Where a model's texture files are: where it says, next to the model, or anywhere in the
/// project (its `Assets` folder, the one with an `umbara.toml` beside it) by the file's name,
/// or failing that by its name with any image extension (a model naming `Rock.psd` finds
/// `Rock.png`). Case doesn't matter. The project's images are listed once, when first needed.
pub(crate) struct TextureFinder {
    dir: PathBuf,
    /// Lower-cased file names and stems → the first such file (in path order).
    project: Option<(HashMap<String, PathBuf>, HashMap<String, PathBuf>)>,
}

impl TextureFinder {
    pub fn new(dir: &Path) -> TextureFinder {
        TextureFinder {
            dir: dir.to_owned(),
            project: None,
        }
    }

    /// The project's `Assets` folder above `dir`, if it's in one.
    fn assets_root(dir: &Path) -> Option<PathBuf> {
        dir.ancestors()
            .find(|a| {
                a.file_name()
                    .is_some_and(|n| n.eq_ignore_ascii_case("assets"))
                    && a.parent().is_some_and(|p| p.join("umbara.toml").is_file())
            })
            .map(Path::to_owned)
    }

    /// The file `name` (a path as a model wrote it, maybe from another machine) is.
    pub fn find(&mut self, name: &str) -> Option<PathBuf> {
        let file = name.rsplit(['\\', '/']).next().filter(|n| !n.is_empty())?;
        let beside = self.dir.join(file);
        if beside.is_file() {
            return Some(beside);
        }
        if self.project.is_none() {
            let mut by_name = HashMap::new();
            let mut by_stem = HashMap::new();
            if let Some(root) = Self::assets_root(&self.dir) {
                let mut all: Vec<PathBuf> = walk_files(&root)
                    .into_iter()
                    .filter(|p| crate::AssetKind::of(p) == crate::AssetKind::Texture)
                    .collect();
                all.sort();
                for p in all {
                    if let Some(n) = p.file_name() {
                        by_name
                            .entry(n.to_string_lossy().to_lowercase())
                            .or_insert_with(|| p.clone());
                    }
                    if let Some(n) = p.file_stem() {
                        by_stem
                            .entry(n.to_string_lossy().to_lowercase())
                            .or_insert_with(|| p.clone());
                    }
                }
            }
            self.project = Some((by_name, by_stem));
        }
        let (by_name, by_stem) = self.project.as_ref()?;
        let lower = file.to_lowercase();
        let stem = Path::new(&lower)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        by_name.get(&lower).or_else(|| by_stem.get(&stem)).cloned()
    }
}

/// Every file under `root` (not hidden folders).
fn walk_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut todo = vec![root.to_owned()];
    while let Some(d) = todo.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                if !e.file_name().to_string_lossy().starts_with('.') {
                    todo.push(p);
                }
            } else {
                out.push(p);
            }
        }
    }
    out
}

/// A texture an FBX or OBJ uses: embedded (any format images read in, DDS included), or the
/// file it names: where it says, or found as [`TextureFinder`] does (noted in `sources`).
fn ufbx_texture(
    t: &ufbx::Texture,
    finder: &mut TextureFinder,
    sources: &mut Vec<PathBuf>,
) -> Option<ImageData> {
    if !t.content.is_empty()
        && let Ok(img) = crate::pak::decode_image(&t.content)
    {
        return Some(img);
    }
    let dir = finder.dir.clone();
    let named = |s: &str| (!s.is_empty()).then(|| PathBuf::from(s));
    let found = [
        named(&t.absolute_filename),
        named(&t.relative_filename).map(|p| dir.join(p)),
        named(&t.filename).map(|p| dir.join(p)),
    ]
    .into_iter()
    .flatten()
    .find(|p| p.is_file())
    .or_else(|| {
        [&t.filename, &t.relative_filename, &t.absolute_filename]
            .into_iter()
            .find_map(|n| finder.find(n))
    });
    let Some(p) = found else {
        // Not there yet: where it's looked for first (beside the model, by its name) is noted
        // as a source too, so the model is imported again when it comes.
        let beside = [&t.filename, &t.relative_filename, &t.absolute_filename]
            .into_iter()
            .find_map(|n| n.rsplit(['\\', '/']).next().filter(|f| !f.is_empty()))
            .map(|f| dir.join(f));
        if let Some(b) = beside
            && !sources.contains(&b)
        {
            sources.push(b);
        }
        return None;
    };
    let img = load_image(&p).ok();
    sources.push(p);
    img
}

pub(crate) fn convert_image(img: &gltf::image::Data) -> ImageData {
    use gltf::image::Format;
    let px = &img.pixels;
    let rgba: Vec<u8> = match img.format {
        Format::R8G8B8A8 => px.clone(),
        Format::R8G8B8 => px
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|c| [c[0], c[1], c[2], 255])
            .collect(),
        Format::R8G8 => px
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|c| [c[0], c[0], c[0], c[1]])
            .collect(),
        Format::R8 => px.iter().flat_map(|&v| [v, v, v, 255]).collect(),
        // 16-bit and float images: the high byte of each channel is close enough for now.
        Format::R16G16B16A16 => px
            .as_chunks::<8>()
            .0
            .iter()
            .flat_map(|c| [c[1], c[3], c[5], c[7]])
            .collect(),
        Format::R16G16B16 => px
            .as_chunks::<6>()
            .0
            .iter()
            .flat_map(|c| [c[1], c[3], c[5], 255])
            .collect(),
        // Grey (and grey with alpha), 16-bit.
        Format::R16 => px
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|c| [c[1], c[1], c[1], 255])
            .collect(),
        Format::R16G16 => px
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|c| [c[1], c[1], c[1], c[3]])
            .collect(),
        // Floats: high dynamic range, as an HDR file's pixels are kept.
        Format::R32G32B32FLOAT | Format::R32G32B32A32FLOAT => {
            let n = if img.format == Format::R32G32B32FLOAT {
                3
            } else {
                4
            };
            let f: Vec<f32> = px
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_ne_bytes(*b))
                .collect();
            let rgba: Vec<f32> = f
                .chunks_exact(n)
                .flat_map(|c| [c[0], c[1], c[2], if n == 4 { c[3] } else { 1.0 }])
                .collect();
            if rgba.len() == (img.width * img.height * 4) as usize {
                return ImageData::from_hdr(img.width, img.height, &rgba);
            }
            Vec::new()
        }
    };
    let expected = (img.width * img.height * 4) as usize;
    let rgba = if rgba.len() == expected {
        rgba
    } else {
        vec![255; expected]
    };
    ImageData {
        width: img.width,
        height: img.height,
        rgba,
        bc: None,
        hdr: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes `json` as `name.gltf` in a fresh folder and reads it.
    fn read_gltf(name: &str, json: &str) -> Result<ModelData, String> {
        let dir = std::env::temp_dir().join(format!("umbara-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!("{name}.gltf"));
        let _ = std::fs::write(&path, json);
        let model = load_model(&path);
        let _ = std::fs::remove_dir_all(&dir);
        model
    }

    fn le(v: &[f32]) -> Vec<u8> {
        v.iter().flat_map(|x| x.to_le_bytes()).collect()
    }

    /// 16-bit grey pictures (in a data URI, which the glTF reader decodes) keep their greys,
    /// with their alpha.
    #[test]
    fn sixteen_bit_grey_images_keep_their_greys() {
        let grey =
            image::ImageBuffer::<image::Luma<u16>, _>::from_pixel(2, 2, image::Luma([0x4080]));
        let grey_alpha = image::ImageBuffer::<image::LumaA<u16>, _>::from_pixel(
            2,
            2,
            image::LumaA([0x4080, 0x8000]),
        );
        for (img, want) in [
            (image::DynamicImage::ImageLuma16(grey), [64, 64, 64, 255]),
            (
                image::DynamicImage::ImageLumaA16(grey_alpha),
                [64, 64, 64, 128],
            ),
        ] {
            let mut png = std::io::Cursor::new(Vec::new());
            assert!(img.write_to(&mut png, image::ImageFormat::Png).is_ok());
            let uri = format!(
                "data:image/png;base64,{}",
                crate::testing::base64(png.get_ref())
            );
            let source = gltf::image::Source::Uri {
                uri: &uri,
                mime_type: None,
            };
            let data = gltf::image::Data::from_source(source, Some(&std::env::temp_dir()), &[]);
            let Ok(data) = data else {
                unreachable!("{:?}", data.err())
            };
            let got = convert_image(&data);
            assert!(
                got.rgba.as_chunks::<4>().0.iter().all(|p| *p == want),
                "{:?}",
                &got.rgba[..4]
            );
        }
    }

    /// An occlusion map of another size than the metallic/roughness one is scaled to it, not
    /// left out; maps of one size are combined as they were.
    #[test]
    fn mask_maps_scale_maps_of_another_size() {
        let flat = |w: u32, px: [u8; 4]| ImageData {
            width: w,
            height: w,
            rgba: px.repeat((w * w) as usize),
            bc: None,
            hdr: Vec::new(),
        };
        let mr = flat(4, [0, 64, 200, 255]);
        let small_ao = flat(2, [100, 100, 100, 255]);
        let same_ao = flat(4, [100, 100, 100, 255]);
        for ao in [&small_ao, &same_ao] {
            let mask = mask_from_gltf(Some(&mr), Some(ao), 1.0);
            let Some(mask) = mask else {
                unreachable!("a mask")
            };
            assert_eq!((mask.width, mask.height), (4, 4));
            assert!(
                mask.rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|p| *p == [200, 100, 0, 191]),
                "{:?}",
                &mask.rgba[..8]
            );
            let maps = mask_from_maps(Some(&mr), None, false, Some(ao));
            assert!(maps.is_some_and(|m| m.rgba.as_chunks::<4>().0.iter().all(|p| p[1] == 100)));
        }
    }

    /// glTF's roughness factor scales the texture's roughness, and lands in the map: the
    /// material's smoothness (which multiplies the map's) is then 1. An occlusion map alone
    /// leaves the smoothness to the material (it used to be 0 there, every object matte).
    #[test]
    fn gltf_roughness_factors_are_baked_into_the_mask() {
        let flat = |px: [u8; 4]| ImageData {
            width: 2,
            height: 2,
            rgba: px.repeat(4),
            bc: None,
            hdr: Vec::new(),
        };
        let alpha = |m: Option<ImageData>| m.map(|m| m.rgba[3]);
        let mr = flat([0, 200, 0, 255]);
        assert_eq!(alpha(mask_from_gltf(Some(&mr), None, 1.0)), Some(55));
        assert_eq!(alpha(mask_from_gltf(Some(&mr), None, 0.5)), Some(155));
        assert_eq!(alpha(mask_from_gltf(None, Some(&mr), 0.3)), Some(255));
    }

    /// A mesh made again as import settings used to make every mesh (at its own size, with
    /// its own normals).
    fn remade_as_before(d: &MeshData) -> MeshData {
        fn some<T>(v: Vec<T>) -> Option<Vec<T>> {
            (!v.is_empty()).then_some(v)
        }
        let one = |p: &[f32; 3]| p.map(|c| c * 1.0);
        let data = MeshData::new(
            d.positions.iter().map(one).collect(),
            Some(d.normals.clone()),
            Some(d.uvs.clone()),
            d.indices.clone(),
        )
        .with_colors(some(d.colors.clone()))
        .with_uv1(some(d.uvs1.clone()))
        .with_skin(some(d.joints.clone()), some(d.weights.clone()));
        if d.morphs.is_empty() {
            return data;
        }
        let morphs = d
            .morphs
            .iter()
            .map(|t| crate::mesh::MorphTarget {
                name: t.name.clone(),
                positions: t.positions.iter().map(one).collect(),
                normals: t.normals.clone(),
            })
            .collect();
        data.with_morphs(morphs, d.morph_weights.clone())
    }

    /// Settings that keep a model's size and normals (turned, parts hidden) leave its meshes
    /// as they were read: the same as made again. Nodes' paths worked out together are each
    /// node's own.
    #[test]
    fn meshes_at_their_own_size_are_kept_as_read() {
        for (name, json) in [
            ("keep-rich", crate::testing::rich_gltf()),
            ("keep-skinned", crate::testing::skinned_gltf()),
        ] {
            let read = || {
                let m = read_gltf(name, &json);
                let Ok(m) = m else {
                    unreachable!("{name}: {:?}", m.err());
                };
                m
            };
            let before: Vec<MeshData> = read()
                .meshes
                .iter()
                .map(|m| remade_as_before(&m.data))
                .collect();
            let model = read();
            let paths = model.node_paths();
            assert_eq!(paths.len(), model.nodes.len());
            for (n, p) in paths.iter().enumerate() {
                assert_eq!(*p, model.node_path(n));
            }
            let settings = ModelImport {
                forward: ModelForward::PosZ,
                hidden: vec![paths[0].clone()],
                ..Default::default()
            };
            let model = model.with_import(&settings);
            assert!(model.nodes[0].hidden);
            let after: Vec<MeshData> = model.meshes.iter().map(|m| (*m.data).clone()).collect();
            assert!(!after.is_empty());
            assert_eq!(after, before, "{name}");
        }
    }

    /// Baking scales follows each node once: nodes that loop don't hang it, a child two
    /// parents name is scaled once.
    #[test]
    fn baking_scales_follows_each_node_once() {
        let node = |name: &str, scale: f32, children: Vec<usize>| ModelNode {
            name: name.into(),
            position: Vec3::X,
            rotation: Quat::IDENTITY,
            scale: Vec3::splat(scale),
            meshes: Vec::new(),
            children,
            light: None,
            camera: None,
            skin: None,
            hidden: false,
            collider: None,
        };
        let model = ModelData {
            nodes: vec![
                node("A", 2.0, vec![2]),
                node("B", 3.0, vec![2]),
                node("C", 1.0, vec![3]),
                node("D", 1.0, vec![2]),
            ],
            roots: vec![0, 1],
            ..Default::default()
        };
        let model = model.with_import(&ModelImport {
            bake_scale: true,
            ..Default::default()
        });
        let p = |n: usize| model.nodes[n].position.x;
        assert_eq!((p(0), p(1)), (1.0, 1.0));
        assert!(p(2) == 2.0 || p(2) == 3.0, "scaled once: {}", p(2));
        assert_eq!(p(3), p(2));
    }

    /// Morph targets come in named, with the mesh's weights, and their weights' animation
    /// as a channel per target; they travel through the import cache and mix as weighted.
    #[test]
    fn gltf_morph_targets_and_their_weights_are_read() {
        use crate::testing::base64;
        let mut data = le(&[0., 0., 0., 1., 0., 0., 0., 1., 0.]);
        // The target: the top vertex up by 1.
        data.extend(le(&[0., 0., 0., 0., 0., 0., 0., 1., 0.]));
        // Two keys, at 0 and 1 s, weights 0 then 1.
        data.extend(le(&[0., 1.]));
        data.extend(le(&[0., 1.]));
        let json = format!(
            r#"{{"asset": {{"version": "2.0"}}, "scenes": [{{"nodes": [0]}}],
            "nodes": [{{"name": "Face", "mesh": 0}}],
            "meshes": [{{"name": "Face", "weights": [0.5], "extras": {{"targetNames": ["Smile"]}},
                "primitives": [{{"attributes": {{"POSITION": 0}}, "targets": [{{"POSITION": 1}}]}}]}}],
            "animations": [{{"channels": [{{"sampler": 0, "target": {{"node": 0, "path": "weights"}}}}],
                "samplers": [{{"input": 2, "output": 3}}]}}],
            "buffers": [{{"byteLength": 88, "uri": "data:application/octet-stream;base64,{}"}}],
            "bufferViews": [{{"buffer": 0, "byteLength": 36}}, {{"buffer": 0, "byteOffset": 36, "byteLength": 36}},
                {{"buffer": 0, "byteOffset": 72, "byteLength": 8}}, {{"buffer": 0, "byteOffset": 80, "byteLength": 8}}],
            "accessors": [
                {{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0]}},
                {{"bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [0, 1, 0]}},
                {{"bufferView": 2, "componentType": 5126, "count": 2, "type": "SCALAR", "min": [0], "max": [1]}},
                {{"bufferView": 3, "componentType": 5126, "count": 2, "type": "SCALAR"}}]}}"#,
            base64(&data)
        );
        let model = read_gltf("morphs", &json);
        let Ok(model) = model else {
            unreachable!("{:?}", model.err());
        };
        let d = &model.meshes[0].data;
        assert_eq!(d.morphs.len(), 1);
        assert_eq!(d.morphs[0].name, "Smile");
        assert_eq!(d.morph_weights, [0.5]);
        let ch = &model.animations[0].channels;
        assert_eq!(ch.len(), 1);
        assert_eq!(ch[0].property, ChannelProperty::Weight(0));
        assert_eq!(
            ch[0].values.iter().map(|v| v[0]).collect::<Vec<_>>(),
            [0.0, 1.0]
        );
        let back = crate::pak::encode_model(&model).and_then(|b| crate::pak::decode_model(&b));
        let Ok(back) = back else {
            unreachable!("{:?}", back.err());
        };
        assert_eq!(back.meshes[0].data, model.meshes[0].data);
        assert_eq!(back.animations, model.animations);
        let mut out = MeshData::default();
        d.morph_into(&[0.5], &mut out);
        assert_eq!(out.positions[2], [0.0, 1.5, 0.0]);
        assert!((out.max.y - 1.5).abs() < 1e-6);
        // Imported at twice the size: its morph targets kept, their moves doubled; with
        // flat normals, a move per corner.
        let Ok(model) = read_gltf("morphs2", &json) else {
            unreachable!()
        };
        let model = model.with_import(&ModelImport {
            scale: 2.0,
            ..Default::default()
        });
        let d = &model.meshes[0].data;
        assert_eq!(d.morphs.len(), 1, "kept");
        assert_eq!(d.morphs[0].positions[2], [0.0, 2.0, 0.0]);
        assert_eq!(d.morph_weights, [0.5]);
        let Ok(model) = read_gltf("morphs3", &json) else {
            unreachable!()
        };
        let model = model.with_import(&ModelImport {
            normals: NormalsImport::Flat,
            ..Default::default()
        });
        let d = &model.meshes[0].data;
        assert_eq!(d.morphs[0].positions.len(), d.positions.len());
    }

    /// Baked: a node scaled 100 (as Blender's files do) gives its mesh at its real size and
    /// sits at 1; its child's position grows with it; a non-uniform scale stays; a mesh
    /// used at two sizes is copied.
    #[test]
    fn baked_scales_go_into_the_meshes() {
        let tri = || {
            Arc::new(MeshData::new(
                vec![[0.0, 0.0, 0.0], [0.01, 0.0, 0.0], [0.0, 0.01, 0.0]],
                None,
                None,
                vec![0, 1, 2],
            ))
        };
        let mesh = |data| ModelMesh {
            name: "Tri".into(),
            data,
            color: [1.0; 4],
            texture: None,
            material: ModelMaterial::default(),
        };
        let node =
            |name: &str, position: Vec3, scale: Vec3, meshes: Vec<usize>, children| ModelNode {
                name: name.into(),
                position,
                rotation: Quat::IDENTITY,
                scale,
                meshes,
                children,
                light: None,
                camera: None,
                skin: None,
                hidden: false,
                collider: None,
            };
        let model = || ModelData {
            meshes: vec![mesh(tri())],
            nodes: vec![
                node("Body", Vec3::ZERO, Vec3::splat(100.0), vec![0], vec![1, 2]),
                node(
                    "Wheel",
                    Vec3::new(0.02, 0.0, 0.0),
                    Vec3::ONE,
                    vec![0],
                    vec![],
                ),
                node("Flat", Vec3::ZERO, Vec3::new(1.0, 2.0, 1.0), vec![], vec![]),
                node("Small", Vec3::ZERO, Vec3::ONE, vec![0], vec![]),
            ],
            roots: vec![0, 3],
            ..Default::default()
        };
        // Not baked: as the file has it.
        let plain = model().with_import(&ModelImport::default());
        assert_eq!(plain.nodes[0].scale, Vec3::splat(100.0));
        let baked = model().with_import(&ModelImport {
            bake_scale: true,
            ..Default::default()
        });
        let n = &baked.nodes;
        assert_eq!(n[0].scale, Vec3::ONE);
        assert_eq!(
            n[1].position,
            Vec3::new(2.0, 0.0, 0.0),
            "the child's place grows"
        );
        assert_eq!(n[2].scale, Vec3::new(1.0, 2.0, 1.0), "non-uniform: kept");
        let size = |i: usize| baked.meshes[i].data.positions[1][0];
        assert!((size(n[0].meshes[0]) - 1.0).abs() < 1e-5, "a meter across");
        assert_eq!(n[1].meshes, n[0].meshes, "the same size: shared");
        assert!(
            (size(n[3].meshes[0]) - 0.01).abs() < 1e-7,
            "unscaled: its own copy"
        );
        assert_eq!(baked.meshes.len(), 2);
    }

    /// A kit's piece saved away from the origin: Root At Origin puts its top node there
    /// (its animation too), its parts kept where they are on it.
    #[test]
    fn models_saved_away_from_the_origin_are_put_on_it() {
        let node = |name: &str, position: Vec3, children: Vec<usize>| ModelNode {
            name: name.to_owned(),
            position,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
            meshes: vec![],
            children,
            light: None,
            camera: None,
            skin: None,
            hidden: false,
            collider: None,
        };
        let model = || ModelData {
            nodes: vec![
                node("Ship", Vec3::new(20.0, 2.0, 18.0), vec![1]),
                node("Wing", Vec3::new(1.0, 0.0, 0.0), vec![]),
            ],
            roots: vec![0],
            animations: vec![ModelAnimation {
                name: "Hover".to_owned(),
                channels: vec![ModelChannel {
                    node: 0,
                    property: ChannelProperty::Translation,
                    times: vec![0.0, 1.0],
                    values: vec![[20.0, 2.0, 18.0, 0.0], [20.0, 3.0, 18.0, 0.0]],
                    step: false,
                }],
            }],
            ..Default::default()
        };
        assert_eq!(model().roots_offset(), Vec3::new(20.0, 2.0, 18.0));
        let kept = model().with_import(&ModelImport::default());
        assert_eq!(
            kept.nodes[0].position,
            Vec3::new(20.0, 2.0, 18.0),
            "as saved"
        );
        let m = model().with_import(&ModelImport {
            root_at_origin: true,
            ..Default::default()
        });
        assert_eq!(m.nodes[0].position, Vec3::ZERO);
        assert_eq!(
            m.nodes[1].position,
            Vec3::new(1.0, 0.0, 0.0),
            "the part on it"
        );
        assert_eq!(
            m.animations[0].channels[0].values[1][..3],
            [0.0, 1.0, 0.0],
            "it hovers in place"
        );
    }

    /// A cut-out material whose picture has no alpha is told (once), unless it's remapped;
    /// one whose picture has alpha isn't.
    #[test]
    fn cutouts_without_alpha_are_told() {
        use crate::testing::base64;
        let png = |alpha: u8| {
            let img = ImageData {
                width: 2,
                height: 2,
                rgba: [40, 160, 40, alpha].repeat(4),
                bc: None,
                hdr: Vec::new(),
            };
            let Ok(bytes) = crate::pak::encode_png(&img) else {
                unreachable!("a PNG")
            };
            base64(&bytes)
        };
        let data = le(&[0., 0., 0., 1., 0., 0., 0., 1., 0.]);
        let json = format!(
            r#"{{"asset": {{"version": "2.0"}}, "scenes": [{{"nodes": [0]}}], "scene": 0,
            "nodes": [{{"mesh": 0}}],
            "meshes": [{{"name": "Plant", "primitives": [
                {{"attributes": {{"POSITION": 0}}, "material": 0}},
                {{"attributes": {{"POSITION": 0}}, "material": 0}},
                {{"attributes": {{"POSITION": 0}}, "material": 1}}]}}],
            "materials": [
                {{"name": "Leaves", "alphaMode": "MASK",
                  "pbrMetallicRoughness": {{"baseColorTexture": {{"index": 0}}}}}},
                {{"name": "Petals", "alphaMode": "MASK",
                  "pbrMetallicRoughness": {{"baseColorTexture": {{"index": 1}}}}}}],
            "textures": [{{"source": 0}}, {{"source": 1}}],
            "images": [{{"uri": "data:image/png;base64,{}"}}, {{"uri": "data:image/png;base64,{}"}}],
            "buffers": [{{"byteLength": 36, "uri": "data:application/octet-stream;base64,{}"}}],
            "bufferViews": [{{"buffer": 0, "byteLength": 36}}],
            "accessors": [{{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
                "min": [0, 0, 0], "max": [1, 1, 0]}}]}}"#,
            png(255),
            png(0),
            base64(&data)
        );
        let model = read_gltf("cutouts", &json);
        let Ok(model) = model else {
            unreachable!("{:?}", model.err());
        };
        let told = model.with_import(&ModelImport::default()).warnings;
        let leaves: Vec<_> = told.iter().filter(|w| w.contains("\"Leaves\"")).collect();
        assert_eq!(leaves.len(), 1, "{told:?}");
        assert!(leaves[0].contains("nothing is cut away"), "{told:?}");
        assert!(!told.iter().any(|w| w.contains("Petals")), "{told:?}");
        let mut remapped = ModelImport::default();
        remapped
            .remap
            .insert("Leaves".into(), "0123456789abcdef0123456789abcdef".into());
        let again = read_gltf("cutouts", &json);
        let Ok(again) = again else {
            unreachable!("{:?}", again.err());
        };
        let told = again.with_import(&remapped).warnings;
        assert!(!told.iter().any(|w| w.contains("Leaves")), "{told:?}");
    }

    /// A triangle whose one material has `extensions` (JSON, inside `"extensions": {…}`), and
    /// two 2×2 pictures: one of `[10, 100, 200, 50]`, one of `[60, 160, 30, 90]`; the
    /// material Standard would take from it, and the model.
    fn layered_gltf(name: &str, extensions: &str) -> (ModelData, MaterialData) {
        use crate::testing::base64;
        let png = |px: [u8; 4]| {
            let img = ImageData {
                width: 2,
                height: 2,
                rgba: px.repeat(4),
                bc: None,
                hdr: Vec::new(),
            };
            let Ok(bytes) = crate::pak::encode_png(&img) else {
                unreachable!("a PNG")
            };
            base64(&bytes)
        };
        let data = le(&[0., 0., 0., 1., 0., 0., 0., 1., 0.]);
        let json = format!(
            r#"{{"asset": {{"version": "2.0"}}, "scenes": [{{"nodes": [0]}}], "scene": 0,
            "extensionsUsed": ["KHR_materials_clearcoat"],
            "extensionsRequired": ["KHR_materials_clearcoat"],
            "nodes": [{{"mesh": 0}}],
            "meshes": [{{"name": "Pane", "primitives": [
                {{"attributes": {{"POSITION": 0}}, "material": 0}}]}}],
            "materials": [{{"name": "Layered", "extensions": {{{extensions}}}}}],
            "textures": [{{"source": 0}}, {{"source": 1}}],
            "images": [{{"uri": "data:image/png;base64,{}"}}, {{"uri": "data:image/png;base64,{}"}}],
            "buffers": [{{"byteLength": 36, "uri": "data:application/octet-stream;base64,{}"}}],
            "bufferViews": [{{"buffer": 0, "byteLength": 36}}],
            "accessors": [{{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
                "min": [0, 0, 0], "max": [1, 1, 0]}}]}}"#,
            png([10, 100, 200, 50]),
            png([60, 160, 30, 90]),
            base64(&data)
        );
        let model = read_gltf(name, &json);
        let Ok(model) = model else {
            unreachable!("{:?}", model.err());
        };
        let material = model.meshes[0].material("m");
        (model, material)
    }

    /// The material's float property `name` (NaN if it isn't one it sets).
    fn float_of(m: &MaterialData, name: &str) -> f32 {
        match m.properties.get(name) {
            Some(crate::shader::PropertyValue::Float(f)) => *f,
            _ => f32::NAN,
        }
    }

    fn on(m: &MaterialData, name: &str) -> bool {
        m.properties.get(name) == Some(&crate::shader::PropertyValue::Bool(true))
    }

    /// KHR_materials_clearcoat: a clearcoat, its maps in the layers map (R the clearcoat
    /// texture's R; G its roughness texture's G as smoothness, the factor baked in); a
    /// required extension the importer reads opens.
    #[test]
    fn gltf_clearcoat_is_read() {
        let (model, m) = layered_gltf(
            "clearcoat",
            r#""KHR_materials_clearcoat": {"clearcoatFactor": 0.8,
                "clearcoatTexture": {"index": 0},
                "clearcoatRoughnessFactor": 0.5,
                "clearcoatRoughnessTexture": {"index": 1}}"#,
        );
        assert!(on(&m, "clearcoat"), "{:?}", m.properties);
        assert_eq!(float_of(&m, "clearcoat_strength"), 0.8);
        assert_eq!(float_of(&m, "clearcoat_smoothness"), 1.0, "in the map");
        let Some(i) = model.meshes[0].material.layers_map else {
            unreachable!("a layers map")
        };
        assert_eq!(model.image_kinds[i], TextureKind::Data);
        // G: 255 - 160 × 0.5; B and A (no transmission or thickness maps) white.
        assert_eq!(model.images[i].rgba[..4], [10, 175, 255, 255]);
        assert_eq!(
            m.properties.get("layers_map"),
            Some(&crate::shader::PropertyValue::Texture(format!("m#t{i}")))
        );
        for off in ["sheen", "anisotropy", "transmission", "specular"] {
            assert!(!m.properties.contains_key(off), "{off} isn't set");
        }
        // Without its roughness texture, the factor is the smoothness.
        let (model, m) = layered_gltf(
            "clearcoat-plain",
            r#""KHR_materials_clearcoat": {"clearcoatFactor": 1, "clearcoatRoughnessFactor": 0.25}"#,
        );
        assert_eq!(float_of(&m, "clearcoat_smoothness"), 0.75);
        assert!(model.meshes[0].material.layers_map.is_none() && model.images.len() == 2);
        // A factor of 0 (glTF's default): no clearcoat.
        let (_, m) = layered_gltf("clearcoat-none", r#""KHR_materials_clearcoat": {}"#);
        assert!(!on(&m, "clearcoat"));
    }

    /// KHR_materials_sheen: its colour (as the material holds colours, sRGB) and roughness.
    #[test]
    fn gltf_sheen_is_read() {
        let (_, m) = layered_gltf(
            "sheen",
            r#""KHR_materials_sheen": {"sheenColorFactor": [1, 0.214, 0], "sheenRoughnessFactor": 0.7}"#,
        );
        assert!(on(&m, "sheen"));
        let Some(crate::shader::PropertyValue::Color(c)) = m.properties.get("sheen_color") else {
            unreachable!("a sheen colour")
        };
        assert!((c[0] - 1.0).abs() < 1e-3 && (c[1] - 0.5).abs() < 0.01 && c[2] == 0.0);
        assert_eq!(float_of(&m, "sheen_roughness"), 0.7);
        let (_, m) = layered_gltf("sheen-black", r#""KHR_materials_sheen": {}"#);
        assert!(!on(&m, "sheen"), "black sheen: none");
    }

    /// KHR_materials_anisotropy: strength, and rotation from radians to degrees (in 0..180).
    #[test]
    fn gltf_anisotropy_is_read() {
        let (_, m) = layered_gltf(
            "anisotropy",
            r#""KHR_materials_anisotropy": {"anisotropyStrength": 0.6, "anisotropyRotation": -1.5707964}"#,
        );
        assert!(on(&m, "anisotropy"));
        assert_eq!(float_of(&m, "anisotropy_strength"), 0.6);
        assert!((float_of(&m, "anisotropy_rotation") - 90.0).abs() < 1e-3);
    }

    /// KHR_materials_transmission with KHR_materials_volume and KHR_materials_ior: the amount,
    /// the thickness (scaled with the import), the attenuation, the index of refraction; the
    /// transmission map in B, the thickness map's G in A.
    #[test]
    fn gltf_transmission_volume_and_ior_are_read() {
        let (model, m) = layered_gltf(
            "transmission",
            r#""KHR_materials_transmission": {"transmissionFactor": 0.9, "transmissionTexture": {"index": 0}},
               "KHR_materials_volume": {"thicknessFactor": 0.1, "thicknessTexture": {"index": 1},
                   "attenuationDistance": 0.5, "attenuationColor": [1, 0.214, 0.214]},
               "KHR_materials_ior": {"ior": 1.33}"#,
        );
        assert!(on(&m, "transmission"));
        assert_eq!(float_of(&m, "transmission_amount"), 0.9);
        assert_eq!(float_of(&m, "transmission_thickness"), 0.1);
        assert_eq!(float_of(&m, "attenuation_distance"), 0.5);
        assert_eq!(float_of(&m, "ior"), 1.33);
        assert!(!on(&m, "specular"), "transmission takes the IOR itself");
        let Some(i) = model.meshes[0].material.layers_map else {
            unreachable!("a layers map")
        };
        assert_eq!(model.images[i].rgba[..4], [255, 255, 10, 160]);
        let scaled = model.with_import(&ModelImport {
            scale: 0.01,
            ..Default::default()
        });
        let m = scaled.meshes[0].material("m");
        assert!((float_of(&m, "transmission_thickness") - 0.001).abs() < 1e-6);
        assert!((float_of(&m, "attenuation_distance") - 0.005).abs() < 1e-6);
        // Volume with no attenuation distance (glTF's infinite): nothing tints.
        let (_, m) = layered_gltf(
            "transmission-clear",
            r#""KHR_materials_transmission": {"transmissionFactor": 1},
               "KHR_materials_volume": {"thicknessFactor": 0.2, "attenuationColor": [1, 0, 0]}"#,
        );
        assert!(!m.properties.contains_key("attenuation_color"));
        assert_eq!(float_of(&m, "transmission_thickness"), 0.2);
    }

    /// KHR_materials_specular: its strength and colour; an index of refraction alone turns
    /// Specular on so it changes the reflectance.
    #[test]
    fn gltf_specular_is_read() {
        let (_, m) = layered_gltf(
            "specular",
            r#""KHR_materials_specular": {"specularFactor": 0.5, "specularColorFactor": [1, 0.214, 1]}"#,
        );
        assert!(on(&m, "specular"));
        assert_eq!(float_of(&m, "specular_strength"), 0.5);
        let Some(crate::shader::PropertyValue::Color(c)) = m.properties.get("specular_color")
        else {
            unreachable!("a specular colour")
        };
        assert!((c[1] - 0.5).abs() < 0.01);
        let (_, m) = layered_gltf("ior", r#""KHR_materials_ior": {"ior": 2.4}"#);
        assert!(on(&m, "specular") && float_of(&m, "ior") == 2.4);
        assert_eq!(float_of(&m, "specular_strength"), 1.0);
    }

    /// A missing image leaves white and a warning, not a failed model; strips become
    /// triangles; points are left out (told); samplers are kept, through the import cache.
    #[test]
    fn gltf_models_survive_bad_images_and_keep_samplers() {
        use crate::testing::base64;
        // A quad as a strip (4 vertices), and the same vertices as points.
        let data = le(&[0., 0., 0., 1., 0., 0., 0., 1., 0., 1., 1., 0.]);
        let json = format!(
            r#"{{"asset": {{"version": "2.0"}}, "scenes": [{{"nodes": [0]}}], "scene": 0,
            "nodes": [{{"mesh": 0}}],
            "meshes": [{{"name": "Quad", "primitives": [
                {{"attributes": {{"POSITION": 0}}, "mode": 5, "material": 0}},
                {{"attributes": {{"POSITION": 0}}, "mode": 0}}]}}],
            "materials": [{{"pbrMetallicRoughness": {{"baseColorTexture": {{"index": 0}}}}}}],
            "textures": [{{"source": 0, "sampler": 0}}],
            "samplers": [{{"magFilter": 9728, "minFilter": 9728, "wrapS": 33071, "wrapT": 33071}}],
            "images": [{{"uri": "missing.png"}}],
            "buffers": [{{"byteLength": 48, "uri": "data:application/octet-stream;base64,{}"}}],
            "bufferViews": [{{"buffer": 0, "byteLength": 48}}],
            "accessors": [{{"bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3",
                "min": [0, 0, 0], "max": [1, 1, 0]}}]}}"#,
            base64(&data)
        );
        let model = read_gltf("robust", &json);
        let Ok(model) = model else {
            unreachable!("{:?}", model.err());
        };
        assert_eq!(model.meshes.len(), 1, "the points are left out");
        assert_eq!(model.meshes[0].data.indices, [0, 1, 2, 2, 1, 3]);
        assert_eq!((model.images[0].width, model.images[0].height), (1, 1));
        assert!(
            model.warnings.iter().any(|w| w.contains("can't be read")),
            "{:?}",
            model.warnings
        );
        assert!(
            model.warnings.iter().any(|w| w.contains("Points")),
            "{:?}",
            model.warnings
        );
        assert_eq!(
            model.image_samplers.first(),
            Some(&(TextureFilter::Point, TextureWrap::Clamp))
        );
        let back = crate::pak::encode_model(&model).and_then(|b| crate::pak::decode_model(&b));
        assert_eq!(
            back.ok().map(|m| m.image_samplers),
            Some(model.image_samplers)
        );
    }

    /// Files that need KHR_mesh_quantization (positions as 16-bit integers) and
    /// EXT_meshopt_compression (vertices and indices compressed) open.
    #[test]
    fn quantized_and_meshopt_compressed_gltf_files_open() {
        use crate::testing::base64;
        // Quantized: positions as i16 (not normalized), scaled by the node.
        let q: Vec<u8> = [[0i16, 0, 0, 0], [100, 0, 0, 0], [0, 100, 0, 0]]
            .iter()
            .flat_map(|v| v.iter().flat_map(|x| x.to_le_bytes()))
            .collect();
        let json = format!(
            r#"{{"asset": {{"version": "2.0"}}, "extensionsUsed": ["KHR_mesh_quantization"],
            "extensionsRequired": ["KHR_mesh_quantization"], "scenes": [{{"nodes": [0]}}],
            "nodes": [{{"mesh": 0, "scale": [0.01, 0.01, 0.01]}}],
            "meshes": [{{"primitives": [{{"attributes": {{"POSITION": 0}}}}]}}],
            "buffers": [{{"byteLength": 24, "uri": "data:application/octet-stream;base64,{}"}}],
            "bufferViews": [{{"buffer": 0, "byteLength": 24, "byteStride": 8}}],
            "accessors": [{{"bufferView": 0, "componentType": 5122, "count": 3, "type": "VEC3",
                "min": [0, 0, 0], "max": [100, 100, 0]}}]}}"#,
            base64(&q)
        );
        let model = read_gltf("quantized", &json);
        let Ok(model) = model else {
            unreachable!("{:?}", model.err());
        };
        assert_eq!(
            model.meshes[0].data.positions,
            [[0.0, 0.0, 0.0], [100.0, 0.0, 0.0], [0.0, 100.0, 0.0]]
        );
        // Meshopt: a triangle's vertices (12 bytes each) and indices, compressed into buffer
        // 0; buffer 1 is the fallback they're decoded into.
        let vertices: Vec<[f32; 3]> = vec![[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 3.0, 0.0]];
        let Ok(vz) = meshopt::encoding::encode_vertex_buffer(&vertices) else {
            unreachable!()
        };
        let Ok(iz) = meshopt::encoding::encode_index_buffer(&[0, 1, 2], 3) else {
            unreachable!()
        };
        let mut packed = vz.clone();
        while packed.len() % 4 != 0 {
            packed.push(0);
        }
        let i_at = packed.len();
        packed.extend_from_slice(&iz);
        let json = format!(
            r#"{{"asset": {{"version": "2.0"}}, "extensionsUsed": ["EXT_meshopt_compression"],
            "extensionsRequired": ["EXT_meshopt_compression"], "scenes": [{{"nodes": [0]}}],
            "nodes": [{{"mesh": 0}}],
            "meshes": [{{"primitives": [{{"attributes": {{"POSITION": 0}}, "indices": 1}}]}}],
            "buffers": [
                {{"byteLength": {}, "uri": "data:application/octet-stream;base64,{}"}},
                {{"byteLength": 48, "extensions": {{"EXT_meshopt_compression": {{"fallback": true}}}}}}],
            "bufferViews": [
                {{"buffer": 1, "byteOffset": 0, "byteLength": 36, "byteStride": 12,
                  "extensions": {{"EXT_meshopt_compression": {{"buffer": 0, "byteOffset": 0,
                  "byteLength": {}, "byteStride": 12, "count": 3, "mode": "ATTRIBUTES"}}}}}},
                {{"buffer": 1, "byteOffset": 36, "byteLength": 12,
                  "extensions": {{"EXT_meshopt_compression": {{"buffer": 0, "byteOffset": {},
                  "byteLength": {}, "byteStride": 4, "count": 3, "mode": "TRIANGLES"}}}}}}],
            "accessors": [
                {{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
                  "min": [0, 0, 0], "max": [2, 3, 0]}},
                {{"bufferView": 1, "componentType": 5125, "count": 3, "type": "SCALAR"}}]}}"#,
            packed.len(),
            base64(&packed),
            vz.len(),
            i_at,
            iz.len()
        );
        let model = read_gltf("meshopt", &json);
        let Ok(model) = model else {
            unreachable!("{:?}", model.err());
        };
        assert_eq!(model.meshes[0].data.positions, vertices);
        assert_eq!(model.meshes[0].data.indices, [0, 1, 2]);
    }

    #[test]
    fn base64_pads() {
        use crate::testing::base64;
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
    }

    #[test]
    fn gltf_colours_uv1_materials_lights_and_cameras_are_read() {
        let dir = std::env::temp_dir().join(format!("umbara-rich-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("rich.gltf");
        let _ = std::fs::write(&path, crate::testing::rich_gltf());
        let model = load_model(&path);
        let _ = std::fs::remove_dir_all(&dir);
        let Ok(model) = model else {
            unreachable!("{:?}", model.err());
        };
        let m = &model.meshes[0];
        assert_eq!(m.data.color(1), [0.0, 1.0, 0.0, 1.0]);
        assert_eq!(m.data.color(2), [0.0, 0.0, 1.0, 0.5]);
        assert_eq!(m.data.uv1(1), [0.25, 0.5]);
        assert!(m.material.unlit);
        assert_eq!(m.material.tiling, [2.0, 3.0]);
        assert_eq!(m.material.offset, [0.5, 0.25]);
        assert_eq!(m.material.emission, [4.0, 2.0, 0.0], "times its strength");
        assert!(
            !m.material.double_sided,
            "one-sided, though the file says double-sided"
        );
        let mat = m.material("g");
        assert_eq!(mat.shader, crate::shader::UNLIT);
        assert_eq!((mat.tiling, mat.offset), ([2.0, 3.0], [0.5, 0.25]));
        let light = model.nodes[1].light.as_ref();
        assert!(light.is_some_and(|l| l.kind == ModelLightKind::Spot
            && (l.outer_cone - 0.4).abs() < 1e-6
            && l.color == [1.0, 0.0, 0.0]));
        let cam = model.nodes[2].camera.as_ref();
        assert!(cam.is_some_and(|c| !c.orthographic && c.far == Some(50.0)));
        // Import settings keep colours and the second UV set, faceted too.
        let flat = model.with_import(&ModelImport {
            normals: NormalsImport::Flat,
            ..Default::default()
        });
        let d = &flat.meshes[0].data;
        assert_eq!((d.colors.len(), d.uvs1.len()), (3, 3));
        assert_eq!(d.color(2), [0.0, 0.0, 1.0, 0.5]);
    }

    #[test]
    fn skins_and_animations_are_read() {
        let dir = std::env::temp_dir().join(format!("umbara-skin-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("strip.gltf");
        let _ = std::fs::write(&path, crate::testing::skinned_gltf());
        let model = load_model(&path);
        let _ = std::fs::remove_dir_all(&dir);
        let Ok(model) = model else {
            unreachable!("{:?}", model.err());
        };
        let d = &model.meshes[0].data;
        assert!(d.is_skinned());
        assert_eq!(d.joints[3][0], 1, "the top follows Tip");
        assert_eq!(d.weights[0], [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(model.nodes[0].skin, Some(0));
        let skin = &model.skins[0];
        assert_eq!(
            (skin.name.as_str(), skin.joints.as_slice()),
            ("Rig", &[1, 2][..])
        );
        assert_eq!(skin.inverse_bind[1].w_axis.y, -1.0);
        let anim = &model.animations[0];
        assert_eq!((anim.name.as_str(), anim.length()), ("Bend", 1.0));
        assert_eq!(anim.channels[0].property, ChannelProperty::Rotation);
        // Posed by Tip turned 90° about Z: the top's right corner goes left of it.
        let tip = Mat4::from_translation(Vec3::Y)
            * Mat4::from_quat(Quat::from_rotation_z(std::f32::consts::FRAC_PI_2));
        let mut posed = MeshData::default();
        d.skin_into(&[Mat4::IDENTITY, tip * skin.inverse_bind[1]], &mut posed);
        let p = Vec3::from(posed.positions[3]);
        assert!(p.distance(Vec3::new(-1.0, 1.1, 0.0)) < 1e-4, "{p}");
        assert_eq!(posed.positions[0], d.positions[0], "the bottom stays");
        assert_eq!(posed.revision, 1);
        // The joints' boxes bound the pose without posing it.
        let matrices = [Mat4::IDENTITY, tip * skin.inverse_bind[1]];
        let (lo, hi) = d.posed_bounds(&d.joint_bounds(), &matrices);
        for p in &posed.positions {
            let p = Vec3::from(*p);
            assert!(
                p.cmpge(lo - 1e-4).all() && p.cmple(hi + 1e-4).all(),
                "{p} in {lo}..{hi}"
            );
        }
        assert!(lo.x < -0.9, "the bent top widens them: {lo}");
        // In the pak and back.
        let cooked = crate::pak::encode_model(&model).and_then(|b| crate::pak::decode_model(&b));
        let Ok(cooked) = cooked else {
            unreachable!("{:?}", cooked.err());
        };
        assert_eq!(cooked.meshes[0].data, model.meshes[0].data);
        assert_eq!(cooked.skins, model.skins);
        assert_eq!(cooked.animations, model.animations);
        assert_eq!(cooked.nodes[0].skin, Some(0));
        // Scaled on import: the skeleton and the animation's moves too.
        let big = model.with_import(&ModelImport {
            scale: 2.0,
            ..Default::default()
        });
        assert_eq!(big.skins[0].inverse_bind[1].w_axis.y, -2.0);
        assert!(big.meshes[0].data.is_skinned());
    }

    /// The import settings that turn a model round, hide parts of it and cut clips from its
    /// animations.
    #[test]
    fn models_are_turned_have_parts_hidden_and_clips_cut() {
        let node = |name: &str, meshes: Vec<usize>, children: Vec<usize>| ModelNode {
            name: name.to_owned(),
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
            meshes,
            children,
            light: None,
            camera: None,
            skin: None,
            hidden: false,
            collider: None,
        };
        let mut top = node("Top", vec![], vec![1, 2]);
        top.position = Vec3::new(0.0, 0.0, 1.0);
        let make = || ModelData {
            nodes: vec![
                top_clone(&top),
                node("Body", vec![], vec![]),
                node("Gun", vec![], vec![]),
            ],
            roots: vec![0],
            animations: vec![ModelAnimation {
                name: "Wave".into(),
                channels: vec![
                    ModelChannel {
                        node: 0,
                        property: ChannelProperty::Rotation,
                        times: vec![0.0, 1.0],
                        values: vec![
                            Quat::IDENTITY.to_array(),
                            Quat::from_rotation_y(1.0).to_array(),
                        ],
                        step: false,
                    },
                    ModelChannel {
                        node: 1,
                        property: ChannelProperty::Translation,
                        times: vec![0.0, 2.0],
                        values: vec![[0.0; 4], [2.0, 0.0, 0.0, 0.0]],
                        step: false,
                    },
                ],
            }],
            ..Default::default()
        };
        fn top_clone(n: &ModelNode) -> ModelNode {
            ModelNode {
                name: n.name.clone(),
                children: n.children.clone(),
                meshes: n.meshes.clone(),
                collider: n.collider.clone(),
                ..*n
            }
        }
        let m = make().with_import(&ModelImport {
            forward: ModelForward::PosZ,
            hidden: vec!["Top/Gun".into()],
            clips: vec![ModelClip {
                name: "Middle".into(),
                source: "Wave".into(),
                start: 0.5,
                end: 1.5,
            }],
            ..Default::default()
        });
        // Turned round: its top, and the top's animated turn; not what's under it.
        assert!((m.nodes[0].position - Vec3::new(0.0, 0.0, -1.0)).length() < 1e-5);
        let back = Quat::from_rotation_y(std::f32::consts::PI);
        assert!(m.nodes[0].rotation.angle_between(back) < 1e-4);
        let last = Quat::from_array(m.animations[0].channels[0].values[1]);
        assert!(last.angle_between(back * Quat::from_rotation_y(1.0)) < 1e-4);
        assert_eq!(m.animations[0].channels[1].values[1], [2.0, 0.0, 0.0, 0.0]);
        // The gun hidden, the body not.
        assert!(m.nodes[2].hidden && !m.nodes[1].hidden);
        assert_eq!(m.node_path(2), "Top/Gun");
        // The clip: after the file's own, a second long, from where the source was at 0.5.
        assert_eq!(m.animations.len(), 2);
        let clip = &m.animations[1];
        assert_eq!(clip.name, "Middle");
        assert!((clip.length() - 1.0).abs() < 1e-5);
        let walk = &clip.channels[1];
        assert!((walk.values[0][0] - 0.5).abs() < 1e-5 && (walk.sample(1.0)[0] - 1.5).abs() < 1e-5);
        // Kept as it's cached.
        let cooked = crate::pak::encode_model(&m).and_then(|b| crate::pak::decode_model(&b));
        let Ok(cooked) = cooked else {
            unreachable!("{:?}", cooked.err());
        };
        assert!(cooked.nodes[2].hidden);
        assert_eq!(cooked.animations.len(), 2);
    }
}
