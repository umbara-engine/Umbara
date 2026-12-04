//! Input actions: an asset (`.uinput`) of **action maps**
//! ("Gameplay", "UI") that are switched on and off as a whole, each with **actions** ("Move",
//! "Jump") of a type (a button, a 1D axis or a 2D vector), each read from **bindings**: a
//! control (`<Keyboard>/space`), or a composite of controls (a 1D axis from two keys, a 2D
//! vector from four: WASD). Bindings can be shaped by **processors** (dead zone, invert,
//! scale, normalize) and belong to a **control scheme** (keyboard and mouse, or gamepad);
//! actions can have an **interaction** (press, hold, tap, multi-tap).
//!
//! [`ActionsState`] runs them frame after frame, for each player (player 1 has the keyboard,
//! the mouse and the first gamepad; player N the Nth gamepad), and keeps the bindings players
//! changed (rebinding).

use std::collections::BTreeMap;

use glam::Vec2;
use serde::{Deserialize, Serialize};

use crate::input::Input;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ActionKind {
    /// Pressed or not (its value is how far: 0 to 1).
    #[default]
    Button,
    /// A number from -1 to 1.
    Axis,
    /// A 2D vector: a stick, WASD, the mouse's movement.
    Vector2,
}

/// How a button-like action turns into presses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Interaction {
    /// Performed when pressed, canceled when released.
    #[default]
    Press,
    /// Performed once held this long (seconds).
    Hold { duration: f32 },
    /// Performed when released before this long.
    Tap { max_duration: f32 },
    /// Performed after `count` taps, each within `max_gap` seconds of the last.
    MultiTap { count: u32, max_gap: f32 },
}

/// What turns a binding's raw value into the action's.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Processor {
    /// Below this length, zero; above, rescaled from it to 1.
    DeadZone(f32),
    Invert,
    InvertX,
    InvertY,
    Scale(f32),
    /// Vectors longer than 1 are shortened to 1 (diagonals of WASD).
    Normalize,
    Clamp(f32, f32),
}

/// Where a binding reads from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Source {
    /// One control: `<Keyboard>/space`, `<Gamepad>/leftStick`.
    Control(String),
    /// A 1D axis from two controls.
    Axis { negative: String, positive: String },
    /// A 2D vector from four controls.
    Vector {
        up: String,
        down: String,
        left: String,
        right: String,
    },
}

impl Source {
    /// Its controls, with the composite part each is (empty for a single control).
    pub fn parts(&self) -> Vec<(&'static str, &str)> {
        match self {
            Source::Control(p) => vec![("", p)],
            Source::Axis { negative, positive } => {
                vec![("negative", negative), ("positive", positive)]
            }
            Source::Vector {
                up,
                down,
                left,
                right,
            } => vec![("up", up), ("down", down), ("left", left), ("right", right)],
        }
    }

    pub fn part_mut(&mut self, part: &str) -> Option<&mut String> {
        match (self, part) {
            (Source::Control(p), _) => Some(p),
            (Source::Axis { negative, .. }, "negative") => Some(negative),
            (Source::Axis { positive, .. }, "positive") => Some(positive),
            (Source::Vector { up, .. }, "up") => Some(up),
            (Source::Vector { down, .. }, "down") => Some(down),
            (Source::Vector { left, .. }, "left") => Some(left),
            (Source::Vector { right, .. }, "right") => Some(right),
            _ => None,
        }
    }
}

pub const KEYBOARD_MOUSE: &str = "Keyboard&Mouse";
pub const GAMEPAD: &str = "Gamepad";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Binding {
    pub source: Source,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub processors: Vec<Processor>,
    /// The control scheme it belongs to ([`KEYBOARD_MOUSE`], [`GAMEPAD`]), or empty for any.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub scheme: String,
}

