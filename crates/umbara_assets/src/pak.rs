//! `.upak` files: a built game's assets in one file, next to the player.
//!
//! A pak is a list of named blobs, each stored as it is or compressed with zstd (whichever is
//! smaller), then their index:
//!
//! ```text
//! "UPAK"  u32 version  blobs
//! index:  u32 count  (name, u64 offset, u64 stored, u64 size, u8 codec, u32 crc) × count
//!         u32 index crc  u64 where the index starts
//! ```
//!
//! Each blob's CRC-32 is of its bytes as stored (compressed or not), and the index's of the
//! index from its count to its last entry: a pak damaged anywhere (a broken download, a
//! failing disk, a byte changed by hand) is refused where it's damaged, before anything is
//! uncompressed or reaches the scripts' VM, which doesn't check the bytecode it runs. They
//! catch damage, not someone who means it: whoever changes a blob can work its CRC out again.
//!
//! with these names:
//!
//! - `manifest`: a [`GameManifest`] (TOML): the game's name, its first scene, its window and
//!   the list of assets.
//! - `scene/GUID`: a scene, as its `.uscene` (RON).
//! - `prefab/GUID`: a prefab, as its `.uprefab` (RON).
//! - `script/GUID`: a script, compiled to Luau bytecode.
//! - `model/GUID`: a model, cooked (see [`encode_model`]): read without glTF's parsing.
//! - `texture/GUID`: an image block-compressed for the GPU with its mips (see
//!   [`encode_bc`]), when its size allows; or an HDR image as half floats (see
//!   [`encode_hdr`]).
//! - `image/GUID`: an image file as it was (PNG, JPEG…), when it doesn't.
//! - `material/GUID`: a material, as its `.umat` (RON).
//! - `rendertexture/GUID`: a render texture's size, as its `.urt` (RON).
//! - `probe/GUID`: a baked reflection probe, as its `.uprobe`.
//! - `audio/GUID`: an audio clip's file as it is (WAV, OGG, MP3, FLAC).
//! - `text/GUID`: a post-processing profile or a physics material, as its `.upost` or
//!   `.uphysmat` (RON).
//!
//! The whole pak is read in memory; streaming can come with bigger games.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;

use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::{TextureFilter, TextureWrap};

use crate::AssetSource;
use crate::import::{ModelData, ModelMaterial, ModelMesh, ModelNode};
use crate::material::{MaterialData, RenderTextureData, TextureImport, TextureKind};
use crate::mesh::{BcFormat, BcImage, ImageData, MeshData};

const MAGIC: &[u8; 4] = b"UPAK";
/// 4: each blob and the index carry a CRC-32.
const VERSION: u32 = 4;
/// What follows the index: its CRC-32 and where it starts.
const TRAILER: u64 = 12;
/// How hard zstd tries: building is rarer than playing.
const ZSTD_LEVEL: i32 = 12;
const CODEC_NONE: u8 = 0;
const CODEC_ZSTD: u8 = 1;
pub const MODEL_VERSION: u32 = 14;
/// The most vertices (or indices) a packed mesh may say it has: far past any real one.
const MAX_PACKED_ELEMENTS: usize = 1 << 28;

/// What the player needs to know before anything else.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GameManifest {
    /// The window's title.
    pub name: String,
    /// The GUID of the scene the game starts in.
    pub main_scene: String,
    /// Scenes In Build: the scenes that go in the pak (with the main scene). Empty: every
    /// scene of the project.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scenes: Vec<String>,
    pub window: WindowSettings,
    /// The editor version that built it.
    pub engine: String,
    /// The project's input actions (its `.uinput`, RON); empty for the default ones.
    pub input: String,
    /// The 32 layers' names (empty: unnamed), for scripts.
    #[serde(default)]
    pub layers: Vec<String>,
    /// The game's version and maker, as Build Settings has them.
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub company: String,
    /// The GUID of the texture that is the game's icon (its window's); empty: none.
    #[serde(default)]
    pub icon: String,
    /// The project's graphics settings (TOML); empty for the defaults.
    #[serde(default)]
    pub graphics: String,
    /// The project's physics settings (TOML); empty for the defaults.
    #[serde(default)]
    pub physics: String,
    pub assets: Vec<PakAsset>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowSettings {
    pub width: u32,
    pub height: u32,
    pub fullscreen: bool,
    pub resizable: bool,
    /// The engine's splash before the game (a few seconds, on black).
    pub splash: bool,
}

impl Default for WindowSettings {
    fn default() -> Self {
        WindowSettings {
            width: 1280,
            height: 720,
            fullscreen: false,
            resizable: true,
            splash: true,
        }
    }
}

/// An asset in a pak: its GUID, where it was in the project (for messages) and its kind.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PakAsset {
    pub guid: String,
    /// Relative to `Assets/`, with `/`.
    pub path: String,
    /// `scene`, `prefab`, `script`, `model`, `material`, `texture` or `image`: also the prefix
    /// of its blob's name.
    pub kind: String,
    /// How a texture is read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture: Option<TextureImport>,
}

/// Builds a pak.
#[derive(Default)]
pub struct PakWriter {
    entries: Vec<(String, Vec<u8>)>,
}

impl PakWriter {
    pub fn add(&mut self, name: impl Into<String>, bytes: Vec<u8>) {
        self.entries.push((name.into(), bytes));
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        self.pack().0
    }

    /// A blob added, by name.
    pub fn get(&self, name: &str) -> Option<&[u8]> {
        self.entries
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, b)| b.as_slice())
    }

    /// The pak's bytes, and each blob's size as it was and as it's stored.
    pub fn pack(&self) -> (Vec<u8>, Vec<PakEntrySize>) {
        let mut out = Vec::new();
        let sizes = self.write_to(&mut out).unwrap_or_default();
        (out, sizes)
    }

    /// Writes the pak to `out` as its blobs are compressed (on every core, a few at a time,
    /// so what's compressed doesn't pile up in memory): the header, the blobs, then their
    /// index and where it starts. Returns each blob's sizes.
    pub fn write_to(&self, out: &mut impl std::io::Write) -> std::io::Result<Vec<PakEntrySize>> {
        // Compressed where it pays (PNGs and JPEGs hardly shrink, and stay as they are).
        let compress = |bytes: &[u8]| -> Option<Vec<u8>> {
            match zstd::bulk::compress(bytes, ZSTD_LEVEL) {
                Ok(z) if z.len() + z.len() / 20 < bytes.len() => Some(z),
                _ => None,
            }
        };
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
        let mut header = Vec::new();
        header.extend_from_slice(MAGIC);
        put_u32(&mut header, VERSION);
        out.write_all(&header)?;
        let mut at = header.len() as u64;
        // (offset, stored, codec, crc) of each blob.
        let mut placed: Vec<(u64, u64, u8, u32)> = Vec::with_capacity(self.entries.len());
        for window in self.entries.chunks(threads * 2) {
            let next = std::sync::atomic::AtomicUsize::new(0);
            let results: Vec<std::sync::Mutex<Option<Vec<u8>>>> =
                window.iter().map(|_| std::sync::Mutex::new(None)).collect();
            std::thread::scope(|s| {
                for _ in 0..threads.min(window.len()) {
                    s.spawn(|| {
                        loop {
                            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            let Some((_, bytes)) = window.get(i) else {
                                break;
                            };
                            let z = compress(bytes);
                            if let Ok(mut slot) = results[i].lock() {
                                *slot = z;
                            }
                        }
                    });
                }
            });
            for ((_, bytes), z) in window.iter().zip(results) {
                let (codec, data): (u8, std::borrow::Cow<[u8]>) =
                    match z.into_inner().ok().flatten() {
                        Some(z) => (CODEC_ZSTD, z.into()),
                        None => (CODEC_NONE, bytes.as_slice().into()),
                    };
                out.write_all(&data)?;
                placed.push((at, data.len() as u64, codec, crc32fast::hash(&data)));
                at += data.len() as u64;
            }
        }
        let mut index = Vec::new();
        put_u32(&mut index, self.entries.len() as u32);
        for ((name, bytes), (offset, stored, codec, crc)) in self.entries.iter().zip(&placed) {
            put_str(&mut index, name);
            put_u64(&mut index, *offset);
            put_u64(&mut index, *stored);
            put_u64(&mut index, bytes.len() as u64);
            index.push(*codec);
            put_u32(&mut index, *crc);
        }
        let index_crc = crc32fast::hash(&index);
        put_u32(&mut index, index_crc);
        put_u64(&mut index, at);
        out.write_all(&index)?;
        Ok(self
            .entries
            .iter()
            .zip(&placed)
            .map(|((name, bytes), (_, stored, _, _))| PakEntrySize {
                name: name.clone(),
                raw: bytes.len() as u64,
                stored: *stored,
            })
            .collect())
    }

    /// Writes the pak; returns each blob's sizes.
    pub fn write(&self, path: &Path) -> Result<Vec<PakEntrySize>, String> {
        let err = |e: std::io::Error| format!("{}: {e}", path.display());
        let file = std::fs::File::create(path).map_err(err)?;
        let mut out = std::io::BufWriter::new(file);
        let sizes = self.write_to(&mut out).map_err(err)?;
        std::io::Write::flush(&mut out).map_err(err)?;
        Ok(sizes)
    }
}

