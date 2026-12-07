//! Light cookies: the pictures lights shine through (a window's panes, a softbox's round
//! glow, a projector's slide). Every light's in one array the lights' shading reads by layer,
//! each picture resized to the same square with its mips (blurrier ones for rough highlights
//! and for light from far away).

use umbara_assets::material::TextureKind;
use umbara_assets::mesh::ImageData;

use crate::types::Texture;

/// Each cookie's size (its mips down to 1 pixel).
pub(crate) const COOKIE_SIZE: u32 = 256;
pub(crate) const COOKIE_MIPS: u32 = 9;
/// The most cookies in view at once (the rest shine without theirs).
pub(crate) const MAX_COOKIES: usize = 16;

pub(crate) struct Cookies {
    /// The pictures in the array (their keys and images), in their layers' order, and
    /// whether a last layer is kept for the clouds' shadow.
    keys: (Vec<(String, usize)>, bool),
    texture: wgpu::Texture,
    pub view: wgpu::TextureView,
}

impl Cookies {
    /// No cookies yet: an array of one white layer (WebGPU wants something bound).
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Cookies {
        let white = vec![[1.0f32; 4]; (COOKIE_SIZE * COOKIE_SIZE) as usize];
        let (texture, view) = upload(device, queue, &[white]);
        Cookies {
            keys: (Vec::new(), false),
            texture,
            view,
        }
    }

    /// The view's cookies as the array's layers, in order (the first 16), and after them
    /// one for the clouds' shadow if `clouds`; made again when they changed.
    pub fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        textures: &[Texture],
        clouds: bool,
    ) {
        let chosen = &textures[..textures.len().min(MAX_COOKIES)];
        let keys: Vec<(String, usize)> = chosen
            .iter()
            .map(|t| (t.key.clone(), std::sync::Arc::as_ptr(&t.image) as usize))
            .collect();
        let keys = (keys, clouds);
        if keys == self.keys {
            return;
        }
        if chosen.is_empty() && !clouds {
            *self = Cookies::new(device, queue);
            return;
        }
        let mut layers: Vec<Vec<[f32; 4]>> = chosen.iter().map(square).collect();
        if clouds {
            layers.push(vec![[1.0f32; 4]; (COOKIE_SIZE * COOKIE_SIZE) as usize]);
        }
        (self.texture, self.view) = upload(device, queue, &layers);
        self.keys = keys;
    }

    /// The clouds' shadow (a `COOKIE_SIZE` square) copied into its layer, the last; only
    /// the sharpest mip, which a directional light reads.
    pub fn copy_clouds(&self, encoder: &mut wgpu::CommandEncoder, shadow: &wgpu::Texture) {
        if !self.keys.1 {
            return;
        }
        encoder.copy_texture_to_texture(
            shadow.as_image_copy(),
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: self.keys.0.len() as u32,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width: COOKIE_SIZE,
                height: COOKIE_SIZE,
                depth_or_array_layers: 1,
            },
        );
    }
}

/// A texture's pixels as linear floats (white where it has none to read).
fn linear(t: &Texture) -> (u32, u32, Vec<[f32; 4]>) {
    let img: &ImageData = &t.image;
    let (w, h) = (img.width.max(1), img.height.max(1));
    let n = (w * h) as usize;
    if img.hdr.len() == n * 4 {
        let f = img.hdr_f32();
        return (w, h, f.as_chunks::<4>().0.to_vec());
    }
    if img.rgba.len() == n * 4 {
        let srgb = t.import.kind == TextureKind::Color;
        let c = |v: u8| {
            let x = f32::from(v) / 255.0;
            if !srgb {
                x
            } else if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        };
        return (
            w,
            h,
            img.rgba
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| [c(p[0]), c(p[1]), c(p[2]), f32::from(p[3]) / 255.0])
                .collect(),
        );
    }
    (1, 1, vec![[1.0; 4]])
}