impl Binding {
    pub fn control(path: &str) -> Binding {
        Binding {
            source: Source::Control(path.to_owned()),
            processors: Vec::new(),
            scheme: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InputAction {
    pub name: String,
    #[serde(default)]
    pub kind: ActionKind,
    #[serde(default)]
    pub interaction: Interaction,
    #[serde(default)]
    pub bindings: Vec<Binding>,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActionMap {
    pub name: String,
    /// On when the game starts.
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub actions: Vec<InputAction>,
}

/// An input actions asset (`.uinput`, RON).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InputActions {
    pub maps: Vec<ActionMap>,
    /// How far gamepads' sticks and triggers move before they count, for the whole game.
    #[serde(default)]
    pub dead_zones: DeadZones,
}

/// How far a gamepad's sticks and triggers move before they count (0 to 0.9), applied to
/// every gamepad before anything reads it (actions and `Input.gamepad_axis` alike): a stick
/// never rests exactly centred, nor a trigger at 0 (some rest well above it), and a game
/// reading that rest as a push drifts, or brakes and goes into reverse. Past it, the value is
/// stretched to reach 1 still.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeadZones {
    /// Each stick's, by how far it's pushed in any direction.
    pub stick: f32,
    pub trigger: f32,
}

impl Default for DeadZones {
    fn default() -> Self {
        DeadZones {
            stick: 0.15,
            trigger: 0.1,
        }
    }
}

impl DeadZones {
    /// `input`'s gamepads with their sticks and triggers inside these dead zones at rest,
    /// stretched past them.
    pub fn apply(&self, input: &mut Input) {
        let stick = self.stick.clamp(0.0, 0.9);
        let trigger = self.trigger.clamp(0.0, 0.9);
        for pad in &mut input.gamepads {
            for (x, y) in [("left_x", "left_y"), ("right_x", "right_y")] {
                let v = Vec2::new(
                    pad.axes.get(x).copied().unwrap_or(0.0),
                    pad.axes.get(y).copied().unwrap_or(0.0),
                );
                let v = process(v, &[Processor::DeadZone(stick)]);
                for (name, value) in [(x, v.x), (y, v.y)] {
                    if let Some(a) = pad.axes.get_mut(name) {
                        *a = value;
                    }
                }
            }
            for name in ["left_trigger", "right_trigger"] {
                if let Some(a) = pad.axes.get_mut(name) {
                    *a = ((*a - trigger) / (1.0 - trigger)).clamp(0.0, 1.0);
                }
            }
        }
    }
}

impl Default for InputActions {
    /// What a new project starts with: Gameplay (Move, Look,
    /// Jump, Fire, Sprint) and UI (Navigate, Submit, Cancel).
    fn default() -> Self {
        let c = Binding::control;
        let km = |path: &str| Binding {
            scheme: KEYBOARD_MOUSE.to_owned(),
            ..c(path)
        };
        let pad = |path: &str| Binding {
            scheme: GAMEPAD.to_owned(),
            ..c(path)
        };
        let keys4 = |u: &str, d: &str, l: &str, r: &str| Binding {
            source: Source::Vector {
                up: format!("<Keyboard>/{u}"),
                down: format!("<Keyboard>/{d}"),
                left: format!("<Keyboard>/{l}"),
                right: format!("<Keyboard>/{r}"),
            },
            processors: vec![Processor::Normalize],
            scheme: KEYBOARD_MOUSE.to_owned(),
        };
        // (The asset's dead zones keep the sticks still at rest.)
        let stick = pad;
        let action = |name: &str, kind: ActionKind, bindings: Vec<Binding>| InputAction {
            name: name.to_owned(),
            kind,
            interaction: Interaction::Press,
            bindings,
        };
        use ActionKind::{Button, Vector2};
        InputActions {
            maps: vec![
                ActionMap {
                    name: "Gameplay".into(),
                    enabled: true,
                    actions: vec![
                        action(
                            "Move",
                            Vector2,
                            vec![
                                keys4("w", "s", "a", "d"),
                                keys4("upArrow", "downArrow", "leftArrow", "rightArrow"),
                                stick("<Gamepad>/leftStick"),
                            ],
                        ),
                        action(
                            "Look",
                            Vector2,
                            vec![
                                Binding {
                                    processors: vec![Processor::Scale(0.1)],
                                    ..km("<Mouse>/delta")
                                },
                                stick("<Gamepad>/rightStick"),
                            ],
                        ),
                        action(
                            "Jump",
                            Button,
                            vec![km("<Keyboard>/space"), pad("<Gamepad>/buttonSouth")],
                        ),
                        action(
                            "Fire",
                            Button,
                            vec![km("<Mouse>/leftButton"), pad("<Gamepad>/rightTrigger")],
                        ),
                        action(
                            "Sprint",
                            Button,
                            vec![km("<Keyboard>/leftShift"), pad("<Gamepad>/leftStickPress")],
                        ),
                    ],
                },
                ActionMap {
                    name: "UI".into(),
                    enabled: true,
                    actions: vec![
                        action(
                            "Navigate",
                            Vector2,
                            vec![
                                keys4("upArrow", "downArrow", "leftArrow", "rightArrow"),
                                pad("<Gamepad>/dpad"),
                                stick("<Gamepad>/leftStick"),
                            ],
                        ),
                        action(
                            "Submit",
                            Button,
                            vec![km("<Keyboard>/enter"), pad("<Gamepad>/buttonSouth")],
                        ),
                        action(
                            "Cancel",
                            Button,
                            vec![km("<Keyboard>/escape"), pad("<Gamepad>/buttonEast")],
                        ),
                    ],
                },
            ],
            dead_zones: DeadZones::default(),
        }
    }
}

impl InputActions {
    pub fn from_ron(text: &str) -> Result<InputActions, String> {
        ron::from_str(text).map_err(|e| e.to_string())
    }

    pub fn to_ron(&self) -> Result<String, String> {
        let config = ron::ser::PrettyConfig::new()
            .struct_names(false)
            .indentor("  ".to_owned());
        ron::ser::to_string_pretty(self, config).map_err(|e| e.to_string())
    }

    /// An action by name: "Jump", or "Gameplay/Jump" when two maps have one. Its map's and its
    /// own index.
    pub fn find(&self, name: &str) -> Option<(usize, usize)> {
        let (map, action) = match name.split_once('/') {
            Some((m, a)) => (Some(m), a),
            None => (None, name),
        };
        self.maps.iter().enumerate().find_map(|(mi, m)| {
            if map.is_some_and(|n| !n.eq_ignore_ascii_case(&m.name)) {
                return None;
            }
            m.actions
                .iter()
                .position(|a| a.name.eq_ignore_ascii_case(action))
                .map(|ai| (mi, ai))
        })
    }
}

/// When something happened to an action, for callbacks (started / performed /
/// canceled).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventPhase {
    Started,
    Performed,
    Canceled,
}

/// What happened this frame.
#[derive(Clone, Debug, PartialEq)]
pub enum InputEvent {
    Action {
        action: String,
        phase: EventPhase,
        /// 0 for player 1.
        player: usize,
        value: Vec2,
        /// What the action gives: a 2D action's value is a vector even when it lies along x.
        kind: ActionKind,
    },
    /// An interactive rebind ended: the path chosen, or none (canceled with Escape).
    Rebound {
        action: String,
        path: Option<String>,
    },
}

#[derive(Clone, Debug, Default)]
struct ActState {
    value: Vec2,
    down: bool,
    held_for: f32,
    /// Performed since it went down (holds).
    performed: bool,
    taps: u32,
    since_tap: f32,
    pressed: bool,
    released: bool,
}

#[derive(Clone, Debug, Default)]
struct PlayerState {
    scheme: String,
    actions: Vec<Vec<ActState>>,
}

#[derive(Clone, Debug)]
struct Rebind {
    map: usize,
    action: usize,
    binding: usize,
    part: String,
    /// Wait a frame: the press that started it doesn't count.
    armed: bool,
}

/// Input actions running: their values and presses for each player, maps on and off, and the
/// bindings players changed.
#[derive(Clone, Debug)]
pub struct ActionsState {
    asset: InputActions,
    enabled: Vec<bool>,
    players: Vec<PlayerState>,
    overrides: BTreeMap<String, String>,
    overrides_changed: bool,
    rebind: Option<Rebind>,
    events: Vec<InputEvent>,
}

impl Default for ActionsState {
    fn default() -> Self {
        ActionsState::new(InputActions::default())
    }
}

/// How far a button has to go to count as pressed.
const PRESS_POINT: f32 = 0.5;

fn override_key(map: &str, action: &str, binding: usize, part: &str) -> String {
    if part.is_empty() {
        format!("{map}/{action}#{binding}")
    } else {
        format!("{map}/{action}#{binding}.{part}")
    }
}

fn process(mut v: Vec2, processors: &[Processor]) -> Vec2 {
    for p in processors {
        v = match *p {
            Processor::DeadZone(min) => {
                let len = v.length();
                if len < min {
                    Vec2::ZERO
                } else {
                    v / len * ((len - min) / (1.0 - min).max(1e-6)).min(1.0)
                }
            }
            Processor::Invert => -v,
            Processor::InvertX => Vec2::new(-v.x, v.y),
            Processor::InvertY => Vec2::new(v.x, -v.y),
            Processor::Scale(f) => v * f,
            Processor::Normalize => {
                if v.length() > 1.0 {
                    v.normalize()
                } else {
                    v
                }
            }
            Processor::Clamp(lo, hi) => v.clamp(Vec2::splat(lo), Vec2::splat(hi)),
        };
    }
    v
}

impl ActionsState {
    pub fn new(asset: InputActions) -> Self {
        let enabled = asset.maps.iter().map(|m| m.enabled).collect();
        ActionsState {
            asset,
            enabled,
            players: Vec::new(),
            overrides: BTreeMap::new(),
            overrides_changed: false,
            rebind: None,
            events: Vec::new(),
        }
    }

