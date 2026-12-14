//! Navigation as the game plays: the scene's baked navmesh, its Nav Agents walking it (put
//! where they walk, or moved through their Character Controller), Nav Obstacles cutting it
//! where they come to rest (their tiles baked again), and what scripts ask of it
//! (`Navigation`, `self.agent`).

use std::collections::HashMap;

use glam::{Mat4, Quat, Vec3};
use umbara_nav::{
    AgentParams, AgentState, BakeSettings, Crowd, NavMesh, OffMeshLink, Source, Volume,
};
use umbara_physics::Physics;
use umbara_scene::components::CharacterController;
use umbara_scene::navigation::{NavAgent, NavArea, NavLink, NavObstacle};
use umbara_scene::settings::NavigationSettings;
use umbara_scene::{Entity, Scene};

/// How a scene's settings bake.
pub fn bake_settings(s: &NavigationSettings) -> BakeSettings {
    let cell = s.cell_size.max(0.02);
    BakeSettings {
        cell_size: cell,
        cell_height: s.cell_height.max(0.02),
        agent_radius: s.agent_radius.max(0.0),
        agent_height: s.agent_height.max(0.1),
        max_climb: s.max_climb.max(0.0),
        max_slope: s.max_slope.clamp(0.0, 89.0),
        tile_size: s.tile_size.clamp(16, 512),
        min_region_area: (s.min_region_area.max(0.0) / (cell * cell)).round() as u32,
        max_edge_error: 1.3,
    }
}

fn box_volume(m: Mat4, center: Vec3, size: Vec3, area: u8) -> Volume {
    let local =
        Mat4::from_scale_rotation_translation(size.max(Vec3::splat(1e-3)), Quat::IDENTITY, center);
    Volume {
        to_local: (m * local).inverse(),
        area,
    }
}

fn box_bounds(m: Mat4, center: Vec3, size: Vec3) -> (Vec3, Vec3) {
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    for k in 0..8 {
        let c = Vec3::new(
            if k & 1 == 0 { -0.5 } else { 0.5 },
            if k & 2 == 0 { -0.5 } else { 0.5 },
            if k & 4 == 0 { -0.5 } else { 0.5 },
        );
        let p = m.transform_point3(center + c * size);
        lo = lo.min(p);
        hi = hi.max(p);
    }
    (lo, hi)
}

/// The areas of the scene's Nav Areas (each cost its own area, unwalkable ones none), and
/// each area's cost.
fn areas(scene: &Scene) -> (Vec<Volume>, Vec<f32>) {
    let mut costs = vec![0.0, 1.0];
    let mut volumes = Vec::new();
    for e in scene.active_with::<NavArea>() {
        let Some(a) = scene.get::<NavArea>(e).filter(|a| a.enabled) else {
            continue;
        };
        let area = if !a.walkable {
            umbara_nav::NULL_AREA
        } else {
            let cost = a.cost.max(0.01);
            match costs.iter().skip(2).position(|c| (*c - cost).abs() < 1e-4) {
                Some(k) => (k + 2) as u8,
                None if costs.len() < 255 => {
                    costs.push(cost);
                    (costs.len() - 1) as u8
                }
                None => (costs.len() - 1) as u8,
            }
        };
        volumes.push(box_volume(scene.global_matrix(e), Vec3::ZERO, a.size, area));
    }
    (volumes, costs)
}

/// The scene's Nav Links.
fn links(scene: &Scene) -> Vec<OffMeshLink> {
    scene
        .active_with::<NavLink>()
        .into_iter()
        .filter_map(|e| {
            let l = scene.get::<NavLink>(e).filter(|l| l.enabled)?;
            let m = scene.global_matrix(e);
            Some(OffMeshLink {
                start: m.transform_point3(Vec3::ZERO),
                end: m.transform_point3(l.end),
                bidirectional: l.bidirectional,
                cost: l.cost.max(0.01),
                owner: scene.id(e).0,
            })
        })
        .collect()
}

/// Whether an entity's colliders are left out of the ground: agents, and obstacles (they
/// cut the mesh themselves, or are steered round).
fn not_ground(scene: &Scene, e: Entity) -> bool {
    scene.has::<NavAgent>(e) || scene.has::<NavObstacle>(e)
}