/// A blob of a pak: its name, its size, and its size as stored (compressed or not).
#[derive(Clone, Debug, PartialEq)]
pub struct PakEntrySize {
    pub name: String,
    pub raw: u64,
    pub stored: u64,
}

/// A pak, open: its index and manifest read, each blob read (and uncompressed) from the
/// file when asked for, so a game holds in memory only what it loaded.
pub struct Pak {
    source: Source,
    entries: HashMap<String, Entry>,
    manifest: GameManifest,
}

/// Where a pak's bytes are.
enum Source {
    File(std::sync::Mutex<std::fs::File>),
    Bytes(Vec<u8>),
}

/// A blob in a pak: where it's stored, how long it is there and once uncompressed, how, and
/// the CRC-32 of its bytes there.
struct Entry {
    offset: u64,
    stored: u64,
    size: u64,
    codec: u8,
    crc: u32,
}

impl Pak {
    pub fn open(path: &Path) -> Result<Pak, String> {
        use std::io::{Read, Seek, SeekFrom};
        let at = |e: String| format!("{}: {e}", path.display());
        let io = |e: std::io::Error| format!("{}: {e}", path.display());
        let mut file = std::fs::File::open(path).map_err(io)?;
        let len = file.metadata().map_err(io)?.len();
        let mut head = [0u8; 8];
        file.read_exact(&mut head).map_err(|_| at(damaged()))?;
        check_header(&head).map_err(at)?;
        // The index, from where its end says it starts.
        if len < 8 + TRAILER {
            return Err(at(damaged()));
        }
        file.seek(SeekFrom::Start(len - TRAILER)).map_err(io)?;
        let mut tail = [0u8; TRAILER as usize];
        file.read_exact(&mut tail).map_err(io)?;
        let (crc, start) = read_trailer(&tail, len).map_err(at)?;
        file.seek(SeekFrom::Start(start)).map_err(io)?;
        let size = usize::try_from(len - TRAILER - start).map_err(|_| at(damaged()))?;
        let mut index = vec![0u8; size];
        file.read_exact(&mut index).map_err(io)?;
        let entries = read_index(&index, crc, start).map_err(at)?;
        Pak::with(Source::File(std::sync::Mutex::new(file)), entries).map_err(at)
    }

    pub fn from_bytes(bytes: Vec<u8>) -> Result<Pak, String> {
        check_header(bytes.get(..8).ok_or_else(damaged)?)?;
        let len = bytes.len() as u64;
        if len < 8 + TRAILER {
            return Err(damaged());
        }
        let end = bytes.len() - TRAILER as usize;
        let (crc, start) = read_trailer(&bytes[end..], len)?;
        let entries = read_index(&bytes[start as usize..end], crc, start)?;
        Pak::with(Source::Bytes(bytes), entries)
    }

    fn with(source: Source, entries: HashMap<String, Entry>) -> Result<Pak, String> {
        let mut pak = Pak {
            source,
            entries,
            manifest: GameManifest::default(),
        };
        let manifest = pak.read("manifest")?;
        let text = std::str::from_utf8(&manifest).map_err(|_| damaged())?;
        pak.manifest = toml::from_str(text).map_err(|e| format!("manifest: {e}"))?;
        Ok(pak)
    }

    pub fn manifest(&self) -> &GameManifest {
        &self.manifest
    }

    /// Blob `name`, read from the pak (and uncompressed); `None` if it has none, or it can't
    /// be read (see [`Pak::read`] for which).
    pub fn get(&self, name: &str) -> Option<Vec<u8>> {
        self.read(name).ok()
    }

    /// Blob `name`, read from the pak (and uncompressed); or why not: the pak has no such
    /// blob, or its bytes aren't the ones written (its CRC differs) or can't be read.
    pub fn read(&self, name: &str) -> Result<Vec<u8>, String> {
        let e = self
            .entries
            .get(name)
            .ok_or_else(|| format!("the pak has no {name}"))?;
        self.blob(e)
            .ok_or_else(|| format!("{name} is damaged in the pak; build the game again"))
    }

    /// An entry's bytes, checked against its CRC and uncompressed.
    fn blob(&self, e: &Entry) -> Option<Vec<u8>> {
        let stored = match &self.source {
            Source::Bytes(b) => {
                let start = usize::try_from(e.offset).ok()?;
                let end = start.checked_add(usize::try_from(e.stored).ok()?)?;
                std::borrow::Cow::Borrowed(b.get(start..end)?)
            }
            Source::File(f) => {
                use std::io::{Read, Seek, SeekFrom};
                let mut f = f.lock().ok()?;
                f.seek(SeekFrom::Start(e.offset)).ok()?;
                let mut buf = vec![0u8; usize::try_from(e.stored).ok()?];
                f.read_exact(&mut buf).ok()?;
                std::borrow::Cow::Owned(buf)
            }
        };
        if crc32fast::hash(&stored) != e.crc {
            return None;
        }
        let size = usize::try_from(e.size).ok()?;
        match e.codec {
            CODEC_NONE => Some(stored.into_owned()),
            // Room is made for the size the index gives only when the compressed data says
            // the same (a damaged index could ask for any amount).
            CODEC_ZSTD
                if matches!(zstd::zstd_safe::get_frame_content_size(&stored),
                    Ok(Some(n)) if n == e.size) =>
            {
                zstd::bulk::decompress(&stored, size)
                    .ok()
                    .filter(|o| o.len() == size)
            }
            _ => None,
        }
    }

    /// The names of its blobs.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.keys().map(String::as_str)
    }

    /// The scene named `name` (its file's name without `.uscene`): its GUID.
    pub fn scene_named(&self, name: &str) -> Option<&str> {
        self.manifest
            .assets
            .iter()
            .find(|a| {
                a.kind == "scene"
                    && a.path
                        .rsplit('/')
                        .next()
                        .and_then(|f| f.strip_suffix(".uscene"))
                        == Some(name)
            })
            .map(|a| a.guid.as_str())
    }

    /// Where asset `guid` was in the project, for messages.
    pub fn asset_path(&self, guid: &str) -> Option<&str> {
        self.manifest
            .assets
            .iter()
            .find(|a| a.guid == guid)
            .map(|a| a.path.as_str())
    }
}

impl AssetSource for Pak {
    fn load_model(&self, guid: &str) -> Result<ModelData, String> {
        let bytes = self.read(&format!("model/{guid}"))?;
        decode_model(&bytes)
    }

    fn load_material(&self, guid: &str) -> Result<MaterialData, String> {
        let bytes = self.read(&format!("material/{guid}"))?;
        MaterialData::from_ron(&String::from_utf8_lossy(&bytes))
    }

    fn texture_import(&self, guid: &str) -> TextureImport {
        self.manifest
            .assets
            .iter()
            .find(|a| a.guid == guid)
            .and_then(|a| a.texture)
            .unwrap_or_default()
    }

    fn load_render_texture(&self, guid: &str) -> Result<RenderTextureData, String> {
        let bytes = self.read(&format!("rendertexture/{guid}"))?;
        RenderTextureData::from_ron(&String::from_utf8_lossy(&bytes))
    }

    fn load_audio(&self, guid: &str) -> Result<Vec<u8>, String> {
        self.read(&format!("audio/{guid}"))
    }

    fn load_font(&self, guid: &str) -> Result<Vec<u8>, String> {
        self.read(&format!("font/{guid}"))
    }

