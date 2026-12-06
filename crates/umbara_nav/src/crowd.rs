//! Agents walking a navmesh: each follows its path (the polygons to its destination, the
//! straight line through them worked out again each step from where it is), slows down as it
//! arrives, steers around the others (choosing among velocities the one least likely to
//! bump into anyone soon, each agent assuming the others do their half), is pushed apart
//! from those it overlaps, crosses off-mesh links, and never leaves the ground.
//!
//! An agent can also be moved by someone else (a character controller): the crowd only
//! tells it how it wants to move, and is told where it got to.

use glam::{Vec2, Vec3};

use crate::{NavMesh, PolyRef, Waypoint};

fn xz(v: Vec3) -> Vec2 {
    Vec2::new(v.x, v.z)
}

/// How an agent moves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AgentParams {
    pub radius: f32,
    pub height: f32,
    /// Its top speed (m/s).
    pub speed: f32,
    /// How fast it changes velocity (m/s²).
    pub acceleration: f32,
    /// It has arrived this near its destination.
    pub stopping_distance: f32,
    /// It steers around other agents.
    pub avoidance: bool,
    /// Someone else moves it (a character controller): the crowd works out its velocity
    /// and is told where it got to ([`Crowd::moved`]).
    pub external: bool,
}

impl Default for AgentParams {
    fn default() -> Self {
        AgentParams {
            radius: 0.4,
            height: 1.8,
            speed: 3.5,
            acceleration: 8.0,
            stopping_distance: 0.1,
            avoidance: true,
            external: false,
        }
    }
}

/// What an agent is doing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AgentState {
    /// Not on the navmesh (nothing near it to stand on).
    Off,
    /// On the ground: walking, or standing.
    Walking,
    /// Crossing off-mesh link `link` from `from` to `to`; `t` is how far (0..1).
    OnLink {
        link: u32,
        from: Vec3,
        to: Vec3,
        t: f32,
    },
}

#[derive(Clone, Debug)]
pub struct Agent {
    pub params: AgentParams,
    pub pos: Vec3,
    pub vel: Vec3,
    /// The velocity it wants (before steering around others).
    pub desired: Vec3,
    pub state: AgentState,
    /// It has no destination, or it's there (or as near as it can get).
    pub arrived: bool,
    /// Its destination can be reached (when it has one).
    pub reachable: bool,
    poly: Option<PolyRef>,
    target: Option<Vec3>,
    target_ref: Option<(PolyRef, Vec3)>,
    corridor: Vec<(PolyRef, Option<u32>)>,
    replan: bool,
    /// The destination moved: the corridor's end is moved after it if it can be.
    retarget: bool,
    /// Seconds since the path was last worked out in full (a corridor stretched after a
    /// moving destination is worked out again now and then: it can go round about).
    since_plan: f32,
    corners: Vec<Waypoint>,
}

impl Agent {
    pub fn destination(&self) -> Option<Vec3> {
        self.target
    }

    /// The path's corners from where it is, to its destination (or as near as it gets).
    pub fn corners(&self) -> &[Waypoint] {
        &self.corners
    }

    /// How far it still has to go along its path.
    pub fn remaining(&self) -> f32 {
        self.corners
            .windows(2)
            .map(|w| w[0].pos.distance(w[1].pos))
            .sum()
    }

    pub fn is_on_mesh(&self) -> bool {
        !matches!(self.state, AgentState::Off)
    }
}

/// Agents walking one navmesh.
#[derive(Clone, Debug, Default)]
pub struct Crowd {
    agents: Vec<Option<Agent>>,
    /// Things in the way that aren't agents (where, how wide, how fast they go): agents
    /// steer round them and are pushed out of them, and they don't make way.
    pub obstacles: Vec<(Vec3, f32, Vec3)>,
    /// Paths searched for so far (A*, each): what moving destinations cost.
    pub searches: usize,
}

/// How far ahead (seconds) agents look for others they might bump into.
const HORIZON: f32 = 2.0;
/// The most paths worked out in one step (the rest wait for the next).
const PLANS_PER_STEP: usize = 16;
/// A corridor stretched after a moving destination is worked out in full again this often
/// (seconds).
const REPLAN_AFTER: f32 = 1.0;