    pub fn asset(&self) -> &InputActions {
        &self.asset
    }

    /// The path a binding reads now: the player's override, or the asset's.
    fn path(
        &self,
        map: usize,
        action: usize,
        binding: usize,
        part: &str,
        asset_path: &str,
    ) -> String {
        let (Some(m), Some(a)) = (
            self.asset.maps.get(map),
            self.asset.maps.get(map).and_then(|m| m.actions.get(action)),
        ) else {
            return asset_path.to_owned();
        };
        self.overrides
            .get(&override_key(&m.name, &a.name, binding, part))
            .cloned()
            .unwrap_or_else(|| asset_path.to_owned())
    }

    fn binding_value(
        &self,
        input: &Input,
        player: usize,
        map: usize,
        action: usize,
        i: usize,
        b: &Binding,
    ) -> Vec2 {
        let read = |part: &str, path: &str| {
            input
                .read(player, &self.path(map, action, i, part, path))
                .unwrap_or(Vec2::ZERO)
        };
        let raw = match &b.source {
            Source::Control(p) => read("", p),
            Source::Axis { negative, positive } => Vec2::new(
                read("positive", positive).x - read("negative", negative).x,
                0.0,
            ),
            Source::Vector {
                up,
                down,
                left,
                right,
            } => Vec2::new(
                read("right", right).x - read("left", left).x,
                read("up", up).x - read("down", down).x,
            ),
        };
        process(raw, &b.processors)
    }

