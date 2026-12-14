//! Terrains: ground made from a grid of heights, painted with up to four layers (grass, rock,
//! sand…), as the *Terrain* component draws it from its data (`.uterrain`).
//!
//! Several terrains side by side are one ground: [`TerrainSet`] reads and edits them in the
//! world's coordinates (a brush over a seam edits both sides), their normals are measured
//! across the seam, and the edges they share are kept the same height ([`TerrainSet::stitch`]).
//!
//! The data a terrain draws is shared while the game runs ([`get`], [`edit`]): the renderer,
//! the physics, scripts and the editor's brushes see the same heights, each change numbered
//! ([`version`]) so what's made from them is made again.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

use crate::components::{Color, Terrain, TextureRef};
use crate::{Entity, Scene};

/// The layers a terrain paints with (its splat map's red, green, blue and alpha).
pub const MAX_LAYERS: usize = 4;

/// A layer the ground is painted with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerrainLayer {
    pub name: String,
    /// Its picture (white if none), tinted by `color`.
    pub texture: TextureRef,
    pub color: Color,
    /// Meters its picture spans before it repeats (in the world: the same across terrains).
    pub tile_size: f32,
    pub smoothness: f32,
}

impl Default for TerrainLayer {
    fn default() -> Self {
        TerrainLayer {
            name: "Grass".into(),
            texture: TextureRef::default(),
            color: Color::rgb(0.42, 0.58, 0.28),
            tile_size: 8.0,
            smoothness: 0.15,
        }
    }
}

/// A terrain's data (`.uterrain`): its heights, its splat map and its layers.
#[derive(Clone, Debug, PartialEq)]
pub struct TerrainData {
    /// Heights a side (a power of two plus one: 129, 257, 513, 1025).
    pub resolution: u32,
    /// Meters: its width (x), the height a heightmap's white is (y), its length (z).
    pub size: Vec3,
    /// Meters above the terrain's origin, a row along x after another along z.
    pub heights: Vec<f32>,
    /// Texels a side of its splat map.
    pub splat_resolution: u32,
    /// Each texel's share of each layer (red the first…), a row along x after another.
    pub splat: Vec<[u8; 4]>,
    pub layers: Vec<TerrainLayer>,
    /// How much the layers' pictures' heights (their alpha) sharpen the borders, 0 to 1.
    pub height_blend: f32,
    /// How much steep slopes take their pictures from the side (no stretching on cliffs).
    pub cliffs: f32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Header {
    resolution: u32,
    splat_resolution: u32,
    size: [f32; 3],
    layers: Vec<TerrainLayer>,
    height_blend: f32,
    cliffs: f32,
}

const MAGIC: &[u8; 9] = b"UTERRAIN\0";

/// The resolutions a terrain can have.
pub const RESOLUTIONS: [u32; 5] = [65, 129, 257, 513, 1025];

impl Default for TerrainData {
    fn default() -> Self {
        TerrainData::new(257, Vec3::new(200.0, 100.0, 200.0), 512)
    }
}

impl TerrainData {
    /// Flat ground of `resolution` heights a side, `size` meters, painted with its first
    /// layer.
    pub fn new(resolution: u32, size: Vec3, splat_resolution: u32) -> TerrainData {
        let r = resolution.clamp(2, 4097) as usize;
        let s = splat_resolution.clamp(1, 4096) as usize;
        TerrainData {
            resolution: r as u32,
            size: size.max(Vec3::splat(0.01)),
            heights: vec![0.0; r * r],
            splat_resolution: s as u32,
            splat: vec![[255, 0, 0, 0]; s * s],
            layers: vec![TerrainLayer::default()],
            height_blend: 0.2,
            cliffs: 0.6,
        }
    }

    /// The file's bytes: a header (RON), then the heights (`f32`) and the splat map.
    pub fn to_bytes(&self) -> Vec<u8> {
        let header = Header {
            resolution: self.resolution,
            splat_resolution: self.splat_resolution,
            size: self.size.to_array(),
            layers: self.layers.clone(),
            height_blend: self.height_blend,
            cliffs: self.cliffs,
        };
        let text = ron::to_string(&header).unwrap_or_default();
        let mut out = Vec::with_capacity(
            MAGIC.len() + 4 + text.len() + self.heights.len() * 4 + self.splat.len() * 4,
        );
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&(text.len() as u32).to_le_bytes());
        out.extend_from_slice(text.as_bytes());
        for h in &self.heights {
            out.extend_from_slice(&h.to_le_bytes());
        }
        for t in &self.splat {
            out.extend_from_slice(t);
        }
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<TerrainData, String> {
        let rest = bytes
            .strip_prefix(MAGIC.as_slice())
            .ok_or("not a terrain's data")?;
        let len = rest
            .get(..4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
            .ok_or("cut short")?;
        let text = rest.get(4..4 + len).ok_or("cut short")?;
        let header: Header = ron::from_str(&String::from_utf8_lossy(text))
            .map_err(|e| format!("its header: {e}"))?;
        let r = header.resolution as usize;
        let s = header.splat_resolution as usize;
        if !(2..=4097).contains(&r) || !(1..=4096).contains(&s) {
            return Err("its resolution is out of range".into());
        }
        let body = &rest[4 + len..];
        let (hb, sb) = (r * r * 4, s * s * 4);
        if body.len() < hb + sb {
            return Err("cut short".into());
        }
        let heights = body[..hb]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c))
            .collect();
        let splat = body[hb..hb + sb].as_chunks::<4>().0.to_vec();
        Ok(TerrainData {
            resolution: header.resolution,
            size: Vec3::from_array(header.size).max(Vec3::splat(0.01)),
            heights,
            splat_resolution: header.splat_resolution,
            splat,
            layers: header.layers,
            height_blend: header.height_blend,
            cliffs: header.cliffs,
        })
    }

