//! Animator controllers (`.uanimator`): a state machine of animation clips. Each state plays
//! a clip; transitions go from one to another when their conditions on the controller's
//! parameters hold (and the state has played far enough, if they ask), fading between the two
//! clips over their duration. Scripts set the parameters (`self.animator:set_float`…).

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::animation::{AnimationClip, AnimationEvent, KeyValue};
use crate::{Entity, Scene};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ParameterKind {
    #[default]
    Float,
    Int,
    Bool,
    /// Set by a script, consumed by the transition it makes happen.
    Trigger,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Parameter {
    pub name: String,
    pub kind: ParameterKind,
    /// Its value when the game starts (bools and triggers: 0 or 1).
    #[serde(default)]
    pub default: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConditionOp {
    /// A bool is on, a trigger set.
    #[default]
    IsTrue,
    IsFalse,
    Greater,
    Less,
    Equals,
    NotEqual,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Condition {
    pub parameter: String,
    pub op: ConditionOp,
    #[serde(default)]
    pub value: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub name: String,
    /// The animation clip it plays (GUID).
    #[serde(default)]
    pub clip: String,
    #[serde(default = "one")]
    pub speed: f32,
    #[serde(default = "yes")]
    pub looping: bool,
    /// Instead of one clip: clips along a parameter, mixed by where its value is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blend: Option<BlendTree>,
    /// Only part of its clip: from and to, in seconds (a crouch held where it's low, without
    /// the clip's getting up again). Each of a blend's clips is cut the same way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<(f32, f32)>,
    /// Where its box is in the Animator tab (none: laid out there).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<[f32; 2]>,
}

impl State {
    /// The part of a clip `len` seconds long it plays: from and to, in seconds.
    pub fn span(&self, len: f32) -> (f32, f32) {
        match self.range {
            Some((a, b)) => {
                // max then min: a NaN end (or length) doesn't panic.
                let a = a.max(0.0).min(len);
                (a, b.max(a).min(len))
            }
            None => (0.0, len),
        }
    }
}

/// A 1D blend: clips placed along a float parameter (walk at 1, run at 4); the two around
/// its value play together, mixed by how close it is to each, in step (each at the same
/// share of its length).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BlendTree {
    pub parameter: String,
    pub motions: Vec<Motion>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Motion {
    /// The animation clip (GUID).
    pub clip: String,
    /// Where it is along the parameter.
    pub threshold: f32,
}

impl BlendTree {
    /// The motions playing at parameter value `v` and their weights (adding up to 1): the
    /// two around it, or the first or last past the ends.
    pub fn weights(&self, v: f32) -> Vec<(usize, f32)> {
        let mut order: Vec<usize> = (0..self.motions.len()).collect();
        order.sort_by(|&a, &b| {
            self.motions[a]
                .threshold
                .total_cmp(&self.motions[b].threshold)
        });
        let (Some(&first), Some(&last)) = (order.first(), order.last()) else {
            return Vec::new();
        };
        if v <= self.motions[first].threshold {
            return vec![(first, 1.0)];
        }
        if v >= self.motions[last].threshold {
            return vec![(last, 1.0)];
        }
        for w in order.windows(2) {
            let (a, b) = (w[0], w[1]);
            let (ta, tb) = (self.motions[a].threshold, self.motions[b].threshold);
            if v >= ta && v <= tb {
                let t = if tb > ta { (v - ta) / (tb - ta) } else { 0.0 };
                return [(a, 1.0 - t), (b, t)]
                    .into_iter()
                    .filter(|(_, w)| *w > 0.0)
                    .collect();
            }
        }
        vec![(last, 1.0)]
    }
}

/// A layer over the base one: its own state machine (over the same parameters), whose pose
/// goes over what's under it by its weight, only on the entities its mask names (an upper
/// body waving while the legs run).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnimatorLayer {
    pub name: String,
    /// 0 to 1 (scripts may change it as it runs).
    #[serde(default = "one")]
    pub weight: f32,
    /// The paths it animates (each entity and what's under it); all when empty.
    #[serde(default)]
    pub mask: Vec<String>,
    #[serde(default)]
    pub states: Vec<State>,
    #[serde(default)]
    pub default_state: String,
    #[serde(default)]
    pub transitions: Vec<Transition>,
    /// Where its Entry and Any State boxes are in the Animator tab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_position: Option<[f32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub any_state_position: Option<[f32; 2]>,
}

impl Default for AnimatorLayer {
    fn default() -> Self {
        AnimatorLayer {
            name: "Layer".into(),
            weight: 1.0,
            mask: Vec::new(),
            states: Vec::new(),
            default_state: String::new(),
            transitions: Vec::new(),
            entry_position: None,
            any_state_position: None,
        }
    }
}

fn one() -> f32 {
    1.0
}
fn yes() -> bool {
    true
}

impl Default for State {
    fn default() -> Self {
        State {
            name: "New State".into(),
            clip: String::new(),
            speed: 1.0,
            looping: true,
            blend: None,
            range: None,
            position: None,
        }
    }
}

/// The name a transition's `from` gives to mean every state.
pub const ANY_STATE: &str = "Any State";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transition {
    /// A state's name, or [`ANY_STATE`].
    pub from: String,
    pub to: String,
    /// All must hold.
    #[serde(default)]
    pub conditions: Vec<Condition>,
    /// Seconds the two clips fade over.
    #[serde(default)]
    pub duration: f32,
    /// Only once the state has played this far (0 to 1 of its clip; 1: its end).
    #[serde(default)]
    pub exit_time: Option<f32>,
    /// Whether another transition may cut its fade short (fading on from where it got).
    #[serde(default = "yes")]
    pub interruptible: bool,
}

impl Default for Transition {
    fn default() -> Self {
        Transition {
            from: String::new(),
            to: String::new(),
            conditions: Vec::new(),
            duration: 0.0,
            exit_time: None,
            interruptible: true,
        }
    }
}

/// An animator controller (`.uanimator`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AnimatorController {
    #[serde(default)]
    pub parameters: Vec<Parameter>,
    #[serde(default)]
    pub states: Vec<State>,
    /// Where it starts (the first state if empty).
    #[serde(default)]
    pub default_state: String,
    #[serde(default)]
    pub transitions: Vec<Transition>,
    /// Layers over the base one (its states, `default_state` and `transitions`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<AnimatorLayer>,
    /// Where the base layer's Entry and Any State boxes are in the Animator tab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_position: Option<[f32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub any_state_position: Option<[f32; 2]>,
}

impl AnimatorController {
    pub fn from_ron(text: &str) -> Result<AnimatorController, String> {
        ron::from_str(text).map_err(|e| e.to_string())
    }

    pub fn to_ron(&self) -> String {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default()).unwrap_or_default()
    }

    pub fn state_index(&self, name: &str) -> Option<usize> {
        self.states.iter().position(|s| s.name == name)
    }
}

