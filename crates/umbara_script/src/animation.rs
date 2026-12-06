//! Animation playback in a running game: each Animation component's clip, advanced every
//! frame and applied to its entity and children; scripts play, stop, pause and scrub it.

use std::collections::{HashMap, HashSet};

use glam::{Quat, Vec3};
use umbara_scene::animation::Bindings;
use umbara_scene::animation::{self, AnimationClip};
use umbara_scene::animator::Pose;
use umbara_scene::animator::{
    AnimatorController, AnimatorEvent, AnimatorRun, apply_pose_bound, blend_poses,
};
use umbara_scene::components::{Animation, Animator, EntityId};
use umbara_scene::rig::{self, RetargetMap, RootMotionState};
use umbara_scene::{Entity, Scene};

/// Where an Animation component is in its clip.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Playhead {
    pub clip: String,
    pub time: f32,
    pub playing: bool,
    /// Moved by a script while stopped: applied once.
    pub dirty: bool,
    /// Fading from another clip (`crossfade`): it and where it is, and how far the fade is
    /// (seconds of `fade_len`).
    pub from: Option<(String, f32)>,
    pub fade: f32,
    pub fade_len: f32,
    /// Its clip has played a frame (its events at 0 played).
    pub started: bool,
    /// The time its clip's pose was last put on its entities at: moved back there by a
    /// script (a timeline holding it, every frame), there's nothing to apply again.
    pub posed: Option<f32>,
}

/// Every Animation component's playhead, and the clips (as the host provides them).
#[derive(Default)]
pub(crate) struct Animations {
    pub clips: HashMap<String, AnimationClip>,
    pub wanted: HashSet<String>,
    pub heads: HashMap<EntityId, Playhead>,
    /// Animator controllers (as the host provides them) and each Animator's run.
    pub controllers: HashMap<String, AnimatorController>,
    pub wanted_controllers: HashSet<String>,
    pub runs: HashMap<EntityId, (String, AnimatorRun)>,
    /// Clips and controllers the host couldn't load: not asked for again.
    pub missing: HashSet<String>,
    /// Where each Animation's and Animator's tracks land, kept between frames.
    pub bindings: HashMap<EntityId, Bindings>,
    /// Root motion as it goes, and retargeted skeletons' bones, per animated entity.
    pub motion: HashMap<EntityId, RootMotionState>,
    pub maps: HashMap<EntityId, RetargetMap>,
    /// The rest poses of clips (by clip) and of controllers' clips together (by
    /// controller), for retargeting.
    pub rests: HashMap<String, HashMap<String, (Vec3, Quat)>>,
}

/// What happens to a pose on its way to its entity besides being applied.
struct Rig<'a> {
    root_motion: bool,
    root_bone: &'a str,
    /// The rest pose of the skeleton its clips were made for: retargeted.
    retarget: Option<&'a HashMap<String, (Vec3, Quat)>>,
}

/// `pose` applied to `e`: retargeted to its skeleton, its root motion moving the entity
/// (the root bone kept over it), as `rig` says.
fn finish(
    scene: &mut Scene,
    e: Entity,
    mut pose: Pose,
    rig: Rig,
    bindings: &mut Bindings,
    motion: &mut RootMotionState,
    map: &mut RetargetMap,
) {
    if let Some(rest) = rig.retarget {
        rig::retarget_pose(scene, e, &mut pose, rest, map);
    }
    let moved = if rig.root_motion {
        rig::root_motion(scene, e, &mut pose, rig.root_bone, motion, bindings)
    } else {
        Vec3::ZERO
    };
    apply_pose_bound(scene, e, &pose, bindings);
    rig::apply_root_motion(scene, e, moved);
}

impl Animations {
    /// The clip's length, if it's there.
    pub fn length(&self, clip: &str) -> Option<f32> {
        self.clips.get(clip).map(AnimationClip::length)
    }

    /// `id`'s playhead, made from its component when first asked for.
    pub fn head(&mut self, scene: &Scene, id: EntityId) -> Option<&mut Playhead> {
        let e = scene.entity(id)?;
        let a = scene.get::<Animation>(e)?;
        Some(self.heads.entry(id).or_insert_with(|| Playhead {
            clip: a.clip.0.clone(),
            playing: a.play_on_start,
            ..Default::default()
        }))
    }

