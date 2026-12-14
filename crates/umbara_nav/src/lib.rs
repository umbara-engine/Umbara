//! Navigation: a navmesh baked from a scene's ground (what agents can walk on, as convex
//! polygons in tiles), paths across it (A* over the polygons, pulled straight through the
//! edges they cross), and agents that follow them, steering around each other.
//!
//! The mesh is cut into square tiles, each baked on its own: a tile under a moved obstacle
//! is baked again alone, and its neighbours joined to it again.

pub mod bake;
mod crowd;
mod query;

use glam::Vec3;

pub use bake::{MAX_CORNERS, NULL_AREA, Volume, WALKABLE};
pub use crowd::{Agent, AgentParams, AgentState, Crowd};
pub use query::{Path, Waypoint};

/// How a navmesh is baked: the agent it's for and how finely the ground is sampled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BakeSettings {
    /// The ground is sampled in cells this wide (meters). Smaller follows walls more closely
    /// and bakes slower; about half the agent's radius is a good start.
    pub cell_size: f32,
    /// And this tall.
    pub cell_height: f32,
    /// How far agents keep from walls.
    pub agent_radius: f32,
    /// The room agents need above the ground.
    pub agent_height: f32,
    /// The highest step agents climb.
    pub max_climb: f32,
    /// The steepest ground they walk, in degrees.
    pub max_slope: f32,
    /// Cells along a tile's side.
    pub tile_size: u32,
    /// Islands of fewer cells are dropped.
    pub min_region_area: u32,
    /// How far (in cells) a polygon's edge may stray from the walls it follows.
    pub max_edge_error: f32,
}

impl Default for BakeSettings {
    fn default() -> Self {
        BakeSettings {
            cell_size: 0.2,
            cell_height: 0.1,
            agent_radius: 0.4,
            agent_height: 1.8,
            max_climb: 0.4,
            max_slope: 45.0,
            tile_size: 64,
            min_region_area: 16,
            max_edge_error: 1.3,
        }
    }
}

/// What's past a polygon's edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolyEdge {
    Wall,
    /// Another polygon of the tile, sharing the edge.
    Poly(u16),
    /// The tile's side (0: -x, 1: +z, 2: +x, 3: -z): the next tile's polygons there.
    Side(u8),
    /// Other polygons of the tile, along part of the edge (they don't share its corners).
    Open,
}

/// A convex polygon (counter-clockwise seen from above, x right and z up), its corners'
/// indices into its tile's.
#[derive(Clone, Debug, PartialEq)]
pub struct Poly {
    pub verts: Vec<u16>,
    /// What's past each edge, from corner k to k + 1.
    pub edges: Vec<PolyEdge>,
    pub area: u8,
}

/// A baked tile's polygons.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TileData {
    pub verts: Vec<Vec3>,
    pub polys: Vec<Poly>,
    /// The ground's height in each of the tile's cells (`tile_size` a side, row by row):
    /// where `cells[k]..cells[k + 1]` of `heights` are cell k's walkable surfaces, lowest
    /// first. Polygons are flat between their corners; agents stand on these (up stairs).
    pub cells: Vec<u32>,
    pub heights: Vec<f32>,
}

/// A jump, a ladder, a gap: a way from one point of the mesh to another it isn't walked to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OffMeshLink {
    pub start: Vec3,
    pub end: Vec3,
    pub bidirectional: bool,
    /// The cost of crossing it per meter (1: as walking).
    pub cost: f32,
    /// Whose it is (an entity's id), told to agents crossing it.
    pub owner: u64,
}

/// What a navmesh is baked from: triangles of the world (in world space) and volumes that
/// change the ground under them.
#[derive(Clone, Debug, Default)]
pub struct Source {
    pub tris: Vec<[Vec3; 3]>,
    pub volumes: Vec<Volume>,
}

impl Source {
    fn bounds(&self) -> Option<(Vec3, Vec3)> {
        let mut it = self.tris.iter().flatten();
        let first = *it.next()?;
        Some(it.fold((first, first), |(lo, hi), &p| (lo.min(p), hi.max(p))))
    }
}

/// A polygon of a mesh: its tile, itself, and the tile's bake (a polygon of a tile baked
/// again isn't the same one).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PolyRef {
    pub tile: u32,
    pub poly: u32,
    pub salt: u32,
}

