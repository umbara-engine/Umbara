//! Meshes on the CPU: what importers produce, the renderer uploads and picking tests against.

use std::sync::{Arc, OnceLock};

use glam::{Mat3, Mat4, Vec3};

/// A triangle mesh. Every vertex has a position, a normal, texture coordinates and a tangent
/// (MikkTSpace, `w` the bitangent's sign) for normal maps; it may have a colour and a second
/// set of texture coordinates.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MeshData {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub tangents: Vec<[f32; 4]>,
    /// Vertex colours, linear RGBA; empty: white.
    pub colors: Vec<[f32; 4]>,
    /// A second set of texture coordinates; empty: the first set again.
    pub uvs1: Vec<[f32; 2]>,
    /// Skinned meshes: each vertex's four bones (indices into its skin's joints) and how much
    /// each moves it (summing to 1). Empty for the rest.
    pub joints: Vec<[u16; 4]>,
    pub weights: Vec<[f32; 4]>,
    /// Bumped when the vertices change in place (a skinned mesh posed again), so the GPU's
    /// copy is updated.
    pub revision: u64,
    pub indices: Vec<u32>,
    pub min: Vec3,
    pub max: Vec3,
    /// Morph targets (blend shapes): shapes it can take, mixed by weights (a face's smile).
    pub morphs: Vec<MorphTarget>,
    /// The weights it has as made (one per morph target).
    pub morph_weights: Vec<f32>,
    /// Its triangles in clusters, side by side in `indices` (big meshes whose vertices stay
    /// put: see [`MeshData::optimize_triangles`]), each with what culling a part of a mesh
    /// needs. Empty: drawn whole.
    pub meshlets: Vec<Meshlet>,
}

/// Meshes with fewer triangles than this are drawn whole (no meshlets).
pub const MESHLET_MIN_TRIANGLES: usize = 1024;
/// The most vertices and triangles of a meshlet.
pub const MESHLET_VERTICES: usize = 64;
pub const MESHLET_TRIANGLES: usize = 124;

/// `indices` in meshlets by meshoptimizer: each cluster's triangles side by side (the same
/// triangles, each turned the same way), and the meshlets; `None` if they don't hold every
/// triangle.
fn clusters(
    indices: &[u32],
    adapter: &meshopt::VertexDataAdapter<'_>,
) -> Option<(Vec<u32>, Vec<Meshlet>)> {
    // (Some weight on the clusters' normals: tighter cones, more of them left out from
    // behind.)
    let built =
        meshopt::build_meshlets(indices, adapter, MESHLET_VERTICES, MESHLET_TRIANGLES, 0.25);
    let mut out = Vec::with_capacity(indices.len());
    let mut meshlets = Vec::with_capacity(built.len());
    for m in built.iter() {
        let b = meshopt::compute_meshlet_bounds(m, adapter);
        let first = out.len() as u32;
        out.extend(m.triangles.iter().map(|&t| m.vertices[usize::from(t)]));
        meshlets.push(Meshlet {
            first,
            count: out.len() as u32 - first,
            center: b.center,
            radius: b.radius,
            axis: b.cone_axis,
            cutoff: b.cone_cutoff,
        });
    }
    (out.len() == indices.len()).then_some((out, meshlets))
}

/// A cluster of a mesh's triangles: its run of indices and its bounds (in the mesh's space).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Meshlet {
    /// Its first index in the mesh's, and how many (three a triangle).
    pub first: u32,
    pub count: u32,
    /// A sphere round its vertices.
    pub center: [f32; 3],
    pub radius: f32,
    /// The cone its triangles face within: seen from where `dot(center - eye, axis) >=
    /// cutoff * |center - eye| + radius`, every one faces away. A cutoff of 1: never.
    pub axis: [f32; 3],
    pub cutoff: f32,
}

/// A morph target: how far each vertex moves (and its normal turns) at full weight.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MorphTarget {
    pub name: String,
    pub positions: Vec<[f32; 3]>,
    /// Empty: normals don't change.
    pub normals: Vec<[f32; 3]>,
}

/// An RGBA image, 8 bits per channel, sRGB. In a built game it can come block-compressed
/// for the GPU instead (`bc`, with its mips; `rgba` then empty): [`ImageData::decoded`] turns
/// it back into pixels where that's needed.
///
/// High dynamic range images (`.hdr`, `.exr`: HDRI skies) keep their real values in `hdr`,
/// linear RGBA as half floats; `rgba` then holds a tonemapped copy for previews.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImageData {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub bc: Option<std::sync::Arc<BcImage>>,
    /// Linear RGBA, half floats (`f16` bits), for high dynamic range images; empty otherwise.
    pub hdr: Vec<u16>,
}

/// A block-compression format.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BcFormat {
    /// RGB (4 bits per pixel): opaque colour.
    #[default]
    Bc1,
    /// RGBA (8 bits): colour with alpha.
    Bc3,
    /// Two channels (8 bits): normal maps' X and Y, Z rebuilt in the shader.
    Bc5,
    /// RGBA (8 bits), much closer to the original than BC1 or BC3.
    Bc7,
    /// High dynamic range RGB (8 bits), unsigned half floats: HDRI skies.
    Bc6h,
}

/// An image block-compressed for the GPU (BC1 when opaque, BC3 with alpha, BC5 for normal
/// maps), every mip level included: what built games carry, read straight into video memory.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BcImage {
    pub format: BcFormat,
    /// Linear data rather than sRGB colour.
    pub linear: bool,
    /// Each level's blocks, the full size first.
    pub levels: Vec<Vec<u8>>,
}

impl BcImage {
    /// texpresso's format, for those it does.
    fn texpresso(&self) -> Option<texpresso::Format> {
        match self.format {
            BcFormat::Bc1 => Some(texpresso::Format::Bc1),
            BcFormat::Bc3 => Some(texpresso::Format::Bc3),
            BcFormat::Bc5 => Some(texpresso::Format::Bc5),
            BcFormat::Bc7 | BcFormat::Bc6h => None,
        }
    }

    /// image_dds's format.
    fn dds_format(&self) -> image_dds::ImageFormat {
        use image_dds::ImageFormat as F;
        match (self.format, self.linear) {
            (BcFormat::Bc1, false) => F::BC1RgbaUnormSrgb,
            (BcFormat::Bc1, true) => F::BC1RgbaUnorm,
            (BcFormat::Bc3, false) => F::BC3RgbaUnormSrgb,
            (BcFormat::Bc3, true) => F::BC3RgbaUnorm,
            (BcFormat::Bc5, _) => F::BC5RgUnorm,
            (BcFormat::Bc7, false) => F::BC7RgbaUnormSrgb,
            (BcFormat::Bc7, true) => F::BC7RgbaUnorm,
            (BcFormat::Bc6h, _) => F::BC6hRgbUfloat,
        }
    }

    /// Bytes per 4×4 block.
    pub fn block_bytes(&self) -> u32 {
        if self.format == BcFormat::Bc1 { 8 } else { 16 }
    }
}

/// Only images whose sides are multiples of 4 can be block-compressed.
pub fn compressible(img: &ImageData) -> bool {
    img.width >= 4
        && img.height >= 4
        && img.width.is_multiple_of(4)
        && img.height.is_multiple_of(4)
        && img.rgba.len() == (img.width * img.height * 4) as usize
}

impl ImageData {
    /// An HDR image from linear RGBA floats (`width × height × 4` of them), with its
    /// tonemapped preview.
    pub fn from_hdr(width: u32, height: u32, rgba: &[f32]) -> ImageData {
        let hdr: Vec<u16> = rgba
            .iter()
            // (to the largest half float: brighter than that, a sun in a sky photographed as
            // it is, would turn infinite, and everything a sky or probe made of it lights black)
            .map(|&v| {
                half::f16::from_f32(if v.is_finite() {
                    v.clamp(0.0, half::f16::MAX.to_f32())
                } else {
                    0.0
                })
                .to_bits()
            })
            .collect();
        let preview = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| {
                let t = |v: f32| linear_to_srgb(1.0 - (-v.max(0.0)).exp());
                [
                    t(p[0]),
                    t(p[1]),
                    t(p[2]),
                    (p[3].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
                ]
            })
            .collect();
        ImageData {
            width,
            height,
            rgba: preview,
            bc: None,
            hdr,
        }
    }

    /// Whether it holds high dynamic range values (`hdr`).
    pub fn is_hdr(&self) -> bool {
        !self.hdr.is_empty()
    }

    /// The HDR pixels as floats (empty for other images).
    pub fn hdr_f32(&self) -> Vec<f32> {
        self.hdr
            .iter()
            .map(|&b| half::f16::from_bits(b).to_f32())
            .collect()
    }

    /// The image block-compressed with its mips, as colour (`None` if its size doesn't allow
    /// it).
    pub fn to_bc(&self) -> Option<BcImage> {
        self.to_bc_as(crate::material::TextureKind::Color)
    }

    /// The image block-compressed with its mips for what it holds, at the normal quality:
    /// BC5 for normal maps, BC1 or BC3 (with alpha) for the rest, BC6H for HDR.
    pub fn to_bc_as(&self, kind: crate::material::TextureKind) -> Option<BcImage> {
        self.to_bc_with(kind, crate::material::TextureCompression::Normal)
    }

