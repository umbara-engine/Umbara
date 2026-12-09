//! `frames`: a scene played as `run` plays it, its view recorded frame after frame at a fixed
//! step, to see and measure what a single shot can't: temporal anti-aliasing and upscaling,
//! their shimmer, flicker and trails. Optionally at another render scale, upscaler or
//! anti-aliasing than the project's, along a camera path, against a reference drawn at more
//! samples a pixel, or timed on the GPU pass by pass. With frame generation, every other frame
//! is generated from the ones around it and measured against that frame drawn.

use std::collections::HashSet;

use glam::{Quat, Vec3};
use umbara_assets::ImageData;
use umbara_render::{AntiAliasing, Renderer, Target, Upscaler, wgpu};
use umbara_runtime::frame::{self, CameraDraw, FrameInput, FrameState};
use umbara_scene::Scene;
use umbara_scene::components::{Camera, CameraTarget, Transform, look_rotation};

use crate::args::Args;
use crate::fgmeter::{self, FgMeter};
use crate::flicker::{self, Meter};
use crate::run::{edited_scene, input_at, parse_input, print_logs, provide, start};
use crate::session::{Session, open_first};

const USAGE: &str = "frames <project> [scene] -o DIR [--frames N] [--warmup S] [--size WxH] \
                     [--scale S] [--upscaler U] [--aa A] [--camera PATH | --orbit X,Y,Z,R,H[,DEG]] \
                     [--reference K] [--fg] [--gpu-times] [--dump DIR]";

pub fn main(all: &[String]) -> i32 {
    let args = match Args::parse(
        all,
        &["quiet", "sheet", "anim", "gpu-times", "no-png", "fg"],
    ) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("umbara-cli: {e}");
            return 2;
        }
    };
    let mut s = match open_first(&args, USAGE) {
        Ok(s) => s,
        Err(c) => return c,
    };
    match record(&mut s, &args) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("umbara-cli: {e}");
            1
        }
    }
}

/// A point of a camera path: at `t` seconds of the recording the eye is at `eye`, looking
/// at `at`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Key {
    t: f32,
    eye: Vec3,
    at: Vec3,
}

/// `T:X,Y,Z>X,Y,Z; …`: where the eye is and what it looks at, at each time (seconds from
/// the first recorded frame).
pub(crate) fn parse_path(spec: &str) -> Result<Vec<Key>, String> {
    let mut keys = Vec::new();
    for part in spec.split(';').map(str::trim).filter(|p| !p.is_empty()) {
        let bad = || format!("--camera: {part:?} isn't T:X,Y,Z>X,Y,Z");
        let (t, rest) = part.split_once(':').ok_or_else(bad)?;
        let (eye, at) = rest.split_once('>').ok_or_else(bad)?;
        let vec = |v: &str| -> Result<Vec3, String> {
            let n: Vec<f32> = v
                .split(',')
                .map(|x| x.trim().parse::<f32>().map_err(|_| bad()))
                .collect::<Result<_, _>>()?;
            match n[..] {
                [x, y, z] => Ok(Vec3::new(x, y, z)),
                _ => Err(bad()),
            }
        };
        keys.push(Key {
            t: t.trim().parse().map_err(|_| bad())?,
            eye: vec(eye)?,
            at: vec(at)?,
        });
    }
    if keys.is_empty() {
        return Err("--camera: no points".to_owned());
    }
    keys.sort_by(|a, b| a.t.total_cmp(&b.t));
    Ok(keys)
}

/// The eye and what it looks at `t` seconds along the path (held before its first point and
/// after its last).
pub(crate) fn path_at(keys: &[Key], t: f32) -> (Vec3, Vec3) {
    let i = keys.partition_point(|k| k.t <= t);
    if i == 0 {
        return (keys[0].eye, keys[0].at);
    }
    if i == keys.len() {
        let k = keys[i - 1];
        return (k.eye, k.at);
    }
    let (a, b) = (keys[i - 1], keys[i]);
    let f = ((t - a.t) / (b.t - a.t).max(1e-6)).clamp(0.0, 1.0);
    (a.eye.lerp(b.eye, f), a.at.lerp(b.at, f))
}

/// A camera going round a point as a right stick would turn it: its yaw at a speed that
/// rises, holds, eases off and stops over a 4-second cycle, its height rising and falling.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Orbit {
    centre: Vec3,
    radius: f32,
    height: f32,
    /// The yaw's fastest, in degrees a second.
    speed: f32,
}

/// `X,Y,Z,R,H[,DEG]`: round X,Y,Z at R, H above it, at most DEG degrees a second (150).
pub(crate) fn parse_orbit(spec: &str) -> Result<Orbit, String> {
    let bad = || format!("--orbit: {spec:?} isn't X,Y,Z,R,H[,DEG]");
    let n: Vec<f32> = spec
        .split(',')
        .map(|x| x.trim().parse::<f32>().map_err(|_| bad()))
        .collect::<Result<_, _>>()?;
    match n[..] {
        [x, y, z, r, h] | [x, y, z, r, h, _] if r > 0.0 => Ok(Orbit {
            centre: Vec3::new(x, y, z),
            radius: r,
            height: h,
            speed: n.get(5).copied().unwrap_or(150.0),
        }),
        _ => Err(bad()),
    }
}