    /// Meters between heights, along x and z.
    pub fn spacing(&self) -> Vec2 {
        let n = (self.resolution.max(2) - 1) as f32;
        Vec2::new(self.size.x / n, self.size.z / n)
    }

    pub fn height(&self, x: usize, z: usize) -> f32 {
        let r = self.resolution as usize;
        self.heights[z.min(r - 1) * r + x.min(r - 1)]
    }

    /// The height at `p` (meters from its origin, x and z), between its heights.
    pub fn sample(&self, p: Vec2) -> f32 {
        let s = self.spacing();
        let r = self.resolution as usize;
        let g = (p / s).clamp(Vec2::ZERO, Vec2::splat((r - 1) as f32));
        let (x0, z0) = (g.x.floor() as usize, g.y.floor() as usize);
        let (x1, z1) = ((x0 + 1).min(r - 1), (z0 + 1).min(r - 1));
        let (fx, fz) = (g.x - x0 as f32, g.y - z0 as f32);
        let a = self.height(x0, z0) + (self.height(x1, z0) - self.height(x0, z0)) * fx;
        let b = self.height(x0, z1) + (self.height(x1, z1) - self.height(x0, z1)) * fx;
        a + (b - a) * fz
    }

    /// Each layer's share at `p` (meters from its origin), 0 to 1, adding up to 1.
    pub fn weights(&self, p: Vec2) -> [f32; 4] {
        let s = self.splat_resolution as usize;
        let f = (p / Vec2::new(self.size.x, self.size.z)) * s as f32;
        let x = (f.x.floor().max(0.0) as usize).min(s - 1);
        let z = (f.y.floor().max(0.0) as usize).min(s - 1);
        let t = self.splat[z * s + x];
        let sum: f32 = t.iter().map(|&v| f32::from(v)).sum();
        if sum <= 0.0 {
            return [1.0, 0.0, 0.0, 0.0];
        }
        t.map(|v| f32::from(v) / sum)
    }

    /// Its heights from a picture's brightness (`pixels` gray, 0 to 1, `w`×`h`, the first
    /// row its far edge as pictures go): black its origin's height, white `size.y` above.
    pub fn set_heightmap(&mut self, pixels: &[f32], w: usize, h: usize) {
        if w == 0 || h == 0 || pixels.len() < w * h {
            return;
        }
        let r = self.resolution as usize;
        for z in 0..r {
            for x in 0..r {
                let u = x as f32 / (r - 1) as f32 * (w - 1) as f32;
                let v = (1.0 - z as f32 / (r - 1) as f32) * (h - 1) as f32;
                let (x0, y0) = (u.floor() as usize, v.floor() as usize);
                let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
                let (fx, fy) = (u - x0 as f32, v - y0 as f32);
                let px = |x: usize, y: usize| pixels[y * w + x];
                let a = px(x0, y0) + (px(x1, y0) - px(x0, y0)) * fx;
                let b = px(x0, y1) + (px(x1, y1) - px(x0, y1)) * fx;
                self.heights[z * r + x] = (a + (b - a) * fy) * self.size.y;
            }
        }
    }

    /// The same ground at another resolution (heights resampled, between their neighbours).
    pub fn resized(&self, resolution: u32) -> TerrainData {
        let mut out = TerrainData::new(resolution, self.size, self.splat_resolution);
        out.splat.clone_from(&self.splat);
        out.layers.clone_from(&self.layers);
        out.height_blend = self.height_blend;
        out.cliffs = self.cliffs;
        let r = out.resolution as usize;
        let s = out.spacing();
        for z in 0..r {
            for x in 0..r {
                out.heights[z * r + x] = self.sample(Vec2::new(x as f32 * s.x, z as f32 * s.y));
            }
        }
        out
    }
}

// ---- The data while the game runs: shared, numbered. ----

