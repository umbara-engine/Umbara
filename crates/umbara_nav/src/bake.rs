//! Baking a tile of navmesh from triangles, the way Recast does it:
//!
//! 1. The triangles are cut into columns of cells (`cell_size` across, `cell_height` tall) and
//!    each column keeps the spans of solid they fill; a span whose top is gentle enough to
//!    stand on is walkable.
//! 2. Spans are filtered: a kerb low enough to step over stays walkable, a ledge's edge and a
//!    floor without room above it for an agent aren't.
//! 3. The open space over each walkable span is kept (its floor and how much room there is),
//!    joined to its neighbours' where an agent can step between them.
//! 4. The walkable area is eroded by the agent's radius, so a path along it never brings an
//!    agent's side into a wall.
//! 5. It's split into regions, each a run of cells per row (monotone: no holes), and each
//!    region's outline is traced, simplified, cut into triangles and those merged into convex
//!    polygons.
//!
//! A tile is baked with a border of cells around it (what's near its edge erodes as it would
//! with its neighbour there), polygons stop exactly at its edges, and neighbours are joined
//! where their edges meet.

use glam::{Mat4, Vec3};

use crate::{BakeSettings, Poly, PolyEdge, TileData};

/// Not walkable.
pub const NULL_AREA: u8 = 0;
/// Walkable, at the cost of 1.
pub const WALKABLE: u8 = 1;

/// A volume that changes what's under it: a box (`to_local` takes the world into a box of
/// -0.5..0.5) that makes the ground in it unwalkable (`area` 0) or of another area.
#[derive(Clone, Copy, Debug)]
pub struct Volume {
    pub to_local: Mat4,
    pub area: u8,
}

impl Volume {
    fn contains(&self, p: Vec3) -> bool {
        let l = self.to_local.transform_point3(p);
        l.abs().max_element() <= 0.5
    }
}

#[derive(Clone, Copy, Debug)]
struct Span {
    smin: u16,
    smax: u16,
    area: u8,
}

/// The solid in each column of cells.
struct Heightfield {
    w: i32,
    h: i32,
    cols: Vec<Vec<Span>>,
}

impl Heightfield {
    fn add_span(&mut self, x: i32, z: i32, smin: u16, smax: u16, area: u8, merge: i32) {
        let col = &mut self.cols[(x + z * self.w) as usize];
        let mut s = Span { smin, smax, area };
        let mut i = 0;
        while i < col.len() {
            let cur = col[i];
            if cur.smin > s.smax {
                break;
            }
            if cur.smax < s.smin {
                i += 1;
                continue;
            }
            s.smin = s.smin.min(cur.smin);
            s.smax = s.smax.max(cur.smax);
            if (s.smax as i32 - cur.smax as i32).abs() <= merge {
                s.area = s.area.max(cur.area);
            }
            col.remove(i);
        }
        col.insert(i, s);
    }
}

/// The polygon `poly` cut by the plane `axis = at`: the part below it, the part above.
fn divide(poly: &[Vec3], at: f32, axis: usize) -> (Vec<Vec3>, Vec<Vec3>) {
    let mut below = Vec::with_capacity(poly.len() + 2);
    let mut above = Vec::with_capacity(poly.len() + 2);
    let n = poly.len();
    let d: Vec<f32> = poly.iter().map(|p| at - p[axis]).collect();
    for i in 0..n {
        let j = (i + n - 1) % n;
        let (a, b) = (d[j] >= 0.0, d[i] >= 0.0);
        if a != b {
            let s = d[j] / (d[j] - d[i]);
            let p = poly[j] + (poly[i] - poly[j]) * s;
            below.push(p);
            above.push(p);
        }
        if d[i] > 0.0 {
            below.push(poly[i]);
        } else if d[i] < 0.0 {
            above.push(poly[i]);
        } else {
            below.push(poly[i]);
            above.push(poly[i]);
        }
    }
    (below, above)
}

struct Grid {
    bmin: Vec3,
    cs: f32,
    ch: f32,
}

fn rasterize(hf: &mut Heightfield, g: &Grid, tri: &[Vec3; 3], area: u8, merge: i32, top: f32) {
    let by = top - g.bmin.y;
    let tmin = tri[0].min(tri[1]).min(tri[2]);
    let tmax = tri[0].max(tri[1]).max(tri[2]);
    let w = hf.w as f32 * g.cs;
    let d = hf.h as f32 * g.cs;
    if tmax.x < g.bmin.x || tmax.z < g.bmin.z || tmin.x > g.bmin.x + w || tmin.z > g.bmin.z + d {
        return;
    }
    if tmax.y < g.bmin.y || tmin.y > top {
        return;
    }
    let z0 = (((tmin.z - g.bmin.z) / g.cs).floor() as i32).clamp(-1, hf.h - 1);
    let z1 = (((tmax.z - g.bmin.z) / g.cs).floor() as i32).clamp(0, hf.h - 1);
    let mut rest: Vec<Vec3> = tri.to_vec();
    for z in z0..=z1 {
        let cz = g.bmin.z + (z + 1) as f32 * g.cs;
        let (row, after) = divide(&rest, cz, 2);
        rest = after;
        if row.len() < 3 || z < 0 {
            continue;
        }
        let (mut rx0, mut rx1) = (row[0].x, row[0].x);
        for p in &row {
            rx0 = rx0.min(p.x);
            rx1 = rx1.max(p.x);
        }
        let x0 = (((rx0 - g.bmin.x) / g.cs).floor() as i32).clamp(-1, hf.w - 1);
        let x1 = (((rx1 - g.bmin.x) / g.cs).floor() as i32).clamp(0, hf.w - 1);
        let mut rrest = row;
        for x in x0..=x1 {
            let cx = g.bmin.x + (x + 1) as f32 * g.cs;
            let (cell, after) = divide(&rrest, cx, 0);
            rrest = after;
            if cell.len() < 3 || x < 0 {
                continue;
            }
            let (mut lo, mut hi) = (cell[0].y, cell[0].y);
            for p in &cell {
                lo = lo.min(p.y);
                hi = hi.max(p.y);
            }
            let (lo, hi) = (lo - g.bmin.y, hi - g.bmin.y);
            if hi < 0.0 || lo > by {
                continue;
            }
            let lo = lo.max(0.0);
            let hi = hi.min(by);
            // Spans past the top cell are squeezed into it (a scene over 6,500 m tall at
            // 0.1 m cells): the bottom kept below the top, so a span is never empty.
            let max = u16::MAX as f32 - 1.0;
            let smin = (lo / g.ch).floor().clamp(0.0, max - 1.0) as u16;
            let smax = (hi / g.ch).ceil().max(smin as f32 + 1.0).min(max) as u16;
            hf.add_span(x, z, smin, smax, area, merge);
        }
    }
}