/// How far the stick is pushed `t` seconds in (0 to 1): pushed, held, eased off, pushed
/// again, let go, every 4 seconds.
fn stick(t: f32) -> f32 {
    const KEYS: [(f32, f32); 8] = [
        (0.0, 0.0),
        (0.3, 1.0),
        (1.3, 1.0),
        (1.7, 0.35),
        (2.3, 0.35),
        (2.6, 1.0),
        (3.6, 1.0),
        (4.0, 0.0),
    ];
    let t = t.rem_euclid(4.0);
    let i = KEYS.partition_point(|k| k.0 <= t).clamp(1, KEYS.len() - 1);
    let (a, b) = (KEYS[i - 1], KEYS[i]);
    let f = ((t - a.0) / (b.0 - a.0)).clamp(0.0, 1.0);
    let f = f * f * (3.0 - 2.0 * f);
    a.1 + (b.1 - a.1) * f
}

/// The eye and what it looks at `t` seconds along an orbit.
pub(crate) fn orbit_at(o: &Orbit, t: f32) -> (Vec3, Vec3) {
    // The yaw: the stick's speed added up a millisecond at a time.
    let steps = (t.max(0.0) * 1000.0) as u32;
    let mut yaw = 0.0f32;
    for i in 0..steps {
        yaw += stick((i as f32 + 0.5) / 1000.0) / 1000.0;
    }
    yaw += stick(t) * (t.max(0.0) - steps as f32 / 1000.0);
    let yaw = (yaw * o.speed).to_radians();
    let h = o.height + 0.25 * o.radius * (t * std::f32::consts::TAU / 2.6).sin();
    let eye = o.centre + Vec3::new(o.radius * yaw.cos(), h, o.radius * yaw.sin());
    (eye, o.centre)
}