struct Entry {
    data: Arc<RwLock<TerrainData>>,
    version: u64,
}

#[derive(Default)]
struct Registry {
    terrains: HashMap<String, Entry>,
    /// Data asked for and not there: for the host to load ([`take_wanted`]).
    wanted: HashSet<String>,
}

fn registry() -> &'static Mutex<Registry> {
    static R: OnceLock<Mutex<Registry>> = OnceLock::new();
    R.get_or_init(Mutex::default)
}

fn next_version() -> u64 {
    static V: AtomicU64 = AtomicU64::new(1);
    V.fetch_add(1, Ordering::Relaxed)
}

/// Terrain data `guid`, and the number of its latest change; asked for (see
/// [`take_wanted`]) when it isn't there.
pub fn get(guid: &str) -> Option<(Arc<RwLock<TerrainData>>, u64)> {
    let mut r = registry().lock().ok()?;
    match r.terrains.get(guid) {
        Some(e) => Some((e.data.clone(), e.version)),
        None => {
            if !guid.is_empty() {
                r.wanted.insert(guid.to_owned());
            }
            None
        }
    }
}

/// The number of `guid`'s latest change (0: not there).
pub fn version(guid: &str) -> u64 {
    registry()
        .lock()
        .ok()
        .and_then(|r| r.terrains.get(guid).map(|e| e.version))
        .unwrap_or(0)
}

/// `guid`'s data, loaded (in place of what was there).
pub fn provide(guid: &str, data: TerrainData) {
    if let Ok(mut r) = registry().lock() {
        r.wanted.remove(guid);
        r.terrains.insert(
            guid.to_owned(),
            Entry {
                data: Arc::new(RwLock::new(data)),
                version: next_version(),
            },
        );
    }
}

/// Data asked for since the last call, to load and [`provide`].
pub fn take_wanted() -> Vec<String> {
    registry()
        .lock()
        .map(|mut r| {
            let mut v: Vec<String> = r.wanted.drain().collect();
            v.sort();
            v
        })
        .unwrap_or_default()
}

/// Changes `guid`'s data; false when it isn't there.
pub fn edit(guid: &str, f: impl FnOnce(&mut TerrainData)) -> bool {
    let Some((data, _)) = get(guid) else {
        return false;
    };
    if let Ok(mut d) = data.write() {
        f(&mut d);
    }
    touch(guid);
    true
}

/// `guid`'s data changed (in place): what's made from it is made again.
pub fn touch(guid: &str) {
    if let Ok(mut r) = registry().lock()
        && let Some(e) = r.terrains.get_mut(guid)
    {
        e.version = next_version();
    }
}

/// Forgets `guid`'s data: read again from its file when next wanted.
pub fn forget(guid: &str) {
    if let Ok(mut r) = registry().lock() {
        r.terrains.remove(guid);
    }
}

/// Forgets all of it (the game stopped, an undo): read again from the files.
pub fn forget_all() {
    if let Ok(mut r) = registry().lock() {
        r.terrains.clear();
    }
}

/// A copy of `guid`'s data as it is now.
pub fn snapshot(guid: &str) -> Option<TerrainData> {
    let (data, _) = get(guid)?;
    data.read().ok().map(|d| d.clone())
}

// ---- Terrains in the world. ----

/// A terrain of the scene: its entity, data and where it is.
#[derive(Clone)]
pub struct Tile {
    pub entity: Entity,
    pub guid: String,
    /// Its corner (the entity's position; terrains don't turn or scale).
    pub origin: Vec3,
    pub size: Vec3,
    pub resolution: u32,
    pub data: Arc<RwLock<TerrainData>>,
}

impl Tile {
    fn contains(&self, x: f32, z: f32, margin: f32) -> bool {
        x >= self.origin.x - margin
            && x <= self.origin.x + self.size.x + margin
            && z >= self.origin.z - margin
            && z <= self.origin.z + self.size.z + margin
    }

    fn local(&self, x: f32, z: f32) -> Vec2 {
        Vec2::new(x - self.origin.x, z - self.origin.z)
    }
}

/// What a brush does where it touches, by its weight there (1 in its middle, fading to 0 at
/// its edge).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BrushOp {
    /// Up by meters (down if negative).
    Raise(f32),
    /// Towards a height (in the world) by a share (0 to 1).
    Flatten { height: f32, strength: f32 },
    /// Towards the average of the heights round each, by a share (0 to 1).
    Smooth(f32),
    /// Up and down by noise: meters, and its features' size in meters.
    Noise { amount: f32, scale: f32, seed: u32 },
    /// A layer's share up by a share (0 to 1), the others' down.
    Paint { layer: usize, strength: f32 },
}

/// A brush over the ground: where (x, z in the world), how big, how soft, what it does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Brush {
    pub center: Vec2,
    pub radius: f32,
    /// 0: hard edged; 1: fading from its middle.
    pub falloff: f32,
    pub op: BrushOp,
}