/// A way from a polygon to another: across part of an edge (`lo..hi` along it), or an
/// off-mesh link.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Link {
    pub to: PolyRef,
    /// The edge crossed (`u8::MAX` for an off-mesh link).
    pub edge: u8,
    pub lo: f32,
    pub hi: f32,
    pub offmesh: Option<u32>,
    /// An off-mesh link crossed from its end to its start.
    pub back: bool,
}

#[derive(Clone, Debug, Default)]
struct Tile {
    data: TileData,
    salt: u32,
    links: Vec<Vec<Link>>,
    /// Each polygon's bounds.
    bounds: Vec<(Vec3, Vec3)>,
}

impl Tile {
    fn new(data: TileData, salt: u32) -> Tile {
        let bounds = data
            .polys
            .iter()
            .map(|p| {
                let first = data.verts[p.verts[0] as usize];
                p.verts.iter().fold((first, first), |(lo, hi), &v| {
                    let v = data.verts[v as usize];
                    (lo.min(v), hi.max(v))
                })
            })
            .collect();
        Tile {
            links: vec![Vec::new(); data.polys.len()],
            data,
            salt,
            bounds,
        }
    }
}

/// A baked navmesh, its tiles joined.
#[derive(Clone, Debug, Default)]
pub struct NavMesh {
    pub settings: BakeSettings,
    /// Tile (0, 0)'s lowest corner.
    pub origin: Vec3,
    pub tiles_x: i32,
    pub tiles_z: i32,
    /// The heights it was baked between (tiles baked again use the same).
    pub y_range: (f32, f32),
    /// Each area's cost per meter (area 1 is plain ground, at 1).
    pub area_costs: Vec<f32>,
    links: Vec<OffMeshLink>,
    tiles: Vec<Tile>,
}

/// The triangles near each tile (by their bounds, with the tile's border around it).
fn bucket(
    tris: &[[Vec3; 3]],
    origin: Vec3,
    tile: f32,
    margin: f32,
    (nx, nz): (i32, i32),
) -> Vec<Vec<[Vec3; 3]>> {
    let mut out = vec![Vec::new(); (nx * nz) as usize];
    for t in tris {
        let lo = t[0].min(t[1]).min(t[2]) - origin - Vec3::splat(margin);
        let hi = t[0].max(t[1]).max(t[2]) - origin + Vec3::splat(margin);
        let x0 = ((lo.x / tile).floor() as i32).max(0);
        let z0 = ((lo.z / tile).floor() as i32).max(0);
        let x1 = ((hi.x / tile).floor() as i32).min(nx - 1);
        let z1 = ((hi.z / tile).floor() as i32).min(nz - 1);
        for z in z0..=z1 {
            for x in x0..=x1 {
                out[(x + z * nx) as usize].push(*t);
            }
        }
    }
    out
}

/// The most tiles a mesh has (along each side): a bake of more refuses.
pub const MAX_TILES: i32 = 256;

impl NavMesh {
    /// Bakes a navmesh from `src`, with these off-mesh links and areas' costs (`area_costs[a]`
    /// for area `a`; areas without one cost 1).
    pub fn bake(
        src: &Source,
        settings: BakeSettings,
        links: Vec<OffMeshLink>,
        area_costs: Vec<f32>,
    ) -> Result<NavMesh, String> {
        NavMesh::bake_with(src, settings, links, area_costs, &|_, _| true)
    }

    /// [`NavMesh::bake`], telling `progress` the tiles baked and the whole as it goes (from the
    /// threads baking them); when it returns false, the bake stops with an error.
    pub fn bake_with(
        src: &Source,
        settings: BakeSettings,
        links: Vec<OffMeshLink>,
        area_costs: Vec<f32>,
        progress: &(dyn Fn(usize, usize) -> bool + Sync),
    ) -> Result<NavMesh, String> {
        let (lo, hi) = src
            .bounds()
            .ok_or("there's nothing to bake the navmesh from")?;
        let tile = settings.cell_size * settings.tile_size as f32;
        if tile <= 0.0 {
            return Err("the navmesh's cells or tiles have no size".to_owned());
        }
        let tiles_x = (((hi.x - lo.x) / tile).ceil() as i32).max(1);
        let tiles_z = (((hi.z - lo.z) / tile).ceil() as i32).max(1);
        if tiles_x > MAX_TILES || tiles_z > MAX_TILES {
            return Err(format!(
                "the navmesh would have {tiles_x} × {tiles_z} tiles: larger cells or tiles make fewer (at most {MAX_TILES} along a side)"
            ));
        }
        let mut mesh = NavMesh {
            settings,
            origin: Vec3::new(lo.x, 0.0, lo.z),
            tiles_x,
            tiles_z,
            y_range: (lo.y, hi.y),
            area_costs,
            links,
            tiles: vec![Tile::default(); (tiles_x * tiles_z) as usize],
        };
        let all: Vec<(i32, i32)> = (0..tiles_z)
            .flat_map(|z| (0..tiles_x).map(move |x| (x, z)))
            .collect();
        if !mesh.rebake_with(src, &all, progress) {
            return Err("cancelled".to_owned());
        }
        Ok(mesh)
    }