/// The camera that draws to the screen: enabled, active, with no render texture; of several,
/// the one drawn last (the highest depth).
pub(crate) fn screen_camera(scene: &Scene) -> Option<umbara_scene::Entity> {
    scene
        .walk()
        .into_iter()
        .filter_map(|e| {
            let c = scene.get::<Camera>(e)?;
            let to_texture = scene
                .get::<CameraTarget>(e)
                .is_some_and(|t| !t.texture.0.is_empty());
            (c.enabled && !to_texture && scene.active_in_hierarchy(e)).then_some((e, c.depth))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(e, _)| e)
}

/// Puts camera `e` at `eye` looking at `at` (its parent's transform taken out).
pub(crate) fn place_camera(scene: &mut Scene, e: umbara_scene::Entity, eye: Vec3, at: Vec3) {
    let rot = look_rotation(at - eye).unwrap_or(Quat::IDENTITY);
    let world = glam::Mat4::from_rotation_translation(rot, eye);
    let local = match scene.parent(e) {
        Some(p) => scene.global_matrix(p).inverse() * world,
        None => world,
    };
    let (_, rotation, position) = local.to_scale_rotation_translation();
    let scale = scene.get::<Transform>(e).map_or(Vec3::ONE, |t| t.scale);
    scene.insert(
        e,
        Transform {
            position,
            rotation,
            scale,
        },
    );
}

/// What the recording changes of the screen cameras' quality.
#[derive(Clone, Copy, Debug, Default)]
struct Look {
    scale: Option<f32>,
    upscaler: Option<Upscaler>,
    sharpness: Option<f32>,
    aa: Option<AntiAliasing>,
}

impl Look {
    fn apply(&self, cams: &mut [CameraDraw]) {
        for c in cams.iter_mut().filter(|c| c.texture.is_none()) {
            let q = &mut c.view.quality;
            if let Some(v) = self.scale {
                q.render_scale = v;
            }
            if let Some(v) = self.upscaler {
                q.upscaler = v;
            }
            if let Some(v) = self.sharpness {
                q.sharpness = v;
            }
            if let Some(v) = self.aa {
                q.anti_aliasing = v;
            }
        }
    }
}

fn upscaler(name: &str) -> Result<Upscaler, String> {
    match name.to_lowercase().as_str() {
        "point" => Ok(Upscaler::Point),
        "bilinear" => Ok(Upscaler::Bilinear),
        "dittosr" => Ok(Upscaler::DittoSr),
        _ => Err(format!(
            "--upscaler: no {name:?} (point, bilinear or dittosr)"
        )),
    }
}

fn anti_aliasing(name: &str) -> Result<AntiAliasing, String> {
    match name.to_lowercase().as_str() {
        "none" | "off" => Ok(AntiAliasing::None),
        "fxaa" => Ok(AntiAliasing::Fxaa),
        "smaa" => Ok(AntiAliasing::Smaa),
        "taa" => Ok(AntiAliasing::Taa),
        _ => Err(format!("--aa: no {name:?} (none, fxaa, smaa or taa)")),
    }
}

/// A part of the image: x, y, width, height in pixels.
fn parse_crop(spec: &str, size: [u32; 2]) -> Result<[u32; 4], String> {
    let bad = || format!("--crop: {spec:?} isn't X,Y,W,H within the frame");
    let n: Vec<u32> = spec
        .split(',')
        .map(|v| v.trim().parse::<u32>().map_err(|_| bad()))
        .collect::<Result<_, _>>()?;
    match n[..] {
        [x, y, w, h] if w > 0 && h > 0 && x + w <= size[0] && y + h <= size[1] => Ok([x, y, w, h]),
        _ => Err(bad()),
    }
}

fn cropped(img: &[u8], width: u32, c: [u32; 4]) -> Vec<u8> {
    let mut out = Vec::with_capacity((c[2] * c[3] * 4) as usize);
    for y in c[1]..c[1] + c[3] {
        let row = ((y * width + c[0]) * 4) as usize;
        out.extend_from_slice(&img[row..row + (c[2] * 4) as usize]);
    }
    out
}

/// Tiles of `w` x `h` (RGBA), `cols` to a row, on black.
fn sheet(tiles: &[Vec<u8>], w: u32, h: u32, cols: u32) -> ImageData {
    let cols = cols.min(tiles.len() as u32).max(1);
    let rows = (tiles.len() as u32).div_ceil(cols).max(1);
    let gap = 4;
    let (sw, sh) = (cols * w + (cols - 1) * gap, rows * h + (rows - 1) * gap);
    let mut rgba = vec![0u8; (sw * sh * 4) as usize];
    for p in rgba.as_chunks_mut::<4>().0 {
        p[3] = 255;
    }
    for (i, t) in tiles.iter().enumerate() {
        let (cx, cy) = ((i as u32 % cols) * (w + gap), (i as u32 / cols) * (h + gap));
        for y in 0..h {
            let from = (y * w * 4) as usize;
            let to = (((cy + y) * sw + cx) * 4) as usize;
            rgba[to..to + (w * 4) as usize].copy_from_slice(&t[from..from + (w * 4) as usize]);
        }
    }
    ImageData {
        width: sw,
        height: sh,
        rgba,
        bc: None,
        hdr: Vec::new(),
    }
}

/// An image scaled by a whole factor: up by repeating pixels, or down by averaging them.
fn rescale(img: &[u8], w: u32, h: u32, up: u32, down: u32) -> (Vec<u8>, u32, u32) {
    if down > 1 {
        let (nw, nh) = (w / down, h / down);
        let mut out = Vec::with_capacity((nw * nh * 4) as usize);
        for y in 0..nh {
            for x in 0..nw {
                let mut acc = [0u32; 4];
                for j in 0..down {
                    for i in 0..down {
                        let p = (((y * down + j) * w + x * down + i) * 4) as usize;
                        for c in 0..4 {
                            acc[c] += u32::from(img[p + c]);
                        }
                    }
                }
                out.extend(acc.map(|a| (a / (down * down)) as u8));
            }
        }
        return (out, nw, nh);
    }
    let up = up.max(1);
    let (nw, nh) = (w * up, h * up);
    let mut out = Vec::with_capacity((nw * nh * 4) as usize);
    for y in 0..nh {
        for x in 0..nw {
            let p = (((y / up) * w + x / up) * 4) as usize;
            out.extend_from_slice(&img[p..p + 4]);
        }
    }
    (out, nw, nh)
}

/// An animated PNG of the frames (RGBA, `w` x `h`), played at `fps`: lossless, so flicker
/// shows as it is.
fn write_apng(
    path: &std::path::Path,
    frames: &[Vec<u8>],
    w: u32,
    h: u32,
    fps: f32,
) -> Result<(), String> {
    let err = |e: png::EncodingError| format!("{}: {e}", path.display());
    let file = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_animated(frames.len() as u32, 0).map_err(err)?;
    enc.set_frame_delay(1, fps.round().clamp(1.0, 1000.0) as u16)
        .map_err(err)?;
    let mut writer = enc.write_header().map_err(err)?;
    for f in frames {
        writer.write_image_data(f).map_err(err)?;
    }
    writer.finish().map_err(err)
}

fn write_file(path: &std::path::Path, data: &[u8]) -> Result<(), String> {
    std::fs::write(path, data).map_err(|e| format!("{}: {e}", path.display()))
}

fn half_to_f32(h: u16) -> f32 {
    let (sign, exp, frac) = (h >> 15, (h >> 10) & 31, f32::from(h & 1023));
    let v = match exp {
        0 => frac * 2f32.powi(-24),
        31 => f32::INFINITY,
        e => (1.0 + frac / 1024.0) * 2f32.powi(i32::from(e) - 15),
    };
    if sign == 1 { -v } else { v }
}

fn f32_to_half(v: f32) -> u16 {
    let b = v.to_bits();
    let sign = ((b >> 16) & 0x8000) as u16;
    let a = v.abs();
    if a.is_nan() {
        return sign | 0x7e00;
    }
    if a >= 65520.0 {
        return sign | 0x7c00;
    }
    if a < 6.103_515_6e-5 {
        return sign | (a / 2f32.powi(-24)).round() as u16;
    }
    let e = a.log2().floor() as i32;
    let m = ((a / 2f32.powi(e) - 1.0) * 1024.0).round() as u32;
    let (e, m) = if m == 1024 { (e + 1, 0) } else { (e, m) };
    sign | (((e + 15) as u16) << 10) | m as u16
}

/// One frame of `--dump`: c_NNN (the colour, RGB half floats), d_NNN (reversed depth, 1 near,
/// floats), m_NNN (the motion as FSR takes it: the previous uv - uv, half floats).
fn write_dump(
    d: &std::path::Path,
    n: u32,
    inp: &umbara_render::UpscalerInputs,
) -> Result<(), String> {
    let px = (inp.size[0] * inp.size[1]) as usize;
    let mut c = Vec::with_capacity(px * 6);
    for t in inp.color.chunks_exact(8) {
        c.extend_from_slice(&t[0..6]);
    }
    let mut dd = Vec::with_capacity(px * 4);
    for t in inp.depth.chunks_exact(4) {
        let v = f32::from_le_bytes([t[0], t[1], t[2], t[3]]);
        dd.extend_from_slice(&(1.0 - v).to_le_bytes());
    }
    let mut m = Vec::with_capacity(px * 4);
    for t in inp.velocity.chunks_exact(2) {
        let h = u16::from_le_bytes([t[0], t[1]]) ^ 0x8000;
        m.extend_from_slice(&h.to_le_bytes());
    }
    write_file(&d.join(format!("c_{n:03}.bin")), &c)?;
    write_file(&d.join(format!("d_{n:03}.bin")), &dd)?;
    write_file(&d.join(format!("m_{n:03}.bin")), &m)
}

/// An RGBA half-float image k times w x h averaged down to w x h, as RGB half floats.
fn downsample_half(src: &[u8], w: u32, h: u32, k: u32) -> Vec<u8> {
    let sw = (w * k) as usize;
    let mut out = Vec::with_capacity((w * h * 6) as usize);
    for y in 0..h as usize {
        for x in 0..w as usize {
            let mut acc = [0f32; 3];
            for j in 0..k as usize {
                for i in 0..k as usize {
                    let o = ((y * k as usize + j) * sw + x * k as usize + i) * 8;
                    for (c, a) in acc.iter_mut().enumerate() {
                        let v =
                            half_to_f32(u16::from_le_bytes([src[o + 2 * c], src[o + 2 * c + 1]]));
                        *a += if v.is_finite() { v.max(0.0) } else { 0.0 };
                    }
                }
            }
            for a in acc {
                out.extend_from_slice(&f32_to_half(a / (k * k) as f32).to_le_bytes());
            }
        }
    }
    out
}

fn write_png(path: &std::path::Path, img: &ImageData) -> Result<(), String> {
    let png = umbara_assets::pak::encode_png(img)?;
    std::fs::write(path, png).map_err(|e| format!("{}: {e}", path.display()))
}

/// A GPU device for recording: with timestamps when it can take them (for --gpu-times), and
/// block-compressed textures as the game has them.
pub(crate) fn device() -> Result<(wgpu::Device, wgpu::Queue, String), String> {
    let instance = wgpu::Instance::new(umbara_render::gpu::instance_descriptor());
    let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all()));
    let adapter = umbara_render::gpu::pick_adapter(&adapters, None)?;
    let name = umbara_render::gpu::describe(&adapter.get_info());
    let features = adapter.features()
        & (wgpu::Features::TEXTURE_COMPRESSION_BC
            | wgpu::Features::TIMESTAMP_QUERY
            | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);
    let mut d = wgpu::DeviceDescriptor {
        required_features: features,
        required_limits: umbara_render::gpu::limits(&adapter.limits()),
        ..Default::default()
    };
    // Rays by the GPU's ray-tracing hardware where it has it, as the editor traces them.
    umbara_render::gpu::ask_features(&adapter, &mut d);
    let (device, queue) = pollster::block_on(adapter.request_device(&d))
        .map_err(|e| format!("no GPU device: {e}"))?;
    Ok((device, queue, name))
}