impl Crowd {
    pub fn new() -> Crowd {
        Crowd::default()
    }

    /// Adds an agent at `pos`; its id.
    pub fn add(&mut self, mesh: &NavMesh, pos: Vec3, params: AgentParams) -> usize {
        let mut a = Agent {
            params,
            pos,
            vel: Vec3::ZERO,
            desired: Vec3::ZERO,
            state: AgentState::Off,
            arrived: true,
            reachable: true,
            poly: None,
            target: None,
            target_ref: None,
            corridor: Vec::new(),
            replan: false,
            retarget: false,
            since_plan: 0.0,
            corners: Vec::new(),
        };
        place(mesh, &mut a);
        match self.agents.iter().position(Option::is_none) {
            Some(k) => {
                self.agents[k] = Some(a);
                k
            }
            None => {
                self.agents.push(Some(a));
                self.agents.len() - 1
            }
        }
    }

    pub fn remove(&mut self, id: usize) {
        if let Some(a) = self.agents.get_mut(id) {
            *a = None;
        }
    }

    pub fn get(&self, id: usize) -> Option<&Agent> {
        self.agents.get(id)?.as_ref()
    }

    pub fn get_mut(&mut self, id: usize) -> Option<&mut Agent> {
        self.agents.get_mut(id)?.as_mut()
    }

    pub fn len(&self) -> usize {
        self.agents.iter().flatten().count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn ids(&self) -> impl Iterator<Item = usize> + '_ {
        self.agents
            .iter()
            .enumerate()
            .filter_map(|(k, a)| a.as_ref().map(|_| k))
    }

    /// Sends an agent somewhere (`None`: stop where it is).
    ///
    /// Set every frame (a target that moves) it's cheap: the path is only worked out again
    /// when the destination leaves the ground round the corridor it's on.
    pub fn set_destination(&mut self, id: usize, to: Option<Vec3>) {
        if let Some(a) = self.get_mut(id) {
            match (a.target, to) {
                // Where it's already going.
                (Some(old), Some(new)) if old.distance_squared(new) < 1e-6 => {}
                // Moved: the corridor's end follows it (in `update`, with the mesh).
                (Some(_), Some(_)) if !a.corridor.is_empty() && !a.replan => {
                    a.target = to;
                    a.retarget = true;
                }
                _ => {
                    a.target = to;
                    a.target_ref = None;
                    a.replan = to.is_some();
                    a.retarget = false;
                    a.arrived = to.is_none();
                    a.reachable = true;
                    if to.is_none() {
                        a.corridor.clear();
                        a.corners.clear();
                    }
                }
            }
        }
    }

    /// Puts an agent somewhere else at once (its path worked out again from there).
    pub fn warp(&mut self, mesh: &NavMesh, id: usize, pos: Vec3) {
        if let Some(a) = self.get_mut(id) {
            a.pos = pos;
            a.vel = Vec3::ZERO;
            a.poly = None;
            a.state = AgentState::Off;
            place(mesh, a);
            if a.target.is_some() {
                a.replan = true;
            }
        }
    }

    /// Paths are worked out again (the mesh changed).
    pub fn replan_all(&mut self) {
        for a in self.agents.iter_mut().flatten() {
            if a.target.is_some() {
                a.replan = true;
                a.target_ref = None;
            }
            a.poly = None;
        }
    }

    /// An agent moved by someone else got to `pos`.
    pub fn moved(&mut self, mesh: &NavMesh, id: usize, pos: Vec3) {
        let Some(a) = self.get_mut(id) else {
            return;
        };
        if matches!(a.state, AgentState::OnLink { .. }) {
            a.pos = pos;
            return;
        }
        match a.poly.filter(|r| mesh.is_valid(*r)) {
            Some(r) => {
                let (p, visited) = mesh.move_along(r, a.pos, pos);
                // Off the ground by more than a step (fell, was pushed off): found again.
                if xz(p).distance(xz(pos)) > a.params.radius {
                    a.pos = pos;
                    a.poly = None;
                    place(mesh, a);
                } else {
                    a.pos = Vec3::new(pos.x, pos.y, pos.z);
                    follow(a, &visited);
                }
            }
            None => {
                a.pos = pos;
                place(mesh, a);
            }
        }
    }