const DX: [i32; 4] = [-1, 0, 1, 0];
const DZ: [i32; 4] = [0, 1, 0, -1];
const NONE: u32 = u32::MAX;
const BORDER: u16 = 0x8000;

/// The open space over the walkable spans.
struct Compact {
    w: i32,
    h: i32,
    /// Each column's first span and how many.
    cells: Vec<(u32, u32)>,
    y: Vec<u16>,
    room: Vec<u16>,
    area: Vec<u8>,
    con: Vec<[u32; 4]>,
    reg: Vec<u16>,
}

impl Compact {
    fn col(&self, x: i32, z: i32) -> std::ops::Range<usize> {
        let (i, n) = self.cells[(x + z * self.w) as usize];
        i as usize..(i + n) as usize
    }
}

/// Bakes one tile: `tri` are the world's triangles near it with whether each is walkable
/// ground (steepness is judged here), `volumes` change the ground under them.
pub(crate) fn bake_tile(
    s: &BakeSettings,
    origin: Vec3,
    (tx, tz): (i32, i32),
    (y_lo, y_hi): (f32, f32),
    tris: &[[Vec3; 3]],
    volumes: &[Volume],
) -> TileData {
    let cs = s.cell_size.max(0.01);
    let ch = s.cell_height.max(0.01);
    let ts = s.tile_size.max(8) as i32;
    let radius = (s.agent_radius / cs).ceil() as i32;
    let height = (s.agent_height / ch).ceil() as i32;
    let climb = (s.max_climb / ch).floor() as i32;
    let border = radius + 3;
    let w = ts + border * 2;
    let bmin = Vec3::new(
        origin.x + (tx * ts - border) as f32 * cs,
        y_lo - ch,
        origin.z + (tz * ts - border) as f32 * cs,
    );
    let g = Grid { bmin, cs, ch };
    let mut hf = Heightfield {
        w,
        h: w,
        cols: vec![Vec::new(); (w * w) as usize],
    };
    let slope = s.max_slope.to_radians().cos();
    for t in tris {
        let n = (t[1] - t[0]).cross(t[2] - t[0]).normalize_or_zero();
        let area = if n.y > slope { WALKABLE } else { NULL_AREA };
        rasterize(&mut hf, &g, t, area, climb, y_hi + s.agent_height);
    }
    low_hanging(&mut hf, climb);
    ledges(&mut hf, height, climb);
    low_room(&mut hf, height);
    // Volumes that make the ground unwalkable act before erosion: agents keep their radius
    // from them as from walls.
    for col in 0..hf.cols.len() {
        let (x, z) = (col as i32 % w, col as i32 / w);
        for sp in hf.cols[col].iter_mut() {
            if sp.area == NULL_AREA {
                continue;
            }
            let p = g.bmin
                + Vec3::new(
                    (x as f32 + 0.5) * cs,
                    sp.smax as f32 * ch,
                    (z as f32 + 0.5) * cs,
                );
            for v in volumes {
                if v.area == NULL_AREA && v.contains(p) {
                    sp.area = NULL_AREA;
                }
            }
        }
    }
    let mut c = compact(&hf, height, climb);
    erode(&mut c, radius);
    for z in 0..w {
        for x in 0..w {
            for i in c.col(x, z) {
                if c.area[i] == NULL_AREA {
                    continue;
                }
                let p = g.bmin
                    + Vec3::new(
                        (x as f32 + 0.5) * cs,
                        c.y[i] as f32 * ch,
                        (z as f32 + 0.5) * cs,
                    );
                for v in volumes {
                    if v.area != NULL_AREA && v.contains(p) {
                        c.area[i] = v.area;
                    }
                }
            }
        }
    }
    regions(&mut c, border, s.min_region_area as i32);
    let contours = contours(&c, s.max_edge_error.max(0.1));
    let mut tile = polygons(&contours, &g, border, ts, (tx, tz), origin, s);
    onto_the_ground(&mut tile, tris, ch, s.max_climb.max(ch * 2.0));
    if !tile.polys.is_empty() {
        heights(&mut tile, &c, &g, border, ts, tris, slope);
    }
    tile
}