    /// Runs a frame of `dt` seconds.
    pub fn update(&mut self, input: &Input, dt: f32) {
        self.events.clear();
        let players = input.gamepads.iter().filter(|g| g.connected).count().max(1);
        let shape: Vec<Vec<ActState>> = self
            .asset
            .maps
            .iter()
            .map(|m| vec![ActState::default(); m.actions.len()])
            .collect();
        if self.players.len() != players {
            self.players.resize(
                players,
                PlayerState {
                    scheme: KEYBOARD_MOUSE.to_owned(),
                    actions: shape.clone(),
                },
            );
        }

        // An interactive rebind takes the next control pressed.
        if let Some(r) = self.rebind.clone() {
            if !r.armed {
                if let Some(rb) = &mut self.rebind {
                    rb.armed = true;
                }
            } else if input.key("escape", crate::input::Phase::Pressed) {
                self.rebind = None;
                self.events.push(InputEvent::Rebound {
                    action: self.action_name(r.map, r.action),
                    path: None,
                });
            } else if let Some(path) = input.first_pressed() {
                self.rebind = None;
                self.set_override(r.map, r.action, r.binding, &r.part, &path);
                self.events.push(InputEvent::Rebound {
                    action: self.action_name(r.map, r.action),
                    path: Some(path),
                });
            }
        }

        for p in 0..players {
            // The scheme in use: whichever device moved last.
            if p == 0 && input.keyboard_mouse_active() {
                self.players[p].scheme = KEYBOARD_MOUSE.to_owned();
            }
            let pad_active = input.gamepad(p).is_some_and(|g| {
                !g.pressed.is_empty() || g.axes.values().any(|v| v.abs() > PRESS_POINT)
            });
            if pad_active || p > 0 {
                self.players[p].scheme = GAMEPAD.to_owned();
            }
            if self.players[p].actions.len() != shape.len() {
                self.players[p].actions = shape.clone();
            }
            for (mi, map) in self.asset.maps.iter().enumerate() {
                for (ai, action) in map.actions.iter().enumerate() {
                    let on = self.enabled.get(mi).copied().unwrap_or(false);
                    let value = if on {
                        action
                            .bindings
                            .iter()
                            .enumerate()
                            .map(|(i, b)| self.binding_value(input, p, mi, ai, i, b))
                            .fold(Vec2::ZERO, |best, v| {
                                if v.length() > best.length() { v } else { best }
                            })
                    } else {
                        Vec2::ZERO
                    };
                    let value = match action.kind {
                        ActionKind::Button => Vec2::new(value.length().min(1.0), 0.0),
                        ActionKind::Axis => Vec2::new(value.x.clamp(-1.0, 1.0), 0.0),
                        ActionKind::Vector2 => value,
                    };
                    let Some(st) = self.players[p]
                        .actions
                        .get_mut(mi)
                        .and_then(|m| m.get_mut(ai))
                    else {
                        continue;
                    };
                    let events = step(st, action, value, dt);
                    // Named only when something happened (most actions, most frames, nothing).
                    if events.is_empty() {
                        continue;
                    }
                    let name = format!("{}/{}", map.name, action.name);
                    for (phase, v) in events {
                        self.events.push(InputEvent::Action {
                            action: name.clone(),
                            phase,
                            player: p,
                            value: v,
                            kind: action.kind,
                        });
                    }
                }
            }
        }
    }

    fn action_name(&self, map: usize, action: usize) -> String {
        self.asset
            .maps
            .get(map)
            .and_then(|m| {
                m.actions
                    .get(action)
                    .map(|a| format!("{}/{}", m.name, a.name))
            })
            .unwrap_or_default()
    }

    fn state(&self, player: usize, name: &str) -> Option<(&ActState, ActionKind)> {
        let (mi, ai) = self.asset.find(name)?;
        let kind = self.asset.maps.get(mi)?.actions.get(ai)?.kind;
        Some((self.players.get(player)?.actions.get(mi)?.get(ai)?, kind))
    }

    /// An action's value: a button's or axis's in x, a vector's in x and y.
    pub fn value(&self, player: usize, name: &str) -> (Vec2, ActionKind) {
        self.state(player, name)
            .map_or((Vec2::ZERO, ActionKind::Button), |(s, k)| (s.value, k))
    }

    /// Performed this frame (pressed, held long enough, tapped…).
    pub fn pressed(&self, player: usize, name: &str) -> bool {
        self.state(player, name).is_some_and(|(s, _)| s.pressed)
    }

    pub fn released(&self, player: usize, name: &str) -> bool {
        self.state(player, name).is_some_and(|(s, _)| s.released)
    }