    /// Bakes these tiles again from `src` (the world as it is now: obstacles moved), and
    /// joins them to their neighbours again.
    pub fn rebake(&mut self, src: &Source, tiles: &[(i32, i32)]) {
        self.rebake_with(src, tiles, &|_, _| true);
    }

    /// [`NavMesh::rebake`], telling `progress` the tiles baked and the whole. When it returns
    /// false the tiles left aren't baked and none changes: false is returned.
    fn rebake_with(
        &mut self,
        src: &Source,
        tiles: &[(i32, i32)],
        progress: &(dyn Fn(usize, usize) -> bool + Sync),
    ) -> bool {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        let s = self.settings;
        let tile = s.cell_size * s.tile_size as f32;
        let margin = (s.agent_radius / s.cell_size).ceil() * s.cell_size + 4.0 * s.cell_size;
        let buckets = bucket(
            &src.tris,
            self.origin,
            tile,
            margin,
            (self.tiles_x, self.tiles_z),
        );
        let tiles: Vec<(i32, i32)> = tiles
            .iter()
            .copied()
            .filter(|&(x, z)| x >= 0 && z >= 0 && x < self.tiles_x && z < self.tiles_z)
            .collect();
        let origin = self.origin;
        let y = self.y_range;
        let nx = self.tiles_x;
        let (done, stopped) = (AtomicUsize::new(0), AtomicBool::new(false));
        let one = |&(x, z): &(i32, i32)| {
            if stopped.load(Ordering::Relaxed) {
                return TileData::default();
            }
            let data = bake::bake_tile(
                &s,
                origin,
                (x, z),
                y,
                &buckets[(x + z * nx) as usize],
                &src.volumes,
            );
            if !progress(done.fetch_add(1, Ordering::Relaxed) + 1, tiles.len()) {
                stopped.store(true, Ordering::Relaxed);
            }
            data
        };
        #[cfg(not(target_arch = "wasm32"))]
        let baked: Vec<TileData> = {
            use rayon::prelude::*;
            tiles.par_iter().map(one).collect()
        };
        #[cfg(target_arch = "wasm32")]
        let baked: Vec<TileData> = tiles.iter().map(one).collect();
        if stopped.load(Ordering::Relaxed) {
            return false;
        }
        let mut touched = Vec::new();
        for (&(x, z), data) in tiles.iter().zip(baked) {
            let k = (x + z * nx) as usize;
            let salt = self.tiles[k].salt.wrapping_add(1);
            self.tiles[k] = Tile::new(data, salt);
            touched.push((x, z));
        }
        self.relink(&touched);
        true
    }

    /// Puts tiles baked elsewhere in (as read from a file).
    fn with_tiles(mut self, tiles: Vec<TileData>) -> NavMesh {
        self.tiles = tiles.into_iter().map(|t| Tile::new(t, 1)).collect();
        let all: Vec<(i32, i32)> = (0..self.tiles_z)
            .flat_map(|z| (0..self.tiles_x).map(move |x| (x, z)))
            .collect();
        self.relink(&all);
        self
    }

    pub fn tile_count(&self) -> usize {
        self.tiles.len()
    }

    /// A tile's polygons.
    pub fn tile(&self, k: usize) -> Option<&TileData> {
        self.tiles.get(k).map(|t| &t.data)
    }

    pub fn poly_count(&self) -> usize {
        self.tiles.iter().map(|t| t.data.polys.len()).sum()
    }

    pub fn offmesh_links(&self) -> &[OffMeshLink] {
        &self.links
    }

