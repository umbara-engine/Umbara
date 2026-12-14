//! Reflection probes: baked cubemaps of what surrounds a point, prefiltered like the sky's
//! (one mip per roughness), that shiny surfaces inside the probe's box reflect instead of the
//! sky. Each object blends the two probes that matter most where it is.

use glam::Vec3;

use crate::types::Probe;
use crate::util;

/// Every probe is baked at this size, with this many mips.
pub const PROBE_SIZE: u32 = 128;
pub const PROBE_MIPS: u32 = crate::environment::SPECULAR_MIPS;
const MAX_PROBES: usize = 64;
const MAGIC: &[u8; 4] = b"UPRB";

/// A baked probe: RGBA half floats, for each mip (largest first) the six faces in order +X,
/// -X, +Y, -Y, +Z, -Z, rows top to bottom.
#[derive(Clone, Debug, PartialEq)]
pub struct ProbeImage {
    pub size: u32,
    pub mips: u32,
    pub data: Vec<u16>,
}

impl ProbeImage {
    /// The expected number of half floats.
    pub fn expected_len(size: u32, mips: u32) -> usize {
        (0..mips)
            .map(|m| {
                let s = (size >> m).max(1) as usize;
                s * s * 6 * 4
            })
            .sum()
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(12 + self.data.len() * 2);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&self.size.to_le_bytes());
        out.extend_from_slice(&self.mips.to_le_bytes());
        out.extend_from_slice(bytemuck::cast_slice(&self.data));
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<ProbeImage, String> {
        if bytes.len() < 12 || &bytes[..4] != MAGIC {
            return Err("not a reflection probe".to_owned());
        }
        let size = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        let mips = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        let body = &bytes[12..];
        // A damaged (or hand-made) file's numbers: within what a cubemap can be, before
        // they're used to size anything.
        if !(1..=8192).contains(&size) || mips == 0 || mips > 32 - size.leading_zeros() {
            return Err("the probe's data is damaged".to_owned());
        }
        if body.len() != Self::expected_len(size, mips) * 2 {
            return Err("the probe's data is damaged".to_owned());
        }
        let data = body
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        Ok(ProbeImage { size, mips, data })
    }
}

/// The probes in view, as one cubemap array.
pub(crate) struct ProbeArray {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    buffer: wgpu::Buffer,
    keys: Vec<String>,
}

impl ProbeArray {
    /// The array (made again when the probes change).
    #[cfg(test)]
    pub(crate) fn texture(&self) -> &wgpu::Texture {
        &self.texture
    }

    pub fn new(device: &wgpu::Device) -> ProbeArray {
        let (texture, view) = Self::make(device, 1);
        ProbeArray {
            texture,
            view,
            buffer: util::storage_buffer(device, "probes", (MAX_PROBES * 32) as u64),
            keys: Vec::new(),
        }
    }

    fn make(device: &wgpu::Device, count: usize) -> (wgpu::Texture, wgpu::TextureView) {
        let texture = util::texture(
            device,
            "reflection probes",
            [PROBE_SIZE, PROBE_SIZE],
            6 * count.max(1) as u32,
            PROBE_MIPS,
            util::HDR_FORMAT,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::CubeArray),
            ..Default::default()
        });
        (texture, view)
    }

    pub fn buffer(&self) -> &wgpu::Buffer {
        &self.buffer
    }

    /// Uploads the probes (their images only when they changed: baked ones when the probes
    /// change, realtime ones too when `fresh` names them); returns the array's view.
    pub fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        probes: &[Probe],
        captured: &std::collections::HashMap<String, (u64, wgpu::Texture)>,
        fresh: &std::collections::HashSet<String>,
    ) -> wgpu::TextureView {
        let probes = &probes[..probes.len().min(MAX_PROBES)];
        let keys: Vec<String> = probes.iter().map(|p| p.key.clone()).collect();
        // A view with none (a probe's capture, a pick) reads none of it: the array stays for
        // the views that do (it was made again, and every baked probe written again, each
        // time one came between two frames of the scene).
        let remade = !probes.is_empty() && keys != self.keys;
        if remade {
            let (t, v) = Self::make(device, probes.len());
            self.texture = t;
            self.view = v;
        }
        // Realtime probes: their captures, copied in on the GPU.
        let mut encoder = device.create_command_encoder(&Default::default());
        let mut copied = false;
        for (i, p) in probes.iter().enumerate() {
            if p.realtime.is_none() || !(remade || fresh.contains(&p.key)) {
                continue;
            }
            let Some((_, tex)) = captured.get(&p.key) else {
                continue;
            };
            for mip in 0..PROBE_MIPS {
                let s = (PROBE_SIZE >> mip).max(1);
                encoder.copy_texture_to_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: tex,
                        mip_level: mip,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.texture,
                        mip_level: mip,
                        origin: wgpu::Origin3d {
                            x: 0,
                            y: 0,
                            z: i as u32 * 6,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::Extent3d {
                        width: s,
                        height: s,
                        depth_or_array_layers: 6,
                    },
                );
            }
            copied = true;
        }
        if copied {
            queue.submit([encoder.finish()]);
        }
        if remade {
            for (i, p) in probes.iter().enumerate() {
                let Some(img) = &p.image else {
                    continue;
                };
                if img.size != PROBE_SIZE
                    || img.mips != PROBE_MIPS
                    || img.data.len() != ProbeImage::expected_len(img.size, img.mips)
                {
                    continue;
                }
                let mut at = 0usize;
                for mip in 0..PROBE_MIPS {
                    let s = (PROBE_SIZE >> mip).max(1);
                    let face = (s * s * 4) as usize;
                    for f in 0..6u32 {
                        let texels = &img.data[at..at + face];
                        at += face;
                        queue.write_texture(
                            wgpu::TexelCopyTextureInfo {
                                texture: &self.texture,
                                mip_level: mip,
                                origin: wgpu::Origin3d {
                                    x: 0,
                                    y: 0,
                                    z: i as u32 * 6 + f,
                                },
                                aspect: wgpu::TextureAspect::All,
                            },
                            bytemuck::cast_slice(texels),
                            wgpu::TexelCopyBufferLayout {
                                offset: 0,
                                bytes_per_row: Some(s * 8),
                                rows_per_image: Some(s),
                            },
                            wgpu::Extent3d {
                                width: s,
                                height: s,
                                depth_or_array_layers: 1,
                            },
                        );
                    }
                }
            }
            self.keys = keys;
        }
        let mut data: Vec<f32> = Vec::with_capacity(probes.len() * 8);
        for p in probes {
            data.extend_from_slice(&[p.center.x, p.center.y, p.center.z, p.intensity]);
            data.extend_from_slice(&[
                p.half_size.x,
                p.half_size.y,
                p.half_size.z,
                if p.box_projection { 1.0 } else { 0.0 },
            ]);
        }
        if !data.is_empty() {
            queue.write_buffer(&self.buffer, 0, util::f32s(&data));
        }
        self.view.clone()
    }
}

