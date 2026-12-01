//! Gamepads (gilrs: XInput and Windows.Gaming.Input on Windows, evdev on Linux, IOKit on
//! macOS), as scripts see them: every connected one (one per player), its buttons and axes
//! named by position (Xbox style), in the editor's Play mode and in built games alike; and
//! their vibration (`Input.rumble`), where the system lets games shake them (Windows, Linux).

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

use gilrs::ff::{BaseEffect, BaseEffectType, Effect, EffectBuilder, Replay, Ticks};
use gilrs::{Axis, Button, GamepadId, Gilrs};
use umbara_script::{GamepadState, Input, Rumble};

const BUTTONS: [(Button, &str); 17] = [
    (Button::South, "south"),
    (Button::East, "east"),
    (Button::West, "west"),
    (Button::North, "north"),
    (Button::LeftTrigger, "left_shoulder"),
    (Button::RightTrigger, "right_shoulder"),
    (Button::LeftTrigger2, "left_trigger"),
    (Button::RightTrigger2, "right_trigger"),
    (Button::Select, "select"),
    (Button::Start, "start"),
    (Button::Mode, "mode"),
    (Button::LeftThumb, "left_stick"),
    (Button::RightThumb, "right_stick"),
    (Button::DPadUp, "dpad_up"),
    (Button::DPadDown, "dpad_down"),
    (Button::DPadLeft, "dpad_left"),
    (Button::DPadRight, "dpad_right"),
];

const AXES: [(Axis, &str); 4] = [
    (Axis::LeftStickX, "left_x"),
    (Axis::LeftStickY, "left_y"),
    (Axis::RightStickX, "right_x"),
    (Axis::RightStickY, "right_y"),
];

pub struct Gamepads {
    gilrs: Option<Gilrs>,
    /// What each gamepad held last frame.
    held: HashMap<GamepadId, HashSet<String>>,
    /// How each player's gamepad shakes, as scripts asked.
    shaking: Shaking,
    /// Each gamepad's motors (made when it first shakes), and the strength they're set to.
    motors: HashMap<GamepadId, Motors>,
}

/// A gamepad's two motors: an effect each, playing all the time, its strength its gain.
struct Motors {
    strong: Effect,
    weak: Effect,
    set: (f32, f32),
}

/// How each player's gamepad should shake now: the last strengths asked for, until their time
/// runs out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shaking {
    /// By player (0: player 1's): strong, weak, seconds left.
    pads: Vec<(f32, f32, f32)>,
}

impl Shaking {
    /// What scripts asked this frame (the last for a pad wins), then `dt` seconds on.
    pub fn step(&mut self, asked: &[Rumble], dt: f32) {
        for p in &mut self.pads {
            p.2 -= dt;
        }
        for r in asked {
            if self.pads.len() <= r.pad {
                self.pads.resize(r.pad + 1, (0.0, 0.0, 0.0));
            }
            if let Some(p) = self.pads.get_mut(r.pad) {
                *p = (r.strong, r.weak, r.seconds);
            }
        }
    }

    /// Player `pad`'s gamepad's strengths now (strong, weak): still where its time's up.
    pub fn level(&self, pad: usize) -> (f32, f32) {
        match self.pads.get(pad) {
            Some(&(strong, weak, left)) if left > 0.0 => (strong, weak),
            _ => (0.0, 0.0),
        }
    }
}

impl Default for Gamepads {
    fn default() -> Self {
        Gamepads::new()
    }
}

impl Gamepads {
    /// Starts listening; without gamepad support (no driver) it just reports none.
    pub fn new() -> Self {
        Gamepads {
            gilrs: Gilrs::new().ok(),
            held: HashMap::new(),
            shaking: Shaking::default(),
            motors: HashMap::new(),
        }
    }

    /// Shakes the gamepads as scripts asked (`Runtime::take_rumbles`), `dt` seconds after
    /// the last time; still once their time is up. A gamepad that can't shake (or a system
    /// that doesn't let it) stays still.
    pub fn rumble(&mut self, asked: &[Rumble], dt: f32) {
        self.shaking.step(asked, dt);
        let Some(g) = &mut self.gilrs else {
            return;
        };
        let mut pads: Vec<GamepadId> = g
            .gamepads()
            .filter(|(_, p)| p.is_connected())
            .map(|(id, _)| id)
            .collect();
        pads.sort_by_key(|id| usize::from(*id));
        for (player, id) in pads.into_iter().enumerate() {
            let want = self.shaking.level(player);
            let m = match self.motors.entry(id) {
                Entry::Occupied(o) => o.into_mut(),
                Entry::Vacant(v) => {
                    if want == (0.0, 0.0) || !g.gamepad(id).is_ff_supported() {
                        continue;
                    }
                    let Some(m) = make_motors(g, id) else {
                        continue;
                    };
                    v.insert(m)
                }
            };
            if m.set != want {
                let _ = m.strong.set_gain(want.0);
                let _ = m.weak.set_gain(want.1);
                m.set = want;
            }
        }
    }