    /// One frame: playing clips advance by `dt` (at their speed), loop or stop at their end,
    /// and are applied (through a crossfade, if one is going on); those set to unscaled time
    /// advance by `real_dt`. Returns what the entities' scripts are told: clip events played
    /// past, animator states entered and left.
    pub fn step(
        &mut self,
        scene: &mut Scene,
        game_dt: f32,
        real_dt: f32,
    ) -> Vec<(EntityId, AnimatorEvent)> {
        let mut told = Vec::new();
        let mut seen = HashSet::new();
        for e in scene.active_with::<Animation>() {
            let Some(a) = scene.get::<Animation>(e) else {
                continue;
            };
            if !a.enabled {
                continue;
            }
            let dt = if a.unscaled_time { real_dt } else { game_dt };
            let id = scene.id(e);
            seen.insert(id);
            let Some(head) = self.head(scene, id) else {
                continue;
            };
            // Its clip changed (a script, the Inspector): from the start.
            if head.clip != a.clip.0 {
                head.clip = a.clip.0.clone();
                head.time = 0.0;
                head.started = false;
                head.posed = None;
            }
            let (playing, dirty, clip_ref) = (head.playing, head.dirty, head.clip.clone());
            let Some(clip) = self.clips.get(&clip_ref) else {
                if !clip_ref.is_empty() && !self.missing.contains(&clip_ref) {
                    self.wanted.insert(clip_ref);
                }
                continue;
            };
            let len = clip.length();
            let Some(head) = self.heads.get_mut(&id) else {
                continue;
            };
            let mut wrapped = false;
            // Gone round its end, either way (root motion).
            let mut looped = false;
            // Where it was: what root motion goes from.
            let was = if head.started { head.time } else { 0.0 };
            if playing {
                let before = if head.started { head.time } else { -1.0 };
                head.started = true;
                let raw = head.time + dt * a.speed;
                head.time = raw;
                if len > 0.0 {
                    if a.looping {
                        head.time = head.time.rem_euclid(len);
                        wrapped = raw >= len;
                        looped = raw >= len || raw < 0.0;
                    } else if head.time >= len {
                        head.time = len;
                        head.playing = false;
                    } else if head.time < 0.0 {
                        head.time = 0.0;
                        head.playing = false;
                    }
                }
                told.extend(
                    clip.events_between(before, head.time, wrapped)
                        .map(|ev| (id, AnimatorEvent::Clip(ev.clone()))),
                );
            }
            // A crossfade: the clip faded from goes on too.
            if let Some((g, t)) = head.from.clone() {
                head.fade += dt;
                if head.fade >= head.fade_len {
                    head.from = None;
                } else if let Some(fc) = self.clips.get(&g) {
                    let fl = fc.length();
                    let t = t + dt * a.speed;
                    let t = if a.looping && fl > 0.0 {
                        t.rem_euclid(fl)
                    } else {
                        t.min(fl)
                    };
                    head.from = Some((g, t));
                }
            }
            if playing || dirty || head.from.is_some() {
                head.dirty = false;
                let t = head.time;
                head.posed = Some(t);
                let b = self.bindings.entry(id).or_default();
                let from = head
                    .from
                    .as_ref()
                    .and_then(|(g, ft)| Some((self.clips.get(g)?, *ft)));
                if from.is_none() && !a.apply_root_motion && !a.retarget {
                    animation::apply_bound(scene, e, clip, t, b);
                } else {
                    let pose = match from {
                        Some((fc, ft)) => {
                            let w = (head.fade / head.fade_len.max(1e-6)).clamp(0.0, 1.0);
                            blend_poses(fc.pose(ft), clip.pose(t), w)
                        }
                        None => clip.pose(t),
                    };
                    let motion = self.motion.entry(id).or_default();
                    // The root bone's walk from where it was to now, from the clip itself
                    // (round its end when it looped); crossfading, from last frame's pose.
                    if looped {
                        motion.restart();
                    }
                    // (Retargeted, the bones are another skeleton's: from last frame's pose.)
                    if a.apply_root_motion
                        && playing
                        && from.is_none()
                        && !a.retarget
                        && let Some(path) = motion.bone(&pose, &a.root_bone).map(str::to_owned)
                        && let Some(track) = clip
                            .tracks
                            .iter()
                            .find(|k| k.path == path && k.property == "Transform.position")
                    {
                        let at = |time: f32| match track.sample(time) {
                            Some(animation::KeyValue::Vector(v)) => v,
                            _ => Vec3::ZERO,
                        };
                        let d = match (looped, a.speed < 0.0) {
                            (false, _) => at(t) - at(was),
                            (true, false) => at(len) - at(was) + at(t) - at(0.0),
                            (true, true) => at(0.0) - at(was) + at(t) - at(len),
                        };
                        motion.give(d);
                    }
                    let rest = if a.retarget {
                        Some(
                            &*self
                                .rests
                                .entry(clip_ref.clone())
                                .or_insert_with(|| clip.rest_map()),
                        )
                    } else {
                        None
                    };
                    finish(
                        scene,
                        e,
                        pose,
                        Rig {
                            // Scrubbed while stopped: posed, not moved.
                            root_motion: a.apply_root_motion && playing,
                            root_bone: &a.root_bone,
                            retarget: rest,
                        },
                        b,
                        motion,
                        self.maps.entry(id).or_default(),
                    );
                }
            }
        }
        self.heads.retain(|id, _| seen.contains(id));
        told.extend(self.step_animators(scene, game_dt, real_dt));
        // Bones reaching and looking, from where the animations left them.
        {
            let _s = umbara_assets::profile::scope("IK");
            rig::solve(scene);
        }
        told
    }