impl Brush {
    /// Its weight at `p` (the world's x, z).
    pub fn weight(&self, p: Vec2) -> f32 {
        let r = self.radius.max(1e-3);
        let d = p.distance(self.center) / r;
        if d >= 1.0 {
            return 0.0;
        }
        let inner = (1.0 - self.falloff.clamp(0.0, 1.0)).min(0.999);
        if d <= inner {
            return 1.0;
        }
        let t = (d - inner) / (1.0 - inner);
        1.0 - t * t * (3.0 - 2.0 * t)
    }
}

/// Value noise: smooth, between -1 and 1.
fn noise(p: Vec2, seed: u32) -> f32 {
    fn hash(x: i32, y: i32, seed: u32) -> f32 {
        let mut h = (x as u32).wrapping_mul(0x8da6_b343)
            ^ (y as u32).wrapping_mul(0xd816_3841)
            ^ seed.wrapping_mul(0xcb1a_b31f);
        h ^= h >> 13;
        h = h.wrapping_mul(0x5bd1_e995);
        h ^= h >> 15;
        (h & 0xffff) as f32 / 32767.5 - 1.0
    }
    let mut total = 0.0;
    let mut amp = 1.0;
    let mut q = p;
    for octave in 0..4 {
        let (x0, y0) = (q.x.floor(), q.y.floor());
        let (fx, fy) = (q.x - x0, q.y - y0);
        let (sx, sy) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
        let (ix, iy) = (x0 as i32, y0 as i32);
        let s = seed.wrapping_add(octave * 7919);
        let a = hash(ix, iy, s) + (hash(ix + 1, iy, s) - hash(ix, iy, s)) * sx;
        let b = hash(ix, iy + 1, s) + (hash(ix + 1, iy + 1, s) - hash(ix, iy + 1, s)) * sx;
        total += (a + (b - a) * sy) * amp;
        amp *= 0.5;
        q *= 2.0;
    }
    total / 1.875
}

/// The scene's terrains as one ground, in the world's coordinates.
#[derive(Clone, Default)]
pub struct TerrainSet {
    pub tiles: Vec<Tile>,
}

impl TerrainSet {
    /// The scene's active terrains whose data is there (asked for when not).
    pub fn of(scene: &Scene) -> TerrainSet {
        let mut tiles = Vec::new();
        for e in scene.active_with::<Terrain>() {
            let Some(t) = scene
                .get_ref::<Terrain>(e)
                .filter(|t| t.enabled)
                .map(|t| t.data.clone())
            else {
                continue;
            };
            let guid = t.guid().to_owned();
            let Some((data, _)) = get(&guid) else {
                continue;
            };
            let (size, resolution) = match data.read() {
                Ok(d) => (d.size, d.resolution),
                Err(_) => continue,
            };
            let m = scene.global_matrix(e);
            tiles.push(Tile {
                entity: e,
                guid,
                origin: m.w_axis.truncate(),
                size,
                resolution,
                data,
            });
        }
        TerrainSet { tiles }
    }

    /// The tile over (x, z), if any (the first, where two share an edge).
    pub fn tile_at(&self, x: f32, z: f32) -> Option<&Tile> {
        self.tiles.iter().find(|t| t.contains(x, z, 1e-4))
    }

    /// The ground's height at (x, z) in the world.
    pub fn height_at(&self, x: f32, z: f32) -> Option<f32> {
        let t = self.tile_at(x, z)?;
        let d = t.data.read().ok()?;
        Some(t.origin.y + d.sample(t.local(x, z)))
    }

    /// Its height at (x, z), or `fallback` off it.
    fn height_or(&self, x: f32, z: f32, fallback: f32) -> f32 {
        self.height_at(x, z).unwrap_or(fallback)
    }

    /// Which way the ground faces at (x, z), measured `step` meters each side (across a
    /// seam, from the terrain there).
    pub fn normal_at(&self, x: f32, z: f32) -> Option<Vec3> {
        let t = self.tile_at(x, z)?;
        let s = t.data.read().ok()?.spacing();
        let here = self.height_at(x, z)?;
        let l = self.height_or(x - s.x, z, here);
        let r = self.height_or(x + s.x, z, here);
        let d = self.height_or(x, z - s.y, here);
        let u = self.height_or(x, z + s.y, here);
        Some(Vec3::new((l - r) / (2.0 * s.x), 1.0, (d - u) / (2.0 * s.y)).normalize())
    }

