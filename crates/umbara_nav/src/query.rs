//! Questions asked of a navmesh: the polygon nearest a point, a path between two points (A*
//! over the polygons, pulled straight through the edges it crosses), moving along the
//! ground without leaving it, whether a straight line along it is clear, random points.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};

use glam::{Vec2, Vec3};

use crate::{NavMesh, PolyRef};

fn xz(v: Vec3) -> Vec2 {
    Vec2::new(v.x, v.z)
}

/// A point along a path. `link`: from here the path crosses that off-mesh link to the next
/// point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Waypoint {
    pub pos: Vec3,
    pub link: Option<u32>,
}

/// A path: its corners, from the start to the end, and whether it gets there (when the end
/// can't be reached, it goes as near as it can).
#[derive(Clone, Debug, PartialEq)]
pub struct Path {
    pub points: Vec<Waypoint>,
    pub complete: bool,
}

impl Path {
    pub fn length(&self) -> f32 {
        self.points
            .windows(2)
            .map(|w| w[0].pos.distance(w[1].pos))
            .sum()
    }
}

/// Whether p is in a convex counter-clockwise polygon, on the ground (edges included).
pub(crate) fn inside(p: Vec2, verts: &[Vec3]) -> bool {
    let n = verts.len();
    (0..n).all(|k| {
        let (a, b) = (xz(verts[k]), xz(verts[(k + 1) % n]));
        (b - a).perp_dot(p - a) >= -1e-5
    })
}