    fn load_text(&self, guid: &str) -> Result<String, String> {
        self.read(&format!("text/{guid}"))
            .map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    fn load_probe(&self, guid: &str) -> Result<Vec<u8>, String> {
        self.read(&format!("probe/{guid}"))
    }

    fn load_vertex_cache(&self, guid: &str) -> Result<Vec<u8>, String> {
        self.read(&format!("vertexcache/{guid}"))
    }

    fn load_occlusion(&self, guid: &str) -> Result<Vec<u8>, String> {
        self.read(&format!("occlusion/{guid}"))
    }

    fn load_navmesh(&self, guid: &str) -> Result<Vec<u8>, String> {
        self.read(&format!("navmesh/{guid}"))
    }

    fn load_lightmap(&self, guid: &str) -> Result<Vec<u8>, String> {
        self.read(&format!("lightmap/{guid}"))
    }

    fn load_terrain(&self, guid: &str) -> Result<Vec<u8>, String> {
        self.read(&format!("terrain/{guid}"))
    }

    fn load_image(&self, guid: &str) -> Result<ImageData, String> {
        // Under whichever name it was written (damaged there, that's the error).
        let texture = format!("texture/{guid}");
        if self.entries.contains_key(&texture) {
            let bytes = self.read(&texture)?;
            if bytes.starts_with(HDR_MAGIC) {
                return decode_hdr(&bytes);
            }
            return decode_bc(&bytes);
        }
        // An SVG image: drawn at a texture's size.
        let vector = format!("vector/{guid}");
        if self.entries.contains_key(&vector) {
            return crate::svg::decode(&self.read(&vector)?);
        }
        let bytes = self.read(&format!("image/{guid}"))?;
        decode_image(&bytes)
    }

    fn load_vector(&self, guid: &str) -> Result<Vec<u8>, String> {
        self.read(&format!("vector/{guid}"))
    }
}

const BC_MAGIC: &[u8; 4] = b"UBC1";
const HDR_MAGIC: &[u8; 4] = b"UHF1";

/// An HDR image as the pak keeps it: its size and its half floats (the pak compresses them).
pub fn encode_hdr(img: &ImageData) -> Vec<u8> {
    let mut out = Vec::with_capacity(12 + img.hdr.len() * 2);
    out.extend_from_slice(HDR_MAGIC);
    put_u32(&mut out, img.width);
    put_u32(&mut out, img.height);
    for v in &img.hdr {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// The image [`encode_hdr`] wrote.
pub fn decode_hdr(bytes: &[u8]) -> Result<ImageData, String> {
    let mut r = Reader::new(bytes);
    if r.take(4)? != HDR_MAGIC {
        return Err(damaged());
    }
    let (width, height) = (r.u32()?, r.u32()?);
    let n = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(damaged)?;
    let data = r.take(n.checked_mul(2).ok_or_else(damaged)?)?;
    let floats: Vec<f32> = data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| half::f16::from_bits(u16::from_le_bytes(*b)).to_f32())
        .collect();
    Ok(ImageData::from_hdr(width, height, &floats))
}

/// An image block-compressed for the GPU, as the pak keeps it: size, alpha, every level.
pub fn encode_bc(width: u32, height: u32, bc: &BcImage) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(BC_MAGIC);
    put_u32(&mut out, width);
    put_u32(&mut out, height);
    out.push(
        match bc.format {
            BcFormat::Bc1 => 0,
            BcFormat::Bc3 => 1,
            BcFormat::Bc5 => 2,
            BcFormat::Bc7 => 3,
            BcFormat::Bc6h => 4,
        } | if bc.linear { 0x80 } else { 0 },
    );
    put_u32(&mut out, bc.levels.len() as u32);
    for level in &bc.levels {
        put_bytes(&mut out, level);
    }
    out
}

/// The image [`encode_bc`] wrote: no pixels, the compressed levels ready to upload.
pub fn decode_bc(bytes: &[u8]) -> Result<ImageData, String> {
    let mut r = Reader::new(bytes);
    if r.take(4)? != BC_MAGIC {
        return Err(damaged());
    }
    let width = r.u32()?;
    let height = r.u32()?;
    let f = r.array::<1>()?[0];
    let format = match f & 0x7f {
        0 => BcFormat::Bc1,
        1 => BcFormat::Bc3,
        2 => BcFormat::Bc5,
        3 => BcFormat::Bc7,
        4 => BcFormat::Bc6h,
        _ => return Err(damaged()),
    };
    let linear = f & 0x80 != 0;
    let n = r.count()?;
    let mut levels = Vec::with_capacity(n.min(32));
    for _ in 0..n {
        let len = r.count()?;
        levels.push(r.take(len)?.to_vec());
    }
    Ok(ImageData {
        width,
        height,
        rgba: Vec::new(),
        bc: Some(Arc::new(BcImage {
            format,
            linear,
            levels,
        })),
        hdr: Vec::new(),
    })
}

/// An image file's bytes, decoded to RGBA.
pub fn decode_image(bytes: &[u8]) -> Result<ImageData, String> {
    decode_image_as(bytes, None)
}

/// [`decode_image`], told the file's extension: what its bytes can't say (a TGA image has no
/// signature to know it by).
pub fn decode_image_as(bytes: &[u8], extension: Option<&str>) -> Result<ImageData, String> {
    if extension.is_some_and(|e| e.eq_ignore_ascii_case("cube")) {
        return crate::lut::parse_cube(&String::from_utf8_lossy(bytes));
    }
    if crate::svg::is_svg(bytes) {
        return crate::svg::decode(bytes);
    }
    if crate::import::is_dds(bytes) {
        return crate::import::decode_dds(bytes);
    }
    if crate::psd::is_psd(bytes) {
        return crate::psd::decode(bytes).map(crate::import::from_dynamic);
    }
    // A TGA has no signature: told by its extension, or its header when there's none.
    let tga_like = extension.is_none_or(|e| e.eq_ignore_ascii_case("tga"));
    if tga_like && crate::tga::is_color_mapped(bytes) {
        return crate::tga::decode(bytes).map(crate::import::from_dynamic);
    }
    // A TIFF's fourth channel, its meaning unspecified: alpha.
    let as_alpha = crate::tiff::extra_sample_as_alpha(bytes);
    let bytes = as_alpha.as_deref().unwrap_or(bytes);
    let by_extension = extension
        .and_then(image::ImageFormat::from_extension)
        .and_then(|f| image::load_from_memory_with_format(bytes, f).ok());
    let img = match by_extension {
        Some(img) => img,
        None => image::load_from_memory(bytes).map_err(|e| e.to_string())?,
    };
    Ok(crate::import::from_dynamic(img))
}

/// An image as PNG.
pub fn encode_png(img: &ImageData) -> Result<Vec<u8>, String> {
    let mut out = Cursor::new(Vec::new());
    image::RgbaImage::from_raw(img.width, img.height, img.rgba.clone())
        .ok_or("the image's size doesn't match its pixels")?
        .write_to(&mut out, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

/// How a cooked model keeps its images.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ModelImages {
    /// Their pixels as they are (the import cache: quick to write and read; zstd packs them).
    Raw,
    /// Block-compressed with their mips for what each holds (builds): BC1 or BC3 for colour,
    /// BC5 for normal maps, linear for data; at most 4096 on a side. PNG when their size
    /// doesn't allow it.
    Build,
}

/// The largest side a model's image keeps in a build.
const MODEL_IMAGE_MAX: u32 = 4096;

/// A model in the import cache's binary form: meshes as arrays ready to upload, images as
/// their pixels.
pub fn encode_model(model: &ModelData) -> Result<Vec<u8>, String> {
    encode_model_as(model, ModelImages::Raw)
}

/// A model as a built game carries it: its images block-compressed for the GPU, with mips
/// (they load straight into video memory, a quarter to an eighth of the size).
pub fn encode_model_for_build(model: &ModelData) -> Result<Vec<u8>, String> {
    encode_model_as(model, ModelImages::Build)
}

fn encode_model_as(model: &ModelData, images: ModelImages) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    put_u32(&mut out, MODEL_VERSION);
    // Builds pack each vertex stream and the triangles with meshoptimizer's codecs (lossless:
    // what zstd packs next is much smaller); the import cache keeps plain arrays, quicker.
    let packed = images == ModelImages::Build;
    out.push(u8::from(packed));
    put_u32(&mut out, model.meshes.len() as u32);
    for m in &model.meshes {
        put_str(&mut out, &m.name);
        for c in m.color {
            put_f32(&mut out, c);
        }
        put_u32(&mut out, m.texture.map_or(u32::MAX, |t| t as u32));
        put_str(
            &mut out,
            &ron::to_string(&m.material).map_err(|e| e.to_string())?,
        );
        let d = &m.data;
        put_u32(&mut out, d.positions.len() as u32);
        put_floats(&mut out, packed, &d.positions)?;
        put_floats(&mut out, packed, &d.normals)?;
        put_floats(&mut out, packed, &d.uvs)?;
        // Its tangents, as worked out (not again when it's read), if it has them.
        let tangents = d.tangents.len() == d.positions.len();
        out.push(u8::from(tangents));
        if tangents {
            put_floats(&mut out, packed, &d.tangents)?;
        }
        // What else its vertices have: 1 colours, 2 a second UV set, 4 bones, 8 morphs.
        out.push(
            u8::from(!d.colors.is_empty())
                | (u8::from(!d.uvs1.is_empty()) << 1)
                | (u8::from(d.is_skinned()) << 2)
                | (u8::from(d.has_morphs()) << 3),
        );
        put_floats(&mut out, packed, &d.colors)?;
        put_floats(&mut out, packed, &d.uvs1)?;
        if d.is_skinned() {
            put_stream(&mut out, packed, &d.joints, |out, j| {
                j.iter()
                    .for_each(|&x| out.extend_from_slice(&x.to_le_bytes()));
            })?;
            put_floats(&mut out, packed, &d.weights)?;
        }
        if d.has_morphs() {
            put_u32(&mut out, d.morphs.len() as u32);
            for (m, w) in d.morphs.iter().zip(&d.morph_weights) {
                put_str(&mut out, &m.name);
                put_f32(&mut out, *w);
                out.push(u8::from(!m.normals.is_empty()));
                put_floats(&mut out, packed, &m.positions)?;
                put_floats(&mut out, packed, &m.normals)?;
            }
        }
        put_u32(&mut out, d.indices.len() as u32);
        // Triangles packed (whole triangles only: anything else as it is).
        let pack_indices = packed && !d.indices.is_empty() && d.indices.len() % 3 == 0;
        out.push(u8::from(pack_indices));
        if pack_indices {
            let bytes = meshopt::encode_index_buffer(&d.indices, d.positions.len())
                .map_err(|e| format!("packing {}'s triangles: {e}", m.name))?;
            put_bytes(&mut out, &bytes);
        } else {
            d.indices.iter().for_each(|&i| put_u32(&mut out, i));
        }
        // Its meshlets: each one's run of indices and bounds.
        put_u32(&mut out, d.meshlets.len() as u32);
        for m in &d.meshlets {
            put_u32(&mut out, m.first);
            put_u32(&mut out, m.count);
            for f in m
                .center
                .into_iter()
                .chain([m.radius])
                .chain(m.axis)
                .chain([m.cutoff])
            {
                put_f32(&mut out, f);
            }
        }
    }
    put_u32(&mut out, model.images.len() as u32);
    for (i, img) in model.images.iter().enumerate() {
        let kind = model
            .image_kinds
            .get(i)
            .copied()
            .unwrap_or(TextureKind::Color);
        let img = img.decoded();
        match images {
            ModelImages::Raw => {
                out.push(1);
                put_u32(&mut out, img.width);
                put_u32(&mut out, img.height);
                put_bytes(&mut out, &img.rgba);
            }
            ModelImages::Build => {
                let img = crate::import::fit_size(img, MODEL_IMAGE_MAX);
                match img.to_bc_as(kind) {
                    Some(bc) => {
                        out.push(2);
                        put_bytes(&mut out, &encode_bc(img.width, img.height, &bc));
                    }
                    None => {
                        out.push(0);
                        put_bytes(&mut out, &encode_png(&img)?);
                    }
                }
            }
        }
        out.push(match kind {
            TextureKind::NormalMap => 1,
            TextureKind::Data => 2,
            TextureKind::Lookup => 3,
            TextureKind::Color => 0,
        });
        let (filter, wrap) = model.image_samplers.get(i).copied().unwrap_or_default();
        out.push(match filter {
            TextureFilter::Point => 0,
            TextureFilter::Bilinear => 1,
            TextureFilter::Trilinear => 2,
        });
        out.push(match wrap {
            TextureWrap::Repeat => 0,
            TextureWrap::Clamp => 1,
            TextureWrap::Mirror => 2,
        });
    }
    put_u32(&mut out, model.nodes.len() as u32);
    for n in &model.nodes {
        put_str(&mut out, &n.name);
        let floats = n
            .position
            .to_array()
            .into_iter()
            .chain(n.rotation.to_array())
            .chain(n.scale.to_array());
        floats.for_each(|x| put_f32(&mut out, x));
        put_u32s(&mut out, n.meshes.iter().map(|&i| i as u32));
        put_u32s(&mut out, n.children.iter().map(|&i| i as u32));
        put_str(
            &mut out,
            &ron::to_string(&(n.light, n.camera, n.skin, n.hidden, &n.collider))
                .map_err(|e| e.to_string())?,
        );
    }
    put_u32s(&mut out, model.roots.iter().map(|&i| i as u32));
    put_u32(&mut out, model.skins.len() as u32);
    for s in &model.skins {
        put_str(&mut out, &s.name);
        put_u32s(&mut out, s.joints.iter().map(|&i| i as u32));
        for m in &s.inverse_bind {
            m.to_cols_array().iter().for_each(|&x| put_f32(&mut out, x));
        }
    }
    put_u32(&mut out, model.animations.len() as u32);
    for a in &model.animations {
        put_str(&mut out, &a.name);
        put_u32(&mut out, a.channels.len() as u32);
        for c in &a.channels {
            put_u32(&mut out, c.node as u32);
            put_u32(
                &mut out,
                match c.property {
                    crate::import::ChannelProperty::Translation => 0,
                    crate::import::ChannelProperty::Rotation => 1,
                    crate::import::ChannelProperty::Scale => 2,
                    // Weights: 3 and up, by target.
                    crate::import::ChannelProperty::Weight(t) => 3 + u32::from(t),
                },
            );
            out.push(u8::from(c.step));
            put_u32(&mut out, c.times.len() as u32);
            c.times.iter().for_each(|&t| put_f32(&mut out, t));
            for v in &c.values {
                v.iter().for_each(|&x| put_f32(&mut out, x));
            }
        }
    }
    Ok(out)
}

pub fn decode_model(bytes: &[u8]) -> Result<ModelData, String> {
    let mut r = Reader::new(bytes);
    if r.u32()? != MODEL_VERSION {
        return Err("the model was cooked by another version".to_owned());
    }
    let packed = r.array::<1>()?[0] != 0;
    let mut model = ModelData::default();
    for _ in 0..r.count()? {
        let name = r.string()?;
        let color = [r.f32()?, r.f32()?, r.f32()?, r.f32()?];
        let texture = r.u32()?;
        let material: ModelMaterial = ron::from_str(&r.string()?).map_err(|_| damaged())?;
        let n = r.elements(packed)?;
        let positions = r.floats::<3>(packed, n)?;
        let normals = r.floats::<3>(packed, n)?;
        let uvs = r.floats::<2>(packed, n)?;
        let tangents = if r.array::<1>()?[0] != 0 {
            Some(r.floats::<4>(packed, n)?)
        } else {
            None
        };
        let has = r.array::<1>()?[0];
        let colors = if has & 1 != 0 {
            Some(r.floats::<4>(packed, n)?)
        } else {
            None
        };
        let uvs1 = if has & 2 != 0 {
            Some(r.floats::<2>(packed, n)?)
        } else {
            None
        };
        let (mut joints, mut weights) = (None, None);
        if has & 4 != 0 {
            joints = Some(r.stream(packed, n, |r| {
                let b = r.take(8)?;
                Ok([0, 2, 4, 6].map(|k| u16::from_le_bytes([b[k], b[k + 1]])))
            })?);
            weights = Some(r.floats::<4>(packed, n)?);
        }
        let (mut morphs, mut morph_weights) = (Vec::new(), Vec::new());
        if has & 8 != 0 {
            for _ in 0..r.count()? {
                let name = r.string()?;
                morph_weights.push(r.f32()?);
                let with_normals = r.array::<1>()?[0] != 0;
                let positions = r.floats::<3>(packed, n)?;
                let normals = r.floats::<3>(packed, if with_normals { n } else { 0 })?;
                morphs.push(crate::mesh::MorphTarget {
                    name,
                    positions,
                    normals,
                });
            }
        }
        let ni = r.elements(packed)?;
        let indices = if r.array::<1>()?[0] != 0 {
            let len = r.count()?;
            meshopt::decode_index_buffer::<u32>(r.take(len)?, ni).map_err(|_| damaged())?
        } else {
            (0..ni).map(|_| r.u32()).collect::<Result<_, _>>()?
        };
        if indices.iter().any(|&i| i as usize >= n) {
            return Err(damaged());
        }
        let mut meshlets = Vec::new();
        for _ in 0..r.count()? {
            let (first, count) = (r.u32()?, r.u32()?);
            let mut f = [0.0f32; 8];
            for v in &mut f {
                *v = r.f32()?;
            }
            meshlets.push(crate::mesh::Meshlet {
                first,
                count,
                center: [f[0], f[1], f[2]],
                radius: f[3],
                axis: [f[4], f[5], f[6]],
                cutoff: f[7],
            });
        }
        model.meshes.push(ModelMesh {
            name,
            data: Arc::new(
                MeshData::with_tangents(positions, Some(normals), Some(uvs), tangents, indices)
                    .with_colors(colors)
                    .with_uv1(uvs1)
                    .with_skin(joints, weights)
                    .with_morphs(morphs, morph_weights)
                    .with_meshlets(meshlets),
            ),
            color,
            texture: (texture != u32::MAX).then_some(texture as usize),
            material,
        });
    }
    for _ in 0..r.count()? {
        let img = match r.array::<1>()?[0] {
            1 => {
                let (width, height) = (r.u32()?, r.u32()?);
                let len = r.count()?;
                let rgba = r.take(len)?.to_vec();
                if rgba.len() as u64 != u64::from(width) * u64::from(height) * 4 {
                    return Err(damaged());
                }
                ImageData {
                    width,
                    height,
                    rgba,
                    bc: None,
                    hdr: Vec::new(),
                }
            }
            2 => {
                let len = r.count()?;
                decode_bc(r.take(len)?)?
            }
            _ => {
                let len = r.count()?;
                decode_image(r.take(len)?)?
            }
        };
        model.images.push(Arc::new(img));
        model.image_kinds.push(match r.array::<1>()?[0] {
            1 => TextureKind::NormalMap,
            2 => TextureKind::Data,
            3 => TextureKind::Lookup,
            _ => TextureKind::Color,
        });
        let [f, w] = r.array::<2>()?;
        model.image_samplers.push((
            match f {
                0 => TextureFilter::Point,
                1 => TextureFilter::Bilinear,
                _ => TextureFilter::Trilinear,
            },
            match w {
                1 => TextureWrap::Clamp,
                2 => TextureWrap::Mirror,
                _ => TextureWrap::Repeat,
            },
        ));
    }
    for _ in 0..r.count()? {
        let name = r.string()?;
        let position = Vec3::new(r.f32()?, r.f32()?, r.f32()?);
        let rotation = Quat::from_array([r.f32()?, r.f32()?, r.f32()?, r.f32()?]);
        let scale = Vec3::new(r.f32()?, r.f32()?, r.f32()?);
        let meshes = r.indices()?;
        let children = r.indices()?;
        let (light, camera, skin, hidden, collider) =
            ron::from_str(&r.string()?).map_err(|_| damaged())?;
        model.nodes.push(ModelNode {
            name,
            position,
            rotation,
            scale,
            meshes,
            children,
            light,
            camera,
            skin,
            hidden,
            collider,
        });
    }
    model.roots = r.indices()?;
    for _ in 0..r.count()? {
        let name = r.string()?;
        let joints = r.indices()?;
        let mut inverse_bind = Vec::with_capacity(joints.len());
        for _ in 0..joints.len() {
            let mut m = [0.0f32; 16];
            for x in &mut m {
                *x = r.f32()?;
            }
            inverse_bind.push(glam::Mat4::from_cols_array(&m));
        }
        model.skins.push(crate::import::ModelSkin {
            name,
            joints,
            inverse_bind,
        });
    }
    for _ in 0..r.count()? {
        let name = r.string()?;
        let mut channels = Vec::new();
        for _ in 0..r.count()? {
            let node = r.u32()? as usize;
            let p = r.u32()?;
            let step = r.array::<1>()?[0];
            let property = match p {
                0 => crate::import::ChannelProperty::Translation,
                1 => crate::import::ChannelProperty::Rotation,
                2 => crate::import::ChannelProperty::Scale,
                w => {
                    crate::import::ChannelProperty::Weight((w - 3).min(u32::from(u16::MAX)) as u16)
                }
            };
            let n = r.count()?;
            let mut times = Vec::with_capacity(n.min(1 << 20));
            for _ in 0..n {
                times.push(r.f32()?);
            }
            let mut values = Vec::with_capacity(n.min(1 << 20));
            for _ in 0..n {
                values.push([r.f32()?, r.f32()?, r.f32()?, r.f32()?]);
            }
            channels.push(crate::import::ModelChannel {
                node,
                property,
                times,
                values,
                step: step != 0,
            });
        }
        model
            .animations
            .push(crate::import::ModelAnimation { name, channels });
    }
    Ok(model)
}

fn damaged() -> String {
    "the pak is damaged".to_owned()
}

/// A pak's first bytes: its magic and a version this player reads.
fn check_header(head: &[u8]) -> Result<(), String> {
    if head.get(..4) != Some(&MAGIC[..]) {
        return Err("not an Umbara pak".to_owned());
    }
    let version = u32::from_le_bytes(
        head.get(4..8)
            .and_then(|v| v.try_into().ok())
            .ok_or_else(damaged)?,
    );
    if version != VERSION {
        return Err(format!(
            "pak version {version}, this player reads version {VERSION}"
        ));
    }
    Ok(())
}

/// What follows a pak's index (`tail`, its last [`TRAILER`] bytes, of a pak `len` long): the
/// index's CRC-32 and where it starts.
fn read_trailer(tail: &[u8], len: u64) -> Result<(u32, u64), String> {
    let mut r = Reader::new(tail);
    let crc = r.u32()?;
    let start = r.u64()?;
    if start < 8 || start > len - TRAILER {
        return Err(damaged());
    }
    Ok((crc, start))
}

/// A pak's index (which starts at byte `start` of the pak: its blobs end there), checked
/// against its CRC-32.
fn read_index(bytes: &[u8], crc: u32, start: u64) -> Result<HashMap<String, Entry>, String> {
    if crc32fast::hash(bytes) != crc {
        return Err(damaged());
    }
    let mut r = Reader::new(bytes);
    let count = r.u32()? as usize;
    let mut entries = HashMap::with_capacity(count.min(1 << 16));
    for _ in 0..count {
        let name = r.string()?;
        let e = Entry {
            offset: r.u64()?,
            stored: r.u64()?,
            size: r.u64()?,
            codec: r.array::<1>()?[0],
            crc: r.u32()?,
        };
        let end = e.offset.checked_add(e.stored).ok_or_else(damaged)?;
        if e.offset < 8 || end > start || !matches!(e.codec, CODEC_NONE | CODEC_ZSTD) {
            return Err(damaged());
        }
        entries.insert(name, e);
    }
    if r.pos != bytes.len() {
        return Err(damaged());
    }
    Ok(entries)
}

fn put_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_u64(out: &mut Vec<u8>, v: u64) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_f32(out: &mut Vec<u8>, v: f32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_bytes(out: &mut Vec<u8>, b: &[u8]) {
    put_u32(out, b.len() as u32);
    out.extend_from_slice(b);
}

/// A vertex stream: packed by meshoptimizer's vertex codec (its bytes, as the machine has them:
/// little-endian everywhere the engine runs), or each vertex as `raw` writes it.
fn put_stream<T: Copy>(
    out: &mut Vec<u8>,
    packed: bool,
    v: &[T],
    raw: impl Fn(&mut Vec<u8>, &T),
) -> Result<(), String> {
    if packed && !v.is_empty() {
        let bytes = meshopt::encode_vertex_buffer(v).map_err(|e| e.to_string())?;
        put_bytes(out, &bytes);
    } else {
        v.iter().for_each(|x| raw(out, x));
    }
    Ok(())
}

/// [`put_stream`] of floats (positions, normals, UVs…).
fn put_floats<const N: usize>(
    out: &mut Vec<u8>,
    packed: bool,
    v: &[[f32; N]],
) -> Result<(), String> {
    put_stream(out, packed, v, |out, x| {
        x.iter().for_each(|&f| put_f32(out, f));
    })
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    put_bytes(out, s.as_bytes());
}

fn put_u32s(out: &mut Vec<u8>, values: impl ExactSizeIterator<Item = u32>) {
    put_u32(out, values.len() as u32);
    values.for_each(|v| put_u32(out, v));
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Reader { bytes, pos: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.pos.checked_add(n).ok_or_else(damaged)?;
        let s = self.bytes.get(self.pos..end).ok_or_else(damaged)?;
        self.pos = end;
        Ok(s)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], String> {
        self.take(N)?.try_into().map_err(|_| damaged())
    }

    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    fn u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_le_bytes(self.array()?))
    }