    /// Where a ray (from `origin`, along `dir`) first meets the ground within `max` meters,
    /// and the terrain there.
    pub fn raycast(&self, origin: Vec3, dir: Vec3, max: f32) -> Option<(Vec3, Entity)> {
        let dir = dir.normalize_or_zero();
        if dir == Vec3::ZERO || self.tiles.is_empty() {
            return None;
        }
        let step = self
            .tiles
            .iter()
            .filter_map(|t| t.data.read().ok().map(|d| d.spacing().min_element()))
            .fold(f32::MAX, f32::min)
            .max(0.05)
            * 0.5;
        let above = |p: Vec3| self.height_at(p.x, p.z).map(|h| p.y - h);
        // Straight up or down: the ground under it, if the ray reaches it.
        if dir.x.abs() < 1e-6 && dir.z.abs() < 1e-6 {
            let h = self.height_at(origin.x, origin.z)?;
            let t = (h - origin.y) / dir.y;
            if !(0.0..=max).contains(&t) {
                return None;
            }
            let hit = Vec3::new(origin.x, h, origin.z);
            return Some((hit, self.tile_at(hit.x, hit.z)?.entity));
        }
        // Only the stretch over the tiles is walked (a ray that misses them, with no
        // distance given, would walk forever: `t` stops growing past 2^24 steps).
        let (lo, hi) = self.tiles.iter().fold(
            (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN)),
            |(lo, hi), t| {
                let o = Vec2::new(t.origin.x, t.origin.z);
                (lo.min(o), hi.max(o + Vec2::new(t.size.x, t.size.z)))
            },
        );
        let (mut start, mut end) = (0.0f32, max);
        for (o, d, lo, hi) in [(origin.x, dir.x, lo.x, hi.x), (origin.z, dir.z, lo.y, hi.y)] {
            if d.abs() < 1e-9 {
                if o < lo - step || o > hi + step {
                    return None;
                }
                continue;
            }
            let (a, b) = ((lo - step - o) / d, (hi + step - o) / d);
            start = start.max(a.min(b));
            end = end.min(a.max(b));
        }
        // Missed (or NaN, from a ray that isn't finite).
        if start.partial_cmp(&end).is_none_or(|o| o.is_gt()) {
            return None;
        }
        // At most a million steps, however long the stretch.
        let step = step.max((end - start) / 1.0e6);
        let mut t = start;
        let mut prev: Option<(f32, f32)> = None;
        while t <= end {
            let p = origin + dir * t;
            match above(p) {
                Some(a) if a <= 0.0 => {
                    // Between the last point above and this one.
                    let (mut lo, mut hi) = prev.map_or((t, t), |(pt, _)| (pt, t));
                    for _ in 0..20 {
                        let mid = (lo + hi) * 0.5;
                        if above(origin + dir * mid).is_some_and(|a| a <= 0.0) {
                            hi = mid;
                        } else {
                            lo = mid;
                        }
                    }
                    let hit = origin + dir * hi;
                    let e = self.tile_at(hit.x, hit.z)?.entity;
                    return Some((hit, e));
                }
                Some(a) => prev = Some((t, a)),
                None => prev = None,
            }
            t += step;
        }
        None
    }

    /// The tiles a brush reaches.
    fn touched(&self, b: &Brush) -> Vec<usize> {
        (0..self.tiles.len())
            .filter(|&i| self.tiles[i].contains(b.center.x, b.center.y, b.radius))
            .collect()
    }

    /// Applies `b` to every terrain it reaches (heights, or the splat map), seams kept
    /// closed. Returns the data it changed (their GUIDs).
    pub fn apply(&self, b: &Brush) -> Vec<String> {
        let hit = self.touched(b);
        if hit.is_empty() {
            return Vec::new();
        }
        if let BrushOp::Paint { layer, strength } = b.op {
            for &i in &hit {
                paint(&self.tiles[i], b, layer, strength);
            }
        } else {
            // Worked out from the ground as it was, then written (smoothing reads across
            // seams).
            let mut writes: Vec<(usize, usize, f32)> = Vec::new();
            for &i in &hit {
                let t = &self.tiles[i];
                // A copy: smoothing reads the ground (this terrain too) as it goes.
                let (r, s, heights) = match t.data.read() {
                    Ok(d) => (d.resolution as usize, d.spacing(), d.heights.clone()),
                    Err(_) => continue,
                };
                let lo = ((b.center - Vec2::new(t.origin.x, t.origin.z) - Vec2::splat(b.radius))
                    / s)
                    .floor()
                    .max(Vec2::ZERO);
                let hi = ((b.center - Vec2::new(t.origin.x, t.origin.z) + Vec2::splat(b.radius))
                    / s)
                    .ceil()
                    .min(Vec2::splat((r - 1) as f32));
                for z in lo.y as usize..=hi.y as usize {
                    for x in lo.x as usize..=hi.x as usize {
                        let world =
                            Vec2::new(t.origin.x + x as f32 * s.x, t.origin.z + z as f32 * s.y);
                        let w = b.weight(world);
                        if w <= 0.0 {
                            continue;
                        }
                        let h = heights[z * r + x];
                        let new = match b.op {
                            BrushOp::Raise(m) => h + m * w,
                            BrushOp::Flatten { height, strength } => {
                                let target = height - t.origin.y;
                                h + (target - h) * (strength.clamp(0.0, 1.0) * w)
                            }
                            BrushOp::Smooth(strength) => {
                                let at = |dx: f32, dz: f32| {
                                    self.height_at(world.x + dx, world.y + dz)
                                        .map_or(h, |v| v - t.origin.y)
                                };
                                let mut sum = 0.0;
                                for (dx, dz) in [
                                    (-1.0, -1.0),
                                    (0.0, -1.0),
                                    (1.0, -1.0),
                                    (-1.0, 0.0),
                                    (0.0, 0.0),
                                    (1.0, 0.0),
                                    (-1.0, 1.0),
                                    (0.0, 1.0),
                                    (1.0, 1.0),
                                ] {
                                    sum += at(dx * s.x, dz * s.y);
                                }
                                h + (sum / 9.0 - h) * (strength.clamp(0.0, 1.0) * w)
                            }
                            BrushOp::Noise {
                                amount,
                                scale,
                                seed,
                            } => h + noise(world / scale.max(0.01), seed) * amount * w,
                            BrushOp::Paint { .. } => h,
                        };
                        writes.push((i, z * r + x, new));
                    }
                }
            }
            for &i in &hit {
                if let Ok(mut d) = self.tiles[i].data.write() {
                    for (_, k, v) in writes.iter().filter(|(t, _, _)| *t == i) {
                        d.heights[*k] = *v;
                    }
                }
            }
        }
        let mut changed: Vec<String> = hit.iter().map(|&i| self.tiles[i].guid.clone()).collect();
        if !matches!(b.op, BrushOp::Paint { .. }) {
            changed.extend(self.stitch(&hit));
        }
        changed.sort();
        changed.dedup();
        for g in &changed {
            touch(g);
        }
        changed
    }

    /// The edges `tiles` share with their neighbours made the same height (the average of
    /// the two sides). Returns the neighbours it changed too.
    pub fn stitch(&self, tiles: &[usize]) -> Vec<String> {
        let mut changed = Vec::new();
        for &i in tiles {
            let a = &self.tiles[i];
            for (j, b) in self.tiles.iter().enumerate() {
                if i == j || Arc::ptr_eq(&a.data, &b.data) || !self.neighbours(a, b) {
                    continue;
                }
                let (Ok(mut da), Ok(mut db)) = (a.data.write(), b.data.write()) else {
                    continue;
                };
                let r = da.resolution as usize;
                let s = da.spacing();
                let mut any = false;
                // Every height of a's edge that lies on b's.
                for k in 0..r {
                    for (x, z) in [(0, k), (r - 1, k), (k, 0), (k, r - 1)] {
                        let wx = a.origin.x + x as f32 * s.x;
                        let wz = a.origin.z + z as f32 * s.y;
                        if !on_edge(b, wx, wz) {
                            continue;
                        }
                        let ha = a.origin.y + da.heights[z * r + x];
                        let hb = b.origin.y + db.sample(b.local(wx, wz));
                        let mean = (ha + hb) * 0.5;
                        da.heights[z * r + x] = mean - a.origin.y;
                        // b's own height there, when it has one at that point.
                        let rb = db.resolution as usize;
                        let sb = db.spacing();
                        let g = b.local(wx, wz) / sb;
                        let (bx, bz) = (g.x.round(), g.y.round());
                        if (g.x - bx).abs() < 1e-3
                            && (g.y - bz).abs() < 1e-3
                            && bx >= 0.0
                            && bz >= 0.0
                            && (bx as usize) < rb
                            && (bz as usize) < rb
                        {
                            db.heights[bz as usize * rb + bx as usize] = mean - b.origin.y;
                        }
                        any = true;
                    }
                }
                if any {
                    changed.push(b.guid.clone());
                }
            }
        }
        changed
    }

    /// Whether two tiles touch along an edge.
    fn neighbours(&self, a: &Tile, b: &Tile) -> bool {
        let eps = 1e-3;
        let touch_x = (a.origin.x + a.size.x - b.origin.x).abs() < eps
            || (b.origin.x + b.size.x - a.origin.x).abs() < eps;
        let touch_z = (a.origin.z + a.size.z - b.origin.z).abs() < eps
            || (b.origin.z + b.size.z - a.origin.z).abs() < eps;
        let overlap_x =
            a.origin.x < b.origin.x + b.size.x - eps && b.origin.x < a.origin.x + a.size.x - eps;
        let overlap_z =
            a.origin.z < b.origin.z + b.size.z - eps && b.origin.z < a.origin.z + a.size.z - eps;
        (touch_x && overlap_z) || (touch_z && overlap_x)
    }

    /// Each layer's share at (x, z), adding up to 1 (none off the ground).
    pub fn weights_at(&self, x: f32, z: f32) -> Option<[f32; 4]> {
        let t = self.tile_at(x, z)?;
        let d = t.data.read().ok()?;
        Some(d.weights(t.local(x, z)))
    }
}