/// The point of segment a..b nearest p (on the ground), and how far along (0..1).
fn nearest_on_seg(p: Vec2, a: Vec2, b: Vec2) -> (Vec2, f32) {
    let d = b - a;
    let len = d.length_squared();
    let t = if len > 0.0 {
        ((p - a).dot(d) / len).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (a + d * t, t)
}

/// The height of a convex polygon at p (inside it), from the triangles of a fan.
fn height_in(p: Vec2, verts: &[Vec3]) -> Option<f32> {
    let a = verts[0];
    for k in 1..verts.len() - 1 {
        let (b, c) = (verts[k], verts[k + 1]);
        let (a2, b2, c2) = (xz(a), xz(b), xz(c));
        let v0 = b2 - a2;
        let v1 = c2 - a2;
        let v2 = p - a2;
        let den = v0.perp_dot(v1);
        if den.abs() < 1e-9 {
            continue;
        }
        let u = v2.perp_dot(v1) / den;
        let v = v0.perp_dot(v2) / den;
        if u >= -1e-4 && v >= -1e-4 && u + v <= 1.0 + 1e-4 {
            return Some(a.y + (b.y - a.y) * u + (c.y - a.y) * v);
        }
    }
    None
}

/// The point of a convex polygon nearest p: p itself (at the polygon's height) when it's
/// over the polygon, else the nearest point of its edges.
pub(crate) fn closest_in(p: Vec3, verts: &[Vec3]) -> Vec3 {
    let q = xz(p);
    if inside(q, verts)
        && let Some(y) = height_in(q, verts)
    {
        return Vec3::new(p.x, y, p.z);
    }
    let n = verts.len();
    let mut best = (f32::INFINITY, verts[0]);
    for k in 0..n {
        let (a, b) = (verts[k], verts[(k + 1) % n]);
        let (c, t) = nearest_on_seg(q, xz(a), xz(b));
        let d = c.distance_squared(q);
        if d < best.0 {
            best = (d, Vec3::new(c.x, a.y + (b.y - a.y) * t, c.y));
        }
    }
    best.1
}

#[derive(Clone, Copy)]
struct Open {
    f: f32,
    node: PolyRef,
}

impl PartialEq for Open {
    fn eq(&self, o: &Self) -> bool {
        self.f == o.f
    }
}
impl Eq for Open {}
impl PartialOrd for Open {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Open {
    fn cmp(&self, o: &Self) -> Ordering {
        // The heap's top is the lowest.
        o.f.total_cmp(&self.f).then_with(|| o.node.cmp(&self.node))
    }
}

struct Node {
    pos: Vec3,
    g: f32,
    parent: Option<(PolyRef, Option<u32>)>,
    closed: bool,
}

/// The most polygons a path search looks at before settling for the nearest it found.
pub const MAX_NODES: usize = 8192;

impl NavMesh {
    /// The ground's height at `p` on polygon `r`: the walkable surface of the cell under it
    /// nearest `p`'s height (on the polygon's plane, as `closest_in` gives it); the plane's
    /// if the cell has none near.
    pub(crate) fn ground_y(&self, r: PolyRef, p: Vec3) -> f32 {
        let Some(tile) = self.tiles.get(r.tile as usize).filter(|t| t.salt == r.salt) else {
            return p.y;
        };
        let t = &tile.data;
        let ts = self.settings.tile_size.max(8) as i32;
        if t.cells.len() != (ts * ts + 1) as usize {
            return p.y;
        }
        let cs = self.settings.cell_size;
        let (tx, tz) = (r.tile as i32 % self.tiles_x, r.tile as i32 / self.tiles_x);
        let fx = ((p.x - self.origin.x) / cs).floor() as i32 - tx * ts;
        let fz = ((p.z - self.origin.z) / cs).floor() as i32 - tz * ts;
        let reach = self
            .settings
            .agent_height
            .max(self.settings.max_climb * 2.0);
        let near = |x: i32, z: i32| -> Option<f32> {
            if x < 0 || z < 0 || x >= ts || z >= ts {
                return None;
            }
            let k = (x + z * ts) as usize;
            t.heights[t.cells[k] as usize..t.cells[k + 1] as usize]
                .iter()
                .copied()
                .filter(|h| (h - p.y).abs() <= reach)
                .min_by(|a, b| (a - p.y).abs().total_cmp(&(b - p.y).abs()))
        };
        let (cx, cz) = (fx.clamp(0, ts - 1), fz.clamp(0, ts - 1));
        if let Some(h) = near(cx, cz) {
            return h;
        }
        // At the polygon's rim the cell can be just outside: the nearest beside it.
        let mut best: Option<f32> = None;
        for (dx, dz) in [
            (-1, 0),
            (1, 0),
            (0, -1),
            (0, 1),
            (-1, -1),
            (1, -1),
            (-1, 1),
            (1, 1),
        ] {
            if let Some(h) = near(cx + dx, cz + dz)
                && best.is_none_or(|b| (h - p.y).abs() < (b - p.y).abs())
            {
                best = Some(h);
            }
        }
        best.unwrap_or(p.y)
    }

    /// The point of polygon `r` nearest `p`, on the ground.
    pub(crate) fn closest_on(&self, r: PolyRef, p: Vec3) -> Vec3 {
        let c = closest_in(p, &self.poly_verts(r));
        Vec3::new(c.x, self.ground_y(r, c), c.z)
    }

    /// The polygon nearest `p` within `half` of it (a box: across, up and down, across), and
    /// the point of it nearest `p`.
    pub fn nearest(&self, p: Vec3, half: Vec3) -> Option<(PolyRef, Vec3)> {
        let (lo, hi) = (p - half, p + half);
        let mut best: Option<(f32, PolyRef, Vec3)> = None;
        for (x, z) in self.tiles_in(lo, hi) {
            let k = (x + z * self.tiles_x) as usize;
            let t = &self.tiles[k];
            for (i, b) in t.bounds.iter().enumerate() {
                if b.0.x > hi.x || b.1.x < lo.x || b.0.z > hi.z || b.1.z < lo.z {
                    continue;
                }
                if b.0.y > hi.y || b.1.y < lo.y {
                    continue;
                }
                let r = self.tile_ref(k, i);
                let verts = self.poly_verts(r);
                let c = closest_in(p, &verts);
                let c = Vec3::new(c.x, self.ground_y(r, c), c.z);
                // Over the polygon, its height is all that matters; a little more to
                // prefer the polygon a point is over than one beside it.
                let over = inside(xz(p), &verts);
                let d = if over {
                    (c.y - p.y).abs()
                } else {
                    c.distance(p) + 0.01
                };
                if (c - p).abs().cmpgt(half).any() {
                    continue;
                }
                if best.is_none_or(|b| d < b.0) {
                    best = Some((d, r, c));
                }
            }
        }
        best.map(|(_, r, c)| (r, c))
    }

    /// The ground's height under `p` (the polygon nearest it, within `reach` up or down).
    pub fn height_at(&self, p: Vec3, reach: f32) -> Option<f32> {
        let half = Vec3::new(self.settings.cell_size, reach, self.settings.cell_size);
        let (r, c) = self.nearest(p, half)?;
        let verts = self.poly_verts(r);
        inside(xz(p), &verts).then_some(c.y)
    }

    /// The part of a polygon's edge `link` crosses, in the world: (its right end, its left
    /// end) seen going through it.
    pub(crate) fn portal(&self, from: PolyRef, link: &crate::Link) -> Option<(Vec3, Vec3)> {
        if let Some(i) = link.offmesh {
            let l = self.links.get(i as usize)?;
            let p = if link.back { l.end } else { l.start };
            return Some((p, p));
        }
        let v = self.poly_verts(from);
        let n = v.len();
        let e = link.edge as usize;
        if e >= n {
            return None;
        }
        let (a, b) = (v[e], v[(e + 1) % n]);
        Some((a.lerp(b, link.lo), a.lerp(b, link.hi)))
    }

    /// The link from `a` to `b` (the first, if several).
    pub(crate) fn link_between(
        &self,
        a: PolyRef,
        b: PolyRef,
        via: Option<u32>,
    ) -> Option<crate::Link> {
        self.links_of(a)
            .iter()
            .filter(|l| l.to == b && l.offmesh == via)
            .max_by(|x, y| (x.hi - x.lo).total_cmp(&(y.hi - y.lo)))
            .copied()
    }

    /// The polygons from `start` (at `from`) to `end` (at `to`): A*, each polygon entered at
    /// the middle of the edge it's entered by. With each, how it was entered (`Some(link)`:
    /// across that off-mesh link). If `end` can't be reached, the polygons to the one
    /// nearest it, and false.
    pub fn poly_path(
        &self,
        start: PolyRef,
        from: Vec3,
        end: PolyRef,
        to: Vec3,
    ) -> (Vec<(PolyRef, Option<u32>)>, bool) {
        if start == end {
            return (vec![(start, None)], true);
        }
        let min_cost = self
            .area_costs
            .iter()
            .copied()
            .filter(|c| *c > 0.0)
            .fold(1.0f32, f32::min)
            .min(
                self.links
                    .iter()
                    .map(|l| l.cost)
                    .filter(|c| *c > 0.0)
                    .fold(1.0, f32::min),
            );
        let h = |p: Vec3| p.distance(to) * min_cost;
        let mut nodes: HashMap<PolyRef, Node> = HashMap::new();
        let mut open = BinaryHeap::new();
        nodes.insert(
            start,
            Node {
                pos: from,
                g: 0.0,
                parent: None,
                closed: false,
            },
        );
        open.push(Open {
            f: h(from),
            node: start,
        });
        let mut nearest = (h(from), start);
        let mut found = false;
        while let Some(Open { node, .. }) = open.pop() {
            let Some(n) = nodes.get_mut(&node) else {
                continue;
            };
            if n.closed {
                continue;
            }
            n.closed = true;
            let (pos, g) = (n.pos, n.g);
            if node == end {
                found = true;
                break;
            }
            if nodes.len() > MAX_NODES {
                break;
            }
            let cost = self.cost_of(self.poly_area(node));
            for l in self.links_of(node) {
                if !self.is_valid(l.to) {
                    continue;
                }
                let (npos, step) = match l.offmesh {
                    Some(i) => {
                        let Some(link) = self.links.get(i as usize) else {
                            continue;
                        };
                        let (a, b) = if l.back {
                            (link.end, link.start)
                        } else {
                            (link.start, link.end)
                        };
                        (
                            b,
                            pos.distance(a) * cost + a.distance(b) * link.cost.max(0.01),
                        )
                    }
                    None => {
                        let Some((r, lft)) = self.portal(node, l) else {
                            continue;
                        };
                        let mid = (r + lft) * 0.5;
                        (mid, pos.distance(mid) * cost)
                    }
                };
                let mut ng = g + step;
                if l.to == end {
                    ng += npos.distance(to) * self.cost_of(self.poly_area(end));
                }
                let better = nodes.get(&l.to).is_none_or(|o| !o.closed && ng < o.g);
                if !better {
                    continue;
                }
                nodes.insert(
                    l.to,
                    Node {
                        pos: npos,
                        g: ng,
                        parent: Some((node, l.offmesh)),
                        closed: false,
                    },
                );
                let hn = h(npos);
                if hn < nearest.0 {
                    nearest = (hn, l.to);
                }
                open.push(Open {
                    f: ng + hn,
                    node: l.to,
                });
            }
        }
        let last = if found { end } else { nearest.1 };
        // Back from the last, each polygon with how it was entered.
        let mut out = Vec::new();
        let mut cur = Some(last);
        while let Some(r) = cur {
            let parent = nodes.get(&r).and_then(|n| n.parent);
            out.push((r, parent.and_then(|p| p.1)));
            cur = parent.map(|p| p.0);
            if out.len() > MAX_NODES {
                break;
            }
        }
        out.reverse();
        (out, found)
    }

    /// The straight path along these polygons from `from` to `to`: its corners, pulled tight
    /// through the edges between them (the funnel), off-mesh links crossed where they come.
    pub fn straight_path(
        &self,
        from: Vec3,
        to: Vec3,
        polys: &[(PolyRef, Option<u32>)],
    ) -> Vec<Waypoint> {
        let mut out = vec![Waypoint {
            pos: from,
            link: None,
        }];
        let mut seg_start = 0;
        let mut at = from;
        for i in 1..=polys.len() {
            let link = polys.get(i).and_then(|p| p.1);
            if i < polys.len() && link.is_none() {
                continue;
            }
            // A stretch walked: polys[seg_start..i], from `at` to the link's start (or `to`).
            let crossing = link.and_then(|k| {
                let l = self.links.get(k as usize)?;
                let back = self
                    .link_between(polys[i - 1].0, polys[i].0, Some(k))
                    .is_some_and(|l| l.back);
                Some((k, l, back))
            });
            let (seg_end, after) = match crossing {
                Some((k, l, back)) => {
                    let (a, b) = if back {
                        (l.end, l.start)
                    } else {
                        (l.start, l.end)
                    };
                    (a, Some((k, b)))
                }
                None => (to, None),
            };
            let corners = self.funnel(at, seg_end, &polys[seg_start..i]);
            for c in corners {
                if out.last().is_none_or(|w| w.pos.distance_squared(c) > 1e-6) {
                    out.push(Waypoint { pos: c, link: None });
                }
            }
            if let Some((k, b)) = after {
                if let Some(last) = out.last_mut() {
                    last.link = Some(k);
                }
                out.push(Waypoint { pos: b, link: None });
                at = b;
            }
            seg_start = i;
        }
        out
    }

    /// The corners of the tightest path from `from` to `to` through these polygons' shared
    /// edges (the start not included, the end included).
    fn funnel(&self, from: Vec3, to: Vec3, polys: &[(PolyRef, Option<u32>)]) -> Vec<Vec3> {
        // Portals: (right, left) seen going through.
        let mut portals: Vec<(Vec3, Vec3)> = vec![(from, from)];
        for w in polys.windows(2) {
            let Some(l) = self.link_between(w[0].0, w[1].0, None) else {
                continue;
            };
            if let Some(p) = self.portal(w[0].0, &l) {
                portals.push(p);
            }
        }
        portals.push((to, to));
        let cross = |o: Vec3, a: Vec3, b: Vec3| (xz(a) - xz(o)).perp_dot(xz(b) - xz(o));
        let same = |a: Vec3, b: Vec3| xz(a).distance_squared(xz(b)) < 1e-8;
        let mut out = Vec::new();
        let (mut apex, mut right, mut left) = (from, from, from);
        let (mut ri, mut li) = (0usize, 0usize);
        let mut i = 1;
        let mut guard = 0;
        while i < portals.len() && guard < 10000 {
            guard += 1;
            let (pr, pl) = portals[i];
            // The right side narrows.
            if cross(apex, right, pr) >= 0.0 {
                if same(apex, right) || cross(apex, left, pr) < 0.0 {
                    right = pr;
                    ri = i;
                } else {
                    // Past the left side: its corner is one of the path's.
                    out.push(left);
                    apex = left;
                    let ai = li;
                    right = apex;
                    ri = ai;
                    i = ai + 1;
                    continue;
                }
            }
            // The left side narrows.
            if cross(apex, left, pl) <= 0.0 {
                if same(apex, left) || cross(apex, right, pl) > 0.0 {
                    left = pl;
                    li = i;
                } else {
                    out.push(right);
                    apex = right;
                    let ai = ri;
                    left = apex;
                    li = ai;
                    i = ai + 1;
                    continue;
                }
            }
            i += 1;
        }
        if out.last().is_none_or(|p| !same(*p, to)) {
            out.push(to);
        } else if let Some(p) = out.last_mut() {
            *p = to;
        }
        // Corners on the straight line between their neighbours (a funnel touching a
        // portal's end exactly) aren't corners.
        let mut k = 0;
        while k < out.len().saturating_sub(1) {
            let prev = if k == 0 { from } else { out[k - 1] };
            let (a, b, c) = (xz(prev), xz(out[k]), xz(out[k + 1]));
            let off = (c - a).perp_dot(b - a).abs() / (c - a).length().max(1e-6);
            if off < 1e-3 && (b - a).dot(c - b) >= 0.0 {
                out.remove(k);
            } else {
                k += 1;
            }
        }
        out
    }

    /// A path from `from` to `to`: both taken to the mesh (within `reach`), and `None` if
    /// either isn't near it.
    pub fn find_path(&self, from: Vec3, to: Vec3, reach: Vec3) -> Option<Path> {
        let (a, pa) = self.nearest(from, reach)?;
        let (b, pb) = self.nearest(to, reach)?;
        let (polys, complete) = self.poly_path(a, pa, b, pb);
        let end = if complete {
            pb
        } else {
            let last = polys.last()?.0;
            self.closest_on(last, pb)
        };
        Some(Path {
            points: self.straight_path(pa, end, &polys),
            complete,
        })
    }

    /// Moves from `from` (on polygon `start`) toward `to` along the ground: where it gets
    /// (sliding along walls it meets), the polygon it ends on and the polygons it went
    /// through on the way (from `start` to that one).
    pub fn move_along(&self, start: PolyRef, from: Vec3, to: Vec3) -> (Vec3, Vec<PolyRef>) {
        let target = xz(to);
        let centre = (xz(from) + target) * 0.5;
        let radius2 = {
            let r = xz(from).distance(target) * 0.5 + 0.001;
            r * r
        };
        let mut parent: HashMap<PolyRef, Option<PolyRef>> = HashMap::new();
        parent.insert(start, None);
        let mut stack = vec![start];
        let mut best = (f32::INFINITY, xz(from), start);
        let mut reached = None;
        while let Some(cur) = stack.pop() {
            let verts = self.poly_verts(cur);
            if verts.len() < 3 {
                continue;
            }
            if inside(target, &verts) {
                reached = Some(cur);
                best = (0.0, target, cur);
                break;
            }
            let n = verts.len();
            let links = self.links_of(cur);
            for e in 0..n {
                let (a, b) = (xz(verts[e]), xz(verts[(e + 1) % n]));
                // The parts of the edge that lead somewhere.
                let mut open: Vec<(f32, f32, PolyRef)> = links
                    .iter()
                    .filter(|l| l.edge as usize == e && l.offmesh.is_none() && self.is_valid(l.to))
                    .map(|l| (l.lo, l.hi, l.to))
                    .collect();
                open.sort_by(|x, y| x.0.total_cmp(&y.0));
                // The wall parts: what the open ones don't cover.
                let mut t = 0.0;
                let mut walls = Vec::new();
                for &(lo, hi, _) in &open {
                    if lo > t + 1e-4 {
                        walls.push((t, lo));
                    }
                    t = t.max(hi);
                }
                if t < 1.0 - 1e-4 {
                    walls.push((t, 1.0));
                }
                for (lo, hi) in walls {
                    let (c, _) = nearest_on_seg(target, a.lerp(b, lo), a.lerp(b, hi));
                    let d = c.distance_squared(target);
                    if d < best.0 {
                        best = (d, c, cur);
                    }
                }
                for (lo, hi, to) in open {
                    if parent.contains_key(&to) {
                        continue;
                    }
                    let (c, _) = nearest_on_seg(centre, a.lerp(b, lo), a.lerp(b, hi));
                    if c.distance_squared(centre) > radius2 {
                        continue;
                    }
                    parent.insert(to, Some(cur));
                    stack.push(to);
                }
            }
        }
        let end = reached.unwrap_or(best.2);
        let mut chain = vec![end];
        let mut cur = end;
        while let Some(Some(p)) = parent.get(&cur) {
            chain.push(*p);
            cur = *p;
            if chain.len() > 4096 {
                break;
            }
        }
        chain.reverse();
        let verts = self.poly_verts(end);
        let p2 = best.1;
        let y = height_in(p2, &verts).unwrap_or(from.y);
        let at = Vec3::new(p2.x, y, p2.y);
        (Vec3::new(p2.x, self.ground_y(end, at), p2.y), chain)
    }

    /// Whether the straight line from `from` to `to` along the ground is clear: `None` if it
    /// is, else how far along (0..1) it meets a wall and the wall's normal (on the ground).
    pub fn raycast(&self, from: Vec3, to: Vec3, reach: Vec3) -> Option<(f32, Vec3)> {
        let (mut cur, _) = self.nearest(from, reach)?;
        let (a, b) = (xz(from), xz(to));
        let d = b - a;
        let mut t_in = 0.0f32;
        for _ in 0..4096 {
            let verts = self.poly_verts(cur);
            let n = verts.len();
            if inside(b, &verts) {
                return None;
            }
            // Where the line leaves this polygon.
            let mut exit: Option<(f32, usize)> = None;
            for e in 0..n {
                let (p0, p1) = (xz(verts[e]), xz(verts[(e + 1) % n]));
                let edge = p1 - p0;
                let den = d.perp_dot(edge);
                if den.abs() < 1e-9 {
                    continue;
                }
                // Leaving: the line crosses the edge from inside to outside.
                let t = (p0 - a).perp_dot(edge) / den;
                let s = (p0 - a).perp_dot(d) / den;
                if t >= t_in - 1e-5
                    && (-1e-4..=1.0 + 1e-4).contains(&s)
                    && edge.perp_dot(d) < 0.0
                    && exit.is_none_or(|x| t < x.0)
                {
                    exit = Some((t, e));
                }
            }
            let (t, e) = exit?;
            if t >= 1.0 {
                return None;
            }
            let (p0, p1) = (xz(verts[e]), xz(verts[(e + 1) % n]));
            let s = {
                let hit = a + d * t;
                let len = (p1 - p0).length_squared();
                if len > 0.0 {
                    (hit - p0).dot(p1 - p0) / len
                } else {
                    0.0
                }
            };
            let next = self
                .links_of(cur)
                .iter()
                .find(|l| {
                    l.edge as usize == e
                        && l.offmesh.is_none()
                        && s >= l.lo - 1e-3
                        && s <= l.hi + 1e-3
                })
                .map(|l| l.to);
            match next {
                Some(n) => {
                    cur = n;
                    t_in = t;
                }
                None => {
                    let edge = (p1 - p0).normalize_or_zero();
                    // The wall's normal points back into the polygon.
                    let normal = Vec3::new(-edge.y, 0.0, edge.x);
                    return Some((t, normal));
                }
            }
        }
        None
    }

    /// A random point of the mesh (each polygon as likely as its area), or of the part of it
    /// within `radius` of `around` that can be walked to from there (not the top of a wall
    /// nearby). `rand` gives numbers in 0..1.
    pub fn random_point(
        &self,
        around: Option<(Vec3, f32)>,
        mut rand: impl FnMut() -> f32,
    ) -> Option<Vec3> {
        let area_of = |v: &[Vec3]| -> f32 {
            (1..v.len().saturating_sub(1))
                .map(|k| (xz(v[k]) - xz(v[0])).perp_dot(xz(v[k + 1]) - xz(v[0])) * 0.5)
                .sum()
        };
        let mut polys: Vec<(PolyRef, f32)> = Vec::new();
        let start = around.and_then(|(c, _)| {
            let s = &self.settings;
            let up = s.agent_height + s.max_climb;
            self.nearest(
                c,
                Vec3::new(s.agent_radius * 4.0 + 1.0, up, s.agent_radius * 4.0 + 1.0),
            )
        });
        match (around, start) {
            // What's reached from the polygon under `around`, while it's within the circle.
            (Some((c, rad)), Some((first, _))) => {
                let mut seen = std::collections::HashSet::from([first]);
                let mut open = vec![first];
                while let Some(r) = open.pop() {
                    let v = self.poly_verts(r);
                    polys.push((r, area_of(&v)));
                    for l in self.links_of(r) {
                        if !self.is_valid(l.to) || seen.contains(&l.to) {
                            continue;
                        }
                        let near = closest_in(c, &self.poly_verts(l.to));
                        if xz(near).distance(xz(c)) <= rad {
                            seen.insert(l.to);
                            open.push(l.to);
                        }
                    }
                }
            }
            _ => {
                let tiles: Vec<(i32, i32)> = match around {
                    Some((c, r)) => self.tiles_in(c - Vec3::splat(r), c + Vec3::splat(r)),
                    None => (0..self.tiles_z)
                        .flat_map(|z| (0..self.tiles_x).map(move |x| (x, z)))
                        .collect(),
                };
                for (x, z) in tiles {
                    let k = (x + z * self.tiles_x) as usize;
                    for i in 0..self.tiles[k].data.polys.len() {
                        let r = self.tile_ref(k, i);
                        let v = self.poly_verts(r);
                        if let Some((c, rad)) = around
                            && xz(closest_in(c, &v)).distance(xz(c)) > rad
                        {
                            continue;
                        }
                        polys.push((r, area_of(&v)));
                    }
                }
            }
        }
        polys.retain(|(_, a)| *a > 0.0);
        // Round a point: a point in the circle, kept if it's on one of them (the polygons
        // can be far bigger than the circle: picked by their area, most points would be out).
        if let Some((c, rad)) = around {
            for _ in 0..32 {
                let (a, d) = (rand() * std::f32::consts::TAU, rad * rand().sqrt());
                let p = c + Vec3::new(a.cos() * d, 0.0, a.sin() * d);
                let on = polys
                    .iter()
                    .find(|(r, _)| xz(closest_in(p, &self.poly_verts(*r))).distance(xz(p)) < 1e-4);
                if let Some(&(r, _)) = on {
                    return Some(Vec3::new(p.x, self.ground_y(r, p), p.z));
                }
            }
        }
        let total: f32 = polys.iter().map(|(_, a)| a).sum();
        for _ in 0..16 {
            let mut pick = rand() * total;
            let r = polys
                .iter()
                .find(|(_, a)| {
                    pick -= a;
                    pick <= 0.0
                })
                .or(polys.last())?
                .0;
            let v = self.poly_verts(r);
            // A triangle of the fan, by area, then a point in it.
            let tris: Vec<f32> = (1..v.len() - 1)
                .map(|k| {
                    (xz(v[k]) - xz(v[0]))
                        .perp_dot(xz(v[k + 1]) - xz(v[0]))
                        .max(0.0)
                })
                .collect();
            let mut t = rand() * tris.iter().sum::<f32>();
            let k = tris
                .iter()
                .position(|a| {
                    t -= a;
                    t <= 0.0
                })
                .unwrap_or(tris.len() - 1)
                + 1;
            let (mut u, mut w) = (rand(), rand());
            if u + w > 1.0 {
                u = 1.0 - u;
                w = 1.0 - w;
            }
            let p = v[0] + (v[k] - v[0]) * u + (v[k + 1] - v[0]) * w;
            match around {
                Some((c, rad)) if xz(p).distance(xz(c)) > rad => continue,
                _ => return Some(Vec3::new(p.x, self.ground_y(r, p), p.z)),
            }
        }
        // Still none (a sliver of mesh in the circle): its point nearest the centre.
        let (c, _) = around?;
        polys
            .iter()
            .map(|(r, _)| (*r, closest_in(c, &self.poly_verts(*r))))
            .min_by(|a, b| xz(a.1).distance(xz(c)).total_cmp(&xz(b.1).distance(xz(c))))
            .map(|(r, q)| Vec3::new(q.x, self.ground_y(r, q), q.z))
    }
}