    /// The image block-compressed with its mips as `compression` says (`None`: not at all,
    /// or its size doesn't allow it).
    pub fn to_bc_with(
        &self,
        kind: crate::material::TextureKind,
        compression: crate::material::TextureCompression,
    ) -> Option<BcImage> {
        use crate::material::TextureCompression as C;
        // A lookup table's numbers are kept exactly.
        if !compressible(self)
            || compression == C::None
            || kind == crate::material::TextureKind::Lookup
        {
            return None;
        }
        if self.is_hdr() {
            return self.to_bc6h();
        }
        let alpha = self.rgba.as_chunks::<4>().0.iter().any(|p| p[3] != 255);
        let normal = kind == crate::material::TextureKind::NormalMap;
        let mut bc = BcImage {
            format: if normal {
                BcFormat::Bc5
            } else if compression == C::High {
                BcFormat::Bc7
            } else if alpha {
                BcFormat::Bc3
            } else {
                BcFormat::Bc1
            },
            linear: kind != crate::material::TextureKind::Color,
            levels: Vec::new(),
        };
        let params = texpresso::Params {
            algorithm: texpresso::Algorithm::RangeFit,
            ..Default::default()
        };
        for level in std::iter::once(self).chain(self.mips_for(kind).iter()) {
            let (w, h) = (level.width as usize, level.height as usize);
            let out = match bc.texpresso() {
                Some(format) => {
                    let mut out = vec![0u8; format.compressed_size(w, h)];
                    format.compress(&level.rgba, w, h, params, &mut out);
                    out
                }
                None => ispc_encode(level, bc.dds_format())?,
            };
            bc.levels.push(out);
        }
        Some(bc)
    }

    /// An HDR image as BC6H, its mips made by the encoder (only where the importers are: not
    /// in the browser, which reads built games).
    #[cfg(not(feature = "import"))]
    fn to_bc6h(&self) -> Option<BcImage> {
        None
    }

    /// An HDR image as BC6H, its mips made by the encoder.
    #[cfg(feature = "import")]
    fn to_bc6h(&self) -> Option<BcImage> {
        let floats = self.hdr_f32();
        let surface = image_dds::SurfaceRgba32Float {
            width: self.width,
            height: self.height,
            depth: 1,
            layers: 1,
            mipmaps: 1,
            data: &floats[..],
        }
        .encode(
            image_dds::ImageFormat::BC6hRgbUfloat,
            image_dds::Quality::Normal,
            image_dds::Mipmaps::GeneratedAutomatic,
        )
        .ok()?;
        let levels = (0..surface.mipmaps)
            .filter_map(|m| surface.get(0, 0, m).map(<[u8]>::to_vec))
            .collect();
        Some(BcImage {
            format: BcFormat::Bc6h,
            linear: true,
            levels,
        })
    }

    /// The pixels: these, or the compressed image's top level decoded.
    pub fn decoded(&self) -> ImageData {
        self.decoded_level(0)
    }

    /// The pixels of a compressed image's mip `level` (`0`: its full size; past its last, its
    /// last), decoded; an uncompressed image as it is.
    pub fn decoded_level(&self, level: usize) -> ImageData {
        let Some(bc) = &self.bc else {
            return self.clone();
        };
        let level = level.min(bc.levels.len().saturating_sub(1));
        let (lw, lh) = ((self.width >> level).max(1), (self.height >> level).max(1));
        let (w, h) = (lw as usize, lh as usize);
        let surface = |top: &[u8]| image_dds::Surface {
            width: lw,
            height: lh,
            depth: 1,
            layers: 1,
            mipmaps: 1,
            image_format: bc.dds_format(),
            data: top.to_vec(),
        };
        if bc.format == BcFormat::Bc6h {
            let floats = bc
                .levels
                .get(level)
                .and_then(|top| surface(top).decode_rgbaf32().ok())
                .map(|s| s.data)
                .unwrap_or_else(|| vec![0.0; w * h * 4]);
            return ImageData::from_hdr(lw, lh, &floats);
        }
        let mut rgba = vec![0u8; w * h * 4];
        if let Some(top) = bc.levels.get(level) {
            match bc.texpresso() {
                Some(t) if top.len() >= t.compressed_size(w, h) => {
                    t.decompress(top, w, h, &mut rgba);
                }
                Some(_) => {}
                None => {
                    if let Ok(s) = surface(top).decode_rgba8() {
                        rgba = s.data;
                    }
                }
            }
        }
        ImageData {
            width: lw,
            height: lh,
            rgba,
            bc: None,
            hdr: Vec::new(),
        }
    }

    /// The mip chain below this image: each level half the one before (rounded down, at
    /// least 1), down to 1×1. Pixels are averaged in linear light, so colours don't darken.
    pub fn mips(&self) -> Vec<ImageData> {
        self.mip_chain(false)
    }

    /// The mip chain of an image whose numbers aren't sRGB colours (normal maps, masks,
    /// heights): its values averaged as they are.
    pub fn mips_linear(&self) -> Vec<ImageData> {
        self.mip_chain(true)
    }

    /// The mip chain of an image holding `kind`: [`Self::mips`] for colours,
    /// [`Self::mips_linear`] for the rest.
    pub fn mips_for(&self, kind: crate::material::TextureKind) -> Vec<ImageData> {
        self.mip_chain(kind != crate::material::TextureKind::Color)
    }

    fn mip_chain(&self, linear: bool) -> Vec<ImageData> {
        let mut out: Vec<ImageData> = Vec::new();
        let mut prev = self;
        while prev.width > 1 || prev.height > 1 {
            let next = prev.half(linear);
            out.push(next);
            prev = out.last().unwrap_or(self);
            if out.len() > 16 {
                break;
            }
        }
        out
    }

    /// How many levels the image has with its mips.
    pub fn mip_levels(&self) -> u32 {
        32 - self.width.max(self.height).max(1).leading_zeros()
    }

    /// This image at half the size, each pixel the average of the 2×2 it covers: in linear
    /// light (its bytes sRGB), or (`linear`) of its bytes as they are.
    fn half(&self, linear: bool) -> ImageData {
        let (w, h) = (self.width.max(1), self.height.max(1));
        let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
        let lut = srgb_to_linear_table();
        let px = |x: u32, y: u32| -> usize { ((y.min(h - 1) * w + x.min(w - 1)) * 4) as usize };
        let mut rgba = vec![0u8; (nw * nh * 4) as usize];
        if self.rgba.len() < (w * h * 4) as usize {
            return ImageData {
                width: nw,
                height: nh,
                rgba,
                bc: None,
                hdr: Vec::new(),
            };
        }
        for y in 0..nh {
            for x in 0..nw {
                let (sx, sy) = (x * w / nw, y * h / nh);
                let corners = [
                    px(sx, sy),
                    px(sx + 1, sy),
                    px(sx, sy + 1),
                    px(sx + 1, sy + 1),
                ];
                let o = ((y * nw + x) * 4) as usize;
                for c in 0..3 {
                    if linear {
                        let sum: u32 = corners.iter().map(|&i| u32::from(self.rgba[i + c])).sum();
                        rgba[o + c] = ((sum + 2) / 4) as u8;
                        continue;
                    }
                    let sum: f32 = corners
                        .iter()
                        .map(|&i| lut[self.rgba[i + c] as usize])
                        .sum();
                    rgba[o + c] = linear_to_srgb(sum / 4.0);
                }
                let a: u32 = corners.iter().map(|&i| u32::from(self.rgba[i + 3])).sum();
                rgba[o + 3] = ((a + 2) / 4) as u8;
            }
        }
        ImageData {
            width: nw,
            height: nh,
            rgba,
            bc: None,
            hdr: Vec::new(),
        }
    }
}

fn srgb_to_linear_table() -> &'static [f32; 256] {
    static TABLE: std::sync::OnceLock<[f32; 256]> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let mut t = [0.0; 256];
        for (i, v) in t.iter_mut().enumerate() {
            let c = i as f32 / 255.0;
            *v = if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            };
        }
        t
    })
}

fn linear_to_srgb(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let s = if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0 + 0.5) as u8
}

impl MeshData {
    /// A simpler version for level of detail `level` (1, 2, 3…: about a half, a quarter, an
    /// eighth of the triangles), by meshoptimizer. The vertices stay; fewer triangles use them.
    pub fn lod(&self, level: u32) -> MeshData {
        if level == 0 || self.indices.len() < 6 {
            return self.clone();
        }
        let ratio = 0.5f32.powi(level.min(8) as i32);
        let target = ((self.indices.len() as f32 * ratio) as usize / 3 * 3).max(3);
        let bytes = self.position_bytes();
        let Ok(adapter) = meshopt::VertexDataAdapter::new(&bytes, 12, 0) else {
            return self.clone();
        };
        // The error allowed grows with the level: far away, more can go.
        let error = 0.01 * level as f32;
        let simplify =
            |options| meshopt::simplify(&self.indices, &adapter, target, error, options, None);
        // Open edges kept where they are (meshes side by side stay joined)…
        let mut indices = simplify(meshopt::SimplifyOptions::LockBorder);
        // …unless that stays well above the target: a mesh of many small open pieces (leaves,
        // grass, cards) is nearly all edges. Then they go too.
        if indices.len() > target + target / 4 {
            let free = simplify(meshopt::SimplifyOptions::None);
            if free.len() >= 3 && free.len() < indices.len() {
                indices = free;
            }
        }
        if indices.len() < 3 {
            return self.clone();
        }
        let mut lod = MeshData {
            indices,
            ..self.clone()
        };
        lod.optimize_triangles();
        lod
    }

    /// Whether `other` has the same vertices (every attribute of every one; its triangles
    /// may differ), as a level of detail ([`MeshData::lod`]) has its mesh's.
    pub fn same_vertices(&self, other: &MeshData) -> bool {
        self.positions == other.positions
            && self.normals == other.normals
            && self.uvs == other.uvs
            && self.tangents == other.tangents
            && self.colors == other.colors
            && self.uvs1 == other.uvs1
            && self.joints == other.joints
            && self.weights == other.weights
    }