    /// Moves every agent `dt` seconds on.
    pub fn update(&mut self, mesh: &NavMesh, dt: f32) {
        if dt <= 0.0 {
            return;
        }
        let mut plans = 0;
        for a in self.agents.iter_mut().flatten() {
            if a.poly.is_none_or(|r| !mesh.is_valid(r))
                && !matches!(a.state, AgentState::OnLink { .. })
            {
                a.poly = None;
                place(mesh, a);
            }
            let stale = a.corridor.iter().any(|(r, _)| !mesh.is_valid(*r));
            a.since_plan += dt;
            if a.retarget && !a.replan && !stale {
                a.retarget = false;
                if !retarget(mesh, a) || a.since_plan > REPLAN_AFTER {
                    a.replan = true;
                }
            }
            if a.target.is_some() && (a.replan || stale) && plans < PLANS_PER_STEP {
                a.retarget = false;
                self.searches += 1;
                plans += 1;
                plan(mesh, a);
            }
            steer(mesh, a);
        }
        // Steering around each other: from where everyone is now.
        let snapshot: Vec<Option<(Vec3, Vec3, f32, bool)>> = self
            .agents
            .iter()
            .map(|a| {
                a.as_ref()
                    .filter(|a| a.is_on_mesh())
                    .map(|a| (a.pos, a.vel, a.params.radius, a.params.avoidance))
            })
            .collect();
        for (k, slot) in self.agents.iter_mut().enumerate() {
            let Some(a) = slot else {
                continue;
            };
            if !matches!(a.state, AgentState::Walking) {
                continue;
            }
            let mut wanted = a.desired;
            if a.params.avoidance && wanted.length_squared() > 1e-6 {
                let range = a.params.radius * 2.0 + a.params.speed * HORIZON;
                let mut near: Vec<(Vec2, Vec2, f32, bool)> = snapshot
                    .iter()
                    .enumerate()
                    .filter(|(j, _)| *j != k)
                    .filter_map(|(_, o)| *o)
                    .filter(|(p, ..)| {
                        xz(*p).distance_squared(xz(a.pos)) < range * range
                            && (p.y - a.pos.y).abs() < a.params.height
                    })
                    .map(|(p, v, r, _)| (xz(p), xz(v), r, true))
                    .collect();
                near.extend(
                    self.obstacles
                        .iter()
                        .filter(|(p, r, _)| {
                            xz(*p).distance(xz(a.pos)) < range + r
                                && (p.y - a.pos.y).abs() < a.params.height + r
                        })
                        .map(|&(p, r, v)| (xz(p), xz(v), r, false)),
                );
                let v = avoid(
                    xz(a.pos),
                    xz(a.vel),
                    xz(wanted),
                    a.params.radius,
                    a.params.speed,
                    &near,
                );
                wanted = Vec3::new(v.x, 0.0, v.y);
            }
            // Towards what it wants, as fast as it can change.
            let dv = wanted - a.vel;
            let max = a.params.acceleration * dt;
            a.vel += if dv.length() > max {
                dv.normalize() * max
            } else {
                dv
            };
            a.vel.y = 0.0;
        }
        // Moved.
        for a in self.agents.iter_mut().flatten() {
            match a.state {
                AgentState::OnLink { link, from, to, t } => {
                    let len = from.distance(to).max(0.01);
                    let t = (t + dt * a.params.speed / len).min(1.0);
                    let arc = (len * 0.25).clamp(0.2, 1.5) * 4.0 * t * (1.0 - t);
                    a.pos = from.lerp(to, t) + Vec3::Y * arc;
                    a.vel = (to - from) / len * a.params.speed;
                    if t >= 1.0 {
                        a.state = AgentState::Walking;
                        a.pos = to;
                        a.poly = None;
                        place(mesh, a);
                        // The path goes on from past the link.
                        if let Some(i) = a.corridor.iter().position(|(_, via)| *via == Some(link)) {
                            a.corridor.drain(..i);
                            if let Some(first) = a.corridor.first_mut() {
                                first.1 = None;
                            }
                        } else if a.target.is_some() {
                            a.replan = true;
                        }
                    } else {
                        a.state = AgentState::OnLink { link, from, to, t };
                    }
                }
                AgentState::Walking if !a.params.external => {
                    let Some(r) = a.poly else {
                        continue;
                    };
                    let to = a.pos + a.vel * dt;
                    let (p, visited) = mesh.move_along(r, a.pos, to);
                    a.pos = p;
                    follow(a, &visited);
                }
                _ => {}
            }
        }
        self.separate(mesh);
    }