/// Whether (x, z) is on one of `t`'s edges.
fn on_edge(t: &Tile, x: f32, z: f32) -> bool {
    let eps = 1e-3;
    if !t.contains(x, z, eps) {
        return false;
    }
    (x - t.origin.x).abs() < eps
        || (x - t.origin.x - t.size.x).abs() < eps
        || (z - t.origin.z).abs() < eps
        || (z - t.origin.z - t.size.z).abs() < eps
}

/// A layer painted on `t`'s splat map under `b`.
fn paint(t: &Tile, b: &Brush, layer: usize, strength: f32) {
    let Ok(mut d) = t.data.write() else {
        return;
    };
    if layer >= MAX_LAYERS {
        return;
    }
    let s = d.splat_resolution as usize;
    let texel = Vec2::new(d.size.x / s as f32, d.size.z / s as f32);
    let corner = Vec2::new(t.origin.x, t.origin.z);
    let lo = ((b.center - corner - Vec2::splat(b.radius)) / texel)
        .floor()
        .max(Vec2::ZERO);
    let hi = ((b.center - corner + Vec2::splat(b.radius)) / texel)
        .ceil()
        .min(Vec2::splat((s - 1) as f32));
    for z in lo.y as usize..=hi.y as usize {
        for x in lo.x as usize..=hi.x as usize {
            let world = corner + Vec2::new((x as f32 + 0.5) * texel.x, (z as f32 + 0.5) * texel.y);
            let w = b.weight(world) * strength.clamp(0.0, 1.0);
            if w <= 0.0 {
                continue;
            }
            let texel_value = &mut d.splat[z * s + x];
            let mut f = texel_value.map(|v| f32::from(v) / 255.0);
            let sum: f32 = f.iter().sum();
            if sum <= 0.0 {
                f = [1.0, 0.0, 0.0, 0.0];
            } else {
                f = f.map(|v| v / sum);
            }
            for (k, v) in f.iter_mut().enumerate() {
                let target = if k == layer { 1.0 } else { 0.0 };
                *v += (target - *v) * w;
            }
            *texel_value = f.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::TerrainDataRef;

    fn tile_scene(guids: &[(&str, Vec3)]) -> Scene {
        let mut s = Scene::new("t");
        for (g, at) in guids {
            let e = s.spawn(g, None);
            s.set_transform(e, crate::components::Transform::from_position(*at));
            s.insert(
                e,
                Terrain {
                    data: TerrainDataRef::new(*g),
                    ..Default::default()
                },
            );
            provide(g, TerrainData::new(33, Vec3::new(32.0, 10.0, 32.0), 32));
        }
        s
    }

    /// The data's file reads back as it was written.
    #[test]
    fn terrain_data_reads_back() {
        let mut d = TerrainData::new(17, Vec3::new(50.0, 20.0, 40.0), 8);
        d.heights[5] = 3.5;
        d.splat[3] = [0, 255, 0, 0];
        d.layers.push(TerrainLayer {
            name: "Rock".into(),
            ..Default::default()
        });
        let back = TerrainData::from_bytes(&d.to_bytes());
        assert_eq!(back.as_ref(), Ok(&d));
        assert!(TerrainData::from_bytes(b"nonsense").is_err());
        assert!(TerrainData::from_bytes(&d.to_bytes()[..60]).is_err());
    }

    /// A brush over the seam of two terrains raises both alike: the shared edge stays
    /// together, and the normals across it agree.
    #[test]
    fn brushes_over_seams_leave_no_seam() {
        let (a, b) = ("seam-a", "seam-b");
        let scene = tile_scene(&[(a, Vec3::ZERO), (b, Vec3::new(32.0, 0.0, 0.0))]);
        let set = TerrainSet::of(&scene);
        assert_eq!(set.tiles.len(), 2);
        let changed = set.apply(&Brush {
            center: Vec2::new(32.0, 16.0),
            radius: 6.0,
            falloff: 0.5,
            op: BrushOp::Raise(2.0),
        });
        assert_eq!(changed, [a.to_owned(), b.to_owned()]);
        let (da, db) = (snapshot(a), snapshot(b));
        let (Some(da), Some(db)) = (da, db) else {
            unreachable!("both are there");
        };
        for z in 0..33 {
            assert_eq!(da.height(32, z), db.height(0, z), "row {z}");
        }
        assert!(da.height(32, 16) > 1.9);
        // Smoothing across the seam keeps it closed too.
        set.apply(&Brush {
            center: Vec2::new(31.0, 16.0),
            radius: 5.0,
            falloff: 0.3,
            op: BrushOp::Smooth(1.0),
        });
        let (Some(da), Some(db)) = (snapshot(a), snapshot(b)) else {
            unreachable!();
        };
        for z in 0..33 {
            assert!((da.height(32, z) - db.height(0, z)).abs() < 1e-5);
        }
        let left = set.normal_at(31.999, 20.0);
        let right = set.normal_at(32.001, 20.0);
        assert!(left.zip(right).is_some_and(|(l, r)| l.dot(r) > 0.999));
        assert!(set.height_at(32.0, 16.0).is_some_and(|h| h > 1.0));
        assert!(set.height_at(100.0, 16.0).is_none(), "off the ground");
    }

    /// Flattening reaches a height in the world (terrains at different heights alike);
    /// painting raises a layer's share and lowers the others'.
    #[test]
    fn flattening_and_painting() {
        let g = "flat-a";
        let scene = tile_scene(&[(g, Vec3::new(0.0, 5.0, 0.0))]);
        let set = TerrainSet::of(&scene);
        set.apply(&Brush {
            center: Vec2::new(16.0, 16.0),
            radius: 4.0,
            falloff: 0.0,
            op: BrushOp::Flatten {
                height: 8.0,
                strength: 1.0,
            },
        });
        assert!(
            set.height_at(16.0, 16.0)
                .is_some_and(|h| (h - 8.0).abs() < 1e-4)
        );
        assert!(
            set.height_at(2.0, 2.0)
                .is_some_and(|h| (h - 5.0).abs() < 1e-4)
        );
        set.apply(&Brush {
            center: Vec2::new(16.0, 16.0),
            radius: 3.0,
            falloff: 0.0,
            op: BrushOp::Paint {
                layer: 2,
                strength: 1.0,
            },
        });
        let w = set.weights_at(16.0, 16.0);
        assert!(w.is_some_and(|w| w[2] > 0.99 && w[0] < 0.01), "{w:?}");
        assert!(set.weights_at(2.0, 2.0).is_some_and(|w| w[0] > 0.99));
    }

    /// A ray from above meets the ground where it is.
    #[test]
    fn rays_meet_the_ground() {
        let g = "ray-a";
        let scene = tile_scene(&[(g, Vec3::ZERO)]);
        edit(g, |d| d.heights.iter_mut().for_each(|h| *h = 3.0));
        let set = TerrainSet::of(&scene);
        let hit = set.raycast(
            Vec3::new(10.0, 20.0, 10.0),
            Vec3::new(0.2, -1.0, 0.1),
            100.0,
        );
        assert!(
            hit.is_some_and(|(p, _)| (p.y - 3.0).abs() < 0.01),
            "{:?}",
            hit.map(|h| h.0)
        );
        assert!(
            set.raycast(Vec3::new(10.0, 20.0, 10.0), Vec3::Y, 100.0)
                .is_none()
        );
        // Straight down, with no distance given (as scripts ask): the ground under it.
        let down = set.raycast(Vec3::new(10.0, 20.0, 10.0), Vec3::NEG_Y, f32::MAX);
        assert!(down.is_some_and(|(p, _)| (p.y - 3.0).abs() < 0.01));
        // Missing the terrain, with no distance given: no hit, and it ends.
        for (o, d) in [
            (Vec3::new(10.0, 20.0, 10.0), Vec3::new(1.0, 0.5, 0.0)),
            (Vec3::new(-50.0, 20.0, -50.0), Vec3::new(-1.0, -0.1, 0.0)),
            (Vec3::new(-50.0, 20.0, 10.0), Vec3::Y),
        ] {
            assert!(set.raycast(o, d, f32::MAX).is_none(), "{o} {d}");
        }
        // From far away, reaching it.
        let from = Vec3::new(-1000.0, 20.0, 10.0);
        let far = set.raycast(from, Vec3::new(8.0, 2.99, 10.0) - from, f32::MAX);
        assert!(
            far.is_some_and(|(p, _)| (p.y - 3.0).abs() < 0.01),
            "from afar: {:?}",
            far.map(|h| h.0)
        );
    }

    /// A heightmap's brightness becomes heights (its first row the far edge); resizing keeps
    /// the ground's shape.
    #[test]
    fn heightmaps_and_resizing() {
        let mut d = TerrainData::new(3, Vec3::new(10.0, 50.0, 10.0), 4);
        // White at the top row (the far edge, z = 10), black at the bottom.
        d.set_heightmap(&[1.0, 1.0, 0.0, 0.0], 2, 2);
        assert_eq!(d.height(0, 2), 50.0);
        assert_eq!(d.height(0, 0), 0.0);
        let r = d.resized(5);
        assert_eq!(r.resolution, 5);
        assert!((r.sample(Vec2::new(5.0, 5.0)) - 25.0).abs() < 1e-3);
    }
}