/// Each cell's walkable surfaces' heights, from the triangles under the cell's centre where
/// they're there (a span's top is only to a cell's height).
fn heights(
    tile: &mut TileData,
    c: &Compact,
    g: &Grid,
    border: i32,
    ts: i32,
    tris: &[[Vec3; 3]],
    slope: f32,
) {
    let kept = |i: usize| c.area[i] != NULL_AREA && c.reg[i] != 0 && c.reg[i] & BORDER == 0;
    let mut exact = vec![f32::NAN; c.y.len()];
    let (lo, hi) = (border, border + ts - 1);
    for t in tris {
        let n = (t[1] - t[0]).cross(t[2] - t[0]).normalize_or_zero();
        if n.y <= slope {
            continue;
        }
        let tmin = t[0].min(t[1]).min(t[2]);
        let tmax = t[0].max(t[1]).max(t[2]);
        // The cells whose centres are over the triangle's bounds.
        let first = |v: f32, o: f32| ((v - o) / g.cs - 0.5).ceil() as i32;
        let last = |v: f32, o: f32| ((v - o) / g.cs - 0.5).floor() as i32;
        let (x0, x1) = (
            first(tmin.x, g.bmin.x).max(lo),
            last(tmax.x, g.bmin.x).min(hi),
        );
        let (z0, z1) = (
            first(tmin.z, g.bmin.z).max(lo),
            last(tmax.z, g.bmin.z).min(hi),
        );
        for z in z0..=z1 {
            for x in x0..=x1 {
                let (cx, cz) = (
                    g.bmin.x + (x as f32 + 0.5) * g.cs,
                    g.bmin.z + (z as f32 + 0.5) * g.cs,
                );
                let Some(h) = height_in(t, cx, cz) else {
                    continue;
                };
                for i in c.col(x, z) {
                    let top = g.bmin.y + c.y[i] as f32 * g.ch;
                    if kept(i) && h <= top + 1e-3 && h >= top - g.ch - 1e-3 {
                        exact[i] = if exact[i].is_nan() {
                            h
                        } else {
                            exact[i].max(h)
                        };
                    }
                }
            }
        }
    }
    let mut cells = Vec::with_capacity((ts * ts + 1) as usize);
    let mut heights = Vec::new();
    cells.push(0);
    for z in 0..ts {
        for x in 0..ts {
            for i in c.col(x + border, z + border) {
                if kept(i) {
                    let top = g.bmin.y + c.y[i] as f32 * g.ch;
                    heights.push(if exact[i].is_nan() {
                        top - g.ch * 0.5
                    } else {
                        exact[i]
                    });
                }
            }
            cells.push(heights.len() as u32);
        }
    }
    tile.cells = cells;
    tile.heights = heights;
}

/// Corners put back down on the triangles they were baked from: a span's top is rounded up
/// to its cell, and a corner takes the highest of the cells round it (on a slope, higher
/// than the ground under it), so agents would hover. The highest ground within a step below
/// is taken.
fn onto_the_ground(tile: &mut TileData, tris: &[[Vec3; 3]], ch: f32, below: f32) {
    for v in &mut tile.verts {
        let (lo, hi) = (v.y - below, v.y + ch * 0.25);
        let mut best: Option<f32> = None;
        for t in tris {
            let (min_x, max_x) = (
                t[0].x.min(t[1].x).min(t[2].x),
                t[0].x.max(t[1].x).max(t[2].x),
            );
            let (min_z, max_z) = (
                t[0].z.min(t[1].z).min(t[2].z),
                t[0].z.max(t[1].z).max(t[2].z),
            );
            if v.x < min_x - 1e-4 || v.x > max_x + 1e-4 || v.z < min_z - 1e-4 || v.z > max_z + 1e-4
            {
                continue;
            }
            if let Some(y) = height_in(t, v.x, v.z)
                && y >= lo
                && y <= hi
                && best.is_none_or(|b| y > b)
            {
                best = Some(y);
            }
        }
        if let Some(y) = best {
            v.y = y;
        }
    }
}

/// The height of triangle `t` at (`x`, `z`), if it's over or under that point.
fn height_in(t: &[Vec3; 3], x: f32, z: f32) -> Option<f32> {
    let (a, b, c) = (t[0], t[1], t[2]);
    let d = (b.z - c.z) * (a.x - c.x) + (c.x - b.x) * (a.z - c.z);
    if d.abs() < 1e-9 {
        return None;
    }
    let u = ((b.z - c.z) * (x - c.x) + (c.x - b.x) * (z - c.z)) / d;
    let w = ((c.z - a.z) * (x - c.x) + (a.x - c.x) * (z - c.z)) / d;
    let e = 1e-4;
    (u >= -e && w >= -e && u + w <= 1.0 + e).then_some(u * a.y + w * b.y + (1.0 - u - w) * c.y)
}

/// A kerb (unwalkable span) low enough to step onto from walkable ground stays walkable.
fn low_hanging(hf: &mut Heightfield, climb: i32) {
    for col in &mut hf.cols {
        let mut prev: Option<(bool, u8, u16)> = None;
        for sp in col.iter_mut() {
            let walkable = sp.area != NULL_AREA;
            if let Some((true, area, smax)) = prev
                && !walkable
                && (sp.smax as i32 - smax as i32).abs() <= climb
            {
                sp.area = area;
            }
            prev = Some((walkable, sp.area, sp.smax));
        }
    }
}

/// The edge of a drop (one an agent can't step down) isn't walkable, nor ground that falls
/// away too steeply across its neighbours.
fn ledges(hf: &mut Heightfield, height: i32, climb: i32) {
    let (w, h) = (hf.w, hf.h);
    let max = i32::from(u16::MAX);
    let mut drop = Vec::new();
    for z in 0..h {
        for x in 0..w {
            let col = &hf.cols[(x + z * w) as usize];
            for (k, sp) in col.iter().enumerate() {
                if sp.area == NULL_AREA {
                    continue;
                }
                let bot = sp.smax as i32;
                let top = col.get(k + 1).map_or(max, |n| n.smin as i32);
                let mut minh = max;
                let (mut lo, mut hi) = (bot, bot);
                for d in 0..4 {
                    let (nx, nz) = (x + DX[d], z + DZ[d]);
                    if nx < 0 || nz < 0 || nx >= w || nz >= h {
                        minh = minh.min(-climb - bot);
                        continue;
                    }
                    let ncol = &hf.cols[(nx + nz * w) as usize];
                    let mut nbot = -climb;
                    let mut ntop = ncol.first().map_or(max, |n| n.smin as i32);
                    if top.min(ntop) - bot.max(nbot) > height {
                        minh = minh.min(nbot - bot);
                    }
                    for (j, ns) in ncol.iter().enumerate() {
                        nbot = ns.smax as i32;
                        ntop = ncol.get(j + 1).map_or(max, |n| n.smin as i32);
                        if top.min(ntop) - bot.max(nbot) > height {
                            minh = minh.min(nbot - bot);
                            if (nbot - bot).abs() <= climb {
                                lo = lo.min(nbot);
                                hi = hi.max(nbot);
                            }
                        }
                    }
                }
                if minh < -climb || hi - lo > climb {
                    drop.push((x + z * w, k));
                }
            }
        }
    }
    for (col, k) in drop {
        hf.cols[col as usize][k].area = NULL_AREA;
    }
}