    /// Agents overlapping each other pushed apart (each half the way, a few times over).
    fn separate(&mut self, mesh: &NavMesh) {
        for _ in 0..4 {
            let snapshot: Vec<Option<(Vec3, f32)>> = self
                .agents
                .iter()
                .map(|a| {
                    a.as_ref()
                        .filter(|a| matches!(a.state, AgentState::Walking) && !a.params.external)
                        .map(|a| (a.pos, a.params.radius))
                })
                .collect();
            for (k, slot) in self.agents.iter_mut().enumerate() {
                let Some(a) = slot else {
                    continue;
                };
                let Some((p, r)) = snapshot[k] else {
                    continue;
                };
                let mut push = Vec2::ZERO;
                let mut n = 0.0;
                for (j, o) in snapshot.iter().enumerate() {
                    let Some((q, s)) = o else {
                        continue;
                    };
                    if j == k || (q.y - p.y).abs() > a.params.height {
                        continue;
                    }
                    let d = xz(p) - xz(*q);
                    let dist = d.length();
                    let pen = r + s - dist;
                    if pen <= 0.0 {
                        continue;
                    }
                    // On the same spot: apart by who's who.
                    let dir = if dist > 1e-4 {
                        d / dist
                    } else if k < j {
                        Vec2::X
                    } else {
                        -Vec2::X
                    };
                    push += dir * pen * 0.5 * 0.7;
                    n += 1.0;
                }
                for &(q, s, _) in &self.obstacles {
                    if (q.y - p.y).abs() > a.params.height + s {
                        continue;
                    }
                    let d = xz(p) - xz(q);
                    let dist = d.length();
                    let pen = r + s - dist;
                    if pen > 0.0 {
                        push += d.normalize_or(Vec2::X) * pen;
                        n += 1.0;
                    }
                }
                if n > 0.0
                    && let Some(poly) = a.poly
                {
                    let delta = push / n;
                    let to = a.pos + Vec3::new(delta.x, 0.0, delta.y);
                    let (p, visited) = mesh.move_along(poly, a.pos, to);
                    a.pos = p;
                    follow(a, &visited);
                }
            }
        }
    }
}

/// Finds the agent's polygon (near where it is), or marks it off the mesh.
fn place(mesh: &NavMesh, a: &mut Agent) {
    let reach = Vec3::new(
        a.params.radius * 2.0 + mesh.settings.cell_size,
        a.params.height * 0.5 + mesh.settings.max_climb,
        a.params.radius * 2.0 + mesh.settings.cell_size,
    );
    match mesh.nearest(a.pos, reach) {
        Some((r, p)) => {
            a.poly = Some(r);
            if !a.params.external {
                a.pos = p;
            }
            if !matches!(a.state, AgentState::OnLink { .. }) {
                a.state = AgentState::Walking;
            }
        }
        None => {
            a.poly = None;
            a.state = AgentState::Off;
        }
    }
}