    fn f32(&mut self) -> Result<f32, String> {
        Ok(f32::from_le_bytes(self.array()?))
    }

    /// A count, checked against what's left so a damaged file can't ask for a huge allocation.
    fn count(&mut self) -> Result<usize, String> {
        let n = self.u32()? as usize;
        if n > self.bytes.len() - self.pos {
            return Err(damaged());
        }
        Ok(n)
    }

    /// How many vertices or indices follow: plain, no more than the bytes left ([`count`]);
    /// packed by meshoptimizer they take less than a byte each, so only kept sane.
    ///
    /// [`count`]: Reader::count
    fn elements(&mut self, packed: bool) -> Result<usize, String> {
        if !packed {
            return self.count();
        }
        let n = self.u32()? as usize;
        if n > MAX_PACKED_ELEMENTS {
            return Err(damaged());
        }
        Ok(n)
    }

    fn string(&mut self) -> Result<String, String> {
        let n = self.count()?;
        String::from_utf8(self.take(n)?.to_vec()).map_err(|_| damaged())
    }

    /// `n` vertices of a stream [`put_stream`] wrote.
    fn stream<T: Clone + Default>(
        &mut self,
        packed: bool,
        n: usize,
        mut raw: impl FnMut(&mut Self) -> Result<T, String>,
    ) -> Result<Vec<T>, String> {
        if packed && n > 0 {
            let len = self.count()?;
            meshopt::decode_vertex_buffer::<T>(self.take(len)?, n).map_err(|_| damaged())
        } else {
            (0..n).map(|_| raw(self)).collect()
        }
    }