    /// Its positions as bytes, for meshoptimizer.
    fn position_bytes(&self) -> Vec<u8> {
        // A float at a time (a byte at a time took long for big meshes).
        let mut bytes: Vec<u8> = Vec::with_capacity(self.positions.len() * 12);
        for v in self.positions.as_flattened() {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        bytes
    }

    /// Its triangles put in the order the GPU draws them fastest, by meshoptimizer: those
    /// sharing vertices together (each vertex shaded fewer times), then, where that costs
    /// little, those in front first (fewer pixels shaded and covered again). The same
    /// triangles, facing the same way; the vertices stay as they are (vertex caches and
    /// morph targets number them).
    ///
    /// Big meshes whose vertices stay put (not skinned, no morph targets) are then put in
    /// [`Meshlet`]s: their triangles in clusters of nearby ones facing about the same way, a
    /// cluster's side by side, so the GPU can leave out the parts it doesn't see.
    pub fn optimize_triangles(&mut self) {
        self.meshlets.clear();
        if self.indices.len() < 6 || !self.indices.len().is_multiple_of(3) {
            return;
        }
        let n = self.positions.len();
        if self.indices.iter().any(|&i| i as usize >= n) {
            return;
        }
        meshopt::optimize_vertex_cache_in_place(&mut self.indices, n);
        let bytes = self.position_bytes();
        let Ok(adapter) = meshopt::VertexDataAdapter::new(&bytes, 12, 0) else {
            return;
        };
        // Up to 5% more vertices shaded again for fewer pixels covered again.
        meshopt::optimize_overdraw_in_place(&mut self.indices, &adapter, 1.05);
        if self.indices.len() / 3 >= MESHLET_MIN_TRIANGLES
            && !self.is_skinned()
            && !self.has_morphs()
        {
            self.build_meshlets(&adapter);
        }
    }

    /// Its triangles in meshlets (see [`MeshData::optimize_triangles`]): each cluster's
    /// triangles side by side, as meshoptimizer made them (the same triangles, each turned
    /// the same way).
    fn build_meshlets(&mut self, adapter: &meshopt::VertexDataAdapter<'_>) {
        if let Some((indices, meshlets)) = clusters(&self.indices, adapter) {
            self.indices = indices;
            self.meshlets = meshlets;
        }
    }

    /// Its triangles in meshlets, as they are or made now (for a mesh with none): its
    /// indices in their order and the meshlets.
    fn clustered(&self) -> Option<(Vec<u32>, Vec<Meshlet>)> {
        if !self.meshlets.is_empty() && self.meshlets_fit() {
            return Some((self.indices.clone(), self.meshlets.clone()));
        }
        if self.indices.is_empty() || !self.indices.len().is_multiple_of(3) {
            return None;
        }
        let bytes = self.position_bytes();
        let adapter = meshopt::VertexDataAdapter::new(&bytes, 12, 0).ok()?;
        clusters(&self.indices, &adapter)
    }

    /// This mesh with `meshlets` (as a model's file keeps them), if they cover its triangles
    /// side by side; drawn whole otherwise.
    pub fn with_meshlets(mut self, meshlets: Vec<Meshlet>) -> Self {
        self.meshlets = meshlets;
        if !self.meshlets_fit() {
            self.meshlets.clear();
        }
        self
    }

    /// Its triangles as they are, in runs of `runs` indices each (side by side, from the
    /// first), made [`Meshlet`]s with their bounds measured: for meshes made while running
    /// whose triangles already come in clusters (a grid's blocks), where meshoptimizer would
    /// take too long. Each run no more than [`MESHLET_TRIANGLES`] triangles.
    pub fn set_meshlets(&mut self, runs: &[u32]) {
        self.meshlets.clear();
        let bytes = self.position_bytes();
        let Ok(adapter) = meshopt::VertexDataAdapter::new(&bytes, 12, 0) else {
            return;
        };
        let mut first = 0u32;
        for &count in runs {
            let Some(ix) = self.indices.get(first as usize..(first + count) as usize) else {
                break;
            };
            if count == 0 || count / 3 > MESHLET_TRIANGLES as u32 {
                break;
            }
            let b = meshopt::compute_cluster_bounds(ix, &adapter);
            self.meshlets.push(Meshlet {
                first,
                count,
                center: b.center,
                radius: b.radius,
                axis: b.cone_axis,
                cutoff: b.cone_cutoff,
            });
            first += count;
        }
        if !self.meshlets_fit() {
            self.meshlets.clear();
        }
    }

    /// Whether its meshlets (if any) still cover its triangles side by side: a mesh whose
    /// triangles were changed after is drawn whole.
    pub fn meshlets_fit(&self) -> bool {
        let mut next = 0u32;
        self.meshlets.iter().all(|m| {
            let ok = m.first == next && m.count > 0 && m.count.is_multiple_of(3);
            next = m.first.saturating_add(m.count);
            ok
        }) && next as usize == self.indices.len()
    }

    /// A mesh from its vertices and triangles. Missing normals are computed (smooth), missing
    /// texture coordinates are zero.
    pub fn new(
        positions: Vec<[f32; 3]>,
        normals: Option<Vec<[f32; 3]>>,
        uvs: Option<Vec<[f32; 2]>>,
        indices: Vec<u32>,
    ) -> Self {
        MeshData::with_tangents(positions, normals, uvs, None, indices)
    }

    /// [`MeshData::new`] with its tangents as they were worked out before (a model's file
    /// keeps them: working them out is most of a big model's reading). Tangents of another
    /// length (or none) are worked out.
    pub fn with_tangents(
        positions: Vec<[f32; 3]>,
        normals: Option<Vec<[f32; 3]>>,
        uvs: Option<Vec<[f32; 2]>>,
        kept: Option<Vec<[f32; 4]>>,
        indices: Vec<u32>,
    ) -> Self {
        let n = positions.len();
        let indices: Vec<u32> = indices
            .as_chunks::<3>()
            .0
            .iter()
            .filter(|t| t.iter().all(|&i| (i as usize) < n))
            .flatten()
            .copied()
            .collect();
        let normals = match normals {
            Some(normals) if normals.len() == n => normals,
            _ => smooth_normals(&positions, &indices),
        };
        let uvs = match uvs {
            Some(uvs) if uvs.len() == n => uvs,
            _ => vec![[0.0, 0.0]; n],
        };
        let (min, max) = positions.iter().fold(
            (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
            |(lo, hi), p| (lo.min(Vec3::from(*p)), hi.max(Vec3::from(*p))),
        );
        let (min, max) = if n == 0 {
            (Vec3::ZERO, Vec3::ZERO)
        } else {
            (min, max)
        };
        let tangents = match kept {
            Some(t) if t.len() == n => t,
            _ => tangents(&positions, &normals, &uvs, &indices),
        };
        MeshData {
            positions,
            normals,
            uvs,
            tangents,
            colors: Vec::new(),
            uvs1: Vec::new(),
            joints: Vec::new(),
            weights: Vec::new(),
            revision: 0,
            indices,
            min,
            max,
            morphs: Vec::new(),
            morph_weights: Vec::new(),
            meshlets: Vec::new(),
        }
    }

    /// With morph targets (those with a move per vertex) and the weights it has as made.
    pub fn with_morphs(mut self, morphs: Vec<MorphTarget>, weights: Vec<f32>) -> Self {
        let n = self.positions.len();
        self.morphs = morphs
            .into_iter()
            .filter(|m| m.positions.len() == n)
            .map(|mut m| {
                if m.normals.len() != n {
                    m.normals.clear();
                }
                m
            })
            .collect();
        let mut weights = weights;
        weights.resize(self.morphs.len(), 0.0);
        self.morph_weights = weights;
        self
    }

    /// Meshes put in one space (each by its matrix) as one: static batching. What some have
    /// and others don't gets a default (white, the first texture coordinates again, a tangent
    /// along x); a mirroring matrix turns its triangles round. Skins and morph targets aren't
    /// kept.
    pub fn merged(parts: &[(&MeshData, Mat4)]) -> MeshData {
        let colors = parts.iter().any(|(m, _)| !m.colors.is_empty());
        let uvs1 = parts.iter().any(|(m, _)| !m.uvs1.is_empty());
        let tangents = parts.iter().any(|(m, _)| !m.tangents.is_empty());
        let vertices: usize = parts.iter().map(|(m, _)| m.positions.len()).sum();
        let mut out = MeshData {
            positions: Vec::with_capacity(vertices),
            normals: Vec::with_capacity(vertices),
            uvs: Vec::with_capacity(vertices),
            indices: Vec::with_capacity(parts.iter().map(|(m, _)| m.indices.len()).sum()),
            ..MeshData::default()
        };
        let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
        // Big enough together: in meshlets, each part's (as it has them, or made now) moved
        // to where it is.
        let triangles: usize = parts.iter().map(|(m, _)| m.indices.len() / 3).sum();
        let mut meshlets = (triangles >= MESHLET_MIN_TRIANGLES).then(Vec::new);
        for (m, model) in parts {
            let base = out.positions.len() as u32;
            let linear = Mat3::from_mat4(*model);
            let normal_matrix = linear.inverse().transpose();
            let mirrored = linear.determinant() < 0.0;
            let clustered = meshlets.as_ref().and_then(|_| m.clustered());
            if clustered.is_none() {
                meshlets = None;
            }
            let (indices, part_meshlets) = match &clustered {
                Some((i, ml)) => (i.as_slice(), ml.as_slice()),
                None => (m.indices.as_slice(), &[][..]),
            };
            if let Some(all) = &mut meshlets {
                let scales = [linear.x_axis, linear.y_axis, linear.z_axis].map(Vec3::length);
                let scale = scales[0].max(scales[1]).max(scales[2]);
                // Turned (and evenly scaled) only, its cones still hold.
                let even = scales.iter().all(|s| (s - scale).abs() <= scale * 1e-3);
                let first = out.indices.len() as u32;
                all.extend(part_meshlets.iter().map(|ml| {
                    let axis = (normal_matrix * Vec3::from_array(ml.axis)).normalize_or(Vec3::Y);
                    Meshlet {
                        first: first + ml.first,
                        count: ml.count,
                        center: model
                            .transform_point3(Vec3::from_array(ml.center))
                            .to_array(),
                        radius: ml.radius * scale,
                        axis: axis.to_array(),
                        cutoff: if even && !mirrored { ml.cutoff } else { 1.0 },
                    }
                }));
            }
            for (i, p) in m.positions.iter().enumerate() {
                let w = model.transform_point3(Vec3::from_array(*p));
                lo = lo.min(w);
                hi = hi.max(w);
                out.positions.push(w.to_array());
                let n = m.normals.get(i).map_or(Vec3::Y, |n| Vec3::from_array(*n));
                out.normals
                    .push((normal_matrix * n).normalize_or(Vec3::Y).to_array());
                out.uvs.push(m.uvs.get(i).copied().unwrap_or_default());
                if uvs1 {
                    out.uvs1
                        .push(m.uvs1.get(i).or(m.uvs.get(i)).copied().unwrap_or_default());
                }
                if colors {
                    out.colors
                        .push(m.colors.get(i).copied().unwrap_or([1.0; 4]));
                }
                if tangents {
                    let t = m.tangents.get(i).copied().unwrap_or([1.0, 0.0, 0.0, 1.0]);
                    let d = (linear * Vec3::new(t[0], t[1], t[2])).normalize_or(Vec3::X);
                    let sign = if mirrored { -t[3] } else { t[3] };
                    out.tangents.push([d.x, d.y, d.z, sign]);
                }
            }
            for [a, b, c] in indices.as_chunks::<3>().0 {
                if mirrored {
                    out.indices.extend([base + a, base + c, base + b]);
                } else {
                    out.indices.extend([base + a, base + b, base + c]);
                }
            }
        }
        if out.positions.is_empty() {
            (lo, hi) = (Vec3::ZERO, Vec3::ZERO);
        }
        out.min = lo;
        out.max = hi;
        out.meshlets = meshlets.unwrap_or_default();
        if !out.meshlets_fit() {
            out.meshlets.clear();
        }
        out
    }

    /// Whether it has morph targets.
    pub fn has_morphs(&self) -> bool {
        !self.morphs.is_empty()
    }

    /// This mesh with its morph targets mixed in by `weights` (one per target), into `out`:
    /// each vertex moved by every target's move times its weight, normals turned likewise.
    /// Its revision goes up.
    pub fn morph_into(&self, weights: &[f32], out: &mut MeshData) {
        let n = self.positions.len();
        if out.positions.len() != n || out.indices.len() != self.indices.len() {
            let revision = out.revision;
            *out = self.clone();
            out.morphs.clear();
            out.revision = revision;
        }
        out.positions.copy_from_slice(&self.positions);
        out.normals.clone_from(&self.normals);
        let mut turned = false;
        for (m, &w) in self.morphs.iter().zip(weights) {
            if w.abs() < 1e-5 {
                continue;
            }
            for (p, d) in out.positions.iter_mut().zip(&m.positions) {
                for k in 0..3 {
                    p[k] += d[k] * w;
                }
            }
            for (nr, d) in out.normals.iter_mut().zip(&m.normals) {
                turned = true;
                for k in 0..3 {
                    nr[k] += d[k] * w;
                }
            }
        }
        if turned {
            for nr in &mut out.normals {
                *nr = Vec3::from(*nr).normalize_or(Vec3::Y).to_array();
            }
        }
        let (lo, hi) = out.positions.iter().fold(
            (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
            |(lo, hi), p| (lo.min(Vec3::from(*p)), hi.max(Vec3::from(*p))),
        );
        if n > 0 {
            out.min = lo;
            out.max = hi;
        }
        out.revision = out.revision.wrapping_add(1);
    }

    /// With bones for skinning, if there are four per vertex (weights made to sum to 1).
    pub fn with_skin(
        mut self,
        joints: Option<Vec<[u16; 4]>>,
        weights: Option<Vec<[f32; 4]>>,
    ) -> Self {
        let n = self.positions.len();
        if let (Some(j), Some(mut w)) = (joints, weights)
            && j.len() == n
            && w.len() == n
        {
            for ws in &mut w {
                let sum: f32 = ws.iter().sum();
                if sum > 1e-6 {
                    ws.iter_mut().for_each(|x| *x /= sum);
                } else {
                    *ws = [1.0, 0.0, 0.0, 0.0];
                }
            }
            self.joints = j;
            self.weights = w;
        }
        self
    }

    /// Whether it moves with bones.
    pub fn is_skinned(&self) -> bool {
        !self.joints.is_empty()
    }

    /// Each joint's box around the vertices it moves (in the bind pose; `None` for a joint
    /// that moves none). With the joints' matrices they bound any pose ([`Self::posed_bounds`]).
    pub fn joint_bounds(&self) -> Vec<Option<(Vec3, Vec3)>> {
        let mut out: Vec<Option<(Vec3, Vec3)>> = Vec::new();
        for (i, p) in self.positions.iter().enumerate() {
            let (Some(j), Some(w)) = (self.joints.get(i), self.weights.get(i)) else {
                continue;
            };
            let p = Vec3::from(*p);
            for k in 0..4 {
                if w[k] <= 0.0 {
                    continue;
                }
                let j = usize::from(j[k]);
                if out.len() <= j {
                    out.resize(j + 1, None);
                }
                let b = out[j].get_or_insert((p, p));
                b.0 = b.0.min(p);
                b.1 = b.1.max(p);
            }
        }
        out
    }

    /// The bounds of this mesh posed by `matrices` (as [`Self::skin_into`] takes them), from
    /// its joints' boxes: every posed vertex is a blend of its joints' moves, so it lies
    /// within their moved boxes. The bind pose's bounds without any.
    pub fn posed_bounds(
        &self,
        joints: &[Option<(Vec3, Vec3)>],
        matrices: &[glam::Mat4],
    ) -> (Vec3, Vec3) {
        let mut lo = Vec3::splat(f32::MAX);
        let mut hi = Vec3::splat(f32::MIN);
        for (j, b) in joints.iter().enumerate() {
            let Some((a, b)) = b else {
                continue;
            };
            let m = matrices.get(j).copied().unwrap_or(glam::Mat4::IDENTITY);
            for c in 0..8 {
                let corner = Vec3::new(
                    if c & 1 == 0 { a.x } else { b.x },
                    if c & 2 == 0 { a.y } else { b.y },
                    if c & 4 == 0 { a.z } else { b.z },
                );
                let p = m.transform_point3(corner);
                lo = lo.min(p);
                hi = hi.max(p);
            }
        }
        if lo.x > hi.x {
            (self.min, self.max)
        } else {
            (lo, hi)
        }
    }

    /// Poses this skinned mesh into `out`: each vertex moved by its bones' `matrices` (bone
    /// space to the mesh's), weighted. `out` keeps what doesn't move (texture coordinates,
    /// colours, triangles) and its bounds follow the pose; its revision goes up.
    pub fn skin_into(&self, matrices: &[glam::Mat4], out: &mut MeshData) {
        use glam::{Mat4, Vec4};
        let n = self.positions.len();
        if out.positions.len() != n || out.indices.len() != self.indices.len() {
            let revision = out.revision;
            *out = self.clone();
            out.joints.clear();
            out.weights.clear();
            out.revision = revision;
        }
        let mut lo = Vec3::splat(f32::MAX);
        let mut hi = Vec3::splat(f32::MIN);
        for i in 0..n {
            let (j, w) = (self.joints[i], self.weights[i]);
            let mut m = Mat4::ZERO;
            for k in 0..4 {
                if w[k] > 0.0 {
                    let b = matrices
                        .get(usize::from(j[k]))
                        .copied()
                        .unwrap_or(Mat4::IDENTITY);
                    m += b * w[k];
                }
            }
            let p = m * Vec3::from(self.positions[i]).extend(1.0);
            let p = p.truncate();
            out.positions[i] = p.to_array();
            lo = lo.min(p);
            hi = hi.max(p);
            let nr = (m * Vec4::from((Vec3::from(self.normals[i]), 0.0))).truncate();
            out.normals[i] = nr.normalize_or(Vec3::Y).to_array();
            if let Some(t) = self.tangents.get(i) {
                let tt = (m * Vec4::new(t[0], t[1], t[2], 0.0)).truncate();
                let tt = tt.normalize_or(Vec3::X);
                out.tangents[i] = [tt.x, tt.y, tt.z, t[3]];
            }
        }
        if n > 0 {
            out.min = lo;
            out.max = hi;
        }
        out.revision = out.revision.wrapping_add(1);
    }

    /// With vertex colours (linear RGBA), if there's one per vertex.
    pub fn with_colors(mut self, colors: Option<Vec<[f32; 4]>>) -> Self {
        self.colors = colors
            .filter(|c| c.len() == self.positions.len())
            .unwrap_or_default();
        self
    }

    /// With a second set of texture coordinates, if there's one per vertex.
    pub fn with_uv1(mut self, uvs: Option<Vec<[f32; 2]>>) -> Self {
        self.uvs1 = uvs
            .filter(|c| c.len() == self.positions.len())
            .unwrap_or_default();
        self
    }

    /// Vertex `i`'s colour (white without colours).
    pub fn color(&self, i: usize) -> [f32; 4] {
        self.colors.get(i).copied().unwrap_or([1.0; 4])
    }

    /// Vertex `i`'s second texture coordinates (its first without a second set).
    pub fn uv1(&self, i: usize) -> [f32; 2] {
        self.uvs1
            .get(i)
            .or_else(|| self.uvs.get(i))
            .copied()
            .unwrap_or_default()
    }

    pub fn triangles(&self) -> impl Iterator<Item = [Vec3; 3]> + '_ {
        self.indices.as_chunks::<3>().0.iter().filter_map(|t| {
            let p = |i: u32| self.positions.get(i as usize).map(|v| Vec3::from(*v));
            Some([p(t[0])?, p(t[1])?, p(t[2])?])
        })
    }

    /// Where the ray (in the mesh's space) first hits the mesh, as a distance along `dir`.
    /// Where a ray first meets the mesh (as [`ray_hit`](Self::ray_hit)) and the face's
    /// normal there, turned towards the ray.
    pub fn ray_hit_normal(&self, origin: Vec3, dir: Vec3) -> Option<(f32, Vec3)> {
        ray_box(
            origin,
            dir,
            self.min - Vec3::splat(1e-3),
            self.max + Vec3::splat(1e-3),
        )?;
        self.triangles()
            .filter_map(|[a, b, c]| {
                let t = ray_triangle(origin, dir, a, b, c)?;
                let n = (b - a).cross(c - a).normalize_or_zero();
                Some((t, if n.dot(dir) > 0.0 { -n } else { n }))
            })
            .min_by(|x, y| x.0.total_cmp(&y.0))
    }

    pub fn ray_hit(&self, origin: Vec3, dir: Vec3) -> Option<f32> {
        ray_box(
            origin,
            dir,
            self.min - Vec3::splat(1e-3),
            self.max + Vec3::splat(1e-3),
        )?;
        self.triangles()
            .filter_map(|[a, b, c]| ray_triangle(origin, dir, a, b, c))
            .min_by(f32::total_cmp)
    }
}

/// MikkTSpace tangents, as the tools that bake normal maps compute them. Vertices shared by
/// triangles whose tangents differ get their average (the mesh isn't split).
fn tangents(
    positions: &[[f32; 3]],
    normals: &[[f32; 3]],
    uvs: &[[f32; 2]],
    indices: &[u32],
) -> Vec<[f32; 4]> {
    struct Geo<'a> {
        p: &'a [[f32; 3]],
        n: &'a [[f32; 3]],
        uv: &'a [[f32; 2]],
        idx: &'a [u32],
        out: Vec<[f32; 4]>,
        hits: Vec<u32>,
    }
    impl bevy_mikktspace::Geometry for Geo<'_> {
        fn num_faces(&self) -> usize {
            self.idx.len() / 3
        }
        fn num_vertices_of_face(&self, _: usize) -> usize {
            3
        }
        fn position(&self, f: usize, v: usize) -> [f32; 3] {
            self.p[self.idx[f * 3 + v] as usize]
        }
        fn normal(&self, f: usize, v: usize) -> [f32; 3] {
            self.n[self.idx[f * 3 + v] as usize]
        }
        fn tex_coord(&self, f: usize, v: usize) -> [f32; 2] {
            self.uv[self.idx[f * 3 + v] as usize]
        }
        fn set_tangent(&mut self, t: Option<bevy_mikktspace::TangentSpace>, f: usize, v: usize) {
            let Some(t) = t else {
                return;
            };
            let i = self.idx[f * 3 + v] as usize;
            let e = t.tangent_encoded();
            let o = &mut self.out[i];
            for k in 0..3 {
                o[k] += e[k];
            }
            o[3] = e[3];
            self.hits[i] += 1;
        }
    }
    let mut g = Geo {
        p: positions,
        n: normals,
        uv: uvs,
        idx: indices,
        out: vec![[0.0; 4]; positions.len()],
        hits: vec![0; positions.len()],
    };
    let ok = bevy_mikktspace::generate_tangents(&mut g).is_ok();
    g.out
        .iter()
        .zip(&g.hits)
        .zip(normals)
        .map(|((t, &hits), n)| {
            let v = Vec3::new(t[0], t[1], t[2]);
            if ok && hits > 0 && v.length_squared() > 1e-12 {
                let v = v.normalize();
                [v.x, v.y, v.z, if t[3] < 0.0 { -1.0 } else { 1.0 }]
            } else {
                // No usable UVs: any direction across the normal.
                let n = Vec3::from(*n);
                let t = n.any_orthonormal_vector();
                [t.x, t.y, t.z, 1.0]
            }
        })
        .collect()
}