/// Works out the agent's path to its destination.
fn plan(mesh: &NavMesh, a: &mut Agent) {
    a.replan = false;
    a.since_plan = 0.0;
    let (Some(start), Some(target)) = (a.poly, a.target) else {
        return;
    };
    let reach = Vec3::new(
        a.params.radius * 4.0 + mesh.settings.cell_size,
        a.params.height + mesh.settings.max_climb,
        a.params.radius * 4.0 + mesh.settings.cell_size,
    );
    let end = match a.target_ref.filter(|(r, _)| mesh.is_valid(*r)) {
        Some(e) => e,
        None => match mesh
            .nearest(target, reach)
            .or_else(|| mesh.nearest(target, reach * Vec3::new(4.0, 4.0, 4.0)))
        {
            Some(e) => e,
            None => {
                // Nowhere near the mesh: nowhere to go.
                a.corridor.clear();
                a.corners.clear();
                a.reachable = false;
                a.arrived = true;
                return;
            }
        },
    };
    a.target_ref = Some(end);
    let (corridor, complete) = mesh.poly_path(start, a.pos, end.0, end.1);
    a.reachable = complete;
    a.corridor = corridor;
    a.arrived = false;
}

/// Moves the corridor's end to the agent's new destination without a search: cut short
/// when it's on a polygon of the corridor, stretched when it's a walk along the ground from
/// the old one. False when it's neither (a new path is needed).
fn retarget(mesh: &NavMesh, a: &mut Agent) -> bool {
    let (Some(target), Some((old_ref, old_pos))) = (a.target, a.target_ref) else {
        return false;
    };
    if a.corridor.is_empty() || !mesh.is_valid(old_ref) {
        return false;
    }
    let reach = Vec3::new(
        a.params.radius * 4.0 + mesh.settings.cell_size,
        a.params.height + mesh.settings.max_climb,
        a.params.radius * 4.0 + mesh.settings.cell_size,
    );
    let Some((r, p)) = mesh.nearest(target, reach) else {
        return false;
    };
    if let Some(i) = a.corridor.iter().position(|(c, _)| *c == r) {
        a.corridor.truncate(i + 1);
        a.target_ref = Some((r, p));
        a.reachable = true;
        return true;
    }
    // Only from the corridor's end (an unreachable destination's end isn't its polygon).
    if a.corridor.last().is_none_or(|(c, _)| *c != old_ref) {
        return false;
    }
    let (end, visited) = mesh.move_along(old_ref, old_pos, p);
    if visited.last() != Some(&r) || xz(end).distance(xz(p)) > 0.05 {
        return false;
    }
    for &v in &visited[1..] {
        // Back over its own steps: the loop cut out.
        if let Some(j) = a.corridor.iter().position(|(c, _)| *c == v) {
            a.corridor.truncate(j + 1);
        } else {
            a.corridor.push((v, None));
        }
    }
    a.target_ref = Some((r, p));
    true
}

/// The corridor after moving through these polygons (from its first to where it is now).
fn follow(a: &mut Agent, visited: &[PolyRef]) {
    let Some(&now) = visited.last() else {
        return;
    };
    a.poly = Some(now);
    if a.corridor.is_empty() {
        return;
    }
    // Furthest along the corridor that was passed through.
    for (i, (r, _)) in a.corridor.iter().enumerate().rev() {
        if let Some(c) = visited.iter().position(|v| v == r) {
            let mut new: Vec<(PolyRef, Option<u32>)> =
                visited[c + 1..].iter().rev().map(|&v| (v, None)).collect();
            new.extend_from_slice(&a.corridor[i..]);
            if let Some(f) = new.first_mut() {
                f.1 = None;
            }
            a.corridor = new;
            return;
        }
    }
    // Off its corridor altogether: a new path.
    if a.target.is_some() {
        a.replan = true;
    }
}