/// What the scene's navmesh is baked from: the triangles of its colliders that don't move
/// (physics must have them: synced, with their meshes), its Nav Areas and the Nav Obstacles
/// that carve, its Nav Links, and its areas' costs.
pub fn source(
    scene: &Scene,
    physics: &Physics,
    settings: &NavigationSettings,
) -> (Source, Vec<OffMeshLink>, Vec<f32>) {
    let tris = physics.static_triangles(settings.layers, &|e| not_ground(scene, e));
    let (mut volumes, costs) = areas(scene);
    for e in scene.active_with::<NavObstacle>() {
        if let Some(o) = scene.get::<NavObstacle>(e).filter(|o| o.enabled && o.carve) {
            volumes.push(box_volume(
                scene.global_matrix(e),
                o.center,
                o.size,
                umbara_nav::NULL_AREA,
            ));
        }
    }
    (Source { tris, volumes }, links(scene), costs)
}

/// What [`NavMesh::bake`] takes to bake the scene's navmesh: its [`source`], with the bake's
/// settings, its links and its areas' costs. Errors when there's nothing to bake it from.
pub type BakeInput = (Source, BakeSettings, Vec<OffMeshLink>, Vec<f32>);

/// What the scene's navmesh is baked from (physics synced with it, its meshes provided).
pub fn bake_input(scene: &Scene, physics: &Physics) -> Result<BakeInput, String> {
    let settings = &scene.settings.navigation;
    let (src, links, costs) = source(scene, physics, settings);
    if src.tris.is_empty() {
        return Err(
            "there are no colliders that don't move to bake the navmesh from (give the ground a Collider, without a Rigid Body or with a static one)".to_owned(),
        );
    }
    Ok((src, bake_settings(settings), links, costs))
}

/// Bakes the scene's navmesh (physics synced with it, its meshes provided).
pub fn bake(scene: &Scene, physics: &Physics) -> Result<NavMesh, String> {
    let (src, settings, links, costs) = bake_input(scene, physics)?;
    NavMesh::bake(&src, settings, links, costs)
}

struct Tracked {
    id: usize,
    /// Where it was put last (its feet): moved elsewhere since, it was moved by someone else.
    written: Vec3,
    external: bool,
    /// The off-mesh link it was crossing.
    link: Option<u32>,
}

struct Obstacle {
    now: (Mat4, Vec3, Vec3),
    still: f32,
    /// What the mesh was last cut with (its box's bounds).
    carved: Option<(Vec3, Vec3)>,
}

/// An agent began or ended crossing a Nav Link.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LinkEvent {
    Start { agent: Entity, link: u64 },
    End { agent: Entity, link: u64 },
}

/// The scene's navigation as it plays.
#[derive(Default)]
pub struct Navigation {
    mesh: Option<NavMesh>,
    /// The bake the scene points at, and whether it's been asked for (or failed).
    guid: String,
    asked: bool,
    crowd: Crowd,
    agents: HashMap<Entity, Tracked>,
    /// Destinations set before an agent was on the mesh.
    pending: HashMap<Entity, Option<Vec3>>,
    obstacles: HashMap<Entity, Obstacle>,
    /// The ground's triangles, gathered once (when an obstacle first cuts the mesh).
    ground: Option<Vec<[Vec3; 3]>>,
    /// Obstacles have been seen once since the mesh was loaded.
    started: bool,
    /// Agents in a scene with no navmesh have been warned about.
    warned: bool,
    pub events: Vec<LinkEvent>,
    /// Problems for the console.
    pub problems: Vec<String>,
}

/// How long an obstacle keeps still before the mesh is cut round it (seconds).
const SETTLE: f32 = 0.25;

impl Navigation {
    /// The bake the scene wants, if it isn't loaded and hasn't been asked for.
    pub fn wanted(&mut self, scene: &Scene) -> Option<String> {
        let g = scene.settings.navigation.data.guid();
        if g != self.guid {
            self.guid = g.to_owned();
            self.asked = false;
            self.mesh = None;
            self.reset();
        }
        if self.guid.is_empty() || self.asked {
            return None;
        }
        self.asked = true;
        Some(self.guid.clone())
    }