/// A layer of the controller as its states run: the base one (0) or `layers[i - 1]`.
#[derive(Clone, Copy)]
pub struct Machine<'a> {
    pub states: &'a [State],
    pub default_state: &'a str,
    pub transitions: &'a [Transition],
}

impl AnimatorController {
    /// Its layers' state machines: the base one first, then [`Self::layers`]'.
    pub fn machine(&self, layer: usize) -> Option<Machine<'_>> {
        if layer == 0 {
            return Some(Machine {
                states: &self.states,
                default_state: &self.default_state,
                transitions: &self.transitions,
            });
        }
        let l = self.layers.get(layer - 1)?;
        Some(Machine {
            states: &l.states,
            default_state: &l.default_state,
            transitions: &l.transitions,
        })
    }

    /// Every clip it plays: its layers' states', and their blend trees' motions.
    pub fn clips(&self) -> impl Iterator<Item = &str> {
        (0..self.layer_count())
            .filter_map(|l| self.machine(l))
            .flat_map(|m| m.states.iter())
            .flat_map(|s| {
                std::iter::once(s.clip.as_str()).chain(
                    s.blend
                        .iter()
                        .flat_map(|b| b.motions.iter().map(|m| m.clip.as_str())),
                )
            })
    }

    /// How many layers it has, the base one included.
    pub fn layer_count(&self) -> usize {
        1 + self.layers.len()
    }

    /// A layer by name ("Base" or "" for the first) or number (0 the base).
    pub fn layer_index(&self, name: &str) -> Option<usize> {
        if name.is_empty() || name.eq_ignore_ascii_case(BASE_LAYER) {
            return Some(0);
        }
        if let Ok(i) = name.parse::<usize>() {
            return (i < self.layer_count()).then_some(i);
        }
        self.layers
            .iter()
            .position(|l| l.name == name)
            .map(|i| i + 1)
    }
}

/// What the base layer is called.
pub const BASE_LAYER: &str = "Base";

/// The values a pose gives: (path, property, value).
pub type Pose = Vec<(String, String, KeyValue)>;

/// `a` moved towards `b` by `w` (0 to 1): values both have are blended; those only `b` has
/// join, and those only `a` has stay (a fade's old clip holds what the new one doesn't
/// move until the fade ends; a layer leaves alone what it doesn't animate).
pub fn blend_poses(a: Pose, b: Pose, w: f32) -> Pose {
    if w <= 0.0 {
        return a;
    }
    let mut at: HashMap<(String, String), usize> = HashMap::with_capacity(a.len());
    for (i, (p, q, _)) in a.iter().enumerate() {
        at.insert((p.clone(), q.clone()), i);
    }
    let mut out = a;
    for (p, q, v) in b {
        match at.get(&(p.clone(), q.clone())) {
            Some(&i) => out[i].2 = out[i].2.lerp(&v, w),
            None => out.push((p, q, v)),
        }
    }
    out
}

/// What an animator tells its entity's scripts.
#[derive(Clone, Debug, PartialEq)]
pub enum AnimatorEvent {
    /// A state started (`layer` 0 is the base one).
    Enter { layer: usize, state: String },
    /// A state ended (another took over).
    Exit { layer: usize, state: String },
    /// A clip's event was played past.
    Clip(AnimationEvent),
}