fn smooth_normals(positions: &[[f32; 3]], indices: &[u32]) -> Vec<[f32; 3]> {
    let mut acc = vec![Vec3::ZERO; positions.len()];
    for t in indices.as_chunks::<3>().0.iter() {
        let p = |i: u32| Vec3::from(positions[i as usize]);
        let n = (p(t[1]) - p(t[0])).cross(p(t[2]) - p(t[0]));
        for &i in t {
            acc[i as usize] += n;
        }
    }
    acc.into_iter()
        .map(|n| n.normalize_or(Vec3::Y).to_array())
        .collect()
}

/// Slab test: the distance to where the ray enters the box, if it does.
pub fn ray_box(origin: Vec3, dir: Vec3, min: Vec3, max: Vec3) -> Option<f32> {
    let inv = dir.recip();
    let t1 = (min - origin) * inv;
    let t2 = (max - origin) * inv;
    let near = t1.min(t2).max_element();
    let far = t1.max(t2).min_element();
    (far >= near.max(0.0)).then_some(near.max(0.0))
}

/// Möller–Trumbore, both faces.
fn ray_triangle(origin: Vec3, dir: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let e1 = b - a;
    let e2 = c - a;
    let p = dir.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-9 {
        return None;
    }
    let inv = 1.0 / det;
    let s = origin - a;
    let u = s.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = dir.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(q) * inv;
    (t >= 0.0).then_some(t)
}