    /// The bake the scene wants, as its file holds it.
    pub fn provide(&mut self, guid: &str, bytes: Result<Vec<u8>, String>) {
        if guid != self.guid {
            return;
        }
        match bytes.and_then(|b| NavMesh::from_bytes(&b)) {
            Ok(m) => {
                self.mesh = Some(m);
                self.reset();
            }
            Err(e) => self.problems.push(format!("Navigation: {e}")),
        }
    }

    /// A navmesh to use (tests, the editor's fresh bake).
    pub fn set_mesh(&mut self, mesh: Option<NavMesh>) {
        self.mesh = mesh;
        self.asked = true;
        self.reset();
    }

    fn reset(&mut self) {
        self.crowd = Crowd::new();
        self.agents.clear();
        self.obstacles.clear();
        self.ground = None;
        self.started = false;
    }

    pub fn mesh(&self) -> Option<&NavMesh> {
        self.mesh.as_ref()
    }

    fn params(a: &NavAgent, external: bool) -> AgentParams {
        AgentParams {
            radius: a.radius.max(0.01),
            height: a.height.max(0.1),
            speed: a.speed.max(0.0),
            acceleration: a.acceleration.max(0.01),
            stopping_distance: a.stopping_distance.max(0.0),
            avoidance: a.avoidance,
            external,
        }
    }

    fn feet(scene: &Scene, e: Entity, a: &NavAgent) -> Vec3 {
        scene.global_matrix(e).transform_point3(Vec3::ZERO) - Vec3::Y * a.base_offset
    }

    /// The agent of entity `e` on the mesh now (made if it's new), its id in the crowd.
    fn ensure(&mut self, scene: &Scene, e: Entity) -> Option<usize> {
        if let Some(t) = self.agents.get(&e) {
            return Some(t.id);
        }
        let mesh = self.mesh.as_ref()?;
        let a = scene.get::<NavAgent>(e).filter(|a| a.enabled)?;
        if !scene.active_in_hierarchy(e) {
            return None;
        }
        let external = scene
            .get::<CharacterController>(e)
            .is_some_and(|c| c.enabled);
        let feet = Self::feet(scene, e, &a);
        let id = self.crowd.add(mesh, feet, Self::params(&a, external));
        if self
            .crowd
            .get(id)
            .is_some_and(|g| matches!(g.state, AgentState::Off))
        {
            self.problems.push(format!(
                "Navigation: {} is nowhere near the navmesh: it stands still (move it onto \
                 the ground, or bake again)",
                scene.name(e)
            ));
        }
        if let Some(dest) = self.pending.remove(&e) {
            self.crowd.set_destination(id, dest);
        }
        self.agents.insert(
            e,
            Tracked {
                id,
                written: feet,
                external,
                link: None,
            },
        );
        Some(id)
    }