/// Ground without room above it for an agent isn't walkable.
fn low_room(hf: &mut Heightfield, height: i32) {
    for col in &mut hf.cols {
        for k in 0..col.len() {
            let top = col
                .get(k + 1)
                .map_or(i32::from(u16::MAX), |n| n.smin as i32);
            if top - col[k].smax as i32 <= height {
                col[k].area = NULL_AREA;
            }
        }
    }
}

fn compact(hf: &Heightfield, height: i32, climb: i32) -> Compact {
    let (w, h) = (hf.w, hf.h);
    let mut c = Compact {
        w,
        h,
        cells: Vec::with_capacity((w * h) as usize),
        y: Vec::new(),
        room: Vec::new(),
        area: Vec::new(),
        con: Vec::new(),
        reg: Vec::new(),
    };
    for col in &hf.cols {
        let first = c.y.len() as u32;
        for (k, sp) in col.iter().enumerate() {
            if sp.area == NULL_AREA {
                continue;
            }
            let top = col.get(k + 1).map_or(u16::MAX, |n| n.smin);
            c.y.push(sp.smax);
            c.room.push(top.saturating_sub(sp.smax));
            c.area.push(sp.area);
        }
        c.cells.push((first, c.y.len() as u32 - first));
    }
    let n = c.y.len();
    c.con = vec![[NONE; 4]; n];
    c.reg = vec![0; n];
    for z in 0..h {
        for x in 0..w {
            for i in c.col(x, z) {
                for d in 0..4 {
                    let (nx, nz) = (x + DX[d], z + DZ[d]);
                    if nx < 0 || nz < 0 || nx >= w || nz >= h {
                        continue;
                    }
                    for j in c.col(nx, nz) {
                        let bot = c.y[i].max(c.y[j]) as i32;
                        let top = (c.y[i] as i32 + c.room[i] as i32)
                            .min(c.y[j] as i32 + c.room[j] as i32);
                        if top - bot >= height && (c.y[j] as i32 - c.y[i] as i32).abs() <= climb {
                            c.con[i][d] = j as u32;
                            break;
                        }
                    }
                }
            }
        }
    }
    c
}

/// Takes away the walkable ground within `radius` cells of its edges.
fn erode(c: &mut Compact, radius: i32) {
    let n = c.y.len();
    let mut dist = vec![u8::MAX; n];
    for (i, d) in dist.iter_mut().enumerate() {
        let edge = c.con[i]
            .iter()
            .any(|&j| j == NONE || c.area[j as usize] == NULL_AREA);
        if c.area[i] == NULL_AREA || edge {
            *d = 0;
        }
    }
    let relax = |dist: &mut Vec<u8>, i: usize, j: u32, add: u8| {
        if j != NONE {
            let nd = dist[j as usize].saturating_add(add);
            if nd < dist[i] {
                dist[i] = nd;
            }
        }
    };
    for z in 0..c.h {
        for x in 0..c.w {
            for i in c.col(x, z) {
                let a = c.con[i][0];
                relax(&mut dist, i, a, 2);
                if a != NONE {
                    relax(&mut dist, i, c.con[a as usize][3], 3);
                }
                let b = c.con[i][3];
                relax(&mut dist, i, b, 2);
                if b != NONE {
                    relax(&mut dist, i, c.con[b as usize][2], 3);
                }
            }
        }
    }
    for z in (0..c.h).rev() {
        for x in (0..c.w).rev() {
            for i in c.col(x, z) {
                let a = c.con[i][2];
                relax(&mut dist, i, a, 2);
                if a != NONE {
                    relax(&mut dist, i, c.con[a as usize][1], 3);
                }
                let b = c.con[i][1];
                relax(&mut dist, i, b, 2);
                if b != NONE {
                    relax(&mut dist, i, c.con[b as usize][0], 3);
                }
            }
        }
    }
    let thr = (radius * 2).min(255) as u8;
    for (a, &d) in c.area.iter_mut().zip(&dist) {
        if d < thr {
            *a = NULL_AREA;
        }
    }
}