/// The engine's own meshes, by the name after `builtin:`.
pub fn builtin(name: &str) -> Option<Arc<MeshData>> {
    static CUBE: OnceLock<Arc<MeshData>> = OnceLock::new();
    static SPHERE: OnceLock<Arc<MeshData>> = OnceLock::new();
    static PLANE: OnceLock<Arc<MeshData>> = OnceLock::new();
    static CAPSULE: OnceLock<Arc<MeshData>> = OnceLock::new();
    static CYLINDER: OnceLock<Arc<MeshData>> = OnceLock::new();
    static IMPOSTOR: OnceLock<Arc<MeshData>> = OnceLock::new();
    match name {
        "cube" => Some(CUBE.get_or_init(|| Arc::new(cube())).clone()),
        "sphere" => Some(SPHERE.get_or_init(|| Arc::new(sphere(24, 16))).clone()),
        "plane" => Some(PLANE.get_or_init(|| Arc::new(plane(10))).clone()),
        "capsule" => Some(CAPSULE.get_or_init(|| Arc::new(capsule(24, 8))).clone()),
        "cylinder" => Some(CYLINDER.get_or_init(|| Arc::new(cylinder(24))).clone()),
        "impostor" => Some(IMPOSTOR.get_or_init(|| Arc::new(impostor_card())).clone()),
        _ => None,
    }
}

/// An impostor's card: a quad from -1 to 1 facing +Z, which its shader turns to face the
/// camera. Two vertices no triangle uses, at -1 and 1 on Z, make its bounds a cube, so it's
/// never culled whichever way it turns.
fn impostor_card() -> MeshData {
    let corners = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]];
    let mut positions: Vec<[f32; 3]> = corners.iter().map(|&[x, y]| [x, y, 0.0]).collect();
    let mut uvs: Vec<[f32; 2]> = corners
        .iter()
        .map(|&[x, y]| [(x + 1.0) * 0.5, (1.0 - y) * 0.5])
        .collect();
    positions.extend([[0.0, 0.0, -1.0], [0.0, 0.0, 1.0]]);
    uvs.extend([[0.5, 0.5]; 2]);
    let normals = vec![[0.0, 0.0, 1.0]; positions.len()];
    MeshData::new(positions, Some(normals), Some(uvs), vec![0, 1, 2, 0, 2, 3])
}

/// One unit across, centred, four vertices per face so each face has its own normal.
fn cube() -> MeshData {
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut uvs = Vec::new();
    let mut indices = Vec::new();
    // Each face: its normal and two axes with u × v = n, so the corners go counter-clockwise.
    for (n, u, v) in [
        (Vec3::X, Vec3::NEG_Z, Vec3::Y),
        (Vec3::NEG_X, Vec3::Z, Vec3::Y),
        (Vec3::Y, Vec3::X, Vec3::NEG_Z),
        (Vec3::NEG_Y, Vec3::X, Vec3::Z),
        (Vec3::Z, Vec3::X, Vec3::Y),
        (Vec3::NEG_Z, Vec3::NEG_X, Vec3::Y),
    ] {
        let base = positions.len() as u32;
        for (a, b) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            positions.push(((n + u * a + v * b) * 0.5).to_array());
            normals.push(n.to_array());
            uvs.push([(a + 1.0) * 0.5, (1.0 - b) * 0.5]);
        }
        indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    MeshData::new(positions, Some(normals), Some(uvs), indices)
}