    /// Moves everything a frame (`dt` seconds) on.
    pub fn step(&mut self, scene: &mut Scene, physics: &mut Physics, dt: f32) {
        if self.mesh.is_none() {
            // Said once: agents with nowhere to walk (a bake still loading isn't missing).
            if self.guid.is_empty() && !self.warned && !scene.active_with::<NavAgent>().is_empty() {
                self.warned = true;
                self.problems.push(
                    "Navigation: the scene has Nav Agents but no navmesh: they stand still \
                     (bake one in Window > Navigation)"
                        .to_owned(),
                );
            }
            return;
        }
        if dt <= 0.0 {
            return;
        }
        // Agents come and go, and are moved by others.
        let present: Vec<Entity> = scene
            .active_with::<NavAgent>()
            .into_iter()
            .filter(|&e| scene.get::<NavAgent>(e).is_some_and(|a| a.enabled))
            .collect();
        let gone: Vec<Entity> = self
            .agents
            .keys()
            .copied()
            .filter(|e| !present.contains(e))
            .collect();
        for e in gone {
            if let Some(t) = self.agents.remove(&e) {
                self.crowd.remove(t.id);
            }
        }
        for &e in &present {
            let Some(id) = self.ensure(scene, e) else {
                continue;
            };
            let Some(a) = scene.get::<NavAgent>(e) else {
                continue;
            };
            let external = scene
                .get::<CharacterController>(e)
                .is_some_and(|c| c.enabled);
            let feet = Self::feet(scene, e, &a);
            let Some(mesh) = self.mesh.as_ref() else {
                return;
            };
            if let Some(t) = self.agents.get_mut(&e) {
                t.external = external;
                let moved = feet.distance(t.written) > 1e-3;
                if let Some(agent) = self.crowd.get_mut(id) {
                    agent.params = Self::params(&a, external);
                }
                if moved && !external {
                    self.crowd.warp(mesh, id, feet);
                } else if moved {
                    self.crowd.moved(mesh, id, feet);
                }
            }
        }
        self.obstacles(scene, physics, dt);
        let Some(mesh) = self.mesh.as_ref() else {
            return;
        };
        self.crowd.update(mesh, dt);
        // Where they got to, back on their entities.
        for (&e, t) in self.agents.iter_mut() {
            let Some(agent) = self.crowd.get(t.id) else {
                continue;
            };
            let Some(a) = scene.get::<NavAgent>(e) else {
                continue;
            };
            let on_link = match agent.state {
                AgentState::OnLink { link, .. } => Some(link),
                _ => None,
            };
            if on_link != t.link {
                let owner = |k: u32| mesh.offmesh_links().get(k as usize).map_or(0, |l| l.owner);
                if let Some(k) = t.link {
                    self.events.push(LinkEvent::End {
                        agent: e,
                        link: owner(k),
                    });
                }
                if let Some(k) = on_link {
                    self.events.push(LinkEvent::Start {
                        agent: e,
                        link: owner(k),
                    });
                }
                t.link = on_link;
            }
            let vel = agent.vel;
            let mut feet = agent.pos;
            if t.external && on_link.is_none() {
                // Through the character controller: across, and down onto the ground.
                let flat = Vec3::new(vel.x, 0.0, vel.z) * dt;
                let down = (flat.length() + 0.05).max(9.81 * dt * dt);
                let before = Self::feet(scene, e, &a);
                physics.move_character(scene, e, flat - Vec3::Y * down, dt);
                feet = Self::feet(scene, e, &a);
                self.crowd.moved(mesh, t.id, feet);
                // How it really went (held back by what it ran into): what it says, and
                // what others steer round.
                if let Some(g) = self.crowd.get_mut(t.id) {
                    let went = (feet - before) / dt;
                    g.vel = Vec3::new(went.x, 0.0, went.z);
                }
            } else {
                set_world_position(scene, e, feet + Vec3::Y * a.base_offset);
            }
            if a.update_rotation {
                let flat = Vec3::new(vel.x, 0.0, vel.z);
                if flat.length() > 0.05 {
                    let want = Quat::from_rotation_y(flat.x.atan2(flat.z));
                    let now = scene.global_matrix(e).to_scale_rotation_translation().1;
                    let angle = now.angle_between(want);
                    let max = a.angular_speed.to_radians() * dt;
                    let rot = if angle <= max || angle < 1e-4 {
                        want
                    } else {
                        now.slerp(want, max / angle)
                    };
                    set_world_rotation(scene, e, rot);
                }
            }
            t.written = feet;
        }
    }

