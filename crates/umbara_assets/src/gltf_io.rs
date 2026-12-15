//! Reading a glTF file beyond what the `gltf` crate's import does: a file that needs
//! `KHR_mesh_quantization` or `EXT_meshopt_compression` opens (quantized attributes are read
//! as floats, meshopt buffers decoded), an image that can't be read leaves a placeholder and a
//! warning instead of failing the whole model, and its textures' samplers are kept.

use std::path::Path;

use gltf::buffer::Data;

use crate::material::{TextureFilter, TextureWrap};

/// Extensions a file may require that this reader handles.
const HANDLED: [&str; 9] = [
    "KHR_mesh_quantization",
    "EXT_meshopt_compression",
    "KHR_materials_clearcoat",
    "KHR_materials_sheen",
    "KHR_materials_anisotropy",
    "KHR_materials_transmission",
    "KHR_materials_volume",
    "KHR_materials_ior",
    "KHR_materials_specular",
];

/// The file's document and its binary chunk (a .glb's), checked as the `gltf` crate checks
/// them but for the extensions this reader handles.
pub(crate) fn open(bytes: &[u8]) -> Result<(gltf::Document, Option<Vec<u8>>), String> {
    use gltf::json::validation::{Error, Validate};
    let g = gltf::Gltf::from_slice_without_validation(bytes).map_err(|e| e.to_string())?;
    let root = g.document.as_json();
    let mut errors: Vec<(String, Error)> = Vec::new();
    root.validate(root, gltf::json::Path::new, &mut |path, err| {
        errors.push((path().to_string(), err));
    });
    // A required extension's path names it: `extensionsRequired[0] = "EXT_…"`.
    errors.retain(|(path, err)| {
        let handled = path.starts_with("extensionsRequired")
            && HANDLED.iter().any(|h| path.contains(&format!("\"{h}\"")));
        !(handled && *err == Error::Unsupported)
    });
    if let Some((path, err)) = errors.first() {
        return Err(format!("{path}: {err}"));
    }
    Ok((g.document, g.blob))
}