/// Radius 0.5, `segments` around and `rings` from pole to pole.
fn sphere(segments: u32, rings: u32) -> MeshData {
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut uvs = Vec::new();
    for r in 0..=rings {
        let v = r as f32 / rings as f32;
        let theta = v * std::f32::consts::PI;
        for s in 0..=segments {
            let u = s as f32 / segments as f32;
            let phi = u * std::f32::consts::TAU;
            let n = Vec3::new(
                theta.sin() * phi.cos(),
                theta.cos(),
                -theta.sin() * phi.sin(),
            );
            positions.push((n * 0.5).to_array());
            normals.push(n.to_array());
            uvs.push([u, v]);
        }
    }
    let row = segments + 1;
    let mut indices = Vec::new();
    for r in 0..rings {
        for s in 0..segments {
            let a = r * row + s;
            let b = a + row;
            indices.extend([a, b, a + 1, a + 1, b, b + 1]);
        }
    }
    MeshData::new(positions, Some(normals), Some(uvs), indices)
}

/// A surface's vertices (positions, normals, UVs) and triangles.
type Surface = (Vec<[f32; 3]>, Vec<[f32; 3]>, Vec<[f32; 2]>, Vec<u32>);

/// Rings of `segments + 1` vertices around Y (the seam doubled for its UVs), from the top
/// down, each `(its normal's angle from +Y, its height offset)`, joined into a surface whose
/// UVs run down `height`.
fn lathe(segments: u32, rings: &[(f32, f32)], height: f32) -> Surface {
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut uvs = Vec::new();
    for &(theta, offset) in rings {
        for s in 0..=segments {
            let u = s as f32 / segments as f32;
            let phi = u * std::f32::consts::TAU;
            let n = Vec3::new(
                theta.sin() * phi.cos(),
                theta.cos(),
                -theta.sin() * phi.sin(),
            );
            let p = n * 0.5 + Vec3::Y * offset;
            positions.push(p.to_array());
            normals.push(n.to_array());
            uvs.push([u, 0.5 - p.y / height]);
        }
    }
    let row = segments + 1;
    let mut indices = Vec::new();
    for r in 0..rings.len() as u32 - 1 {
        for s in 0..segments {
            let a = r * row + s;
            let b = a + row;
            indices.extend([a, b, a + 1, a + 1, b, b + 1]);
        }
    }
    (positions, normals, uvs, indices)
}

/// Two units tall and one across (as a capsule collider is by default): half spheres of
/// `cap_rings` rings on a tube.
fn capsule(segments: u32, cap_rings: u32) -> MeshData {
    let half = std::f32::consts::FRAC_PI_2;
    let top = (0..=cap_rings).map(|r| (r as f32 / cap_rings as f32 * half, 0.5));
    let bottom = (0..=cap_rings).map(|r| (half + r as f32 / cap_rings as f32 * half, -0.5));
    let rings: Vec<(f32, f32)> = top.chain(bottom).collect();
    let (positions, normals, uvs, indices) = lathe(segments, &rings, 2.0);
    MeshData::new(positions, Some(normals), Some(uvs), indices)
}

/// Two units tall and one across, its ends flat.
fn cylinder(segments: u32) -> MeshData {
    let half = std::f32::consts::FRAC_PI_2;
    let (mut positions, mut normals, mut uvs, mut indices) =
        lathe(segments, &[(half, 1.0), (half, -1.0)], 2.0);
    // The ends: a fan each, facing out.
    for (y, n) in [(1.0f32, 1.0f32), (-1.0, -1.0)] {
        let centre = positions.len() as u32;
        positions.push([0.0, y, 0.0]);
        normals.push([0.0, n, 0.0]);
        uvs.push([0.5, 0.5]);
        for s in 0..=segments {
            let phi = s as f32 / segments as f32 * std::f32::consts::TAU;
            let (x, z) = (phi.cos() * 0.5, -phi.sin() * 0.5);
            positions.push([x, y, z]);
            normals.push([0.0, n, 0.0]);
            uvs.push([0.5 + x, 0.5 + z * n]);
        }
        for s in 0..segments {
            let (a, b) = (centre + 1 + s, centre + 2 + s);
            if n > 0.0 {
                indices.extend([centre, a, b]);
            } else {
                indices.extend([centre, b, a]);
            }
        }
    }
    MeshData::new(positions, Some(normals), Some(uvs), indices)
}

/// Ten by ten units on y = 0, facing up, in `cells` × `cells` squares.
fn plane(cells: u32) -> MeshData {
    let mut positions = Vec::new();
    let mut uvs = Vec::new();
    for z in 0..=cells {
        for x in 0..=cells {
            let (u, v) = (x as f32 / cells as f32, z as f32 / cells as f32);
            positions.push([u * 10.0 - 5.0, 0.0, v * 10.0 - 5.0]);
            uvs.push([u, v]);
        }
    }
    let row = cells + 1;
    let mut indices = Vec::new();
    for z in 0..cells {
        for x in 0..cells {
            let a = z * row + x;
            let b = a + row;
            indices.extend([a, b, a + 1, a + 1, b, b + 1]);
        }
    }
    let normals = vec![[0.0, 1.0, 0.0]; positions.len()];
    MeshData::new(positions, Some(normals), Some(uvs), indices)
}

/// One level as BC7 (or what ISPC makes): Intel's ISPC encoders, built with the importers
/// (they're native code, not in the browser).
#[cfg(feature = "import")]
fn ispc_encode(level: &ImageData, format: image_dds::ImageFormat) -> Option<Vec<u8>> {
    let surface = image_dds::SurfaceRgba8 {
        width: level.width,
        height: level.height,
        depth: 1,
        layers: 1,
        mipmaps: 1,
        data: &level.rgba[..],
    }
    .encode(
        format,
        image_dds::Quality::Normal,
        image_dds::Mipmaps::Disabled,
    )
    .ok()?;
    Some(surface.data)
}