/// Splits the walkable ground into monotone regions (each a single run of cells per row, so
/// none has a hole), the tile's border strips their own; islands too small to matter (and
/// not reaching the border, where they may go on in the next tile) are dropped.
fn regions(c: &mut Compact, border: i32, min_area: i32) {
    let (w, h) = (c.w, c.h);
    let mut next: u16 = 1;
    // The border strips.
    for (x0, x1, z0, z1) in [
        (0, border, 0, h),
        (w - border, w, 0, h),
        (0, w, 0, border),
        (0, w, h - border, h),
    ] {
        let id = next | BORDER;
        next += 1;
        for z in z0..z1 {
            for x in x0..x1 {
                for i in c.col(x, z) {
                    if c.area[i] != NULL_AREA {
                        c.reg[i] = id;
                    }
                }
            }
        }
    }
    #[derive(Clone, Copy, Default)]
    struct Sweep {
        id: u16,
        ns: u32,
        nei: u16,
    }
    const NULL_NEI: u16 = 0xffff;
    let mut prev: Vec<u32> = vec![0; 256];
    let mut sweeps: Vec<Sweep> = vec![Sweep::default(); (w + 1) as usize];
    for z in border..h - border {
        prev.iter_mut().for_each(|p| *p = 0);
        let mut rid: u16 = 1;
        for x in border..w - border {
            for i in c.col(x, z) {
                if c.area[i] == NULL_AREA {
                    continue;
                }
                let mut previd = 0;
                let a = c.con[i][0];
                if a != NONE {
                    let a = a as usize;
                    if c.reg[a] & BORDER == 0 && c.area[a] == c.area[i] {
                        previd = c.reg[a];
                    }
                }
                if previd == 0 {
                    previd = rid;
                    rid += 1;
                    if sweeps.len() <= previd as usize {
                        sweeps.resize(previd as usize + 1, Sweep::default());
                    }
                    sweeps[previd as usize] = Sweep::default();
                }
                c.reg[i] = previd;
                let b = c.con[i][3];
                if b != NONE {
                    let b = b as usize;
                    let nr = c.reg[b];
                    if nr != 0 && nr & BORDER == 0 && c.area[b] == c.area[i] {
                        let sw = &mut sweeps[previd as usize];
                        if sw.nei == 0 || sw.nei == nr {
                            sw.nei = nr;
                            sw.ns += 1;
                            if prev.len() <= nr as usize {
                                prev.resize(nr as usize + 1, 0);
                            }
                            prev[nr as usize] += 1;
                        } else {
                            sw.nei = NULL_NEI;
                        }
                    }
                }
            }
        }
        for sw in sweeps.iter_mut().take(rid as usize).skip(1) {
            sw.id = if sw.nei != NULL_NEI
                && sw.nei != 0
                && prev.get(sw.nei as usize).copied() == Some(sw.ns)
            {
                sw.nei
            } else {
                let id = next;
                next = next.saturating_add(1).min(BORDER - 1);
                id
            };
        }
        for x in border..w - border {
            for i in c.col(x, z) {
                let r = c.reg[i];
                if r > 0 && r < rid && r & BORDER == 0 {
                    c.reg[i] = sweeps[r as usize].id;
                }
            }
        }
    }
    // Islands: regions joined to each other, too small and not at the border, go.
    let nreg = next as usize;
    let mut size = vec![0i32; nreg];
    let mut touches_border = vec![false; nreg];
    let mut links: Vec<Vec<u16>> = vec![Vec::new(); nreg];
    for i in 0..c.reg.len() {
        let r = c.reg[i];
        if r == 0 || r & BORDER != 0 {
            continue;
        }
        size[r as usize] += 1;
        for d in 0..4 {
            let j = c.con[i][d];
            if j == NONE {
                continue;
            }
            let nr = c.reg[j as usize];
            if nr & BORDER != 0 {
                touches_border[r as usize] = true;
            } else if nr != 0 && nr != r && !links[r as usize].contains(&nr) {
                links[r as usize].push(nr);
            }
        }
    }
    let mut seen = vec![false; nreg];
    let mut gone = vec![false; nreg];
    for r in 1..nreg {
        if seen[r] || size[r] == 0 {
            continue;
        }
        let mut stack = vec![r];
        let mut group = Vec::new();
        seen[r] = true;
        while let Some(k) = stack.pop() {
            group.push(k);
            for &n in &links[k] {
                if !seen[n as usize] {
                    seen[n as usize] = true;
                    stack.push(n as usize);
                }
            }
        }
        let total: i32 = group.iter().map(|&k| size[k]).sum();
        if total < min_area && !group.iter().any(|&k| touches_border[k]) {
            for k in group {
                gone[k] = true;
            }
        }
    }
    for r in c.reg.iter_mut() {
        if *r & BORDER == 0 && gone[*r as usize] {
            *r = 0;
        }
    }
}

/// A region's outline: corners in cells (x, y, z) and the region across the edge from each
/// corner to the next (0: a wall).
struct Contour {
    verts: Vec<[i32; 4]>,
    reg: u16,
    area: u8,
}

fn corner_height(c: &Compact, i: usize, d: usize) -> i32 {
    let mut h = c.y[i] as i32;
    let dn = (d + 1) & 3;
    let a = c.con[i][d];
    if a != NONE {
        h = h.max(c.y[a as usize] as i32);
        let b = c.con[a as usize][dn];
        if b != NONE {
            h = h.max(c.y[b as usize] as i32);
        }
    }
    let e = c.con[i][dn];
    if e != NONE {
        h = h.max(c.y[e as usize] as i32);
        let f = c.con[e as usize][d];
        if f != NONE {
            h = h.max(c.y[f as usize] as i32);
        }
    }
    h
}

fn contours(c: &Compact, max_error: f32) -> Vec<Contour> {
    let n = c.y.len();
    let mut flags = vec![0u8; n];
    for (i, f) in flags.iter_mut().enumerate() {
        let r = c.reg[i];
        if r == 0 || r & BORDER != 0 {
            continue;
        }
        let mut same = 0u8;
        for (d, &j) in c.con[i].iter().enumerate() {
            if j != NONE && c.reg[j as usize] == r {
                same |= 1 << d;
            }
        }
        *f = same ^ 0xf;
    }
    let mut out = Vec::new();
    for z in 0..c.h {
        for x in 0..c.w {
            for i in c.col(x, z) {
                if flags[i] == 0 {
                    continue;
                }
                let raw = walk(c, x, z, i, &mut flags);
                let verts = simplify(&raw, max_error);
                if verts.len() >= 3 {
                    out.push(Contour {
                        verts,
                        reg: c.reg[i],
                        area: c.area[i],
                    });
                }
            }
        }
    }
    out
}