/// A texture as the cookies' square: each texel the mean of the picture under it (or read
/// between its pixels, for a smaller picture).
fn square(t: &Texture) -> Vec<[f32; 4]> {
    let (w, h, px) = linear(t);
    let size = COOKIE_SIZE as usize;
    let (w, h) = (w as usize, h as usize);
    let at = |x: usize, y: usize| px[y.min(h - 1) * w + x.min(w - 1)];
    let mut out = Vec::with_capacity(size * size);
    for y in 0..size {
        for x in 0..size {
            let (x0, x1) = (x * w / size, ((x + 1) * w).div_ceil(size));
            let (y0, y1) = (y * h / size, ((y + 1) * h).div_ceil(size));
            if x1 - x0 >= 2 || y1 - y0 >= 2 {
                let mut sum = [0.0f32; 4];
                for sy in y0..y1.max(y0 + 1) {
                    for sx in x0..x1.max(x0 + 1) {
                        let p = at(sx, sy);
                        for c in 0..4 {
                            sum[c] += p[c];
                        }
                    }
                }
                let k = ((x1.max(x0 + 1) - x0) * (y1.max(y0 + 1) - y0)) as f32;
                out.push(sum.map(|v| v / k));
            } else {
                // Bilinear, between the picture's pixel centres.
                let fx = ((x as f32 + 0.5) * w as f32 / size as f32 - 0.5).max(0.0);
                let fy = ((y as f32 + 0.5) * h as f32 / size as f32 - 0.5).max(0.0);
                let (ix, iy) = (fx as usize, fy as usize);
                let (tx, ty) = (fx - ix as f32, fy - iy as f32);
                let (a, b) = (at(ix, iy), at(ix + 1, iy));
                let (c, d) = (at(ix, iy + 1), at(ix + 1, iy + 1));
                let mut p = [0.0f32; 4];
                for k in 0..4 {
                    let top = a[k] + (b[k] - a[k]) * tx;
                    let bottom = c[k] + (d[k] - c[k]) * tx;
                    p[k] = top + (bottom - top) * ty;
                }
                out.push(p);
            }
        }
    }
    out
}

/// The layers (each `COOKIE_SIZE` square) as a 2D array with their mips, half floats.
fn upload(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layers: &[Vec<[f32; 4]>],
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("light cookies"),
        size: wgpu::Extent3d {
            width: COOKIE_SIZE,
            height: COOKIE_SIZE,
            depth_or_array_layers: layers.len().max(1) as u32,
        },
        mip_level_count: COOKIE_MIPS,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for (layer, px) in layers.iter().enumerate() {
        let mut level = px.clone();
        let mut size = COOKIE_SIZE as usize;
        for mip in 0..COOKIE_MIPS {
            let bytes: Vec<u8> = level
                .iter()
                .flat_map(|p| p.iter().flat_map(|v| half::f16::from_f32(*v).to_le_bytes()))
                .collect();
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: mip,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: 0,
                        z: layer as u32,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &bytes,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(size as u32 * 8),
                    rows_per_image: Some(size as u32),
                },
                wgpu::Extent3d {
                    width: size as u32,
                    height: size as u32,
                    depth_or_array_layers: 1,
                },
            );
            if size == 1 {
                break;
            }
            // The next mip: each texel the mean of the four under it.
            let half_size = size / 2;
            let mut next = Vec::with_capacity(half_size * half_size);
            for y in 0..half_size {
                for x in 0..half_size {
                    let q = |dx: usize, dy: usize| level[(y * 2 + dy) * size + x * 2 + dx];
                    let (a, b, c, d) = (q(0, 0), q(1, 0), q(0, 1), q(1, 1));
                    let mut p = [0.0f32; 4];
                    for k in 0..4 {
                        p[k] = (a[k] + b[k] + c[k] + d[k]) * 0.25;
                    }
                    next.push(p);
                }
            }
            level = next;
            size = half_size;
        }
    }
    let view = texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    });
    (texture, view)
}