    /// `id`'s Animation fades into `clip` over `duration` seconds from what it plays now,
    /// playing it from its start.
    pub fn crossfade(&mut self, scene: &Scene, id: EntityId, clip: &str, duration: f32) {
        let Some(e) = scene.entity(id) else {
            return;
        };
        if let Ok(mut a) = scene.world().get::<&mut Animation>(e) {
            a.clip = umbara_scene::components::AnimationClipRef::new(clip);
        }
        let Some(head) = self.head(scene, id) else {
            return;
        };
        let old = std::mem::replace(&mut head.clip, clip.to_owned());
        head.from = (duration > 0.0 && !old.is_empty() && head.playing).then_some((old, head.time));
        head.fade = 0.0;
        head.fade_len = duration.max(0.0);
        head.time = 0.0;
        head.playing = true;
        head.started = false;
        if !clip.is_empty() && !self.clips.contains_key(clip) && !self.missing.contains(clip) {
            self.wanted.insert(clip.to_owned());
        }
    }

    /// `id`'s animator run and its controller, made at the controller's start when first
    /// asked for.
    pub fn run(
        &mut self,
        scene: &Scene,
        id: EntityId,
    ) -> Option<(&AnimatorController, &mut AnimatorRun)> {
        let e = scene.entity(id)?;
        let a = scene.get::<Animator>(e)?;
        let c = self.controllers.get(&a.controller.0)?;
        let entry = self
            .runs
            .entry(id)
            .or_insert_with(|| (a.controller.0.clone(), AnimatorRun::new(c)));
        // Another controller: from its start.
        if entry.0 != a.controller.0 {
            *entry = (a.controller.0.clone(), AnimatorRun::new(c));
        }
        Some((c, &mut entry.1))
    }

    /// Forgets the playheads, runs and what goes with them of entities `keep` says are gone.
    pub fn retain(&mut self, keep: impl Fn(EntityId) -> bool) {
        self.heads.retain(|id, _| keep(*id));
        self.runs.retain(|id, _| keep(*id));
        self.bindings.retain(|id, _| keep(*id));
        self.motion.retain(|id, _| keep(*id));
        self.maps.retain(|id, _| keep(*id));
    }

    /// Where an Animator's layer is in its state.
    pub fn animator_info(
        &mut self,
        scene: &Scene,
        id: EntityId,
        layer: &str,
    ) -> Option<umbara_scene::animator::StateInfo> {
        self.run(scene, id)?;
        let (guid, run) = self.runs.get(&id)?;
        let c = self.controllers.get(guid.as_str())?;
        let layer = c.layer_index(layer)?;
        let clips = &self.clips;
        run.state_info(c, layer, &|g| clips.get(g))
    }