    /// Held down (for a hold, once held long enough).
    pub fn held(&self, player: usize, name: &str) -> bool {
        let Some((mi, ai)) = self.asset.find(name) else {
            return false;
        };
        let interaction = self
            .asset
            .maps
            .get(mi)
            .and_then(|m| m.actions.get(ai))
            .map(|a| a.interaction);
        self.state(player, name)
            .is_some_and(|(s, kind)| match (kind, interaction) {
                (ActionKind::Button, Some(Interaction::Hold { .. })) => s.down && s.performed,
                (ActionKind::Button, _) => s.down,
                _ => s.value != Vec2::ZERO,
            })
    }

    /// What happened this frame, for callbacks.
    pub fn events(&self) -> &[InputEvent] {
        &self.events
    }

    pub fn players(&self) -> usize {
        self.players.len().max(1)
    }

    /// The control scheme player `player` is using: [`KEYBOARD_MOUSE`] or [`GAMEPAD`].
    pub fn scheme(&self, player: usize) -> String {
        self.players
            .get(player)
            .map_or_else(|| KEYBOARD_MOUSE.to_owned(), |p| p.scheme.clone())
    }

    fn map_index(&self, name: &str) -> Option<usize> {
        self.asset
            .maps
            .iter()
            .position(|m| m.name.eq_ignore_ascii_case(name))
    }

    pub fn set_map_enabled(&mut self, name: &str, on: bool) -> bool {
        match self.map_index(name).and_then(|i| self.enabled.get_mut(i)) {
            Some(e) => {
                *e = on;
                true
            }
            None => false,
        }
    }

    /// Only this map on.
    pub fn switch_map(&mut self, name: &str) -> bool {
        let Some(i) = self.map_index(name) else {
            return false;
        };
        for (k, e) in self.enabled.iter_mut().enumerate() {
            *e = k == i;
        }
        true
    }

    pub fn map_enabled(&self, name: &str) -> bool {
        self.map_index(name)
            .and_then(|i| self.enabled.get(i).copied())
            .unwrap_or(false)
    }

    fn set_override(&mut self, map: usize, action: usize, binding: usize, part: &str, path: &str) {
        let (Some(m), Some(a)) = (
            self.asset.maps.get(map),
            self.asset.maps.get(map).and_then(|m| m.actions.get(action)),
        ) else {
            return;
        };
        self.overrides.insert(
            override_key(&m.name, &a.name, binding, part),
            path.to_owned(),
        );
        self.overrides_changed = true;
    }

    /// The binding `index` (from 0) of an action, and its part for a composite.
    fn binding(&self, name: &str, index: usize, part: &str) -> Option<(usize, usize, String)> {
        let (mi, ai) = self.asset.find(name)?;
        let b = self
            .asset
            .maps
            .get(mi)?
            .actions
            .get(ai)?
            .bindings
            .get(index)?;
        let parts = b.source.parts();
        let found = parts
            .iter()
            .find(|(p, _)| p.eq_ignore_ascii_case(part) || (part.is_empty() && parts.len() == 1))?;
        Some((mi, ai, self.path(mi, ai, index, found.0, found.1)))
    }

    /// The path a binding reads now (with the player's changes).
    pub fn binding_path(&self, name: &str, index: usize, part: &str) -> Option<String> {
        self.binding(name, index, part).map(|(_, _, p)| p)
    }

    /// Changes a binding to `path`. False if there is no such binding.
    pub fn rebind(&mut self, name: &str, index: usize, part: &str, path: &str) -> bool {
        let Some((mi, ai, _)) = self.binding(name, index, part) else {
            return false;
        };
        let part = self.part_name(mi, ai, index, part);
        self.set_override(mi, ai, index, &part, path);
        true
    }

    fn part_name(&self, mi: usize, ai: usize, index: usize, part: &str) -> String {
        self.asset
            .maps
            .get(mi)
            .and_then(|m| m.actions.get(ai))
            .and_then(|a| a.bindings.get(index))
            .map(|b| {
                b.source
                    .parts()
                    .iter()
                    .find(|(p, _)| p.eq_ignore_ascii_case(part))
                    .map_or("", |(p, _)| p)
                    .to_owned()
            })
            .unwrap_or_default()
    }

    /// Waits for the next control pressed, which becomes the binding; Escape cancels. Ends
    /// with an [`InputEvent::Rebound`].
    pub fn start_rebind(&mut self, name: &str, index: usize, part: &str) -> bool {
        let Some((mi, ai, _)) = self.binding(name, index, part) else {
            return false;
        };
        let part = self.part_name(mi, ai, index, part);
        self.rebind = Some(Rebind {
            map: mi,
            action: ai,
            binding: index,
            part,
            armed: false,
        });
        true
    }

    pub fn cancel_rebind(&mut self) {
        self.rebind = None;
    }

    pub fn rebinding(&self) -> bool {
        self.rebind.is_some()
    }