/// Frames drawn before the recording, so that what resolves over time has settled.
const SETTLE: u32 = 32;

#[allow(clippy::too_many_lines)]
fn record(s: &mut Session, args: &Args) -> Result<i32, String> {
    let mut scene = edited_scene(s, args)?;
    let fps = args.number("fps", 60.0)?.clamp(1.0, 1000.0);
    let dt = 1.0 / fps;
    let count = args.number("frames", 60.0)?.max(1.0) as u32;
    let warmup = args.number("warmup", 1.0)?.max(0.0);
    let warm_frames = (warmup * fps).round() as u32;
    let size = args.sizes([1280, 720])?[0];
    let timing = args.flag("gpu-times");
    let out = args.get("o").or_else(|| args.get("output"));
    let out = match (out, timing) {
        (Some(o), _) => Some(std::path::PathBuf::from(o)),
        (None, true) => None,
        (None, false) => return Err(format!("frames needs -o DIR\n  {USAGE}")),
    };
    if let Some(o) = &out {
        std::fs::create_dir_all(o).map_err(|e| format!("{}: {e}", o.display()))?;
    }
    let look = Look {
        scale: match args.get("scale") {
            Some(_) => Some(args.number("scale", 1.0)?.clamp(0.25, 1.0)),
            None => None,
        },
        upscaler: args.get("upscaler").map(upscaler).transpose()?,
        sharpness: match args.get("sharpness") {
            Some(_) => Some(args.number("sharpness", 0.6)?.clamp(0.0, 1.0)),
            None => None,
        },
        aa: args.get("aa").map(anti_aliasing).transpose()?,
    };
    let path = args.get("camera").map(parse_path).transpose()?;
    let orbit = args.get("orbit").map(parse_orbit).transpose()?;
    let camera = screen_camera(&scene);
    if (path.is_some() || orbit.is_some()) && camera.is_none() {
        return Err("--camera: the scene has no camera drawing to the screen".to_owned());
    }
    let fg = args.flag("fg");
    let k = args.number("reference", 0.0)?.round().clamp(0.0, 4.0) as u32;
    let crop = args.get("crop").map(|c| parse_crop(c, size)).transpose()?;
    // The far part measured apart: the upper half unless given.
    let far = match args.get("far") {
        Some(v) => parse_crop(v, size).map_err(|e| e.replace("--crop", "--far"))?,
        None => [0, 0, size[0], size[1] / 2],
    };
    let write_frames = !timing && !args.flag("no-png");
    let events = match args.get("input") {
        Some(spec) => parse_input(spec)?,
        None => Vec::new(),
    };
    let quiet = args.flag("quiet");
    // --dump DIR: what the upscaler is handed each recorded frame (the colour, the depth, the motion,
    // the jitter) and, with --reference, the reference in linear light - DittoSR's harness format.
    let dump = args.get("dump").map(std::path::PathBuf::from);
    if let Some(d) = &dump {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let mut dump_jitter: Vec<[f32; 2]> = Vec::new();
    let mut dump_size = [0u32; 2];

    let (device, queue, gpu) = device()?;
    if !quiet {
        println!("{gpu}");
    }
    let graphics = s.graphics();
    let mut renderer = Renderer::new(&device, &queue);
    let mut target = Target::new(&device, size);
    let mut state = FrameState::at(0.0);
    state.set_static_batching(true);
    // The reference: as many times the pixels, native resolution, no anti-aliasing.
    let mut reference = (k > 0 && !timing).then(|| {
        let mut st = FrameState::at(0.0);
        st.set_static_batching(true);
        (
            Renderer::new(&device, &queue),
            Target::new(&device, [size[0] * k, size[1] * k]),
            st,
        )
    });
    let ref_look = Look {
        scale: Some(1.0),
        upscaler: Some(Upscaler::Bilinear),
        sharpness: None,
        aa: Some(AntiAliasing::None),
    };
    let mut meter = Meter::new(size[0], size[1], far);
    // Frame generation: the frames between, drawn apart to measure the generated ones against
    // (with their own temporal history, at the same rate as the frames generated from).
    let mut between = (fg && !timing).then(|| {
        let mut st = FrameState::at(0.0);
        st.set_static_batching(true);
        (
            Renderer::new(&device, &queue),
            Target::new(&device, size),
            st,
        )
    });
    let mut fg_meter = FgMeter::new(size[0], size[1]);
    let mut fg_before: Option<Vec<u8>> = None;
    let mut fg_truth: Option<(Vec<u8>, Vec<bool>)> = None;
    let mut fg_tiles: Vec<Vec<u8>> = Vec::new();
    let mut fg_times: Vec<f32> = Vec::new();
    let mut fg_passes: Vec<(&'static str, Vec<f32>)> = Vec::new();
    let mut kept: Vec<Vec<u8>> = Vec::new();
    let (kw, kh) = crop.map_or((size[0], size[1]), |c| (c[2], c[3]));
    let keep_all = args.flag("anim");
    let keep_sheet = args.flag("sheet");

    let mut rt = start(s, &scene)?;
    let screen = [size[0] as f32, size[1] as f32];
    let mut down = HashSet::new();
    let mut failed = 0;
    let mut spline_meshes = umbara_runtime::splines::SplineMeshes::default();
    let mut in_flight = std::collections::VecDeque::new();
    let mut passes: Vec<(&'static str, Vec<f32>)> = Vec::new();
    let mut gpu_frames: Vec<f32> = Vec::new();
    let draw_from = warm_frames.saturating_sub(SETTLE);
    for f in 0..warm_frames + count {
        let t = f as f32 * dt;
        let input = input_at(&events, t, dt, &down, screen);
        down.clone_from(&input.down);
        spline_meshes.update(&scene, &s.db, &mut s.cache);
        umbara_runtime::terrain::ensure(&scene, &s.db);
        provide(s, &mut rt, &scene);
        rt.update(&mut scene, dt, &input);
        let _ = rt.take_audio_commands();
        let _ = rt.take_scene_requests();
        failed += print_logs(&mut rt, t + dt, quiet);
        let recorded = f >= warm_frames;
        // From the first recorded frame on (held at its start before).
        let tp = (f as f32 - warm_frames as f32 + 1.0).max(0.0) * dt;
        if let (Some(keys), Some(cam)) = (&path, camera) {
            let (eye, at) = path_at(keys, tp);
            place_camera(&mut scene, cam, eye, at);
        }
        if let (Some(o), Some(cam)) = (&orbit, camera) {
            let (eye, at) = orbit_at(o, tp);
            place_camera(&mut scene, cam, eye, at);
        }
        if f < draw_from {
            continue;
        }
        let input = FrameInput { size, dt };
        // Frame generation: the frames between drawn apart (not at all while timing), to
        // measure the one generated in their place.
        if fg && (i64::from(f) - i64::from(warm_frames)).rem_euclid(2) == 1 {
            if let Some((r, t, st)) = between.as_mut() {
                let mut cams =
                    frame::cameras(&scene, &s.db, &mut s.cache, st, &graphics, input, &|_| {
                        false
                    });
                look.apply(&mut cams);
                frame::draw(r, t, st, &cams);
                if recorded {
                    let img = r.read_pixels(t).ok_or("the GPU gave nothing back")?;
                    if let Some(o) = &out
                        && write_frames
                    {
                        let n = f - warm_frames;
                        write_png(&o.join(format!("between_{n:04}.png")), &img)?;
                    }
                    let (motion, field) = r.read_motion(t).ok_or("the GPU gave nothing back")?;
                    let c = fgmeter::contours(&motion, field, size, 1.0, 6);
                    fg_truth = Some((img.rgba, c));
                }
            }
            continue;
        }
        let mut cams = frame::cameras(
            &scene,
            &s.db,
            &mut s.cache,
            &mut state,
            &graphics,
            input,
            &|_| false,
        );
        look.apply(&mut cams);
        frame::draw(&mut renderer, &mut target, &mut state, &cams);
        let generated = fg && renderer.generate_frames(&mut target, 2) > 0;
        if !recorded {
            continue;
        }
        let n = f - warm_frames;
        if timing {
            // As the player runs: two frames in flight, waiting only for the one before.
            in_flight.push_back(queue.submit([]));
            while in_flight.len() > 2 {
                let idx = in_flight.pop_front();
                let _ = device.poll(wgpu::PollType::Wait {
                    submission_index: idx,
                    timeout: Some(std::time::Duration::from_secs(5)),
                });
            }
            if generated && let (Some(ms), list) = target.frame_generation_gpu() {
                fg_times.push(ms);
                for &(name, ms) in list {
                    match fg_passes.iter_mut().find(|p| p.0 == name) {
                        Some(p) => p.1.push(ms),
                        None => fg_passes.push((name, vec![ms])),
                    }
                }
            }
            if let Some(ms) = target.gpu_ms() {
                gpu_frames.push(ms);
                for &(name, ms) in target.gpu_passes() {
                    match passes.iter_mut().find(|p| p.0 == name) {
                        Some(p) => p.1.push(ms),
                        None => passes.push((name, vec![ms])),
                    }
                }
            }
            continue;
        }
        let img = renderer
            .read_pixels(&target)
            .ok_or("the GPU gave nothing back")?;
        if let Some(d) = &dump {
            let inp = renderer
                .read_upscaler_inputs(&target)
                .ok_or("the GPU gave nothing back")?;
            dump_size = inp.size;
            dump_jitter.push(inp.jitter);
            write_dump(d, n, &inp)?;
        }
        if generated
            && let (Some((truth, contour)), Some(before)) = (fg_truth.take(), fg_before.as_ref())
        {
            let made = renderer
                .read_generated(&target, 0)
                .ok_or("the GPU gave nothing back")?;
            fg_meter.add(&made.rgba, &truth, before, &img.rgba, &contour);
            if let Some(o) = &out
                && write_frames
            {
                write_png(&o.join(format!("generated_{:04}.png", n - 1)), &made)?;
            }
            if keep_sheet && fg_tiles.len() < 12 {
                let part = |v: &[u8]| match crop {
                    Some(c) => cropped(v, size[0], c),
                    None => v.to_vec(),
                };
                let diff: Vec<u8> = made
                    .rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(truth.as_chunks::<4>().0)
                    .flat_map(|(a, b)| {
                        let d = (0..3)
                            .map(|c| a[c].abs_diff(b[c]))
                            .max()
                            .unwrap_or(0)
                            .saturating_mul(4);
                        [d, d, d, 255]
                    })
                    .collect();
                fg_tiles.push(part(&truth));
                fg_tiles.push(part(&made.rgba));
                fg_tiles.push(part(&diff));
            }
            if keep_all {
                kept.push(match crop {
                    Some(c) => cropped(&made.rgba, size[0], c),
                    None => made.rgba.clone(),
                });
            }
        }
        if fg {
            fg_before = Some(img.rgba.clone());
        }
        let ref_img = match reference.as_mut() {
            Some((r, rt_target, st)) => {
                let mut cams = frame::cameras(
                    &scene,
                    &s.db,
                    &mut s.cache,
                    st,
                    &graphics,
                    FrameInput {
                        size: [size[0] * k, size[1] * k],
                        dt,
                    },
                    &|_| false,
                );
                ref_look.apply(&mut cams);
                frame::draw(r, rt_target, st, &cams);
                if let Some(d) = &dump {
                    let inp = r
                        .read_upscaler_inputs(rt_target)
                        .ok_or("the GPU gave nothing back")?;
                    let lin = downsample_half(&inp.color, size[0], size[1], k);
                    write_file(&d.join(format!("r_{n:03}.bin")), &lin)?;
                }
                let big = r
                    .read_pixels(rt_target)
                    .ok_or("the GPU gave nothing back")?;
                Some(flicker::downsample(&big.rgba, size[0], size[1], k))
            }
            None => None,
        };
        meter.add(&img.rgba, ref_img.as_deref());
        if let Some(o) = &out
            && write_frames
        {
            write_png(&o.join(format!("frame_{n:04}.png")), &img)?;
            if let Some(r) = &ref_img {
                let r = ImageData {
                    width: size[0],
                    height: size[1],
                    rgba: r.clone(),
                    bc: None,
                    hdr: Vec::new(),
                };
                write_png(&o.join(format!("reference_{n:04}.png")), &r)?;
            }
        }
        if keep_all || (keep_sheet && kept.len() < 8) {
            kept.push(match crop {
                Some(c) => cropped(&img.rgba, size[0], c),
                None => img.rgba.clone(),
            });
        }
    }
    if let Some(d) = &dump {
        let mut meta = format!(
            "{} {} {} {} {}
",
            dump_size[0],
            dump_size[1],
            size[0],
            size[1],
            dump_jitter.len()
        );
        for j in &dump_jitter {
            meta += &format!(
                "{:.7} {:.7}
",
                j[0], j[1]
            );
        }
        write_file(&d.join("meta.txt"), meta.as_bytes())?;
    }
    if timing {
        let stat = |v: &mut Vec<f32>| {
            v.sort_by(f32::total_cmp);
            let mean = v.iter().sum::<f32>() / v.len().max(1) as f32;
            (mean, v.get(v.len() / 2).copied().unwrap_or(0.0))
        };
        if gpu_frames.is_empty() {
            println!("GPU times: this GPU takes no timestamps");
        } else {
            let (mean, median) = stat(&mut gpu_frames);
            println!(
                "GPU frame {mean:.3} ms (median {median:.3}) over {} frames",
                gpu_frames.len()
            );
            for (name, v) in &mut passes {
                let (mean, median) = stat(v);
                println!("  {mean:7.3} ms  (median {median:7.3})  {name}");
            }
        }
        if fg && !fg_times.is_empty() {
            let (mean, median) = stat(&mut fg_times);
            println!(
                "frame generation {mean:.3} ms (median {median:.3}) over {} frames",
                fg_times.len()
            );
            for (name, v) in &mut fg_passes {
                let (mean, median) = stat(v);
                println!("  {mean:7.3} ms  (median {median:7.3})  {name}");
            }
        }
        return Ok(i32::from(failed > 0));
    }
    print!("{}", meter.table());
    if fg {
        print!("{}", fg_meter.table());
    }
    if let Some(o) = &out {
        std::fs::write(o.join("metrics.json"), meter.json())
            .map_err(|e| format!("{}: {e}", o.display()))?;
        if fg {
            std::fs::write(o.join("framegen.json"), fg_meter.json())
                .map_err(|e| format!("{}: {e}", o.display()))?;
            let heat = ImageData {
                width: size[0],
                height: size[1],
                rgba: fg_meter.heat_map(24.0),
                bc: None,
                hdr: Vec::new(),
            };
            write_png(&o.join("framegen_error.png"), &heat)?;
            if !fg_tiles.is_empty() {
                let (up, shrink) = match kw {
                    0..=320 => (2, 1),
                    321..=960 => (1, 1),
                    961..=1599 => (1, 2),
                    _ => (1, 4),
                };
                let (mut tw, mut th) = (kw, kh);
                let tiles: Vec<Vec<u8>> = fg_tiles
                    .iter()
                    .map(|t| {
                        let (img, w, h) = rescale(t, kw, kh, up, shrink);
                        (tw, th) = (w, h);
                        img
                    })
                    .collect();
                write_png(&o.join("framegen_sheet.png"), &sheet(&tiles, tw, th, 3))?;
            }
        }
        let heat = ImageData {
            width: size[0],
            height: size[1],
            rgba: meter.heat_map(16.0),
            bc: None,
            hdr: Vec::new(),
        };
        write_png(&o.join("flicker.png"), &heat)?;
        if keep_sheet && !kept.is_empty() {
            // Small parts shown bigger, whole frames smaller.
            let (up, shrink) = match kw {
                0..=320 => (2, 1),
                321..=960 => (1, 1),
                961..=1599 => (1, 2),
                _ => (1, 4),
            };
            let mut tiles: Vec<Vec<u8>> = Vec::new();
            let (mut tw, mut th) = (kw, kh);
            for t in kept.iter().take(8) {
                let (img, w, h) = rescale(t, kw, kh, up, shrink);
                (tw, th) = (w, h);
                tiles.push(img);
            }
            let heat_part = match crop {
                Some(c) => cropped(&heat.rgba, size[0], c),
                None => heat.rgba.clone(),
            };
            tiles.push(rescale(&heat_part, kw, kh, up, shrink).0);
            write_png(&o.join("sheet.png"), &sheet(&tiles, tw, th, 3))?;
        }
        if keep_all && !kept.is_empty() {
            write_apng(&o.join("anim.png"), &kept, kw, kh, fps)?;
        }
        if !quiet {
            println!("wrote {} frames to {}", meter.frames(), o.display());
        }
    }
    Ok(i32::from(failed > 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_paths_are_held_at_their_ends_and_eased_between() {
        let keys = parse_path("2:0,1,0>0,1,-5; 0:10,1,0>10,1,-5");
        let Ok(keys) = keys else {
            unreachable!("{:?}", keys.err());
        };
        assert_eq!(keys[0].t, 0.0, "sorted by time");
        assert_eq!(path_at(&keys, -1.0).0, Vec3::new(10.0, 1.0, 0.0));
        assert_eq!(path_at(&keys, 1.0).0, Vec3::new(5.0, 1.0, 0.0));
        assert_eq!(path_at(&keys, 9.0).1, Vec3::new(0.0, 1.0, -5.0));
        assert!(parse_path("1:0,0>1,1,1").is_err());
        assert!(parse_path("").is_err());
        assert!(upscaler("DittoSR").is_ok() && upscaler("fsr").is_err());
        assert!(anti_aliasing("TAA").is_ok() && anti_aliasing("msaa").is_err());
        assert_eq!(parse_crop("10,20,30,40", [100, 100]), Ok([10, 20, 30, 40]));
        assert!(parse_crop("90,0,20,10", [100, 100]).is_err());
    }

    /// A camera under a moved parent ends up where the path says, looking along it.
    #[test]
    fn cameras_are_placed_in_the_world() {
        let mut scene = Scene::new("Rig");
        let parent = scene.spawn("Rig", None);
        scene.insert(
            parent,
            Transform {
                position: Vec3::new(5.0, 0.0, 0.0),
                ..Default::default()
            },
        );
        let cam = scene.spawn("Camera", Some(parent));
        scene.insert(cam, Transform::default());
        scene.insert(cam, Camera::default());
        assert_eq!(screen_camera(&scene), Some(cam));
        place_camera(
            &mut scene,
            cam,
            Vec3::new(1.0, 2.0, 3.0),
            Vec3::new(1.0, 2.0, -7.0),
        );
        let m = scene.global_matrix(cam);
        assert!(m.w_axis.truncate().distance(Vec3::new(1.0, 2.0, 3.0)) < 1e-4);
        let fwd = m.transform_vector3(Vec3::NEG_Z);
        assert!(fwd.distance(Vec3::NEG_Z) < 1e-4, "{fwd}");
    }

    #[test]
    fn sheets_and_scales_keep_their_pixels() {
        let red = [255u8, 0, 0, 255].repeat(4);
        let (up, w, h) = rescale(&red, 2, 2, 2, 1);
        assert_eq!((w, h, up.len()), (4, 4, 64));
        let (down, w, h) = rescale(&up, 4, 4, 1, 2);
        assert_eq!((w, h), (2, 2));
        assert_eq!(down, red);
        let s = sheet(&[red.clone(), red.clone(), red], 2, 2, 2);
        assert_eq!((s.width, s.height), (8, 8), "2 by 2 tiles with a gap of 4");
        assert_eq!(
            cropped(&[1, 1, 1, 1, 2, 2, 2, 2], 2, [1, 0, 1, 1]),
            vec![2, 2, 2, 2]
        );
    }
}