/// Walks a region's outline from span `i` (keeping the wall on its left), taking each edge
/// off `flags` as it goes. Each point is (x, y, z, region across the edge ending there).
fn walk(c: &Compact, mut x: i32, mut z: i32, mut i: usize, flags: &mut [u8]) -> Vec<[i32; 4]> {
    let mut d = 0;
    while flags[i] & (1 << d) == 0 {
        d += 1;
    }
    let (start, start_d) = (i, d);
    let mut pts = Vec::new();
    for _ in 0..40000 {
        if flags[i] & (1 << d) != 0 {
            let py = corner_height(c, i, d);
            let (mut px, mut pz) = (x, z);
            match d {
                0 => pz += 1,
                1 => {
                    px += 1;
                    pz += 1;
                }
                2 => px += 1,
                _ => {}
            }
            let j = c.con[i][d];
            let r = if j == NONE {
                0
            } else {
                c.reg[j as usize] as i32
            };
            pts.push([px, py, pz, r]);
            flags[i] &= !(1 << d);
            d = (d + 1) & 3;
        } else {
            let j = c.con[i][d];
            if j == NONE {
                break;
            }
            x += DX[d];
            z += DZ[d];
            i = j as usize;
            d = (d + 3) & 3;
        }
        if i == start && d == start_d {
            break;
        }
    }
    pts
}