#[cfg(not(feature = "import"))]
fn ispc_encode(_: &ImageData, _: image_dds::ImageFormat) -> Option<Vec<u8>> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A value past the half floats' range (a sun in a sky photographed as it is) is kept as
    /// bright as a half float goes, not turned infinite.
    #[test]
    fn hdr_values_past_half_floats_stay_finite() {
        let img = ImageData::from_hdr(1, 1, &[73216.0, 1.0, f32::INFINITY, 1.0]);
        let r = half::f16::from_bits(img.hdr[0]);
        assert!(r.is_finite());
        assert_eq!(r, half::f16::MAX);
        assert_eq!(half::f16::from_bits(img.hdr[1]).to_f32(), 1.0);
        assert_eq!(img.hdr[2], 0);
    }

    /// Triangles put in a better order are the same triangles, each turned the same way,
    /// and shade fewer vertices again (a grid's, shuffled first).
    #[test]
    fn optimized_triangles_are_the_same_in_a_better_order() {
        let n = 32u32;
        let positions: Vec<[f32; 3]> = (0..n * n)
            .map(|i| [(i % n) as f32, (i / n) as f32, 0.0])
            .collect();
        let mut triangles: Vec<[u32; 3]> = Vec::new();
        for y in 0..n - 1 {
            for x in 0..n - 1 {
                let i = y * n + x;
                triangles.push([i, i + 1, i + n + 1]);
                triangles.push([i, i + n + 1, i + n]);
            }
        }
        // Shuffled (the same each run).
        let mut seed = 12345u32;
        for k in (1..triangles.len()).rev() {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            triangles.swap(k, (seed >> 8) as usize % (k + 1));
        }
        let mut mesh = MeshData::new(positions, None, None, triangles.concat());
        let before = mesh.indices.clone();
        let vertices = mesh.positions.len();
        let acmr = |i: &[u32]| meshopt::analyze_vertex_cache(i, vertices, 16, 0, 0).acmr;
        mesh.optimize_triangles();
        // Each triangle as its corners from the smallest (its winding kept).
        let canon = |i: &[u32]| {
            let mut t: Vec<[u32; 3]> = i
                .chunks(3)
                .map(|c| {
                    let k = (0..3).min_by_key(|&k| c[k]).unwrap_or(0);
                    [c[k], c[(k + 1) % 3], c[(k + 2) % 3]]
                })
                .collect();
            t.sort_unstable();
            t
        };
        assert_eq!(canon(&mesh.indices), canon(&before));
        let (a, b) = (acmr(&before), acmr(&mesh.indices));
        assert!(
            b < a * 0.6,
            "vertices shaded a triangle: {a} before, {b} after"
        );
        // A level of detail comes out optimized too.
        let lod = mesh.lod(1);
        let mut again = lod.clone();
        again.optimize_triangles();
        assert_eq!(again.indices, lod.indices, "already in its best order");
    }

    /// A sphere of triangles, big enough for meshlets.
    fn ball() -> MeshData {
        let (rings, segments) = (40u32, 48u32);
        let mut positions = Vec::new();
        for r in 0..=rings {
            let t = std::f32::consts::PI * r as f32 / rings as f32;
            for s in 0..=segments {
                let p = std::f32::consts::TAU * s as f32 / segments as f32;
                positions.push([t.sin() * p.cos(), t.cos(), t.sin() * p.sin()]);
            }
        }
        let mut indices = Vec::new();
        let w = segments + 1;
        for r in 0..rings {
            for s in 0..segments {
                let i = r * w + s;
                indices.extend([i, i + 1, i + w + 1, i, i + w + 1, i + w]);
            }
        }
        MeshData::new(positions, None, None, indices)
    }

    /// Checks `mesh`'s meshlets from eyes all round `at`, near and far: each holds no more
    /// triangles than a meshlet may, its sphere holds its vertices, and its cone leaves it
    /// out only where none of its triangles faces the eye. How many times one was left out.
    fn meshlets_hold(mesh: &MeshData, at: Vec3) -> usize {
        let p = |i: u32| Vec3::from(mesh.positions[i as usize]);
        let eyes: Vec<Vec3> = (0..64)
            .map(|k| {
                let a = k as f32 * 2.4;
                let y = (k as f32 / 32.0) - 1.0;
                at + Vec3::new(a.cos(), y, a.sin()).normalize() * (1.2 + (k % 4) as f32 * 3.0)
            })
            .collect();
        let mut culled = 0;
        for m in &mesh.meshlets {
            assert!(m.count / 3 <= MESHLET_TRIANGLES as u32);
            let tris = &mesh.indices[m.first as usize..(m.first + m.count) as usize];
            let center = Vec3::from(m.center);
            for &i in tris {
                assert!(p(i).distance(center) <= m.radius * 1.0001 + 1e-5);
            }
            let axis = Vec3::from(m.axis);
            for &eye in &eyes {
                let d = center - eye;
                if d.dot(axis) >= m.cutoff * d.length() + m.radius {
                    culled += 1;
                    for t in tris.chunks(3) {
                        let n = (p(t[1]) - p(t[0])).cross(p(t[2]) - p(t[0]));
                        assert!(n.dot(eye - p(t[0])) <= 1e-5, "a triangle in sight culled");
                    }
                }
            }
        }
        culled
    }

    /// Meshes merged (a static batch) keep their parts' meshlets where the parts are, and
    /// parts without (small ones) get theirs: together they hold every triangle.
    #[test]
    fn merged_meshes_keep_their_parts_meshlets() {
        let mut big = ball();
        big.optimize_triangles();
        let small = MeshData::new(
            vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 1.0, 0.0]],
            None,
            None,
            vec![0, 1, 2, 2, 1, 3],
        );
        let turned = Mat4::from_translation(Vec3::new(5.0, 0.0, 0.0))
            * Mat4::from_rotation_y(0.7)
            * Mat4::from_scale(Vec3::splat(2.0));
        let mirrored = Mat4::from_translation(Vec3::new(-5.0, 0.0, 0.0))
            * Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0));
        let squashed = Mat4::from_scale(Vec3::new(1.0, 0.3, 1.0));
        let merged = MeshData::merged(&[
            (&big, turned),
            (&small, Mat4::IDENTITY),
            (&big, mirrored),
            (&big, squashed),
        ]);
        assert!(merged.meshlets_fit());
        assert_eq!(
            merged.meshlets.len(),
            big.meshlets.len() * 3 + 1,
            "the small part in one"
        );
        // Cones that still hold where turned; none where mirrored or squashed.
        assert!(meshlets_hold(&merged, Vec3::new(5.0, 0.0, 0.0)) > 0);
        meshlets_hold(&merged, Vec3::new(-5.0, 0.0, 0.0));
        meshlets_hold(&merged, Vec3::ZERO);
        let n = big.meshlets.len();
        assert!(merged.meshlets[n + 1..].iter().all(|m| m.cutoff == 1.0));
    }

    /// Big meshes come out in meshlets: every triangle in exactly one (the same triangles,
    /// turned the same way), each meshlet's sphere round its vertices, and its cone only
    /// ever leaving out triangles that face away.
    #[test]
    fn meshlets_hold_every_triangle_once_and_never_cull_one_in_sight() {
        let mut mesh = ball();
        let triangles = |i: &[u32]| {
            let mut t: Vec<[u32; 3]> = i
                .chunks(3)
                .map(|c| {
                    let k = (0..3).min_by_key(|&k| c[k]).unwrap_or(0);
                    [c[k], c[(k + 1) % 3], c[(k + 2) % 3]]
                })
                .collect();
            t.sort_unstable();
            t
        };
        let before = triangles(&mesh.indices);
        assert!(before.len() >= MESHLET_MIN_TRIANGLES);
        mesh.optimize_triangles();
        assert!(mesh.meshlets.len() > 10, "{}", mesh.meshlets.len());
        assert!(mesh.meshlets_fit());
        assert_eq!(triangles(&mesh.indices), before);
        assert!(
            meshlets_hold(&mesh, Vec3::ZERO) > 0,
            "some face away from some eyes"
        );
        // Small meshes, and skinned ones, are drawn whole.
        let mut small = MeshData::new(
            vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 1.0, 0.0]],
            None,
            None,
            vec![0, 1, 2, 2, 1, 3],
        );
        small.optimize_triangles();
        assert!(small.meshlets.is_empty());
        let mut skinned = ball();
        let n = skinned.positions.len();
        skinned = skinned.with_skin(Some(vec![[0; 4]; n]), Some(vec![[1.0, 0.0, 0.0, 0.0]; n]));
        skinned.optimize_triangles();
        assert!(skinned.meshlets.is_empty());
        // Triangles changed after: they no longer fit.
        mesh.indices.truncate(mesh.indices.len() - 3);
        assert!(!mesh.meshlets_fit());
    }

    /// A compressed image's levels decode at their own sizes, to its colour (past its last
    /// level, the last).
    #[test]
    fn compressed_levels_decode_at_their_size() {
        let red = ImageData {
            width: 64,
            height: 32,
            rgba: [200, 40, 20, 255].repeat(64 * 32),
            bc: None,
            hdr: Vec::new(),
        };
        let Some(bc) = red.to_bc_with(
            crate::material::TextureKind::Color,
            crate::material::TextureCompression::Normal,
        ) else {
            unreachable!("64 × 32 compresses");
        };
        let packed = ImageData {
            width: 64,
            height: 32,
            rgba: Vec::new(),
            bc: Some(std::sync::Arc::new(bc)),
            hdr: Vec::new(),
        };
        for (level, size) in [(0, (64, 32)), (2, (16, 8)), (4, (4, 2)), (99, (1, 1))] {
            let d = packed.decoded_level(level);
            assert_eq!((d.width, d.height), size, "level {level}");
            assert_eq!(d.rgba.len(), (size.0 * size.1 * 4) as usize);
            let p = d
                .rgba
                .as_chunks::<4>()
                .0
                .first()
                .copied()
                .unwrap_or_default();
            assert!(
                (i32::from(p[0]) - 200).abs() < 12 && (i32::from(p[1]) - 40).abs() < 12,
                "level {level}: {p:?}"
            );
        }
        assert_eq!(packed.decoded().width, 64);
    }

    /// Merged meshes are in the world: each moved by its matrix, its normals turned with it,
    /// a mirrored one's triangles turned round, what one lacks filled in.
    #[test]
    fn meshes_merge_into_one_in_the_world() {
        let tri = MeshData {
            positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            normals: vec![[0.0, 0.0, 1.0]; 3],
            uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
            indices: vec![0, 1, 2],
            ..MeshData::default()
        };
        let mut colored = tri.clone();
        colored.colors = vec![[1.0, 0.0, 0.0, 1.0]; 3];
        let moved = Mat4::from_translation(Vec3::new(10.0, 0.0, 0.0));
        let mirrored = Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0));
        let m = MeshData::merged(&[(&tri, moved), (&colored, mirrored)]);
        assert_eq!(m.positions.len(), 6);
        assert_eq!(m.positions[1], [11.0, 0.0, 0.0]);
        assert_eq!(m.indices, vec![0, 1, 2, 3, 5, 4]);
        assert_eq!(m.colors[0], [1.0; 4], "white where it had none");
        assert_eq!(m.colors[3], [1.0, 0.0, 0.0, 1.0]);
        assert!((m.normals[3][2] - 1.0).abs() < 1e-6);
        assert_eq!(
            (m.min, m.max),
            (Vec3::new(-1.0, 0.0, 0.0), Vec3::new(11.0, 1.0, 0.0))
        );
        assert!(m.tangents.is_empty() && m.uvs1.is_empty(), "none had them");
        assert!(MeshData::merged(&[]).positions.is_empty());
    }

    #[test]
    fn levels_of_detail_have_fewer_triangles() {
        let Some(sphere) = builtin("sphere") else {
            unreachable!("the sphere is built in");
        };
        let lod1 = sphere.lod(1);
        let lod2 = sphere.lod(2);
        assert!(lod1.indices.len() < sphere.indices.len());
        assert!(lod2.indices.len() < lod1.indices.len());
        assert_eq!(lod1.indices.len() % 3, 0);
        assert_eq!(
            lod1.positions.len(),
            sphere.positions.len(),
            "the vertices stay"
        );
        assert_eq!(sphere.lod(0).indices, sphere.indices);
    }

    /// A grid of `n` by `n` quads, `size` across, at `at` (flat, facing up).
    fn grid(n: u32, size: f32, at: [f32; 3]) -> (Vec<[f32; 3]>, Vec<u32>) {
        let mut p = Vec::new();
        let mut idx = Vec::new();
        for z in 0..=n {
            for x in 0..=n {
                let f = |i: u32| i as f32 / n as f32 * size;
                p.push([at[0] + f(x), at[1], at[2] + f(z)]);
            }
        }
        for z in 0..n {
            for x in 0..n {
                let a = z * (n + 1) + x;
                idx.extend_from_slice(&[a, a + n + 1, a + 1, a + 1, a + n + 1, a + n + 2]);
            }
        }
        (p, idx)
    }

    /// Meshes of many small open pieces (leaves, grass cards: nearly all edges) are
    /// simplified too, while a mesh with few edges keeps them where they are (so meshes side
    /// by side stay joined).
    #[test]
    fn levels_of_detail_thin_out_leaves_and_keep_edges() {
        let (mut positions, mut indices) = (Vec::new(), Vec::new());
        for i in 0..400u32 {
            let at = [
                (i % 20) as f32 * 0.5,
                (i / 20) as f32 * 0.37,
                (i % 7) as f32 * 0.3,
            ];
            let (p, idx) = grid(2, 0.15, at);
            let base = positions.len() as u32;
            positions.extend(p);
            indices.extend(idx.iter().map(|k| k + base));
        }
        let leaves = MeshData::new(positions, None, None, indices);
        let lod = leaves.lod(1);
        assert!(
            lod.indices.len() * 10 < leaves.indices.len() * 7,
            "{} of {} triangles",
            lod.indices.len() / 3,
            leaves.indices.len() / 3
        );
        let (p, idx) = grid(24, 4.0, [0.0; 3]);
        let plane = MeshData::new(p, None, None, idx);
        let lod = plane.lod(2);
        assert!(lod.indices.len() * 2 < plane.indices.len());
        // Its corners and the middle of its sides are still used: the edge is where it was.
        for corner in [0, 12, 24, 24 * 25, 25 * 25 - 1] {
            assert!(lod.indices.contains(&corner), "vertex {corner} of the edge");
        }
    }

    #[test]
    fn images_compress_for_the_gpu_and_decode_back() {
        let mut rgba = Vec::new();
        for _ in 0..8u8 {
            for x in 0..8u8 {
                // BC1 keeps the colours of a block along one line: a gradient across.
                rgba.extend_from_slice(&[x * 30, x * 15, 128, 255]);
            }
        }
        let img = ImageData {
            width: 8,
            height: 8,
            rgba,
            bc: None,
            hdr: Vec::new(),
        };
        let Some(bc) = img.to_bc() else {
            unreachable!("8×8 compresses")
        };
        assert_eq!(bc.format, BcFormat::Bc1);
        // 8×8, 4×4, 2×2, 1×1: two by two blocks, then one block each.
        assert_eq!(
            bc.levels.iter().map(Vec::len).collect::<Vec<_>>(),
            vec![32, 8, 8, 8]
        );
        let packed = ImageData {
            width: 8,
            height: 8,
            rgba: Vec::new(),
            bc: Some(std::sync::Arc::new(bc)),
            hdr: Vec::new(),
        };
        let back = packed.decoded();
        let err = back
            .rgba
            .iter()
            .zip(&img.rgba)
            .map(|(a, b)| a.abs_diff(*b) as u32)
            .max()
            .unwrap_or(0);
        assert!(err < 24, "{err}");
        // Odd sizes stay as pixels; transparent ones use BC3.
        let odd = ImageData {
            width: 6,
            height: 4,
            rgba: vec![255; 96],
            bc: None,
            hdr: Vec::new(),
        };
        assert!(odd.to_bc().is_none());
        let clear = ImageData {
            width: 4,
            height: 4,
            rgba: [10u8, 20, 30, 100].repeat(16),
            bc: None,
            hdr: Vec::new(),
        };
        assert!(
            clear
                .to_bc()
                .is_some_and(|b| b.format == BcFormat::Bc3 && b.levels[0].len() == 16)
        );
    }

    #[test]
    fn mips_halve_down_to_one_pixel_and_keep_colours() {
        let img = ImageData {
            width: 8,
            height: 2,
            rgba: [255u8, 0, 0, 255, 0, 0, 255, 255].repeat(8),
            bc: None,
            hdr: Vec::new(),
        };
        assert_eq!(img.mip_levels(), 4);
        let mips = img.mips();
        let sizes: Vec<(u32, u32)> = mips.iter().map(|m| (m.width, m.height)).collect();
        assert_eq!(sizes, vec![(4, 1), (2, 1), (1, 1)]);
        // Red and blue columns, averaged in linear light: a brighter purple than 128.
        let last = &mips[2].rgba;
        assert!(
            last[0] > 180 && last[2] > 180 && last[1] == 0 && last[3] == 255,
            "{last:?}"
        );
        // A flat colour stays the same.
        let grey = ImageData {
            width: 5,
            height: 3,
            rgba: [90u8, 90, 90, 200].repeat(15),
            bc: None,
            hdr: Vec::new(),
        };
        for m in grey.mips() {
            assert!(
                m.rgba.chunks(4).all(|p| p == [90, 90, 90, 200]),
                "{:?}",
                m.rgba
            );
        }
        assert!(
            ImageData {
                width: 1,
                height: 1,
                rgba: vec![0; 4],
                bc: None,
                hdr: Vec::new(),
            }
            .mips()
            .is_empty()
        );
    }

    /// The mips as they were made before linear textures had their own: colours averaged in
    /// linear light, alpha as it is.
    fn srgb_half_as_before(img: &ImageData) -> ImageData {
        let (w, h) = (img.width.max(1), img.height.max(1));
        let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
        let lut = srgb_to_linear_table();
        let px = |x: u32, y: u32| -> usize { ((y.min(h - 1) * w + x.min(w - 1)) * 4) as usize };
        let mut rgba = vec![0u8; (nw * nh * 4) as usize];
        for y in 0..nh {
            for x in 0..nw {
                let (sx, sy) = (x * w / nw, y * h / nh);
                let corners = [
                    px(sx, sy),
                    px(sx + 1, sy),
                    px(sx, sy + 1),
                    px(sx + 1, sy + 1),
                ];
                let o = ((y * nw + x) * 4) as usize;
                for c in 0..3 {
                    let sum: f32 = corners.iter().map(|&i| lut[img.rgba[i + c] as usize]).sum();
                    rgba[o + c] = linear_to_srgb(sum / 4.0);
                }
                let a: u32 = corners.iter().map(|&i| u32::from(img.rgba[i + 3])).sum();
                rgba[o + 3] = ((a + 2) / 4) as u8;
            }
        }
        ImageData {
            width: nw,
            height: nh,
            rgba,
            bc: None,
            hdr: Vec::new(),
        }
    }

    /// Colour textures' mips are byte for byte what they were; normal maps and other numbers
    /// are averaged as they are (a flat normal stays flat, a 0/255 mask gives 128).
    #[test]
    fn linear_textures_mip_without_the_srgb_curve() {
        use crate::material::TextureKind;
        let mut seed = 0x1234_5678u32;
        let rgba: Vec<u8> = (0..37 * 23 * 4)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 24) as u8
            })
            .collect();
        let img = ImageData {
            width: 37,
            height: 23,
            rgba,
            bc: None,
            hdr: Vec::new(),
        };
        let mut before = Vec::new();
        let mut prev = img.clone();
        while prev.width > 1 || prev.height > 1 {
            prev = srgb_half_as_before(&prev);
            before.push(prev.clone());
        }
        let same = |a: &[ImageData], b: &[ImageData]| {
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|(a, b)| (a.width, a.height, &a.rgba) == (b.width, b.height, &b.rgba))
        };
        assert!(same(&img.mips(), &before));
        assert!(same(&img.mips_for(TextureKind::Color), &before));
        // A mask of black and white columns: mid grey, not the brighter sRGB average.
        let mask = ImageData {
            width: 4,
            height: 1,
            rgba: [0u8, 0, 0, 255, 255, 255, 255, 255].repeat(2),
            bc: None,
            hdr: Vec::new(),
        };
        for m in [mask.mips_linear(), mask.mips_for(TextureKind::Data)] {
            assert_eq!(m[0].rgba, [128, 128, 128, 255, 128, 128, 128, 255]);
        }
        assert_eq!(mask.mips()[0].rgba[0], 188);
        // A normal map's mips, compressed: the flat normal (128, 128) stays where it was.
        let flat = ImageData {
            width: 8,
            height: 8,
            rgba: [128u8, 128, 255, 255, 120, 136, 255, 255].repeat(32),
            bc: None,
            hdr: Vec::new(),
        };
        let m = flat.mips_for(TextureKind::NormalMap);
        assert_eq!(&m[m.len() - 1].rgba[..2], [124, 132]);
    }

    /// Counter-clockwise triangles (seen from outside) have normals pointing away from the centre.
    fn faces_point_out(m: &MeshData) -> bool {
        m.triangles().all(|[a, b, c]| {
            let n = (b - a).cross(c - a);
            n.length() < 1e-9 || n.dot((a + b + c) / 3.0) > -1e-6
        })
    }

    #[test]
    fn builtins_are_wound_outwards() {
        for name in ["cube", "sphere", "capsule", "cylinder"] {
            let m = builtin(name);
            assert!(m.as_deref().is_some_and(faces_point_out), "{name}");
        }
        // The capsule and cylinder: as tall and as wide as a capsule collider by default.
        for name in ["capsule", "cylinder"] {
            let Some(m) = builtin(name) else {
                unreachable!("{name} is built in")
            };
            let (lo, hi) = m
                .positions
                .iter()
                .fold((Vec3::MAX, Vec3::MIN), |(lo, hi), p| {
                    (lo.min(Vec3::from(*p)), hi.max(Vec3::from(*p)))
                });
            assert!(
                (hi - Vec3::new(0.5, 1.0, 0.5)).length() < 1e-4,
                "{name}: {hi}"
            );
            assert!(
                (lo + Vec3::new(0.5, 1.0, 0.5)).length() < 1e-4,
                "{name}: {lo}"
            );
        }
        let plane = builtin("plane");
        assert!(plane.is_some_and(|p| p.triangles().all(|[a, b, c]| (b - a).cross(c - a).y > 0.0)));
    }

    #[test]
    fn rays_hit_the_cube() {
        let Some(cube) = builtin("cube") else {
            unreachable!()
        };
        let t = cube.ray_hit(Vec3::new(0.0, 0.0, 5.0), Vec3::NEG_Z);
        assert!(t.is_some_and(|t| (t - 4.5).abs() < 1e-4), "{t:?}");
        assert!(
            cube.ray_hit(Vec3::new(2.0, 0.0, 5.0), Vec3::NEG_Z)
                .is_none()
        );
    }

    #[test]
    fn normals_are_computed_when_missing() {
        let m = MeshData::new(
            vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, -1.0]],
            None,
            None,
            vec![0, 1, 2],
        );
        assert_eq!(m.normals[0], [0.0, 1.0, 0.0]);
    }
}