    /// Back to the asset's bindings: of one action, or of all.
    pub fn reset_bindings(&mut self, name: Option<&str>) {
        let before = self.overrides.len();
        match name.and_then(|n| self.asset.find(n)) {
            Some((mi, ai)) => {
                let prefix = self.action_name(mi, ai) + "#";
                self.overrides.retain(|k, _| !k.starts_with(&prefix));
            }
            None => self.overrides.clear(),
        }
        self.overrides_changed |= self.overrides.len() != before;
    }

    /// The bindings players changed, to keep between sessions.
    pub fn overrides(&self) -> &BTreeMap<String, String> {
        &self.overrides
    }

    pub fn set_overrides(&mut self, overrides: BTreeMap<String, String>) {
        self.overrides = overrides;
    }

    /// Whether the overrides changed since the last call (to save them).
    pub fn take_overrides_changed(&mut self) -> bool {
        std::mem::take(&mut self.overrides_changed)
    }
}

/// One frame of an action's state machine; returns its events.
fn step(st: &mut ActState, action: &InputAction, value: Vec2, dt: f32) -> Vec<(EventPhase, Vec2)> {
    let mut events = Vec::new();
    st.pressed = false;
    st.released = false;
    let was = st.value;
    st.value = value;
    if action.kind != ActionKind::Button {
        // Values: started and performed when they leave zero, performed while they change,
        // canceled when back to zero.
        let now = value != Vec2::ZERO;
        let before = was != Vec2::ZERO;
        if now && !before {
            st.pressed = true;
            events.push((EventPhase::Started, value));
            events.push((EventPhase::Performed, value));
        } else if now && value != was {
            events.push((EventPhase::Performed, value));
        } else if !now && before {
            st.released = true;
            events.push((EventPhase::Canceled, value));
        }
        st.down = now;
        return events;
    }
    let down = value.x >= PRESS_POINT;
    let went_down = down && !st.down;
    let went_up = !down && st.down;
    st.down = down;
    match action.interaction {
        Interaction::Press => {
            if went_down {
                st.pressed = true;
                events.push((EventPhase::Started, value));
                events.push((EventPhase::Performed, value));
            }
            if went_up {
                st.released = true;
                events.push((EventPhase::Canceled, value));
            }
        }
        Interaction::Hold { duration } => {
            if went_down {
                st.held_for = 0.0;
                st.performed = false;
                events.push((EventPhase::Started, value));
            }
            if down {
                st.held_for += dt;
                if !st.performed && st.held_for >= duration {
                    st.performed = true;
                    st.pressed = true;
                    events.push((EventPhase::Performed, value));
                }
            }
            if went_up {
                st.released = st.performed;
                st.performed = false;
                events.push((EventPhase::Canceled, value));
            }
        }
        Interaction::Tap { max_duration } => {
            if went_down {
                st.held_for = 0.0;
                st.performed = false;
                events.push((EventPhase::Started, value));
            }
            if down {
                st.held_for += dt;
                if !st.performed && st.held_for > max_duration {
                    // Too long for a tap.
                    st.performed = true;
                    events.push((EventPhase::Canceled, value));
                }
            }
            if went_up && !st.performed {
                st.pressed = true;
                st.released = true;
                events.push((EventPhase::Performed, value));
            }
        }
        Interaction::MultiTap { count, max_gap } => {
            if went_down {
                if st.taps == 0 {
                    events.push((EventPhase::Started, value));
                }
                st.since_tap = 0.0;
            }
            if went_up {
                st.taps += 1;
                st.since_tap = 0.0;
                if st.taps >= count.max(1) {
                    st.taps = 0;
                    st.pressed = true;
                    events.push((EventPhase::Performed, value));
                }
            }
            if !down && st.taps > 0 && !went_up {
                st.since_tap += dt;
                if st.since_tap > max_gap {
                    st.taps = 0;
                    events.push((EventPhase::Canceled, value));
                }
            }
        }
    }
    events
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::GamepadState;

    fn keys(down: &[&str]) -> Input {
        let mut i = Input::default();
        for k in down {
            i.down.insert((*k).to_owned());
        }
        i
    }

    #[test]
    fn composites_and_sticks_make_one_vector() {
        let mut s = ActionsState::default();
        s.update(&keys(&["w", "d"]), 0.016);
        let (v, kind) = s.value(0, "Move");
        assert_eq!(kind, ActionKind::Vector2);
        // Normalized: the diagonal isn't faster.
        assert!(
            (v.length() - 1.0).abs() < 1e-5 && v.x > 0.0 && v.y > 0.0,
            "{v}"
        );
        assert!(s.pressed(0, "Move"));
        // A stick inside its dead zone is nothing.
        let mut input = Input::default();
        let mut pad = GamepadState {
            connected: true,
            ..Default::default()
        };
        pad.axes.insert("left_x".into(), 0.1);
        input.gamepads.push(pad.clone());
        s.asset().dead_zones.apply(&mut input);
        s.update(&input, 0.016);
        assert_eq!(s.value(0, "Move").0, Vec2::ZERO);
        assert!(s.released(0, "Move"));
        pad.axes.insert("left_x".into(), 1.0);
        input.gamepads[0] = pad;
        s.update(&input, 0.016);
        assert_eq!(s.value(0, "Gameplay/Move").0, Vec2::X);
        assert_eq!(s.scheme(0), GAMEPAD);
    }

    /// The events of a run of frames, each with its action's full name, phase, value and
    /// kind (names made only for the actions something happened to).
    #[test]
    fn events_name_their_actions_and_kinds() {
        let mut s = ActionsState::default();
        let mut seen = Vec::new();
        for frame in [&["d"][..], &["d", "space"], &["space"], &[]] {
            s.update(&keys(frame), 0.016);
            for e in s.events() {
                if let InputEvent::Action {
                    action,
                    phase,
                    player,
                    value,
                    kind,
                } = e
                {
                    seen.push((action.clone(), *phase, *player, *value, *kind));
                }
            }
        }
        use EventPhase::{Canceled, Performed, Started};
        let (move_, jump) = ("Gameplay/Move".to_owned(), "Gameplay/Jump".to_owned());
        let (v, b) = (ActionKind::Vector2, ActionKind::Button);
        assert_eq!(
            seen,
            [
                (move_.clone(), Started, 0, Vec2::X, v),
                (move_.clone(), Performed, 0, Vec2::X, v),
                (jump.clone(), Started, 0, Vec2::X, b),
                (jump.clone(), Performed, 0, Vec2::X, b),
                (move_, Canceled, 0, Vec2::ZERO, v),
                (jump, Canceled, 0, Vec2::ZERO, b),
            ]
        );
    }

    #[test]
    fn buttons_press_and_release_and_emit_events() {
        let mut s = ActionsState::default();
        s.update(&keys(&["space"]), 0.016);
        assert!(s.pressed(0, "Jump") && s.held(0, "Jump"));
        assert!(s.events().iter().any(|e| matches!(e, InputEvent::Action { phase: EventPhase::Performed, action, .. } if action == "Gameplay/Jump")));
        s.update(&keys(&["space"]), 0.016);
        assert!(!s.pressed(0, "Jump") && s.held(0, "Jump"));
        s.update(&keys(&[]), 0.016);
        assert!(s.released(0, "Jump") && !s.held(0, "Jump"));
    }

    /// The asset's dead zones: a stick or trigger at rest (a little off) reads 0; past the
    /// dead zone it's stretched to still reach 1; none of it without dead zones.
    #[test]
    fn dead_zones_keep_sticks_and_triggers_still_at_rest() {
        let pad = |axes: &[(&str, f32)]| {
            let mut i = Input::default();
            let mut p = GamepadState {
                connected: true,
                ..Default::default()
            };
            for (n, v) in axes {
                p.axes.insert((*n).to_owned(), *v);
            }
            i.gamepads.push(p);
            i
        };
        let axis = |i: &Input, n: &str| i.gamepads[0].axes[n];
        let zones = InputActions::default().dead_zones;
        assert_eq!(
            zones,
            DeadZones {
                stick: 0.15,
                trigger: 0.1
            }
        );
        // A ROG Ally's brake at rest, a stick drifting a little.
        let mut i = pad(&[
            ("left_trigger", 0.08),
            ("right_trigger", 1.0),
            ("left_x", 0.1),
            ("left_y", -0.08),
        ]);
        zones.apply(&mut i);
        assert_eq!(axis(&i, "left_trigger"), 0.0);
        assert_eq!(axis(&i, "right_trigger"), 1.0);
        assert_eq!((axis(&i, "left_x"), axis(&i, "left_y")), (0.0, 0.0));
        // Half way past the trigger's: a half. The stick by its length, its direction kept.
        let mut i = pad(&[("right_trigger", 0.55), ("right_x", 0.6), ("right_y", 0.8)]);
        zones.apply(&mut i);
        assert!((axis(&i, "right_trigger") - 0.5).abs() < 1e-5);
        assert!(
            (axis(&i, "right_x") - 0.6).abs() < 1e-5 && (axis(&i, "right_y") - 0.8).abs() < 1e-5
        );
        // Off: as they come.
        let mut i = pad(&[("left_trigger", 0.08)]);
        DeadZones {
            stick: 0.0,
            trigger: 0.0,
        }
        .apply(&mut i);
        assert_eq!(axis(&i, "left_trigger"), 0.08);
        // Kept in the asset.
        let a = InputActions {
            dead_zones: DeadZones {
                stick: 0.2,
                trigger: 0.05,
            },
            ..Default::default()
        };
        assert_eq!(
            InputActions::from_ron(&a.to_ron().unwrap_or_default()).ok(),
            Some(a)
        );
        // An asset from before dead zones: the defaults.
        let old = "(maps: [])";
        assert_eq!(
            InputActions::from_ron(old).map(|a| a.dead_zones),
            Ok(DeadZones::default())
        );
    }

    #[test]
    fn a_tap_inside_one_frame_still_presses() {
        // Down and up between two frames (a quick tap; on the web, events come between
        // frames): only "pressed" says so, and the action still fires, then lets go.
        let mut s = ActionsState::default();
        let tap = |k: &str| {
            let mut i = Input::default();
            i.pressed.insert(k.to_owned());
            i.released.insert(k.to_owned());
            i
        };
        s.update(&tap("space"), 0.016);
        assert!(s.pressed(0, "Jump"));
        s.update(&tap("mouse0"), 0.016);
        assert!(s.released(0, "Jump") && s.pressed(0, "Fire"));
        let mut input = Input::default();
        let mut pad = GamepadState {
            connected: true,
            ..Default::default()
        };
        pad.pressed.insert("south".into());
        input.gamepads.push(pad);
        s.update(&input, 0.016);
        assert!(s.pressed(0, "Jump"));
        s.update(&Input::default(), 0.016);
        assert!(!s.held(0, "Jump") && !s.held(0, "Fire"));
    }

    fn with_interaction(i: Interaction) -> ActionsState {
        let mut asset = InputActions::default();
        if let Some(a) = asset.maps[0].actions.iter_mut().find(|a| a.name == "Jump") {
            a.interaction = i;
        }
        ActionsState::new(asset)
    }

    #[test]
    fn hold_tap_and_multi_tap() {
        let mut s = with_interaction(Interaction::Hold { duration: 0.5 });
        s.update(&keys(&["space"]), 0.3);
        assert!(!s.pressed(0, "Jump"));
        s.update(&keys(&["space"]), 0.3);
        assert!(s.pressed(0, "Jump") && s.held(0, "Jump"));

        let mut s = with_interaction(Interaction::Tap { max_duration: 0.2 });
        s.update(&keys(&["space"]), 0.1);
        s.update(&keys(&[]), 0.1);
        assert!(s.pressed(0, "Jump"));
        s.update(&keys(&["space"]), 0.1);
        s.update(&keys(&["space"]), 0.3);
        s.update(&keys(&[]), 0.1);
        assert!(!s.pressed(0, "Jump"), "held too long for a tap");

        let mut s = with_interaction(Interaction::MultiTap {
            count: 2,
            max_gap: 0.3,
        });
        for (down, pressed) in [(true, false), (false, false), (true, false), (false, true)] {
            s.update(&keys(if down { &["space"] } else { &[] }), 0.05);
            assert_eq!(s.pressed(0, "Jump"), pressed);
        }
    }

    #[test]
    fn maps_switch_on_and_off() {
        let mut s = ActionsState::default();
        assert!(s.switch_map("UI"));
        s.update(&keys(&["space", "enter"]), 0.016);
        assert!(!s.pressed(0, "Jump") && s.pressed(0, "Submit"));
        assert!(!s.map_enabled("Gameplay") && s.map_enabled("ui"));
    }

    #[test]
    fn rebinding_by_path_and_by_pressing() {
        let mut s = ActionsState::default();
        assert!(s.rebind("Jump", 0, "", "<Keyboard>/f"));
        s.update(&keys(&["f"]), 0.016);
        assert!(s.pressed(0, "Jump"));
        assert!(s.take_overrides_changed());
        // A part of a composite.
        assert!(s.rebind("Move", 0, "up", "<Keyboard>/i"));
        s.update(&keys(&["i"]), 0.016);
        assert!(s.value(0, "Move").0.y > 0.5);

        assert!(s.start_rebind("Fire", 0, ""));
        let mut press = Input::default();
        press.pressed.insert("k".into());
        // The frame it starts doesn't count.
        s.update(&press, 0.016);
        assert!(s.rebinding());
        s.update(&press, 0.016);
        assert!(!s.rebinding());
        assert_eq!(
            s.binding_path("Fire", 0, "").as_deref(),
            Some("<Keyboard>/k")
        );
        assert!(s.events().iter().any(
            |e| matches!(e, InputEvent::Rebound { path: Some(p), .. } if p == "<Keyboard>/k")
        ));

        s.reset_bindings(Some("Fire"));
        assert_eq!(
            s.binding_path("Fire", 0, "").as_deref(),
            Some("<Mouse>/leftButton")
        );
        s.reset_bindings(None);
        assert!(s.overrides().is_empty());
    }

    #[test]
    fn each_gamepad_is_a_player() {
        let mut s = ActionsState::default();
        let mut input = Input::default();
        for south in [false, true] {
            let mut pad = GamepadState {
                connected: true,
                ..Default::default()
            };
            if south {
                pad.down.insert("south".into());
            }
            input.gamepads.push(pad);
        }
        s.update(&input, 0.016);
        assert_eq!(s.players(), 2);
        assert!(!s.held(0, "Jump") && s.held(1, "Jump"));
        assert_eq!(s.scheme(1), GAMEPAD);
    }

    #[test]
    fn the_asset_round_trips_as_ron() {
        let a = InputActions::default();
        let text = a.to_ron().unwrap_or_default();
        assert_eq!(InputActions::from_ron(&text), Ok(a));
    }
}