    /// Obstacles: those that don't carve are steered round where they are; those that do cut
    /// the mesh once they've kept still a moment (the tiles under where they were and are
    /// baked again).
    fn obstacles(&mut self, scene: &Scene, physics: &Physics, dt: f32) {
        let mut dodge = Vec::new();
        let mut redo: Vec<(Vec3, Vec3)> = Vec::new();
        let mut seen = Vec::new();
        for e in scene.active_with::<NavObstacle>() {
            let Some(o) = scene.get::<NavObstacle>(e).filter(|o| o.enabled) else {
                continue;
            };
            let m = scene.global_matrix(e);
            if !o.carve {
                let (lo, hi) = box_bounds(m, o.center, o.size);
                let c = (lo + hi) * 0.5;
                let r = ((hi - lo) * Vec3::new(0.5, 0.0, 0.5)).length();
                dodge.push((c, r, physics.velocity(e)));
                continue;
            }
            seen.push(e);
            let now = (m, o.center, o.size);
            // Those there when the mesh was loaded were baked into it.
            let baked = !self.started;
            let entry = self.obstacles.entry(e).or_insert(Obstacle {
                now,
                still: 0.0,
                carved: baked.then(|| box_bounds(m, o.center, o.size)),
            });
            let same = entry.now.0.abs_diff_eq(m, 1e-3)
                && entry.now.1.abs_diff_eq(o.center, 1e-4)
                && entry.now.2.abs_diff_eq(o.size, 1e-4);
            if same {
                entry.still += dt;
            } else {
                entry.now = now;
                entry.still = 0.0;
            }
            let bounds = box_bounds(m, o.center, o.size);
            if entry.still >= SETTLE && entry.carved != Some(bounds) {
                // Baked with the obstacle where it was (an obstacle in the bake, or moved
                // since): the old place too.
                if let Some(old) = entry.carved {
                    redo.push(old);
                }
                redo.push(bounds);
                entry.carved = Some(bounds);
            }
        }
        // Obstacles gone: where they were.
        let gone: Vec<Entity> = self
            .obstacles
            .keys()
            .copied()
            .filter(|e| !seen.contains(e))
            .collect();
        for e in gone {
            if let Some(o) = self.obstacles.remove(&e)
                && let Some(b) = o.carved
            {
                redo.push(b);
            }
        }
        self.crowd.obstacles = dodge;
        self.started = true;
        if redo.is_empty() {
            return;
        }
        let Some(mesh) = self.mesh.as_mut() else {
            return;
        };
        let settings = &scene.settings.navigation;
        let tris = self
            .ground
            .get_or_insert_with(|| {
                physics.static_triangles(settings.layers, &|e| not_ground(scene, e))
            })
            .clone();
        let (mut volumes, _) = areas(scene);
        for o in self.obstacles.values() {
            if o.carved.is_some() {
                let (m, c, s) = o.now;
                volumes.push(box_volume(m, c, s, umbara_nav::NULL_AREA));
            }
        }
        let mut tiles = Vec::new();
        let margin = Vec3::splat(mesh.settings.agent_radius + mesh.settings.cell_size * 2.0);
        for (lo, hi) in redo {
            for t in mesh.tiles_in(lo - margin, hi + margin) {
                if !tiles.contains(&t) {
                    tiles.push(t);
                }
            }
        }
        mesh.rebake(&Source { tris, volumes }, &tiles);
        self.crowd.replan_all();
    }

    // ---- What scripts ask ----

    pub fn set_destination(&mut self, scene: &Scene, e: Entity, to: Option<Vec3>) {
        match self.ensure(scene, e) {
            Some(id) => self.crowd.set_destination(id, to),
            None => {
                self.pending.insert(e, to);
            }
        }
    }

    pub fn warp(&mut self, scene: &mut Scene, e: Entity, to: Vec3) {
        let Some(a) = scene.get::<NavAgent>(e) else {
            return;
        };
        set_world_position(scene, e, to + Vec3::Y * a.base_offset);
        if let (Some(id), Some(mesh)) = (self.ensure(scene, e), self.mesh.as_ref()) {
            self.crowd.warp(mesh, id, to);
            if let Some(t) = self.agents.get_mut(&e) {
                t.written = self.crowd.get(id).map_or(to, |a| a.pos);
            }
        }
    }

    pub fn agent(&self, e: Entity) -> Option<&umbara_nav::Agent> {
        self.crowd.get(self.agents.get(&e)?.id)
    }

    /// A destination set before the agent was on the mesh.
    pub fn pending_destination(&self, e: Entity) -> Option<Vec3> {
        self.pending.get(&e).copied().flatten()
    }

    /// The agents' paths, for the editor to draw.
    pub fn paths(&self) -> Vec<Vec<Vec3>> {
        self.agents
            .values()
            .filter_map(|t| self.crowd.get(t.id))
            .filter(|a| !a.arrived)
            .map(|a| a.corners().iter().map(|w| w.pos).collect())
            .collect()
    }
}

/// Puts an entity at `p` in the world (under its parent).
fn set_world_position(scene: &mut Scene, e: Entity, p: Vec3) {
    let mut t = scene.transform(e);
    let parent = scene.parent(e).map(|p| scene.global_matrix(p));
    t.position = parent.map_or(p, |m| m.inverse().transform_point3(p));
    scene.set_transform(e, t);
}

fn set_world_rotation(scene: &mut Scene, e: Entity, r: Quat) {
    let mut t = scene.transform(e);
    let parent = scene
        .parent(e)
        .map(|p| scene.global_matrix(p).to_scale_rotation_translation().1);
    t.rotation = parent.map_or(r, |q| q.inverse() * r).normalize();
    scene.set_transform(e, t);
}