/// How far inside a probe's box a point is, from 0 at its walls to 1 a metre in.
fn influence(p: &Probe, at: Vec3) -> f32 {
    let d = (at - p.center).abs();
    let inside = p.half_size - d;
    let depth = inside.min_element();
    if depth < 0.0 {
        return 0.0;
    }
    (depth / p.blend.max(1e-3)).clamp(0.0, 1.0)
}

/// For each item (where it reads them: `at`), the probes it reflects: (A, B, blend towards B), or with only A, the blend
/// towards the sky (1 - A's influence). -1: none.
pub(crate) fn choose(probes: &[Probe], at: &[Vec3], enabled: bool) -> Vec<(f32, f32, f32)> {
    at.iter()
        .map(|&c| {
            if !enabled || probes.is_empty() {
                return (-1.0, -1.0, 0.0);
            }
            let mut best: Vec<(usize, f32)> = probes
                .iter()
                .enumerate()
                .take(MAX_PROBES)
                .map(|(i, p)| (i, influence(p, c)))
                .filter(|(_, w)| *w > 0.0)
                .collect();
            best.sort_by(|a, c| {
                probes[c.0]
                    .importance
                    .total_cmp(&probes[a.0].importance)
                    .then(c.1.total_cmp(&a.1))
            });
            match best.as_slice() {
                [] => (-1.0, -1.0, 0.0),
                [(a, wa)] => (*a as f32, -1.0, 1.0 - wa),
                [(a, wa), (bb, wb), ..] => {
                    if probes[*a].importance > probes[*bb].importance && *wa >= 1.0 {
                        (*a as f32, -1.0, 0.0)
                    } else {
                        (*a as f32, *bb as f32, wb / (wa + wb).max(1e-5))
                    }
                }
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    /// A probe file read back as written; one with numbers no cubemap has is refused, not
    /// used to size anything (no panic, no endless loop).
    #[test]
    fn damaged_probe_files_are_refused() {
        let img = ProbeImage {
            size: 4,
            mips: 3,
            data: vec![7; ProbeImage::expected_len(4, 3)],
        };
        let Ok(back) = ProbeImage::from_bytes(&img.to_bytes()) else {
            unreachable!("read back")
        };
        assert_eq!((back.size, back.mips, back.data), (4, 3, img.data.clone()));
        for (size, mips) in [
            (4, 40),
            (4, 4),
            (0, 1),
            (4, 0),
            (u32::MAX, 1),
            (4, u32::MAX),
        ] {
            let mut bytes = img.to_bytes();
            bytes[4..8].copy_from_slice(&u32::to_le_bytes(size));
            bytes[8..12].copy_from_slice(&u32::to_le_bytes(mips));
            assert!(ProbeImage::from_bytes(&bytes).is_err(), "{size} {mips}");
        }
    }

    fn probe(center: Vec3, half: f32, importance: f32) -> Probe {
        Probe {
            image: Some(Arc::new(ProbeImage {
                size: 1,
                mips: 1,
                data: vec![0; 24],
            })),
            realtime: None,
            blend: 1.0,
            key: format!("{center}"),
            center,
            half_size: Vec3::splat(half),
            box_projection: false,
            importance,
            intensity: 1.0,
            culling_mask: u32::MAX,
        }
    }

    #[test]
    fn objects_take_the_probes_around_them() {
        let probes = vec![
            probe(Vec3::ZERO, 5.0, 1.0),
            probe(Vec3::new(8.0, 0.0, 0.0), 5.0, 1.0),
        ];
        let b = |x: f32| Vec3::new(x, 0.0, 0.0);
        let c = choose(&probes, &[b(0.0), b(4.0), b(40.0)], true);
        assert_eq!(c[0], (0.0, -1.0, 0.0), "deep in the first: just it");
        assert!(
            c[1].0 >= 0.0 && c[1].1 >= 0.0,
            "between both: blended {:?}",
            c[1]
        );
        assert_eq!(c[2], (-1.0, -1.0, 0.0), "outside: the sky");
        assert!(choose(&probes, &[b(0.0)], false)[0].0 < 0.0);
        let img = ProbeImage {
            size: 2,
            mips: 2,
            data: vec![7; ProbeImage::expected_len(2, 2)],
        };
        assert_eq!(ProbeImage::from_bytes(&img.to_bytes()), Ok(img));
        assert!(ProbeImage::from_bytes(b"nope").is_err());
    }
}