/// Where a layer is, for scripts (`animator:state_info()`).
#[derive(Clone, Debug, PartialEq)]
pub struct StateInfo {
    pub name: String,
    /// Seconds into the state.
    pub time: f32,
    /// The state's length in seconds (a blend's, as its weights are now).
    pub length: f32,
    /// How many times through it is: 0.5 halfway the first time, 2.5 halfway the third time
    /// (looping), 1 at the end (not looping).
    pub normalized_time: f32,
    pub looping: bool,
    pub speed: f32,
    /// Fading into it from another state.
    pub in_transition: bool,
    /// How far the fade is, 0 to 1 (1 when there's none).
    pub transition_progress: f32,
    /// The state it's fading from.
    pub previous: Option<String>,
}

/// One layer running: its state, where it is in it, and the fade into it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MachineRun {
    pub state: usize,
    /// Seconds into the state (a blend's: of its blended length).
    pub time: f32,
    /// The state faded from and its time, and how far the fade is (seconds of `fade_len`).
    pub from: Option<(usize, f32)>,
    /// A fade cut short by another: the pose it had got to, faded from instead of a state.
    pub frozen: Option<Pose>,
    pub fade: f32,
    pub fade_len: f32,
    /// Whether the fade going on may be cut short by another transition.
    pub interruptible: bool,
    /// Its state has run a frame (its entry told, its events at 0 played).
    entered: bool,
    /// The state it left for this one, still to be told.
    left: Option<String>,
}

impl MachineRun {
    fn fading(&self) -> bool {
        self.from.is_some() || self.frozen.is_some()
    }
}

/// An animator running: each layer's state, and the parameters.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnimatorRun {
    pub layers: Vec<MachineRun>,
    /// Each layer's weight as scripts set it (`None`: the controller's).
    pub weights: Vec<Option<f32>>,
    pub params: HashMap<String, f32>,
}

impl AnimatorRun {
    /// A controller at its start: each layer in its default state, the parameters' defaults.
    pub fn new(c: &AnimatorController) -> AnimatorRun {
        AnimatorRun {
            layers: (0..c.layer_count())
                .map(|i| MachineRun {
                    state: c
                        .machine(i)
                        .and_then(|m| m.states.iter().position(|s| s.name == m.default_state))
                        .unwrap_or_default(),
                    interruptible: true,
                    ..Default::default()
                })
                .collect(),
            weights: vec![None; c.layer_count()],
            params: c
                .parameters
                .iter()
                .map(|p| (p.name.clone(), p.default))
                .collect(),
        }
    }

    /// The base layer's state.
    pub fn state(&self) -> usize {
        self.layers.first().map_or(0, |l| l.state)
    }