    /// `id`'s Animator: layer `layer` (a name or number; the base one when empty) fades
    /// into state `state` over `duration` seconds. False without the animator, layer or
    /// state.
    pub fn animator_crossfade(
        &mut self,
        scene: &Scene,
        id: EntityId,
        layer: &str,
        state: &str,
        duration: f32,
    ) -> bool {
        if self.run(scene, id).is_none() {
            return false;
        }
        let Some((guid, run)) = self.runs.get_mut(&id) else {
            return false;
        };
        let Some(c) = self.controllers.get(guid.as_str()) else {
            return false;
        };
        let Some(layer) = c.layer_index(layer) else {
            return false;
        };
        let clips = &self.clips;
        run.crossfade(c, layer, state, duration, &|g| clips.get(g))
    }

    /// Animators: their state machines step and their pose is applied.
    fn step_animators(
        &mut self,
        scene: &mut Scene,
        game_dt: f32,
        real_dt: f32,
    ) -> Vec<(EntityId, AnimatorEvent)> {
        let mut told = Vec::new();
        let mut seen = HashSet::new();
        for e in scene.active_with::<Animator>() {
            let Some(a) = scene.get::<Animator>(e) else {
                continue;
            };
            if !a.enabled || a.controller.is_none() {
                continue;
            }
            let dt = if a.unscaled_time { real_dt } else { game_dt };
            let id = scene.id(e);
            seen.insert(id);
            let Some(c) = self.controllers.get(&a.controller.0) else {
                if !self.missing.contains(&a.controller.0) {
                    self.wanted_controllers.insert(a.controller.0.clone());
                }
                continue;
            };
            // Every clip it plays (its layers' states, their blend trees' motions too), asked
            // for once.
            for g in c.clips() {
                if !g.is_empty() && !self.clips.contains_key(g) && !self.missing.contains(g) {
                    self.wanted.insert(g.to_owned());
                }
            }
            let clips = &self.clips;
            let entry = self
                .runs
                .entry(id)
                .or_insert_with(|| (a.controller.0.clone(), AnimatorRun::new(c)));
            if entry.0 != a.controller.0 {
                *entry = (a.controller.0.clone(), AnimatorRun::new(c));
            }
            let events = entry.1.step(c, dt * a.speed, &|g| clips.get(g));
            told.extend(events.into_iter().map(|ev| (id, ev)));
            let pose = entry.1.pose(c, &|g| clips.get(g));
            let b = self.bindings.entry(id).or_default();
            if !a.apply_root_motion && !a.retarget {
                apply_pose_bound(scene, e, &pose, b);
                continue;
            }
            // Its clips' rest poses together: kept once they're all loaded.
            let merged = || {
                let mut rest = HashMap::new();
                for g in c.clips() {
                    if let Some(clip) = clips.get(g) {
                        for (p, r) in clip.rest_map() {
                            rest.entry(p).or_insert(r);
                        }
                    }
                }
                rest
            };
            let loading;
            let rest = if !a.retarget {
                None
            } else if c
                .clips()
                .all(|g| g.is_empty() || clips.contains_key(g) || self.missing.contains(g))
            {
                Some(
                    &*self
                        .rests
                        .entry(a.controller.0.clone())
                        .or_insert_with(merged),
                )
            } else {
                loading = merged();
                Some(&loading)
            };
            finish(
                scene,
                e,
                pose,
                Rig {
                    root_motion: a.apply_root_motion,
                    root_bone: &a.root_bone,
                    retarget: rest,
                },
                b,
                self.motion.entry(id).or_default(),
                self.maps.entry(id).or_default(),
            );
        }
        self.runs.retain(|id, _| seen.contains(id));
        let live = |id: &EntityId| self.heads.contains_key(id) || self.runs.contains_key(id);
        self.bindings.retain(|id, _| live(id));
        self.motion.retain(|id, _| live(id));
        self.maps.retain(|id, _| live(id));
        told
    }
}