fn dist_to_seg(p: [i32; 4], a: [i32; 4], b: [i32; 4]) -> f32 {
    let (px, pz) = (p[0] as f32, p[2] as f32);
    let (ax, az) = (a[0] as f32, a[2] as f32);
    let (dx, dz) = (b[0] as f32 - ax, b[2] as f32 - az);
    let len = dx * dx + dz * dz;
    let t = if len > 0.0 {
        (((px - ax) * dx + (pz - az) * dz) / len).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (ex, ez) = (ax + t * dx - px, az + t * dz - pz);
    ex * ex + ez * ez
}

/// The outline with fewer corners: kept wherever the region across changes (so neighbours
/// share their corners), walls straightened as long as they stay within `max_error` cells of
/// the cells' edges. Each corner keeps the region across the edge that starts at it.
fn simplify(raw: &[[i32; 4]], max_error: f32) -> Vec<[i32; 4]> {
    let n = raw.len();
    if n < 3 {
        return Vec::new();
    }
    // The region across the edge from raw point k to k+1.
    let er = |k: usize| raw[(k + 1) % n][3];
    let mut keep: Vec<usize> = (0..n).filter(|&k| er(k) != er((k + n - 1) % n)).collect();
    if keep.is_empty() {
        let mut ll = 0;
        let mut ur = 0;
        for k in 0..n {
            let (p, l, u) = (raw[k], raw[ll], raw[ur]);
            if p[0] < l[0] || (p[0] == l[0] && p[2] < l[2]) {
                ll = k;
            }
            if p[0] > u[0] || (p[0] == u[0] && p[2] > u[2]) {
                ur = k;
            }
        }
        keep = if ll == ur {
            vec![ll]
        } else {
            vec![ll.min(ur), ll.max(ur)]
        };
    }
    let thr = max_error * max_error;
    let mut i = 0;
    while i < keep.len() {
        let ii = (i + 1) % keep.len();
        let (a, b) = (keep[i], keep[ii]);
        let mut worst = (0.0, None);
        if er(a) == 0 {
            let mut k = (a + 1) % n;
            while k != b {
                let d = dist_to_seg(raw[k], raw[a], raw[b]);
                if d > worst.0 {
                    worst = (d, Some(k));
                }
                k = (k + 1) % n;
            }
        }
        match worst {
            (d, Some(k)) if d > thr => keep.insert(i + 1, k),
            _ => i += 1,
        }
    }
    keep.sort_unstable();
    let mut out: Vec<[i32; 4]> = keep
        .iter()
        .map(|&k| [raw[k][0], raw[k][1], raw[k][2], er(k)])
        .collect();
    // Corners on the same spot.
    let mut k = 0;
    while out.len() > 2 && k < out.len() {
        let nx = (k + 1) % out.len();
        if out[k][0] == out[nx][0] && out[k][2] == out[nx][2] {
            out.remove(nx);
        } else {
            k += 1;
        }
    }
    out
}

/// Twice the signed area of a, b, c on the ground (positive: counter-clockwise, seen from
/// above with x to the right and z up).
fn area2(a: [i32; 4], b: [i32; 4], c: [i32; 4]) -> i64 {
    let (bx, bz) = ((b[0] - a[0]) as i64, (b[2] - a[2]) as i64);
    let (cx, cz) = ((c[0] - a[0]) as i64, (c[2] - a[2]) as i64);
    bx * cz - cx * bz
}

/// Whether p is in triangle a, b, c (counter-clockwise), its edges included.
fn in_tri(p: [i32; 4], a: [i32; 4], b: [i32; 4], c: [i32; 4]) -> bool {
    area2(a, b, p) >= 0 && area2(b, c, p) >= 0 && area2(c, a, p) >= 0
}

/// Cuts a simple counter-clockwise polygon into triangles (indices into `v`), each time the
/// ear with the shortest new edge.
fn triangulate(v: &[[i32; 4]]) -> Vec<[usize; 3]> {
    let mut idx: Vec<usize> = (0..v.len()).collect();
    let mut tris = Vec::new();
    while idx.len() > 3 {
        let m = idx.len();
        let mut best: Option<(i64, usize)> = None;
        for k in 0..m {
            let (a, b, c) = (idx[(k + m - 1) % m], idx[k], idx[(k + 1) % m]);
            if area2(v[a], v[b], v[c]) <= 0 {
                continue;
            }
            let blocked = idx.iter().any(|&o| {
                o != a
                    && o != b
                    && o != c
                    && (v[o][0], v[o][2]) != (v[a][0], v[a][2])
                    && (v[o][0], v[o][2]) != (v[b][0], v[b][2])
                    && (v[o][0], v[o][2]) != (v[c][0], v[c][2])
                    && in_tri(v[o], v[a], v[b], v[c])
            });
            if blocked {
                continue;
            }
            let (dx, dz) = ((v[c][0] - v[a][0]) as i64, (v[c][2] - v[a][2]) as i64);
            let len = dx * dx + dz * dz;
            if best.is_none_or(|(l, _)| len < l) {
                best = Some((len, k));
            }
        }
        let k = match best {
            Some((_, k)) => k,
            // Nothing is a clean ear (a degenerate outline): cut the least bad corner.
            None => (0..m)
                .max_by_key(|&k| area2(v[idx[(k + m - 1) % m]], v[idx[k]], v[idx[(k + 1) % m]]))
                .unwrap_or(0),
        };
        let (a, b, c) = (idx[(k + m - 1) % m], idx[k], idx[(k + 1) % m]);
        if area2(v[a], v[b], v[c]) > 0 {
            tris.push([a, b, c]);
        }
        idx.remove(k);
    }
    if idx.len() == 3 && area2(v[idx[0]], v[idx[1]], v[idx[2]]) > 0 {
        tris.push([idx[0], idx[1], idx[2]]);
    }
    tris
}

/// Merging polygon `a` and `b` (counter-clockwise, sharing an edge): the merged polygon and
/// the shared edge's length², if it stays convex and has at most `max` corners.
fn merge(a: &[usize], b: &[usize], v: &[[i32; 4]], max: usize) -> Option<(Vec<usize>, i64)> {
    if a.len() + b.len() - 2 > max {
        return None;
    }
    let (na, nb) = (a.len(), b.len());
    for i in 0..na {
        let (a0, a1) = (a[i], a[(i + 1) % na]);
        for j in 0..nb {
            let (b0, b1) = (b[j], b[(j + 1) % nb]);
            if a0 != b1 || a1 != b0 {
                continue;
            }
            // a from a1 round to a0, then b's corners between b1 (= a0) and b0 (= a1).
            let mut out = Vec::with_capacity(na + nb - 2);
            for k in 0..na {
                out.push(a[(i + 1 + k) % na]);
            }
            for k in 0..nb - 2 {
                out.push(b[(j + 2 + k) % nb]);
            }
            let m = out.len();
            let convex =
                (0..m).all(|k| area2(v[out[(k + m - 1) % m]], v[out[k]], v[out[(k + 1) % m]]) >= 0);
            if !convex {
                return None;
            }
            let (dx, dz) = ((v[a1][0] - v[a0][0]) as i64, (v[a1][2] - v[a0][2]) as i64);
            return Some((out, dx * dx + dz * dz));
        }
    }
    None
}

/// The most corners a polygon has.
pub const MAX_CORNERS: usize = 6;

#[allow(clippy::too_many_arguments)]
fn polygons(
    contours: &[Contour],
    g: &Grid,
    border: i32,
    ts: i32,
    (tx, tz): (i32, i32),
    origin: Vec3,
    s: &BakeSettings,
) -> TileData {
    let mut verts: Vec<[i32; 4]> = Vec::new();
    let weld = ((s.max_climb / g.ch).floor() as i32).max(2);
    let add = |p: [i32; 4], verts: &mut Vec<[i32; 4]>| -> usize {
        if let Some(k) = verts
            .iter()
            .position(|q| q[0] == p[0] && q[2] == p[2] && (q[1] - p[1]).abs() <= weld)
        {
            return k;
        }
        verts.push([p[0], p[1], p[2], 0]);
        verts.len() - 1
    };
    let mut polys: Vec<(Vec<usize>, u8, u16)> = Vec::new();
    // The region across each outline edge, by its corners (welded).
    let mut across: std::collections::HashMap<(usize, usize), u16> = Default::default();
    for ct in contours {
        // Outlines walk with the wall on their left: clockwise seen from above. Reversed to
        // counter-clockwise.
        let mut pts = ct.verts.clone();
        let n = pts.len();
        let signed: i64 = (0..n)
            .map(|k| {
                let (a, b) = (pts[k], pts[(k + 1) % n]);
                a[0] as i64 * b[2] as i64 - b[0] as i64 * a[2] as i64
            })
            .sum();
        // The region across each edge goes with the edge's start: reversing makes the edge
        // from k+1 to k start at k+1.
        if signed < 0 {
            let regs: Vec<i32> = pts.iter().map(|p| p[3]).collect();
            pts.reverse();
            for k in 0..n {
                // pts[k] is the old n-1-k; its new edge goes to the old n-2-k: that old edge
                // started at n-2-k.
                pts[k][3] = regs[(2 * n - 2 - k) % n];
            }
        }
        let ids: Vec<usize> = pts.iter().map(|&p| add(p, &mut verts)).collect();
        for k in 0..n {
            across.insert((ids[k], ids[(k + 1) % n]), pts[k][3] as u16);
        }
        let local: Vec<[i32; 4]> = ids.iter().map(|&k| verts[k]).collect();
        let mut tris: Vec<Vec<usize>> = triangulate(&local)
            .into_iter()
            .map(|t| t.iter().map(|&k| ids[k]).collect())
            .filter(|t: &Vec<usize>| t[0] != t[1] && t[1] != t[2] && t[0] != t[2])
            .collect();
        // Merge into convex polygons, the longest shared edge first.
        loop {
            let mut best: Option<(i64, usize, usize, Vec<usize>)> = None;
            for i in 0..tris.len() {
                for j in i + 1..tris.len() {
                    if let Some((m, len)) = merge(&tris[i], &tris[j], &verts, MAX_CORNERS)
                        && best.as_ref().is_none_or(|b| len > b.0)
                    {
                        best = Some((len, i, j, m));
                    }
                }
            }
            let Some((_, i, j, m)) = best else {
                break;
            };
            tris[i] = m;
            tris.swap_remove(j);
        }
        for t in tris {
            polys.push((t, ct.area, ct.reg));
        }
    }
    // Edges: shared with another polygon here, across a tile side or a wall.
    let mut owner: std::collections::HashMap<(usize, usize), (usize, usize)> = Default::default();
    for (p, (vs, ..)) in polys.iter().enumerate() {
        for k in 0..vs.len() {
            owner.insert((vs[k], vs[(k + 1) % vs.len()]), (p, k));
        }
    }
    let lo = border;
    let hi = border + ts;
    let side_of = |a: [i32; 4], b: [i32; 4]| -> Option<u8> {
        if a[0] == lo && b[0] == lo {
            Some(0)
        } else if a[2] == hi && b[2] == hi {
            Some(1)
        } else if a[0] == hi && b[0] == hi {
            Some(2)
        } else if a[2] == lo && b[2] == lo {
            Some(3)
        } else {
            None
        }
    };
    let mut out_polys = Vec::with_capacity(polys.len());
    for (vs, area, _) in &polys {
        let m = vs.len();
        let mut edges = Vec::with_capacity(m);
        for k in 0..m {
            let (a, b) = (vs[k], vs[(k + 1) % m]);
            let e = if let Some(&(p, _)) = owner.get(&(b, a)) {
                PolyEdge::Poly(p as u16)
            } else if let Some(side) = side_of(verts[a], verts[b]) {
                PolyEdge::Side(side)
            } else if across
                .get(&(a, b))
                .is_some_and(|&r| r != 0 && r & BORDER == 0)
            {
                // Another region's edge that doesn't share these corners (a T-junction):
                // joined where they overlap when the mesh is linked, as tiles' sides are.
                PolyEdge::Open
            } else {
                PolyEdge::Wall
            };
            edges.push(e);
        }
        out_polys.push(Poly {
            verts: vs.iter().map(|&k| k as u16).collect(),
            edges,
            area: *area,
        });
    }
    let world = |p: [i32; 4]| {
        Vec3::new(
            origin.x + ((tx * ts + p[0] - border) as f32) * g.cs,
            g.bmin.y + p[1] as f32 * g.ch,
            origin.z + ((tz * ts + p[2] - border) as f32) * g.cs,
        )
    };
    TileData {
        verts: verts.iter().map(|&p| world(p)).collect(),
        polys: out_polys,
        ..TileData::default()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn triangles_are_cut_into_columns() {
        let g = Grid {
            bmin: Vec3::ZERO,
            cs: 1.0,
            ch: 0.5,
        };
        let mut hf = Heightfield {
            w: 4,
            h: 4,
            cols: vec![Vec::new(); 16],
        };
        let tri = [
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(0.0, 1.0, 4.0),
            Vec3::new(4.0, 1.0, 0.0),
        ];
        rasterize(&mut hf, &g, &tri, WALKABLE, 1, 10.0);
        let filled = hf.cols.iter().filter(|c| !c.is_empty()).count();
        // The triangle covers the cells below its diagonal, and those it crosses.
        assert_eq!(filled, 10, "{filled}");
        // Tops are rounded up, at least a cell above their bottoms (as Recast does).
        assert!(hf.cols.iter().flatten().all(|s| s.smax == 3));
    }

    /// A triangle past the tallest height a span can have (6,553 m over the lowest at 0.1 m
    /// cells: a kill floor far below) is squeezed into the top cell, not a panic.
    #[test]
    fn triangles_past_the_top_are_squeezed_in() {
        let g = Grid {
            bmin: Vec3::new(0.0, -10_000.0, 0.0),
            cs: 1.0,
            ch: 0.1,
        };
        let mut hf = Heightfield {
            w: 2,
            h: 2,
            cols: vec![Vec::new(); 4],
        };
        let tri = [
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(2.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 2.0),
        ];
        rasterize(&mut hf, &g, &tri, WALKABLE, 1, 10.0);
        let s = hf.cols[0].first().map(|s| (s.smin, s.smax));
        assert!(s.is_some_and(|(lo, hi)| lo < hi), "{s:?}");
    }

    #[test]
    fn spans_merge_where_they_touch() {
        let mut hf = Heightfield {
            w: 1,
            h: 1,
            cols: vec![Vec::new()],
        };
        hf.add_span(0, 0, 0, 2, WALKABLE, 1);
        hf.add_span(0, 0, 5, 6, WALKABLE, 1);
        hf.add_span(0, 0, 1, 5, NULL_AREA, 1);
        assert_eq!(hf.cols[0].len(), 1);
        assert_eq!((hf.cols[0][0].smin, hf.cols[0][0].smax), (0, 6));
        assert_eq!(hf.cols[0][0].area, WALKABLE);
    }

    #[test]
    fn polygons_are_triangulated_and_merged_convex() {
        // An L: six corners, counter-clockwise.
        let v: Vec<[i32; 4]> = [[0, 0], [4, 0], [4, 2], [2, 2], [2, 4], [0, 4]]
            .iter()
            .map(|p| [p[0], 0, p[1], 0])
            .collect();
        let tris = triangulate(&v);
        assert_eq!(tris.len(), 4);
        let total: i64 = tris.iter().map(|t| area2(v[t[0]], v[t[1]], v[t[2]])).sum();
        assert_eq!(total, 2 * 12, "the triangles cover the L");
    }
}