    /// `n` vertices of floats, as [`put_floats`] wrote them.
    fn floats<const N: usize>(&mut self, packed: bool, n: usize) -> Result<Vec<[f32; N]>, String>
    where
        [f32; N]: Default,
    {
        self.stream(packed, n, |r| {
            let mut v = [0.0; N];
            for x in &mut v {
                *x = r.f32()?;
            }
            Ok(v)
        })
    }

    fn indices(&mut self) -> Result<Vec<usize>, String> {
        let n = self.count()?;
        let mut v = Vec::with_capacity(n);
        for _ in 0..n {
            v.push(self.u32()? as usize);
        }
        Ok(v)
    }
}

#[cfg(test)]
mod hdr_tests {
    use super::*;

    #[test]
    fn hdr_images_travel_as_half_floats() {
        let px: Vec<f32> = (0..16).map(|i| i as f32 * 2.5).collect();
        let img = ImageData::from_hdr(2, 2, &px);
        let bytes = encode_hdr(&img);
        let Ok(back) = decode_hdr(&bytes) else {
            unreachable!()
        };
        assert_eq!(back, img);
        assert!((back.hdr_f32()[15] - 37.5).abs() < 0.05);
        assert!(decode_hdr(&bytes[..bytes.len() - 2]).is_err(), "cut short");
        // A pak finds it under texture/.
        let mut w = PakWriter::default();
        w.add("manifest", b"name = 'x'".to_vec());
        w.add("texture/sky", bytes);
        let Ok(pak) = Pak::from_bytes(w.to_bytes()) else {
            unreachable!()
        };
        let Ok(loaded) = pak.load_image("sky") else {
            unreachable!()
        };
        assert!(loaded.is_hdr());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::TRIANGLE_GLTF;

    #[test]
    fn a_pak_reads_back_what_was_written() {
        let manifest = GameManifest {
            name: "Game".to_owned(),
            main_scene: "abc".to_owned(),
            ..Default::default()
        };
        let mut w = PakWriter::default();
        w.add(
            "manifest",
            toml::to_string(&manifest).unwrap_or_default().into_bytes(),
        );
        w.add("scene/abc", b"(entities: [])".to_vec());
        let pak = Pak::from_bytes(w.to_bytes());
        let Ok(pak) = pak else {
            unreachable!("{:?}", pak.err());
        };
        assert_eq!(pak.manifest(), &manifest);
        assert_eq!(
            pak.get("scene/abc").as_deref(),
            Some(&b"(entities: [])"[..])
        );
        assert_eq!(pak.get("scene/nope"), None);
    }

    #[test]
    fn big_blobs_are_compressed_and_textures_keep_their_mips() {
        let mut w = PakWriter::default();
        w.add("manifest", b"name = 'x'".to_vec());
        // Something that compresses well, and something that doesn't (noise).
        let text = "entity ".repeat(10_000).into_bytes();
        let mut seed = 7u32;
        let noise: Vec<u8> = (0..20_000)
            .map(|_| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                (seed >> 16) as u8
            })
            .collect();
        w.add("scene/a", text.clone());
        w.add("image/b", noise.clone());
        let img = ImageData {
            width: 8,
            height: 8,
            rgba: [200u8, 100, 50, 255].repeat(64),
            bc: None,
            hdr: Vec::new(),
        };
        let Some(bc) = img.to_bc() else {
            unreachable!()
        };
        w.add("texture/c", encode_bc(8, 8, &bc));
        let bytes = w.to_bytes();
        assert!(
            bytes.len() < text.len() / 10 + noise.len() + 1_000,
            "{}",
            bytes.len()
        );
        let pak = Pak::from_bytes(bytes);
        let Ok(pak) = pak else {
            unreachable!("{:?}", pak.err());
        };
        assert_eq!(pak.get("scene/a").as_deref(), Some(text.as_slice()));
        assert_eq!(pak.get("image/b").as_deref(), Some(noise.as_slice()));
        let tex = pak.load_image("c");
        let Ok(tex) = tex else {
            unreachable!("{:?}", tex.err());
        };
        assert_eq!((tex.width, tex.height), (8, 8));
        assert!(
            tex.bc
                .as_ref()
                .is_some_and(|b| b.levels.len() == 4 && b.format == BcFormat::Bc1)
        );
        let px = tex.decoded();
        assert!(
            px.rgba
                .chunks(4)
                .all(|p| p[0].abs_diff(200) < 8 && p[3] == 255)
        );
    }