/// The agent's wanted velocity along its path (and onto an off-mesh link when it's at one).
fn steer(mesh: &NavMesh, a: &mut Agent) {
    a.desired = Vec3::ZERO;
    if !matches!(a.state, AgentState::Walking) || a.target.is_none() || a.corridor.is_empty() {
        a.corners.clear();
        if a.target.is_none() {
            a.arrived = true;
        }
        return;
    }
    let Some(&(end_ref, end_pos)) = a.target_ref.as_ref() else {
        return;
    };
    let end = if a.corridor.last().is_some_and(|(r, _)| *r == end_ref) {
        end_pos
    } else {
        let last = a.corridor[a.corridor.len() - 1].0;
        mesh.closest_on(last, end_pos)
    };
    a.corners = mesh.straight_path(a.pos, end, &a.corridor);
    let Some(next) = a.corners.get(1).copied() else {
        a.arrived = true;
        return;
    };
    // At an off-mesh link's start: onto it.
    let onto = match (a.corners[0].link, next.link) {
        (Some(link), _) => Some((link, next.pos)),
        (None, Some(link)) if xz(next.pos).distance(xz(a.pos)) < a.params.radius.max(0.1) => {
            a.corners.get(2).map(|w| (link, w.pos))
        }
        _ => None,
    };
    if let Some((link, to)) = onto {
        a.state = AgentState::OnLink {
            link,
            from: a.pos,
            to,
            t: 0.0,
        };
        return;
    }
    let remaining = a.remaining();
    let last_leg = a.corners.len() == 2 && next.link.is_none();
    if last_leg && remaining <= a.params.stopping_distance.max(0.05) {
        a.arrived = true;
        a.desired = Vec3::ZERO;
        return;
    }
    a.arrived = false;
    let to = xz(next.pos) - xz(a.pos);
    let dir = to.normalize_or_zero();
    // Slowing down to stop at the end (not at corners), from as far as its braking takes
    // (or twice its radius).
    let brake = (a.params.speed * a.params.speed / a.params.acceleration.max(0.1))
        .max(a.params.radius * 2.0);
    let scale = if a.corners.iter().skip(1).any(|w| w.link.is_some()) {
        1.0
    } else {
        (remaining / brake).clamp(0.0, 1.0)
    };
    let v = dir * a.params.speed * scale;
    a.desired = Vec3::new(v.x, 0.0, v.y);
}

/// The velocity to take among a few around `desired` (and stopping): the one least likely to
/// bump into these others soon (each assumed to do half the dodging), and nearest what's
/// wanted.
fn avoid(
    pos: Vec2,
    vel: Vec2,
    desired: Vec2,
    radius: f32,
    vmax: f32,
    others: &[(Vec2, Vec2, f32, bool)],
) -> Vec2 {
    if others.is_empty() || vmax <= 0.0 {
        return desired;
    }
    let dir = desired.normalize_or(Vec2::X);
    let mut cands = vec![desired, Vec2::ZERO, vel];
    for ring in [0.4, 0.75, 1.0] {
        for k in 0..12 {
            let a = k as f32 * std::f32::consts::TAU / 12.0;
            let d = Vec2::from_angle(a).rotate(dir);
            cands.push(d * vmax * ring);
        }
    }
    let inv = 1.0 / vmax;
    let mut best = (f32::INFINITY, desired);
    for c in cands {
        let mut tmin = HORIZON;
        let mut side = 0.0;
        for &(p, v, r, reciprocal) in others {
            let dp = p - pos;
            // Another agent does half the dodging; an obstacle none.
            let vab = if reciprocal { c * 2.0 - vel - v } else { c - v };
            let rr = radius + r;
            // Heading at them costs a little, passing them on one side (the same for
            // everyone) less than on the other: fewer dances face to face.
            let dn = dp.normalize_or_zero();
            let right = Vec2::new(dn.y, -dn.x);
            let vn = vab.normalize_or_zero();
            side += (dn.dot(vn) * 0.5 + 0.5)
                .min(right.dot(vn) * 2.0)
                .clamp(0.0, 1.0);
            let a = vab.length_squared();
            let b = dp.dot(vab);
            let cc = dp.length_squared() - rr * rr;
            let t = if cc < 0.0 {
                // Overlapping: only moving apart is fine.
                if b > 0.0 { 0.0 } else { HORIZON }
            } else if a < 1e-8 {
                HORIZON
            } else {
                let disc = b * b - a * cc;
                if disc < 0.0 {
                    HORIZON
                } else {
                    let t = (b - disc.sqrt()) / a;
                    if t >= 0.0 { t } else { HORIZON }
                }
            };
            tmin = tmin.min(t);
        }
        let pen = 2.0 * (c - desired).length() * inv
            + 0.75 * (c - vel).length() * inv
            + 2.5 / (0.1 + tmin / HORIZON)
            + 0.75 * side / others.len() as f32;
        if pen < best.0 {
            best = (pen, c);
        }
    }
    best.1
}