    /// Where layer `layer` is in its state.
    pub fn state_info<'c>(
        &self,
        c: &AnimatorController,
        layer: usize,
        clips: &dyn Fn(&str) -> Option<&'c AnimationClip>,
    ) -> Option<StateInfo> {
        let m = c.machine(layer)?;
        let run = self.layers.get(layer)?;
        let s = m.states.get(run.state)?;
        let length = state_length(s, &self.params, clips);
        let mut normalized = if length > 0.0 { run.time / length } else { 0.0 };
        if !s.looping {
            normalized = normalized.min(1.0);
        }
        let fading = run.fading();
        Some(StateInfo {
            name: s.name.clone(),
            time: run.time,
            length,
            normalized_time: normalized,
            looping: s.looping,
            speed: s.speed,
            in_transition: fading,
            transition_progress: if fading && run.fade_len > 0.0 {
                (run.fade / run.fade_len).clamp(0.0, 1.0)
            } else {
                1.0
            },
            previous: run
                .from
                .and_then(|(i, _)| m.states.get(i))
                .map(|s| s.name.clone()),
        })
    }

    /// The name of layer `layer`'s state.
    pub fn state_name<'c>(&self, c: &'c AnimatorController, layer: usize) -> Option<&'c str> {
        let m = c.machine(layer)?;
        let run = self.layers.get(layer)?;
        m.states.get(run.state).map(|s| s.name.as_str())
    }

    /// Layer `layer`'s weight (the base one's is always 1).
    pub fn weight(&self, c: &AnimatorController, layer: usize) -> f32 {
        if layer == 0 {
            return 1.0;
        }
        self.weights
            .get(layer)
            .copied()
            .flatten()
            .or_else(|| c.layers.get(layer - 1).map(|l| l.weight))
            .unwrap_or(0.0)
            .clamp(0.0, 1.0)
    }

    pub fn set_weight(&mut self, layer: usize, w: f32) {
        if self.weights.len() <= layer {
            self.weights.resize(layer + 1, None);
        }
        self.weights[layer] = Some(w.clamp(0.0, 1.0));
    }

    /// Jumps to state `name` of `layer` (from its start, no fade).
    pub fn play(&mut self, c: &AnimatorController, name: &str) -> bool {
        self.play_in(c, 0, name)
    }

    pub fn play_in(&mut self, c: &AnimatorController, layer: usize, name: &str) -> bool {
        self.crossfade(c, layer, name, 0.0, &|_| None)
    }

    /// Fades layer `layer` into state `name` over `duration` seconds, from wherever it is
    /// (mid-fade too). `clips` gives the clips, for the pose it fades from.
    pub fn crossfade<'c>(
        &mut self,
        c: &AnimatorController,
        layer: usize,
        name: &str,
        duration: f32,
        clips: &dyn Fn(&str) -> Option<&'c AnimationClip>,
    ) -> bool {
        let Some(m) = c.machine(layer) else {
            return false;
        };
        let Some(to) = m.states.iter().position(|s| s.name == name) else {
            return false;
        };
        let params = self.params.clone();
        let Some(run) = self.layers.get_mut(layer) else {
            return false;
        };
        start(run, m, to, duration, true, &params, clips);
        true
    }

    fn holds(&self, cond: &Condition) -> bool {
        let v = self.params.get(&cond.parameter).copied().unwrap_or(0.0);
        match cond.op {
            ConditionOp::IsTrue => v != 0.0,
            ConditionOp::IsFalse => v == 0.0,
            ConditionOp::Greater => v > cond.value,
            ConditionOp::Less => v < cond.value,
            ConditionOp::Equals => (v - cond.value).abs() < 1e-6,
            ConditionOp::NotEqual => (v - cond.value).abs() >= 1e-6,
        }
    }

    /// One frame: every layer's states advance `dt` seconds, fades go on, and the first
    /// transition whose conditions hold starts (consuming its triggers; cutting short a fade
    /// that allows it). Returns what the scripts are told: states entered and left, clip
    /// events played past.
    pub fn step<'c>(
        &mut self,
        c: &AnimatorController,
        dt: f32,
        clips: &dyn Fn(&str) -> Option<&'c AnimationClip>,
    ) -> Vec<AnimatorEvent> {
        let mut events = Vec::new();
        while self.layers.len() < c.layer_count() {
            self.layers.push(MachineRun {
                interruptible: true,
                ..Default::default()
            });
        }
        let kinds: HashMap<&str, ParameterKind> = c
            .parameters
            .iter()
            .map(|p| (p.name.as_str(), p.kind))
            .collect();
        for layer in 0..c.layer_count() {
            let Some(m) = c.machine(layer) else {
                continue;
            };
            let params = self.params.clone();
            let found = {
                let Some(run) = self.layers.get_mut(layer) else {
                    continue;
                };
                let Some(state) = m.states.get(run.state) else {
                    continue;
                };
                if let Some(state) = run.left.take() {
                    events.push(AnimatorEvent::Exit { layer, state });
                }
                if !run.entered {
                    run.entered = true;
                    events.push(AnimatorEvent::Enter {
                        layer,
                        state: state.name.clone(),
                    });
                    // Its events at the very start.
                    events.extend(clip_events(state, &params, clips, -1.0, 0.0, false));
                }
                let len = state_length(state, &params, clips);
                let raw = run.time + dt * state.speed;
                let before = run.time;
                run.time = advance(state, len, run.time, dt);
                let wrapped = state.looping && len > 0.0 && raw >= len;
                events.extend(clip_events(
                    state, &params, clips, before, run.time, wrapped,
                ));
                // How far it has played, in clips (beyond 1 once a looping clip went round).
                let played = if len > 0.0 { raw / len } else { 1.0 };
                if let Some((f, ft)) = run.from {
                    run.fade += dt;
                    match m.states.get(f) {
                        Some(fs) if run.fade < run.fade_len => {
                            let fl = state_length(fs, &params, clips);
                            run.from = Some((f, advance(fs, fl, ft, dt)));
                        }
                        _ => run.from = None,
                    }
                } else if run.frozen.is_some() {
                    run.fade += dt;
                    if run.fade >= run.fade_len {
                        run.frozen = None;
                    }
                }
                if run.fading() && !run.interruptible {
                    continue;
                }
                m.transitions.iter().find(|tr| {
                    let from_here =
                        tr.from == state.name || (tr.from == ANY_STATE && tr.to != state.name);
                    from_here
                        && tr.exit_time.is_none_or(|e| played >= e)
                        && tr.conditions.iter().all(|cond| self.holds(cond))
                })
            };
            let Some(tr) = found else {
                continue;
            };
            let Some(to) = m.states.iter().position(|s| s.name == tr.to) else {
                continue;
            };
            for cond in &tr.conditions {
                if kinds.get(cond.parameter.as_str()) == Some(&ParameterKind::Trigger) {
                    self.params.insert(cond.parameter.clone(), 0.0);
                }
            }
            let Some(run) = self.layers.get_mut(layer) else {
                continue;
            };
            start(run, m, to, tr.duration, tr.interruptible, &params, clips);
        }
        // States entered by a transition or a script this frame: told now.
        for (layer, run) in self.layers.iter_mut().enumerate() {
            if let Some(state) = run.left.take() {
                events.push(AnimatorEvent::Exit { layer, state });
            }
            if run.entered {
                continue;
            }
            let Some(state) = c.machine(layer).and_then(|m| m.states.get(run.state)) else {
                continue;
            };
            run.entered = true;
            events.push(AnimatorEvent::Enter {
                layer,
                state: state.name.clone(),
            });
            events.extend(clip_events(state, &self.params, clips, -1.0, 0.0, false));
        }
        events
    }

    /// The values the running states give: each layer's, blended through its fade, over the
    /// layers under it by its weight (only what its mask names).
    pub fn pose<'c>(
        &self,
        c: &AnimatorController,
        clips: &dyn Fn(&str) -> Option<&'c AnimationClip>,
    ) -> Pose {
        let mut out = Pose::new();
        for (layer, run) in self.layers.iter().enumerate().take(c.layer_count()) {
            let Some(m) = c.machine(layer) else {
                continue;
            };
            let mut p = machine_pose(run, m, &self.params, clips);
            if layer == 0 {
                out = p;
                continue;
            }
            let w = self.weight(c, layer);
            if w <= 0.0 {
                continue;
            }
            let mask = c
                .layers
                .get(layer - 1)
                .map_or(&[][..], |l| l.mask.as_slice());
            if !mask.is_empty() {
                p.retain(|(path, _, _)| {
                    mask.iter().any(|m| {
                        path == m
                            || m.is_empty()
                            || path
                                .strip_prefix(m.as_str())
                                .is_some_and(|r| r.starts_with('/'))
                    })
                });
            }
            out = blend_poses(out, p, w);
        }
        out
    }
}