    /// A pak on disk is opened by its index alone; each blob is read (and uncompressed)
    /// when asked for. Written as its blobs are compressed, it's the same as in memory.
    #[test]
    fn paks_on_disk_read_blobs_when_asked() {
        let mut w = PakWriter::default();
        w.add("manifest", b"name = 'disk'".to_vec());
        let text = b"abc".repeat(5000);
        w.add("scene/a", text.clone());
        let small: Vec<Vec<u8>> = (0..40u8).map(|i| vec![i; usize::from(i) * 7]).collect();
        for (i, b) in small.iter().enumerate() {
            w.add(format!("data/{i}"), b.clone());
        }
        let dir = std::env::temp_dir().join(format!("umbara-pak-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("game.pak");
        let sizes = w.write(&path);
        let on_disk = std::fs::read(&path).unwrap_or_default();
        let pak = Pak::open(&path);
        let _ = std::fs::remove_dir_all(&dir);
        let (Ok(sizes), Ok(pak)) = (sizes, pak) else {
            unreachable!("written and opened");
        };
        assert_eq!(on_disk, w.to_bytes(), "streamed as packed in memory");
        assert_eq!(pak.manifest().name, "disk");
        assert_eq!(pak.get("scene/a"), Some(text));
        for (i, b) in small.iter().enumerate() {
            assert_eq!(pak.get(&format!("data/{i}")).as_ref(), Some(b));
        }
        assert!(pak.get("nothing").is_none());
        let scene = sizes.iter().find(|s| s.name == "scene/a");
        assert!(scene.is_some_and(|s| s.stored < s.raw / 10), "compressed");
    }

    #[test]
    fn damaged_paks_are_refused() {
        assert!(Pak::from_bytes(b"nope".to_vec()).is_err());
        let mut w = PakWriter::default();
        w.add("manifest", b"name = 'x'".to_vec());
        let mut bytes = w.to_bytes();
        bytes.truncate(bytes.len() - 3);
        assert!(Pak::from_bytes(bytes).is_err());
        // Without a manifest.
        assert!(Pak::from_bytes(PakWriter::default().to_bytes()).is_err());
    }

    /// A compressed blob whose index gives an absurd size is refused, not made room for: even
    /// in an index whose CRC was worked out again to match it.
    #[test]
    fn damaged_sizes_ask_for_no_room() {
        let mut w = PakWriter::default();
        w.add("manifest", b"name = 'x'".to_vec());
        let text = "entity ".repeat(10_000).into_bytes();
        w.add("scene/a", text.clone());
        let mut bytes = w.to_bytes();
        let Ok(pak) = Pak::from_bytes(bytes.clone()) else {
            unreachable!()
        };
        assert_eq!(pak.get("scene/a"), Some(text.clone()));
        // The index: after the name, its offset, its stored size, then its size.
        let tail: [u8; 8] = bytes[bytes.len() - 8..].try_into().unwrap_or_default();
        let start = u64::from_le_bytes(tail) as usize;
        let name = bytes[start..]
            .windows(7)
            .position(|w| w == b"scene/a")
            .map(|i| start + i + 7);
        let Some(at) = name else {
            unreachable!("the index names it")
        };
        let size = u64::from_le_bytes(bytes[at + 16..at + 24].try_into().unwrap_or_default());
        assert_eq!(size, text.len() as u64);
        bytes[at + 16..at + 24].copy_from_slice(&(1u64 << 44).to_le_bytes());
        // As it is, the index's CRC refuses the pak.
        assert!(Pak::from_bytes(bytes.clone()).is_err());
        let end = bytes.len() - TRAILER as usize;
        let crc = crc32fast::hash(&bytes[start..end]);
        bytes[end..end + 4].copy_from_slice(&crc.to_le_bytes());
        let Ok(pak) = Pak::from_bytes(bytes) else {
            unreachable!()
        };
        assert_eq!(pak.get("scene/a"), None);
    }

    /// A pak's index, as its reader sees it.
    fn entries_of(bytes: &[u8]) -> HashMap<String, Entry> {
        let end = bytes.len() - TRAILER as usize;
        let Ok((crc, start)) = read_trailer(&bytes[end..], bytes.len() as u64) else {
            unreachable!("a whole pak")
        };
        read_index(&bytes[start as usize..end], crc, start).unwrap_or_default()
    }

    /// A byte changed in a blob, compressed or not, makes that blob unreadable with an error
    /// that says it's damaged (never handed on: a script's bytecode isn't checked by the VM),
    /// and the rest of the pak still reads; from a file as from memory.
    #[test]
    fn damaged_blobs_are_refused_by_their_crc() {
        let mut w = PakWriter::default();
        w.add("manifest", b"name = 'x'".to_vec());
        let text = "entity ".repeat(10_000).into_bytes();
        let mut seed = 7u32;
        let noise: Vec<u8> = (0..20_000)
            .map(|_| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                (seed >> 16) as u8
            })
            .collect();
        w.add("scene/a", text);
        w.add("script/b", noise);
        w.add("scene/c", b"(entities: [])".to_vec());
        let bytes = w.to_bytes();
        let entries = entries_of(&bytes);
        let dir = std::env::temp_dir().join(format!("umbara-pak-crc-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        for (name, codec) in [("scene/a", CODEC_ZSTD), ("script/b", CODEC_NONE)] {
            let Some(e) = entries.get(name) else {
                unreachable!("{name} is in the index")
            };
            assert_eq!(e.codec, codec, "{name}");
            let mut damaged = bytes.clone();
            damaged[(e.offset + e.stored / 2) as usize] ^= 0x10;
            let path = dir.join("game.upak");
            let _ = std::fs::write(&path, &damaged);
            for pak in [Pak::from_bytes(damaged), Pak::open(&path)] {
                let Ok(pak) = pak else {
                    unreachable!("its index is whole")
                };
                assert!(pak.get(name).is_none(), "{name}");
                let read = pak.read(name);
                assert!(read.is_err_and(|m| m.contains("damaged")), "{name}");
                assert_eq!(pak.get("scene/c").as_deref(), Some(&b"(entities: [])"[..]));
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
        let Ok(pak) = Pak::from_bytes(bytes) else {
            unreachable!()
        };
        assert!(pak.read("script/b").is_ok());
        assert!(pak.read("scene/z").is_err_and(|m| m.contains("has no")));
    }

    /// A byte changed in the index, its CRC or where it says the index starts refuses the
    /// whole pak.
    #[test]
    fn a_damaged_index_refuses_the_pak() {
        let mut w = PakWriter::default();
        w.add("manifest", b"name = 'x'".to_vec());
        w.add("scene/a", b"(entities: [])".to_vec());
        let bytes = w.to_bytes();
        assert!(Pak::from_bytes(bytes.clone()).is_ok());
        let len = bytes.len();
        let tail: [u8; 8] = bytes[len - 8..].try_into().unwrap_or_default();
        let start = u64::from_le_bytes(tail) as usize;
        // In its count, in a name, in an entry's CRC, in its own CRC, in where it starts.
        for at in [
            start,
            start + 6,
            len - TRAILER as usize - 2,
            len - 11,
            len - 8,
        ] {
            let mut damaged = bytes.clone();
            damaged[at] ^= 0x01;
            assert!(Pak::from_bytes(damaged).is_err(), "byte {at} of {len}");
        }
    }

    #[test]
    fn a_cooked_model_is_the_model() {
        let dir = std::env::temp_dir().join(format!("umbara-cook-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("tri.gltf");
        let _ = std::fs::write(&path, TRIANGLE_GLTF);
        let model = crate::import::load_model(&path);
        let Ok(mut model) = model else {
            unreachable!("{:?}", model.err());
        };
        model.images.push(Arc::new(ImageData {
            width: 2,
            height: 1,
            rgba: vec![255, 0, 0, 255, 0, 0, 255, 128],
            bc: None,
            hdr: Vec::new(),
        }));
        let cooked = encode_model(&model).and_then(|b| decode_model(&b));
        let Ok(cooked) = cooked else {
            unreachable!("{:?}", cooked.err());
        };
        assert_eq!(cooked.meshes.len(), 1);
        assert_eq!(cooked.meshes[0].data, model.meshes[0].data);
        assert_eq!(cooked.meshes[0].color, model.meshes[0].color);
        assert_eq!(cooked.images[0], model.images[0]);
        assert_eq!(cooked.nodes[0].position, model.nodes[0].position);
        assert_eq!(cooked.roots, model.roots);
        // Colours, the second UV set, lights and cameras too.
        let path = dir.join("rich.gltf");
        let _ = std::fs::write(&path, crate::testing::rich_gltf());
        let rich = crate::import::load_model(&path);
        let _ = std::fs::remove_dir_all(&dir);
        let Ok(rich) = rich else {
            unreachable!("{:?}", rich.err());
        };
        let cooked = encode_model(&rich).and_then(|b| decode_model(&b));
        let Ok(cooked) = cooked else {
            unreachable!("{:?}", cooked.err());
        };
        assert_eq!(cooked.meshes[0].data, rich.meshes[0].data);
        assert_eq!(cooked.meshes[0].material, rich.meshes[0].material);
        assert_eq!(cooked.nodes[1].light, rich.nodes[1].light);
        assert_eq!(cooked.nodes[2].camera, rich.nodes[2].camera);
    }

    /// A built model's meshes are packed by meshoptimizer: every stream (skin, morphs,
    /// colours, second UVs, tangents) and the triangles read back exactly, and the pak keeps
    /// it smaller than the plain arrays.
    #[test]
    fn built_meshes_are_packed_losslessly() {
        // A wavy 64 x 64 grid: what a terrain or a track's surface is like.
        let side = 64u32;
        let mut positions = Vec::new();
        let mut uvs = Vec::new();
        for z in 0..side {
            for x in 0..side {
                let (fx, fz) = (x as f32 * 0.37, z as f32 * 0.37);
                positions.push([fx, (fx * 0.7).sin() * (fz * 0.4).cos(), fz]);
                uvs.push([x as f32 / 63.0, z as f32 / 63.0]);
            }
        }
        let mut indices = Vec::new();
        for z in 0..side - 1 {
            for x in 0..side - 1 {
                let i = z * side + x;
                indices.extend([i, i + side, i + 1, i + 1, i + side, i + side + 1]);
            }
        }
        let n = positions.len();
        let colors = (0..n)
            .map(|i| [i as f32 / n as f32, 0.5, 0.25, 1.0])
            .collect();
        let uv1 = uvs.iter().map(|[u, v]| [u * 0.5, v * 0.5]).collect();
        let joints = (0..n).map(|i| [(i % 3) as u16, 3, 0, 0]).collect();
        let weights = (0..n).map(|i| [0.75, 0.25 - (i % 2) as f32 * 0.25, 0.0, 0.0]);
        let smile = crate::mesh::MorphTarget {
            name: "Smile".into(),
            positions: (0..n).map(|i| [0.0, (i % 5) as f32 * 0.01, 0.0]).collect(),
            normals: Vec::new(),
        };
        let mesh = crate::mesh::MeshData::new(positions, None, Some(uvs), indices)
            .with_colors(Some(colors))
            .with_uv1(Some(uv1))
            .with_skin(Some(joints), Some(weights.collect()))
            .with_morphs(vec![smile], vec![0.5]);
        assert!(mesh.is_skinned() && mesh.has_morphs() && !mesh.tangents.is_empty());
        let model = ModelData {
            meshes: vec![ModelMesh {
                name: "Grid".into(),
                data: Arc::new(mesh),
                color: [1.0; 4],
                texture: None,
                material: ModelMaterial::default(),
            }],
            ..Default::default()
        };
        let (Ok(plain), Ok(built)) = (encode_model(&model), encode_model_for_build(&model)) else {
            unreachable!("encodes");
        };
        let back = decode_model(&built);
        let Ok(back) = back else {
            unreachable!("{:?}", back.err());
        };
        assert_eq!(
            back.meshes[0].data, model.meshes[0].data,
            "exactly as it was"
        );
        let zipped = |b: &[u8]| zstd::bulk::compress(b, ZSTD_LEVEL).map_or(0, |z| z.len());
        assert!(
            zipped(&built) * 10 < zipped(&plain) * 9,
            "packed {} vs plain {}",
            zipped(&built),
            zipped(&plain)
        );
        // A damaged one is refused, not read as something else.
        let mut bad = built.clone();
        let at = bad.len() / 2;
        bad.truncate(at);
        assert!(decode_model(&bad).is_err());
    }

    /// A model's meshlets come back as they went in, from the import cache and from a build.
    #[test]
    fn cooked_models_keep_their_meshlets() {
        let n = 40u32;
        let positions: Vec<[f32; 3]> = (0..n * n)
            .map(|i| [(i % n) as f32, ((i % n) as f32 * 0.3).sin(), (i / n) as f32])
            .collect();
        let mut indices = Vec::new();
        for y in 0..n - 1 {
            for x in 0..n - 1 {
                let i = y * n + x;
                indices.extend([i, i + n + 1, i + 1, i, i + n, i + n + 1]);
            }
        }
        let mut mesh = MeshData::new(positions, None, None, indices);
        mesh.optimize_triangles();
        assert!(!mesh.meshlets.is_empty());
        let model = ModelData {
            meshes: vec![ModelMesh {
                name: "Ground".into(),
                data: Arc::new(mesh.clone()),
                color: [1.0; 4],
                texture: None,
                material: ModelMaterial::default(),
            }],
            ..Default::default()
        };
        for bytes in [encode_model(&model), encode_model_for_build(&model)] {
            let Ok(back) = bytes.and_then(|b| decode_model(&b)) else {
                unreachable!("encodes and decodes");
            };
            // The same triangles in the same places (the packing may start one at another
            // corner, turned the same way).
            let turned = |i: &[u32]| -> Vec<[u32; 3]> {
                i.chunks(3)
                    .map(|c| {
                        let k = (0..3).min_by_key(|&k| c[k]).unwrap_or(0);
                        [c[k], c[(k + 1) % 3], c[(k + 2) % 3]]
                    })
                    .collect()
            };
            assert_eq!(turned(&back.meshes[0].data.indices), turned(&mesh.indices));
            assert_eq!(back.meshes[0].data.meshlets, mesh.meshlets);
        }
    }

    /// A model's tangents are kept as they were worked out (reading it doesn't work them out
    /// again: that was most of reading a big model).
    #[test]
    fn cooked_models_keep_their_tangents() {
        let mesh = crate::mesh::MeshData::new(
            vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            None,
            Some(vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]),
            vec![0, 1, 2],
        );
        // Tangents no working out would give: if they come back, they were kept.
        let mut odd = mesh.clone();
        odd.tangents = vec![[0.25, 0.5, 0.75, -1.0]; 3];
        assert_ne!(odd.tangents, mesh.tangents);
        let model = ModelData {
            meshes: vec![ModelMesh {
                name: "tri".into(),
                data: Arc::new(odd.clone()),
                color: [1.0; 4],
                texture: None,
                material: Default::default(),
            }],
            ..Default::default()
        };
        let cooked = encode_model(&model).and_then(|b| decode_model(&b));
        let Ok(cooked) = cooked else {
            unreachable!("{:?}", cooked.err());
        };
        assert_eq!(cooked.meshes[0].data.tangents, odd.tangents);
        assert_eq!(*cooked.meshes[0].data, odd);
        // Tangents that don't fit its vertices: worked out.
        let made = crate::mesh::MeshData::with_tangents(
            mesh.positions.clone(),
            Some(mesh.normals.clone()),
            Some(mesh.uvs.clone()),
            Some(vec![[0.0; 4]; 2]),
            mesh.indices.clone(),
        );
        assert_eq!(made.tangents, mesh.tangents);
    }

    /// In a build, a model's images are block-compressed for what they hold (with mips);
    /// one whose size doesn't allow it stays a PNG. The import cache keeps the pixels.
    #[test]
    fn model_images_are_compressed_for_builds() {
        let img = |w: u32, h: u32| {
            Arc::new(ImageData {
                width: w,
                height: h,
                rgba: (0..w * h * 4)
                    .map(|i| (i % 251) as u8 | 1)
                    .map(|v| v.max(1))
                    .collect::<Vec<u8>>()
                    .chunks(4)
                    .flat_map(|p| [p[0], p[1], p[2], 255])
                    .collect(),
                bc: None,
                hdr: Vec::new(),
            })
        };
        let model = ModelData {
            images: vec![img(64, 64), img(32, 32), img(6, 6)],
            image_kinds: vec![
                TextureKind::Color,
                TextureKind::NormalMap,
                TextureKind::Color,
            ],
            ..Default::default()
        };
        let built = encode_model_for_build(&model).and_then(|b| decode_model(&b));
        let Ok(built) = built else {
            unreachable!("{:?}", built.err())
        };
        let format = |i: usize| {
            built.images[i]
                .bc
                .as_ref()
                .map(|b| (b.format, b.levels.len()))
        };
        assert_eq!(format(0), Some((crate::mesh::BcFormat::Bc1, 7)));
        assert_eq!(format(1), Some((crate::mesh::BcFormat::Bc5, 6)));
        assert_eq!(format(2), None, "6×6: a PNG");
        assert_eq!(built.images[2].rgba, model.images[2].rgba);
        // The cache's form keeps the pixels exactly.
        let cached = encode_model(&model).and_then(|b| decode_model(&b));
        assert!(cached.is_ok_and(|c| c.images[0].rgba == model.images[0].rgba));
    }
}