    /// The tiles a box overlaps (on the ground).
    pub fn tiles_in(&self, lo: Vec3, hi: Vec3) -> Vec<(i32, i32)> {
        let tile = self.settings.cell_size * self.settings.tile_size as f32;
        let x0 = (((lo.x - self.origin.x) / tile).floor() as i32).max(0);
        let z0 = (((lo.z - self.origin.z) / tile).floor() as i32).max(0);
        let x1 = (((hi.x - self.origin.x) / tile).floor() as i32).min(self.tiles_x - 1);
        let z1 = (((hi.z - self.origin.z) / tile).floor() as i32).min(self.tiles_z - 1);
        (z0..=z1)
            .flat_map(|z| (x0..=x1).map(move |x| (x, z)))
            .collect()
    }

    pub fn is_valid(&self, r: PolyRef) -> bool {
        self.tiles
            .get(r.tile as usize)
            .is_some_and(|t| t.salt == r.salt && (r.poly as usize) < t.data.polys.len())
    }

    fn poly(&self, r: PolyRef) -> Option<(&TileData, &Poly)> {
        let t = self.tiles.get(r.tile as usize)?;
        if t.salt != r.salt {
            return None;
        }
        Some((&t.data, t.data.polys.get(r.poly as usize)?))
    }

    /// A polygon's corners, in the world.
    pub fn poly_verts(&self, r: PolyRef) -> Vec<Vec3> {
        self.poly(r)
            .map(|(t, p)| p.verts.iter().map(|&v| t.verts[v as usize]).collect())
            .unwrap_or_default()
    }

    pub fn poly_area(&self, r: PolyRef) -> u8 {
        self.poly(r).map_or(NULL_AREA, |(_, p)| p.area)
    }

    fn links_of(&self, r: PolyRef) -> &[Link] {
        self.tiles
            .get(r.tile as usize)
            .filter(|t| t.salt == r.salt)
            .and_then(|t| t.links.get(r.poly as usize))
            .map_or(&[], Vec::as_slice)
    }

    fn cost_of(&self, area: u8) -> f32 {
        self.area_costs
            .get(area as usize)
            .copied()
            .filter(|c| *c > 0.0)
            .unwrap_or(1.0)
    }

    fn tile_ref(&self, k: usize, poly: usize) -> PolyRef {
        PolyRef {
            tile: k as u32,
            poly: poly as u32,
            salt: self.tiles[k].salt,
        }
    }

    /// Joins these tiles' polygons to each other and to their neighbours', and the off-mesh
    /// links to the polygons at their ends.
    fn relink(&mut self, tiles: &[(i32, i32)]) {
        let nx = self.tiles_x;
        let mut redo: Vec<(i32, i32)> = Vec::new();
        for &(x, z) in tiles {
            for (dx, dz) in [(0, 0), (-1, 0), (1, 0), (0, -1), (0, 1)] {
                let t = (x + dx, z + dz);
                if t.0 >= 0 && t.1 >= 0 && t.0 < nx && t.1 < self.tiles_z && !redo.contains(&t) {
                    redo.push(t);
                }
            }
        }
        let tol = self.settings.max_climb + self.settings.cell_height * 2.0;
        for &(x, z) in &redo {
            let k = (x + z * nx) as usize;
            let mut all = Vec::new();
            let tile = &self.tiles[k];
            for (p, poly) in tile.data.polys.iter().enumerate() {
                let mut links = Vec::new();
                let n = poly.verts.len();
                for (e, edge) in poly.edges.iter().enumerate() {
                    let a0 = tile.data.verts[poly.verts[e] as usize];
                    let a1 = tile.data.verts[poly.verts[(e + 1) % n] as usize];
                    let along = |other: usize, side: Option<u8>, links: &mut Vec<Link>| {
                        let ot = &self.tiles[other];
                        for (q, op) in ot.data.polys.iter().enumerate() {
                            if other == k && q == p {
                                continue;
                            }
                            let m = op.verts.len();
                            for (f, oe) in op.edges.iter().enumerate() {
                                let fits = match (side, oe) {
                                    (Some(s), PolyEdge::Side(os)) => *os == (s + 2) % 4,
                                    (None, PolyEdge::Open) => true,
                                    _ => false,
                                };
                                if !fits {
                                    continue;
                                }
                                let b0 = ot.data.verts[op.verts[f] as usize];
                                let b1 = ot.data.verts[op.verts[(f + 1) % m] as usize];
                                if let Some((lo, hi)) = overlap(a0, a1, b0, b1, tol) {
                                    links.push(Link {
                                        to: PolyRef {
                                            tile: other as u32,
                                            poly: q as u32,
                                            salt: ot.salt,
                                        },
                                        edge: e as u8,
                                        lo,
                                        hi,
                                        offmesh: None,
                                        back: false,
                                    });
                                }
                            }
                        }
                    };
                    match *edge {
                        PolyEdge::Wall => {}
                        PolyEdge::Poly(q) => links.push(Link {
                            to: PolyRef {
                                tile: k as u32,
                                poly: q as u32,
                                salt: tile.salt,
                            },
                            edge: e as u8,
                            lo: 0.0,
                            hi: 1.0,
                            offmesh: None,
                            back: false,
                        }),
                        PolyEdge::Open => along(k, None, &mut links),
                        PolyEdge::Side(s) => {
                            let (dx, dz) = [(-1, 0), (0, 1), (1, 0), (0, -1)][s as usize % 4];
                            let (ox, oz) = (x + dx, z + dz);
                            if ox >= 0 && oz >= 0 && ox < nx && oz < self.tiles_z {
                                along((ox + oz * nx) as usize, Some(s), &mut links);
                            }
                        }
                    }
                }
                all.push(links);
            }
            self.tiles[k].links = all;
        }
        self.link_offmesh();
    }