/// `run` goes to state `to` of `m`, fading over `duration` from where it is (the pose a
/// fade had got to, if it's in one).
fn start<'c>(
    run: &mut MachineRun,
    m: Machine<'_>,
    to: usize,
    duration: f32,
    interruptible: bool,
    params: &HashMap<String, f32>,
    clips: &dyn Fn(&str) -> Option<&'c AnimationClip>,
) {
    if duration > 0.0 {
        if run.fading() {
            run.frozen = Some(machine_pose(run, m, params, clips));
            run.from = None;
        } else {
            run.from = Some((run.state, run.time));
            run.frozen = None;
        }
    } else {
        run.from = None;
        run.frozen = None;
    }
    run.fade = 0.0;
    run.fade_len = duration.max(0.0);
    run.interruptible = interruptible;
    // Left (told with the next step), if it had started.
    if run.entered {
        run.left = m.states.get(run.state).map(|s| s.name.clone());
    }
    run.state = to;
    run.time = 0.0;
    run.entered = false;
}

/// A state's time `t` moved on `dt` seconds (at its speed): round again when it loops, held
/// at its end when it doesn't.
fn advance(s: &State, len: f32, t: f32, dt: f32) -> f32 {
    let t = t + dt * s.speed;
    if s.looping && len > 0.0 {
        t.rem_euclid(len)
    } else if len > 0.0 {
        t.clamp(0.0, len)
    } else {
        t
    }
}

/// The clips a state plays now and their weights: its own, or its blend's around its
/// parameter's value.
fn state_clips<'s>(s: &'s State, params: &HashMap<String, f32>) -> Vec<(&'s str, f32)> {
    match &s.blend {
        Some(b) => {
            let v = params.get(&b.parameter).copied().unwrap_or(0.0);
            b.weights(v)
                .into_iter()
                .filter_map(|(i, w)| b.motions.get(i).map(|m| (m.clip.as_str(), w)))
                .collect()
        }
        None => vec![(s.clip.as_str(), 1.0)],
    }
}

/// The seconds of a clip a state plays (its range of it).
fn played(s: &State, clip: &AnimationClip) -> (f32, f32) {
    s.span(clip.length())
}

/// A state's length in seconds: its clip's (the part it plays), or its blend's clips' by
/// their weights.
fn state_length<'c>(
    s: &State,
    params: &HashMap<String, f32>,
    clips: &dyn Fn(&str) -> Option<&'c AnimationClip>,
) -> f32 {
    state_clips(s, params)
        .into_iter()
        .map(|(g, w)| {
            w * clips(g).map_or(0.0, |c| {
                let (a, b) = played(s, c);
                b - a
            })
        })
        .sum()
}

/// A state's pose `t` seconds in: its clip, or its blend's clips each at the same share of
/// its length, mixed by their weights.
fn state_pose<'c>(
    s: &State,
    t: f32,
    params: &HashMap<String, f32>,
    clips: &dyn Fn(&str) -> Option<&'c AnimationClip>,
) -> Pose {
    let len = state_length(s, params, clips);
    let share = if len > 0.0 { t / len } else { 0.0 };
    let mut out = Pose::new();
    let mut total = 0.0;
    for (g, w) in state_clips(s, params) {
        let Some(clip) = clips(g) else {
            continue;
        };
        let (a, b) = played(s, clip);
        let p = clip.pose(a + share * (b - a));
        total += w;
        out = if total <= w {
            p
        } else {
            blend_poses(out, p, w / total)
        };
    }
    out
}