/// The file's buffers: its binary chunk, data URIs, the files they name (beside it). A
/// meshopt fallback buffer (no data of its own) starts as zeros, its views decoded into it.
pub(crate) fn buffers(
    doc: &gltf::Document,
    dir: &Path,
    mut blob: Option<Vec<u8>>,
) -> Result<Vec<Data>, String> {
    let mut out = Vec::new();
    for b in doc.buffers() {
        let fallback = b
            .extension_value("EXT_meshopt_compression")
            .and_then(|v| v.get("fallback"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let mut data = match b.source() {
            gltf::buffer::Source::Bin if !fallback => blob
                .take()
                .ok_or_else(|| format!("buffer {} has no data", b.index()))?,
            gltf::buffer::Source::Bin => Vec::new(),
            source => match Data::from_source(source, Some(dir)) {
                Ok(d) => d.0,
                Err(_) if fallback => Vec::new(),
                Err(e) => return Err(format!("buffer {}: {e}", b.index())),
            },
        };
        if data.len() < b.length() {
            data.resize(b.length(), 0);
        }
        out.push(Data(data));
    }
    Ok(out)
}

/// Decodes the views `EXT_meshopt_compression` compressed, into the buffers they view.
pub(crate) fn decode_meshopt(doc: &gltf::Document, buffers: &mut [Data]) -> Result<(), String> {
    for view in doc.views() {
        let Some(ext) = view.extension_value("EXT_meshopt_compression") else {
            continue;
        };
        let num = |k: &str| ext.get(k).and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let text = |k: &str| ext.get(k).and_then(|v| v.as_str()).unwrap_or("").to_owned();
        let (src_buf, offset, length) = (num("buffer"), num("byteOffset"), num("byteLength"));
        let (stride, count) = (num("byteStride"), num("count"));
        let (mode, filter) = (text("mode"), text("filter"));
        let fail = |what: &str| format!("buffer view {}: {what}", view.index());
        let src = buffers
            .get(src_buf)
            .and_then(|b| b.0.get(offset..offset + length))
            .ok_or_else(|| fail("its compressed data is out of range"))?
            .to_vec();
        let mut decoded = match mode.as_str() {
            "ATTRIBUTES" => vertex_buffer(&src, count, stride)
                .ok_or_else(|| fail("its vertices can't be decoded"))?,
            "TRIANGLES" | "INDICES" => indices(&src, count, stride, mode == "TRIANGLES")
                .ok_or_else(|| fail("its indices can't be decoded"))?,
            other => return Err(fail(&format!("unknown meshopt mode {other}"))),
        };
        if mode == "ATTRIBUTES" {
            unfilter(&mut decoded, stride, &filter).map_err(|e| fail(&e))?;
        }
        let target = &mut buffers
            .get_mut(view.buffer().index())
            .ok_or_else(|| fail("its buffer is missing"))?
            .0;
        let at = view.offset();
        if target.len() < at + decoded.len() {
            target.resize(at + decoded.len(), 0);
        }
        target[at..at + decoded.len()].copy_from_slice(&decoded);
    }
    Ok(())
}

/// `count` indices of `size` bytes each: a triangle list's or a plain sequence.
fn indices(src: &[u8], count: usize, size: usize, triangles: bool) -> Option<Vec<u8>> {
    use meshopt::encoding::{decode_index_buffer, decode_index_sequence};
    match (size, triangles) {
        (2, true) => decode_index_buffer::<u16>(src, count)
            .ok()
            .map(|v| v.iter().flat_map(|i| i.to_le_bytes()).collect()),
        (4, true) => decode_index_buffer::<u32>(src, count)
            .ok()
            .map(|v| v.iter().flat_map(|i| i.to_le_bytes()).collect()),
        (2, false) => decode_index_sequence::<u16>(src, count)
            .ok()
            .map(|v| v.iter().flat_map(|i| i.to_le_bytes()).collect()),
        (4, false) => decode_index_sequence::<u32>(src, count)
            .ok()
            .map(|v| v.iter().flat_map(|i| i.to_le_bytes()).collect()),
        _ => None,
    }
}

/// `count` vertices of `stride` bytes (a multiple of 4, up to 256).
fn vertex_buffer(src: &[u8], count: usize, stride: usize) -> Option<Vec<u8>> {
    /// A vertex of N bytes (the decoder's element; arrays this long aren't `Default`).
    #[derive(Clone, Copy)]
    #[repr(transparent)]
    struct Vertex<const N: usize>([u8; N]);
    impl<const N: usize> Default for Vertex<N> {
        fn default() -> Self {
            Vertex([0; N])
        }
    }
    fn dec<const N: usize>(src: &[u8], count: usize) -> Option<Vec<u8>> {
        meshopt::encoding::decode_vertex_buffer::<Vertex<N>>(src, count)
            .ok()
            .map(|v| v.iter().flat_map(|x| x.0).collect())
    }
    match stride {
        4 => dec::<4>(src, count),
        8 => dec::<8>(src, count),
        12 => dec::<12>(src, count),
        16 => dec::<16>(src, count),
        20 => dec::<20>(src, count),
        24 => dec::<24>(src, count),
        28 => dec::<28>(src, count),
        32 => dec::<32>(src, count),
        36 => dec::<36>(src, count),
        40 => dec::<40>(src, count),
        44 => dec::<44>(src, count),
        48 => dec::<48>(src, count),
        52 => dec::<52>(src, count),
        56 => dec::<56>(src, count),
        60 => dec::<60>(src, count),
        64 => dec::<64>(src, count),
        68 => dec::<68>(src, count),
        72 => dec::<72>(src, count),
        76 => dec::<76>(src, count),
        80 => dec::<80>(src, count),
        84 => dec::<84>(src, count),
        88 => dec::<88>(src, count),
        92 => dec::<92>(src, count),
        96 => dec::<96>(src, count),
        100 => dec::<100>(src, count),
        104 => dec::<104>(src, count),
        108 => dec::<108>(src, count),
        112 => dec::<112>(src, count),
        116 => dec::<116>(src, count),
        120 => dec::<120>(src, count),
        124 => dec::<124>(src, count),
        128 => dec::<128>(src, count),
        132 => dec::<132>(src, count),
        136 => dec::<136>(src, count),
        140 => dec::<140>(src, count),
        144 => dec::<144>(src, count),
        148 => dec::<148>(src, count),
        152 => dec::<152>(src, count),
        156 => dec::<156>(src, count),
        160 => dec::<160>(src, count),
        164 => dec::<164>(src, count),
        168 => dec::<168>(src, count),
        172 => dec::<172>(src, count),
        176 => dec::<176>(src, count),
        180 => dec::<180>(src, count),
        184 => dec::<184>(src, count),
        188 => dec::<188>(src, count),
        192 => dec::<192>(src, count),
        196 => dec::<196>(src, count),
        200 => dec::<200>(src, count),
        204 => dec::<204>(src, count),
        208 => dec::<208>(src, count),
        212 => dec::<212>(src, count),
        216 => dec::<216>(src, count),
        220 => dec::<220>(src, count),
        224 => dec::<224>(src, count),
        228 => dec::<228>(src, count),
        232 => dec::<232>(src, count),
        236 => dec::<236>(src, count),
        240 => dec::<240>(src, count),
        244 => dec::<244>(src, count),
        248 => dec::<248>(src, count),
        252 => dec::<252>(src, count),
        256 => dec::<256>(src, count),
        _ => None,
    }
}

/// Undoes a meshopt filter on decoded vertices (normals packed octahedrally, quaternions,
/// floats sharing an exponent).
fn unfilter(data: &mut [u8], stride: usize, filter: &str) -> Result<(), String> {
    use meshopt::encoding::{decode_filter_exp, decode_filter_oct, decode_filter_quat};
    fn i16s(d: &[u8]) -> Vec<[i16; 4]> {
        d.as_chunks::<8>()
            .0
            .iter()
            .map(|c| {
                let v = |k: usize| i16::from_le_bytes([c[k], c[k + 1]]);
                [v(0), v(2), v(4), v(6)]
            })
            .collect()
    }
    fn put_i16s(d: &mut [u8], v: &[[i16; 4]]) {
        for (c, x) in d.as_chunks_mut::<8>().0.iter_mut().zip(v) {
            for (k, n) in x.iter().enumerate() {
                c[k * 2..k * 2 + 2].copy_from_slice(&n.to_le_bytes());
            }
        }
    }
    match (filter, stride) {
        ("" | "NONE", _) => {}
        ("OCTAHEDRAL", 4) => {
            let mut v: Vec<[i8; 4]> = data
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| [c[0] as i8, c[1] as i8, c[2] as i8, c[3] as i8])
                .collect();
            decode_filter_oct(&mut v);
            for (c, x) in data.as_chunks_mut::<4>().0.iter_mut().zip(&v) {
                for k in 0..4 {
                    c[k] = x[k] as u8;
                }
            }
        }
        ("OCTAHEDRAL", 8) => {
            let mut v = i16s(data);
            decode_filter_oct(&mut v);
            put_i16s(data, &v);
        }
        ("QUATERNION", 8) => {
            let mut v = i16s(data);
            decode_filter_quat(&mut v);
            put_i16s(data, &v);
        }
        ("EXPONENTIAL", s) if s % 4 == 0 => {
            let mut v: Vec<u32> = data
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect();
            match s / 4 {
                1 => decode_filter_exp(v.as_chunks_mut::<1>().0),
                2 => decode_filter_exp(v.as_chunks_mut::<2>().0),
                3 => decode_filter_exp(v.as_chunks_mut::<3>().0),
                4 => decode_filter_exp(v.as_chunks_mut::<4>().0),
                _ => return Err(format!("an exponential filter on {s}-byte vertices")),
            }
            for (c, x) in data.as_chunks_mut::<4>().0.iter_mut().zip(&v) {
                c.copy_from_slice(&x.to_le_bytes());
            }
        }
        (f, s) => return Err(format!("the meshopt filter {f} on {s}-byte vertices")),
    }
    Ok(())
}

/// An image's bytes as the file holds them: in a buffer, a data URI, or a file beside it.
pub(crate) fn image(
    img: &gltf::Image<'_>,
    dir: &Path,
    buffers: &[Data],
) -> Result<crate::ImageData, String> {
    match img.source() {
        gltf::image::Source::View { view, .. } => {
            let data = buffers
                .get(view.buffer().index())
                .and_then(|b| b.0.get(view.offset()..view.offset() + view.length()))
                .ok_or("its data is out of range")?;
            crate::pak::decode_image(data)
        }
        gltf::image::Source::Uri { uri, .. } if !uri.starts_with("data:") => {
            crate::import::load_image(&dir.join(crate::import::percent_decoded(uri)))
        }
        source => gltf::image::Data::from_source(source, Some(dir), buffers)
            .map(|d| crate::import::convert_image(&d))
            .map_err(|e| e.to_string()),
    }
}

/// An accessor's values as floats, whatever its components (quantized ones scaled back
/// when normalized); `None` for sparse accessors (left to the `gltf` crate's reader).
pub(crate) fn floats<const N: usize>(
    acc: &gltf::Accessor<'_>,
    buffers: &[Data],
) -> Option<Vec<[f32; N]>> {
    use gltf::accessor::DataType as D;
    if acc.sparse().is_some() {
        return None;
    }
    let view = acc.view()?;
    let data = &buffers.get(view.buffer().index())?.0;
    let size = acc.data_type().size();
    let stride = view.stride().unwrap_or(size * N);
    let start = view.offset() + acc.offset();
    let norm = acc.normalized();
    let read = |at: usize| -> Option<f32> {
        let b = data.get(at..at + size)?;
        Some(match acc.data_type() {
            D::F32 => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            D::I8 if norm => (f32::from(b[0] as i8) / 127.0).max(-1.0),
            D::I8 => f32::from(b[0] as i8),
            D::U8 if norm => f32::from(b[0]) / 255.0,
            D::U8 => f32::from(b[0]),
            D::I16 if norm => (f32::from(i16::from_le_bytes([b[0], b[1]])) / 32767.0).max(-1.0),
            D::I16 => f32::from(i16::from_le_bytes([b[0], b[1]])),
            D::U16 if norm => f32::from(u16::from_le_bytes([b[0], b[1]])) / 65535.0,
            D::U16 => f32::from(u16::from_le_bytes([b[0], b[1]])),
            D::U32 => u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32,
        })
    };
    (0..acc.count())
        .map(|i| {
            let mut out = [0.0; N];
            for (c, o) in out.iter_mut().enumerate() {
                *o = read(start + i * stride + c * size)?;
            }
            Some(out)
        })
        .collect()
}

/// A primitive's triangles from its indices (or its vertices in order): lists as they are,
/// strips and fans unrolled. `None` for points and lines.
pub(crate) fn triangles(mode: gltf::mesh::Mode, indices: Vec<u32>) -> Option<Vec<u32>> {
    use gltf::mesh::Mode as M;
    match mode {
        M::Triangles => Some(indices),
        M::TriangleStrip => Some(
            (0..indices.len().saturating_sub(2))
                .flat_map(|i| {
                    let (a, b, c) = (indices[i], indices[i + 1], indices[i + 2]);
                    if i % 2 == 0 { [a, b, c] } else { [b, a, c] }
                })
                .collect(),
        ),
        M::TriangleFan => Some(
            (1..indices.len().saturating_sub(1))
                .flat_map(|i| [indices[0], indices[i], indices[i + 1]])
                .collect(),
        ),
        _ => None,
    }
}

/// How a texture's sampler reads it.
pub(crate) fn sampler(s: &gltf::texture::Sampler<'_>) -> (TextureFilter, TextureWrap) {
    use gltf::texture::{MagFilter, MinFilter, WrappingMode};
    let filter = match (s.mag_filter(), s.min_filter()) {
        (Some(MagFilter::Nearest), _)
        | (_, Some(MinFilter::Nearest | MinFilter::NearestMipmapNearest)) => TextureFilter::Point,
        (_, Some(MinFilter::Linear | MinFilter::LinearMipmapNearest)) => TextureFilter::Bilinear,
        _ => TextureFilter::Trilinear,
    };
    let wrap = match s.wrap_s() {
        WrappingMode::ClampToEdge => TextureWrap::Clamp,
        WrappingMode::MirroredRepeat => TextureWrap::Mirror,
        WrappingMode::Repeat => TextureWrap::Repeat,
    };
    (filter, wrap)
}