    /// Off-mesh links joined to the polygons at their ends (again: tiles may have changed).
    fn link_offmesh(&mut self) {
        for t in &mut self.tiles {
            for l in &mut t.links {
                l.retain(|l| l.offmesh.is_none());
            }
        }
        let reach = Vec3::new(
            self.settings.agent_radius * 2.0 + self.settings.cell_size,
            self.settings.agent_height * 0.5 + self.settings.max_climb,
            self.settings.agent_radius * 2.0 + self.settings.cell_size,
        );
        for (i, l) in self.links.clone().iter().enumerate() {
            let (Some((a, _)), Some((b, _))) =
                (self.nearest(l.start, reach), self.nearest(l.end, reach))
            else {
                continue;
            };
            let mut add = |from: PolyRef, to: PolyRef, back: bool| {
                if let Some(v) = self.tiles[from.tile as usize]
                    .links
                    .get_mut(from.poly as usize)
                {
                    v.push(Link {
                        to,
                        edge: u8::MAX,
                        lo: 0.0,
                        hi: 1.0,
                        offmesh: Some(i as u32),
                        back,
                    });
                }
            };
            add(a, b, false);
            if l.bidirectional {
                add(b, a, true);
            }
        }
    }

    /// Replaces the off-mesh links.
    pub fn set_offmesh_links(&mut self, links: Vec<OffMeshLink>) {
        self.links = links;
        self.link_offmesh();
    }
}

/// Where edge b (running the other way) lies along edge a, on the ground: the part of a it
/// covers (0..1), if they're on one line, overlap, and are within `tol` of each other's
/// height there.
fn overlap(a0: Vec3, a1: Vec3, b0: Vec3, b1: Vec3, tol: f32) -> Option<(f32, f32)> {
    let d = glam::Vec2::new(a1.x - a0.x, a1.z - a0.z);
    let len2 = d.length_squared();
    if len2 < 1e-8 {
        return None;
    }
    let off = |p: Vec3| {
        let q = glam::Vec2::new(p.x - a0.x, p.z - a0.z);
        (d.perp_dot(q) / len2.sqrt(), d.dot(q) / len2)
    };
    let (o0, t0) = off(b0);
    let (o1, t1) = off(b1);
    if o0.abs() > 0.02 || o1.abs() > 0.02 || t1 >= t0 {
        return None;
    }
    let (lo, hi) = (t1.max(0.0), t0.min(1.0));
    if (hi - lo) * len2.sqrt() < 0.01 {
        return None;
    }
    // Heights at the middle of the overlap.
    let mid = (lo + hi) * 0.5;
    let ya = a0.y + (a1.y - a0.y) * mid;
    let s = if (t0 - t1).abs() > 1e-6 {
        (mid - t1) / (t0 - t1)
    } else {
        0.0
    };
    let yb = b1.y + (b0.y - b1.y) * s;
    ((ya - yb).abs() <= tol).then_some((lo, hi))
}

// ---- Files ----