/// A layer's pose: its state's, through its fade.
fn machine_pose<'c>(
    run: &MachineRun,
    m: Machine<'_>,
    params: &HashMap<String, f32>,
    clips: &dyn Fn(&str) -> Option<&'c AnimationClip>,
) -> Pose {
    let Some(state) = m.states.get(run.state) else {
        return Pose::new();
    };
    let now = state_pose(state, run.time, params, clips);
    let w = if run.fade_len > 0.0 {
        (run.fade / run.fade_len).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let before = match (&run.frozen, run.from) {
        (Some(p), _) => p.clone(),
        (None, Some((f, ft))) => match m.states.get(f) {
            Some(fs) => state_pose(fs, ft, params, clips),
            None => return now,
        },
        (None, None) => return now,
    };
    blend_poses(before, now, w)
}

/// The events a state's main clip (its heaviest, for a blend) plays past going from `from`
/// to `to` seconds into the state (`wrapped`: round past its end).
fn clip_events<'c>(
    s: &State,
    params: &HashMap<String, f32>,
    clips: &dyn Fn(&str) -> Option<&'c AnimationClip>,
    from: f32,
    to: f32,
    wrapped: bool,
) -> Vec<AnimatorEvent> {
    let len = state_length(s, params, clips);
    let main = state_clips(s, params)
        .into_iter()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .and_then(|(g, _)| clips(g));
    let Some(clip) = main else {
        return Vec::new();
    };
    let (a, b) = played(s, clip);
    let scale = if len > 0.0 { (b - a) / len } else { 1.0 };
    clip.events_between(a + from * scale, a + to * scale, wrapped)
        .filter(|e| e.time >= a && e.time <= b)
        .map(|e| AnimatorEvent::Clip(e.clone()))
        .collect()
}

/// Applies a pose to `root` and its descendants; returns how many values applied.
pub fn apply_pose(scene: &mut Scene, root: Entity, pose: &[(String, String, KeyValue)]) -> usize {
    apply_pose_bound(
        scene,
        root,
        pose,
        &mut crate::animation::Bindings::default(),
    )
}