    /// Every gamepad still (the game stopped or paused).
    pub fn stop_rumble(&mut self) {
        self.shaking = Shaking::default();
        for m in self.motors.values_mut() {
            let _ = m.strong.set_gain(0.0);
            let _ = m.weak.set_gain(0.0);
            m.set = (0.0, 0.0);
        }
    }

    /// Fills `input.gamepads` with the connected gamepads as they are now, in the order they
    /// were plugged in (player 1's first).
    pub fn poll(&mut self, input: &mut Input) {
        input.gamepads.clear();
        let Some(g) = &mut self.gilrs else {
            return;
        };
        while g.next_event().is_some() {}
        let mut pads: Vec<(GamepadId, gilrs::Gamepad<'_>)> =
            g.gamepads().filter(|(_, p)| p.is_connected()).collect();
        pads.sort_by_key(|(id, _)| usize::from(*id));
        let mut held = HashMap::new();
        for (id, pad) in pads {
            let mut state = GamepadState {
                connected: true,
                ..Default::default()
            };
            for (button, name) in BUTTONS {
                if pad.is_pressed(button) {
                    state.down.insert(name.to_owned());
                }
            }
            for (axis, name) in AXES {
                state.axes.insert(name.to_owned(), pad.value(axis));
            }
            // Triggers are buttons with a value too.
            for (button, name) in [
                (Button::LeftTrigger2, "left_trigger"),
                (Button::RightTrigger2, "right_trigger"),
            ] {
                let v = pad.button_data(button).map_or(0.0, |d| d.value());
                state.axes.insert(name.to_owned(), v);
            }
            let before = self.held.get(&id).cloned().unwrap_or_default();
            state.pressed = state.down.difference(&before).cloned().collect();
            state.released = before.difference(&state.down).cloned().collect();
            held.insert(id, state.down.clone());
            input.gamepads.push(state);
        }
        self.held = held;
    }
}

/// A gamepad's two motors, playing on and on at no strength.
fn make_motors(g: &mut Gilrs, id: GamepadId) -> Option<Motors> {
    let motor = |g: &mut Gilrs, kind: BaseEffectType| {
        let effect = EffectBuilder::new()
            .add_effect(BaseEffect {
                kind,
                scheduling: Replay {
                    play_for: Ticks::from_ms(1000),
                    ..Default::default()
                },
                envelope: Default::default(),
            })
            .gamepads(&[id])
            .gain(0.0)
            .finish(g)
            .ok()?;
        effect.play().ok()?;
        Some(effect)
    };
    Some(Motors {
        strong: motor(
            g,
            BaseEffectType::Strong {
                magnitude: u16::MAX,
            },
        )?,
        weak: motor(
            g,
            BaseEffectType::Weak {
                magnitude: u16::MAX,
            },
        )?,
        set: (0.0, 0.0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A shake lasts its seconds (asked again, it goes on; the last asked wins), each player's
    /// gamepad its own; 0 stops it.
    #[test]
    fn shakes_last_as_long_as_asked() {
        let ask = |pad, strong, weak, seconds| Rumble {
            pad,
            strong,
            weak,
            seconds,
        };
        let mut s = Shaking::default();
        assert_eq!(s.level(0), (0.0, 0.0));
        s.step(&[ask(0, 0.8, 0.2, 0.25)], 0.0);
        assert_eq!(s.level(0), (0.8, 0.2));
        assert_eq!(s.level(1), (0.0, 0.0), "player 2's still");
        s.step(&[], 0.1);
        assert_eq!(s.level(0), (0.8, 0.2), "a tenth of a second in");
        s.step(&[], 0.2);
        assert_eq!(s.level(0), (0.0, 0.0), "its quarter of a second over");
        // Asked every frame: on and on, the newest strength.
        for i in 0..10 {
            s.step(&[ask(0, 0.1 * i as f32, 0.5, 0.1)], 1.0 / 60.0);
        }
        assert!((s.level(0).0 - 0.9).abs() < 1e-6);
        s.step(&[ask(1, 0.3, 0.3, 1.0), ask(1, 0.6, 0.0, 1.0)], 1.0 / 60.0);
        assert_eq!(s.level(1), (0.6, 0.0), "the last asked wins");
        s.step(&[ask(0, 0.0, 0.0, 0.5)], 1.0 / 60.0);
        assert_eq!(s.level(0), (0.0, 0.0), "stopped");
    }
}