const MAGIC: &[u8; 4] = b"UNAV";
const VERSION: u32 = 2;

/// Heights are written as steps up from the bottom of what was baked: a sixteenth of a cell's
/// height, or more over very tall levels (what 16 bits hold).
fn height_steps(y_range: (f32, f32), cell_height: f32) -> (f32, f32) {
    let base = y_range.0 - cell_height * 2.0;
    let span = (y_range.1 - y_range.0) + cell_height * 4.0;
    (base, (span / 65000.0).max(cell_height / 16.0).max(1e-4))
}

fn edge_code(e: PolyEdge) -> u16 {
    match e {
        PolyEdge::Wall => 0xffff,
        PolyEdge::Open => 0xfffe,
        PolyEdge::Side(s) => 0xfff0 + s as u16,
        PolyEdge::Poly(p) => p,
    }
}

fn edge_of(c: u16) -> PolyEdge {
    match c {
        0xffff => PolyEdge::Wall,
        0xfffe => PolyEdge::Open,
        0xfff0..=0xfff3 => PolyEdge::Side((c - 0xfff0) as u8),
        p => PolyEdge::Poly(p),
    }
}

impl NavMesh {
    /// The mesh as a `.unav` file's bytes.
    fn height_steps(&self) -> (f32, f32) {
        height_steps(self.y_range, self.settings.cell_height)
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        let f = |out: &mut Vec<u8>, v: f32| out.extend_from_slice(&v.to_le_bytes());
        let u = |out: &mut Vec<u8>, v: u32| out.extend_from_slice(&v.to_le_bytes());
        let v3 = |out: &mut Vec<u8>, v: Vec3| {
            for c in v.to_array() {
                out.extend_from_slice(&c.to_le_bytes());
            }
        };
        u(&mut out, VERSION);
        let s = &self.settings;
        for v in [
            s.cell_size,
            s.cell_height,
            s.agent_radius,
            s.agent_height,
            s.max_climb,
            s.max_slope,
            s.max_edge_error,
        ] {
            f(&mut out, v);
        }
        u(&mut out, s.tile_size);
        u(&mut out, s.min_region_area);
        v3(&mut out, self.origin);
        u(&mut out, self.tiles_x as u32);
        u(&mut out, self.tiles_z as u32);
        f(&mut out, self.y_range.0);
        f(&mut out, self.y_range.1);
        u(&mut out, self.area_costs.len() as u32);
        for &c in &self.area_costs {
            f(&mut out, c);
        }
        u(&mut out, self.links.len() as u32);
        for l in &self.links {
            v3(&mut out, l.start);
            v3(&mut out, l.end);
            u(&mut out, l.bidirectional as u32);
            f(&mut out, l.cost);
            out.extend_from_slice(&l.owner.to_le_bytes());
        }
        for t in &self.tiles {
            u(&mut out, t.data.verts.len() as u32);
            for &v in &t.data.verts {
                v3(&mut out, v);
            }
            u(&mut out, t.data.polys.len() as u32);
            for p in &t.data.polys {
                out.push(p.verts.len() as u8);
                out.push(p.area);
                for &v in &p.verts {
                    out.extend_from_slice(&v.to_le_bytes());
                }
                for &e in &p.edges {
                    out.extend_from_slice(&edge_code(e).to_le_bytes());
                }
            }
            // The heights: how many in each cell, then all of them.
            let cells = t.data.cells.len().saturating_sub(1);
            u(&mut out, cells as u32);
            for w in t.data.cells.windows(2) {
                out.push((w[1] - w[0]).min(255) as u8);
            }
            let (base, step) = self.height_steps();
            for w in t.data.cells.windows(2) {
                for &h in &t.data.heights[w[0] as usize..(w[0] + (w[1] - w[0]).min(255)) as usize] {
                    let q = ((h - base) / step).round().clamp(0.0, 65535.0) as u16;
                    out.extend_from_slice(&q.to_le_bytes());
                }
            }
        }
        out
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<NavMesh, String> {
        struct R<'a>(&'a [u8]);
        impl R<'_> {
            fn take<const N: usize>(&mut self) -> Result<[u8; N], String> {
                let (head, rest) = self
                    .0
                    .split_first_chunk::<N>()
                    .ok_or("the navmesh is cut short")?;
                self.0 = rest;
                Ok(*head)
            }
            fn u32(&mut self) -> Result<u32, String> {
                self.take::<4>().map(u32::from_le_bytes)
            }
            fn u16(&mut self) -> Result<u16, String> {
                self.take::<2>().map(u16::from_le_bytes)
            }
            fn u8(&mut self) -> Result<u8, String> {
                self.take::<1>().map(|b| b[0])
            }
            fn f32(&mut self) -> Result<f32, String> {
                self.take::<4>().map(f32::from_le_bytes)
            }
            fn v3(&mut self) -> Result<Vec3, String> {
                Ok(Vec3::new(self.f32()?, self.f32()?, self.f32()?))
            }
        }
        let mut r = R(bytes);
        if &r.take::<4>()? != MAGIC {
            return Err("not a navmesh".to_owned());
        }
        let version = r.u32()?;
        if version != VERSION {
            return Err(format!("a navmesh of version {version}: bake it again"));
        }
        let settings = BakeSettings {
            cell_size: r.f32()?,
            cell_height: r.f32()?,
            agent_radius: r.f32()?,
            agent_height: r.f32()?,
            max_climb: r.f32()?,
            max_slope: r.f32()?,
            max_edge_error: r.f32()?,
            tile_size: r.u32()?,
            min_region_area: r.u32()?,
        };
        let origin = r.v3()?;
        let tiles_x = r.u32()? as i32;
        let tiles_z = r.u32()? as i32;
        if !(1..=MAX_TILES).contains(&tiles_x) || !(1..=MAX_TILES).contains(&tiles_z) {
            return Err("the navmesh's tiles are out of range".to_owned());
        }
        let y_range = (r.f32()?, r.f32()?);
        let n = r.u32()? as usize;
        let area_costs = (0..n.min(256)).map(|_| r.f32()).collect::<Result<_, _>>()?;
        let n = r.u32()? as usize;
        let mut links = Vec::new();
        for _ in 0..n.min(1 << 16) {
            links.push(OffMeshLink {
                start: r.v3()?,
                end: r.v3()?,
                bidirectional: r.u32()? != 0,
                cost: r.f32()?,
                owner: r.take::<8>().map(u64::from_le_bytes)?,
            });
        }
        let steps = height_steps(y_range, settings.cell_height);
        let mut tiles = Vec::new();
        for _ in 0..tiles_x * tiles_z {
            let nv = r.u32()? as usize;
            let verts = (0..nv).map(|_| r.v3()).collect::<Result<Vec<_>, _>>()?;
            let np = r.u32()? as usize;
            let mut polys = Vec::with_capacity(np.min(1 << 16));
            for _ in 0..np {
                let m = r.u8()? as usize;
                let area = r.u8()?;
                let vs = (0..m).map(|_| r.u16()).collect::<Result<Vec<_>, _>>()?;
                let edges = (0..m)
                    .map(|_| r.u16().map(edge_of))
                    .collect::<Result<Vec<_>, _>>()?;
                if m < 3 || vs.iter().any(|&v| v as usize >= nv) {
                    return Err("a navmesh polygon is broken".to_owned());
                }
                if edges
                    .iter()
                    .any(|e| matches!(e, PolyEdge::Poly(p) if *p as usize >= np))
                {
                    return Err("a navmesh polygon's neighbour is missing".to_owned());
                }
                polys.push(Poly {
                    verts: vs,
                    edges,
                    area,
                });
            }
            let nc = r.u32()? as usize;
            if nc > 1 << 20 {
                return Err("a navmesh tile is too big".to_owned());
            }
            let counts = (0..nc).map(|_| r.u8()).collect::<Result<Vec<_>, _>>()?;
            let mut cells = Vec::with_capacity(nc + 1);
            let mut total = 0u32;
            cells.push(0);
            for c in counts {
                total += u32::from(c);
                cells.push(total);
            }
            let (base, step) = steps;
            let heights = (0..total)
                .map(|_| r.u16().map(|q| base + f32::from(q) * step))
                .collect::<Result<Vec<_>, _>>()?;
            if nc == 0 {
                cells.clear();
            }
            tiles.push(TileData {
                verts,
                polys,
                cells,
                heights,
            });
        }
        let mesh = NavMesh {
            settings,
            origin,
            tiles_x,
            tiles_z,
            y_range,
            area_costs,
            links,
            tiles: Vec::new(),
        };
        Ok(mesh.with_tiles(tiles))
    }
}

#[cfg(test)]
mod tests;