/// [`apply_pose`], finding the entities through `bindings` (kept between frames).
pub fn apply_pose_bound(
    scene: &mut Scene,
    root: Entity,
    pose: &[(String, String, KeyValue)],
    bindings: &mut crate::animation::Bindings,
) -> usize {
    pose.iter()
        .filter(|(path, property, v)| {
            crate::animation::set_value(scene, root, path, property, v, bindings)
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::animation::{AnimationTrack, Interpolation, Keyframe};
    use glam::Vec3;

    /// A clip one second long holding the entity (or `path`) at height `y`.
    fn clip_at(path: &str, y: f32) -> AnimationClip {
        let key = |time| Keyframe {
            time,
            value: KeyValue::Vector(Vec3::new(0.0, y, 0.0)),
            interpolation: Interpolation::Linear,
        };
        AnimationClip {
            rest: Vec::new(),
            tracks: vec![AnimationTrack {
                path: path.into(),
                property: "Transform.position".into(),
                keys: vec![key(0.0), key(1.0)],
            }],
            events: Vec::new(),
        }
    }

    fn clip(y: f32) -> AnimationClip {
        clip_at("", y)
    }

    fn state(name: &str, clip: &str, looping: bool) -> State {
        State {
            name: name.into(),
            clip: clip.into(),
            looping,
            ..Default::default()
        }
    }

    fn controller() -> AnimatorController {
        AnimatorController {
            parameters: vec![
                Parameter {
                    name: "speed".into(),
                    kind: ParameterKind::Float,
                    default: 0.0,
                },
                Parameter {
                    name: "jump".into(),
                    kind: ParameterKind::Trigger,
                    default: 0.0,
                },
            ],
            states: vec![
                state("Idle", "idle", true),
                state("Run", "run", true),
                state("Jump", "jump", false),
            ],
            default_state: "Idle".into(),
            transitions: vec![
                Transition {
                    from: "Idle".into(),
                    to: "Run".into(),
                    conditions: vec![Condition {
                        parameter: "speed".into(),
                        op: ConditionOp::Greater,
                        value: 0.1,
                    }],
                    duration: 0.5,
                    ..Default::default()
                },
                Transition {
                    from: ANY_STATE.into(),
                    to: "Jump".into(),
                    conditions: vec![Condition {
                        parameter: "jump".into(),
                        op: ConditionOp::IsTrue,
                        value: 0.0,
                    }],
                    ..Default::default()
                },
                // Back to idle when the jump has played to its end.
                Transition {
                    from: "Jump".into(),
                    to: "Idle".into(),
                    exit_time: Some(1.0),
                    ..Default::default()
                },
            ],
            layers: Vec::new(),
            ..Default::default()
        }
    }

    fn clips() -> HashMap<&'static str, AnimationClip> {
        [
            ("idle", clip(0.0)),
            ("run", clip(4.0)),
            ("jump", clip(10.0)),
            ("wave", clip_at("Arm", 7.0)),
        ]
        .into_iter()
        .collect()
    }

    fn y(pose: &Pose, path: &str) -> f32 {
        match pose.iter().find(|(p, _, _)| p == path).map(|(_, _, v)| v) {
            Some(KeyValue::Vector(v)) => v.y,
            _ => f32::NAN,
        }
    }

    #[test]
    fn states_change_when_their_conditions_hold_and_fade() {
        let c = controller();
        let all = clips();
        let clips = |g: &str| all.get(g);
        let name = |run: &AnimatorRun| c.states[run.state()].name.clone();
        let mut run = AnimatorRun::new(&c);
        run.step(&c, 0.1, &clips);
        assert_eq!(name(&run), "Idle");
        run.params.insert("speed".into(), 2.0);
        run.step(&c, 0.1, &clips);
        assert_eq!(name(&run), "Run");
        // Half way through the half-second fade: half of each.
        run.step(&c, 0.25, &clips);
        let pose = run.pose(&c, &clips);
        assert_eq!(pose.len(), 1);
        assert!((y(&pose, "") - 2.0).abs() < 1e-4, "{pose:?}");
        run.step(&c, 0.5, &clips);
        assert!(run.layers[0].from.is_none(), "the fade ended");
        // A trigger, from any state, consumed.
        run.params.insert("jump".into(), 1.0);
        run.step(&c, 0.1, &clips);
        assert_eq!(name(&run), "Jump");
        assert_eq!(run.params.get("jump"), Some(&0.0));
        // The jump plays to its end, then back to idle.
        run.step(&c, 0.5, &clips);
        assert_eq!(name(&run), "Jump");
        run.step(&c, 0.6, &clips);
        assert_eq!(name(&run), "Idle");
        assert!(run.play(&c, "Run") && name(&run) == "Run");
        // Its file reads back.
        assert_eq!(AnimatorController::from_ron(&c.to_ron()), Ok(c));
    }

    /// A state that plays part of its clip: its time runs over that part, and it holds at
    /// the part's end (a crouch kept, never getting up).
    #[test]
    fn states_can_play_part_of_their_clip() {
        let key = |time: f32, y: f32| Keyframe {
            time,
            value: KeyValue::Vector(Vec3::new(0.0, y, 0.0)),
            interpolation: Interpolation::Linear,
        };
        // Up from 0 to 2 over a second.
        let rise = AnimationClip {
            rest: Vec::new(),
            tracks: vec![AnimationTrack {
                path: String::new(),
                property: "Transform.position".into(),
                keys: vec![key(0.0, 0.0), key(1.0, 2.0)],
            }],
            events: Vec::new(),
        };
        let c = AnimatorController {
            states: vec![State {
                name: "Crouch".into(),
                clip: "rise".into(),
                looping: false,
                range: Some((0.25, 0.5)),
                ..Default::default()
            }],
            default_state: "Crouch".into(),
            ..Default::default()
        };
        let clips = |g: &str| (g == "rise").then_some(&rise);
        let mut run = AnimatorRun::new(&c);
        run.step(&c, 0.1, &clips);
        // 0.1 s into a quarter second: 0.35 s into the clip.
        assert!((y(&run.pose(&c, &clips), "") - 0.7).abs() < 1e-4);
        run.step(&c, 1.0, &clips);
        assert!(
            (y(&run.pose(&c, &clips), "") - 1.0).abs() < 1e-4,
            "held at 0.5 s"
        );
        // A range past the clip's end is cut to it.
        assert_eq!(c.states[0].span(0.4), (0.25, 0.4));
        assert_eq!(AnimatorController::from_ron(&c.to_ron()), Ok(c));
    }

    /// Entering and leaving states is told, and so are the events of the clips played past
    /// (those at 0 when a state starts, and round again as it loops).
    #[test]
    fn states_and_clip_events_are_told() {
        let c = controller();
        let mut all = clips();
        if let Some(idle) = all.get_mut("idle") {
            idle.events = vec![
                AnimationEvent {
                    time: 0.0,
                    name: "start".into(),
                    value: String::new(),
                },
                AnimationEvent {
                    time: 0.5,
                    name: "step".into(),
                    value: "left".into(),
                },
            ];
        }
        let clips = |g: &str| all.get(g);
        let clip_names = |evs: &[AnimatorEvent]| -> Vec<String> {
            evs.iter()
                .filter_map(|e| match e {
                    AnimatorEvent::Clip(e) => Some(e.name.clone()),
                    _ => None,
                })
                .collect()
        };
        let mut run = AnimatorRun::new(&c);
        let first = run.step(&c, 0.25, &clips);
        assert_eq!(
            first.first(),
            Some(&AnimatorEvent::Enter {
                layer: 0,
                state: "Idle".into()
            })
        );
        assert_eq!(clip_names(&first), vec!["start"]);
        assert_eq!(clip_names(&run.step(&c, 0.5, &clips)), vec!["step"]);
        // Round past the end: the one at 0 again.
        assert_eq!(clip_names(&run.step(&c, 0.5, &clips)), vec!["start"]);
        run.params.insert("jump".into(), 1.0);
        let evs = run.step(&c, 0.1, &clips);
        assert!(evs.contains(&AnimatorEvent::Exit {
            layer: 0,
            state: "Idle".into()
        }));
        assert!(evs.contains(&AnimatorEvent::Enter {
            layer: 0,
            state: "Jump".into()
        }));
    }

    /// A blend tree mixes the two clips around its parameter's value.
    #[test]
    fn blend_trees_mix_the_clips_around_their_parameter() {
        let mut c = controller();
        c.transitions.clear();
        c.states[1].blend = Some(BlendTree {
            parameter: "speed".into(),
            motions: vec![
                Motion {
                    clip: "jump".into(),
                    threshold: 4.0,
                },
                Motion {
                    clip: "run".into(),
                    threshold: 2.0,
                },
            ],
        });
        let all = clips();
        let clips = |g: &str| all.get(g);
        let mut run = AnimatorRun::new(&c);
        assert!(run.play(&c, "Run"));
        for (speed, want) in [(3.0, 7.0), (2.0, 4.0), (0.0, 4.0), (9.0, 10.0)] {
            run.params.insert("speed".into(), speed);
            run.step(&c, 0.1, &clips);
            let pose = run.pose(&c, &clips);
            assert!((y(&pose, "") - want).abs() < 1e-4, "{speed}: {pose:?}");
        }
        let b = c.states[1].blend.as_ref();
        assert_eq!(b.map(|b| b.weights(3.0).len()), Some(2));
        assert_eq!(AnimatorController::from_ron(&c.to_ron()), Ok(c));
    }

    /// A layer's pose goes over the base one by its weight, only where its mask says.
    #[test]
    fn layers_go_over_the_base_on_what_their_mask_names() {
        let mut c = controller();
        let mut both = clip(0.0);
        both.tracks.extend(clip_at("Arm", 1.0).tracks);
        let mut wave = clip_at("Arm", 7.0);
        wave.tracks.extend(clip(50.0).tracks);
        let mut all = clips();
        all.insert("idle", both);
        all.insert("wave", wave);
        c.layers.push(AnimatorLayer {
            name: "Wave".into(),
            weight: 1.0,
            mask: vec!["Arm".into()],
            states: vec![State {
                name: "Wave".into(),
                clip: "wave".into(),
                ..Default::default()
            }],
            default_state: "Wave".into(),
            transitions: Vec::new(),
            ..Default::default()
        });
        let clips = |g: &str| all.get(g);
        let mut run = AnimatorRun::new(&c);
        run.step(&c, 0.1, &clips);
        let pose = run.pose(&c, &clips);
        assert!((y(&pose, "Arm") - 7.0).abs() < 1e-4, "the arm waves");
        assert!(y(&pose, "").abs() < 1e-4, "the rest isn't in its mask");
        run.set_weight(1, 0.5);
        let pose = run.pose(&c, &clips);
        assert!((y(&pose, "Arm") - 4.0).abs() < 1e-4, "half way: {pose:?}");
        assert_eq!(c.layer_index("Wave"), Some(1));
        assert_eq!(run.state_name(&c, 1), Some("Wave"));
        assert_eq!(AnimatorController::from_ron(&c.to_ron()), Ok(c));
    }

    /// A transition during a fade cuts it short, fading on from the pose it had got to;
    /// unless the fade doesn't allow it.
    #[test]
    fn fades_can_be_cut_short_from_where_they_got() {
        let mut c = controller();
        c.transitions[1].duration = 0.4;
        let all = clips();
        let clips = |g: &str| all.get(g);
        let mut run = AnimatorRun::new(&c);
        run.step(&c, 0.1, &clips);
        run.params.insert("speed".into(), 2.0);
        run.step(&c, 0.1, &clips);
        run.step(&c, 0.25, &clips);
        // Half way from idle (0) to run (4), at 2: the jump interrupts.
        run.params.insert("jump".into(), 1.0);
        run.step(&c, 0.0, &clips);
        assert_eq!(c.states[run.state()].name, "Jump");
        let pose = run.pose(&c, &clips);
        assert!(
            (y(&pose, "") - 2.0).abs() < 1e-3,
            "from where it got: {pose:?}"
        );
        run.step(&c, 0.2, &clips);
        let pose = run.pose(&c, &clips);
        assert!(
            (y(&pose, "") - 6.0).abs() < 1e-3,
            "half way to 10: {pose:?}"
        );
        // Not interruptible: the trigger waits for the fade to end.
        let mut c = controller();
        c.transitions[0].interruptible = false;
        let mut run = AnimatorRun::new(&c);
        run.params.insert("speed".into(), 2.0);
        run.step(&c, 0.1, &clips);
        run.params.insert("jump".into(), 1.0);
        run.step(&c, 0.1, &clips);
        assert_eq!(c.states[run.state()].name, "Run");
        run.step(&c, 0.5, &clips);
        run.step(&c, 0.0, &clips);
        assert_eq!(c.states[run.state()].name, "Jump");
    }

    /// What a controller plays: its states' clips, its layers', its blend trees'.
    #[test]
    fn controllers_list_every_clip_they_play() {
        let mut c = controller();
        c.states[0].blend = Some(BlendTree {
            parameter: "speed".into(),
            motions: vec![Motion {
                clip: "walk".into(),
                threshold: 1.0,
            }],
        });
        c.layers.push(AnimatorLayer {
            states: vec![state("Wave", "wave", true)],
            ..Default::default()
        });
        let all: Vec<&str> = c.clips().filter(|g| !g.is_empty()).collect();
        for g in ["idle", "walk", "run", "jump", "wave"] {
            assert!(all.contains(&g), "{g} in {all:?}");
        }
    }

    #[test]
    fn poses_apply_to_the_entity() {
        let mut scene = Scene::new("t");
        let e = scene.spawn("E", None);
        let pose = vec![(
            String::new(),
            "Transform.position".to_owned(),
            KeyValue::Vector(Vec3::ONE),
        )];
        assert_eq!(apply_pose(&mut scene, e, &pose), 1);
        assert_eq!(scene.transform(e).position, Vec3::ONE);
    }
}
