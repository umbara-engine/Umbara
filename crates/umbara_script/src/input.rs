//! The devices: keys, the mouse and gamepads as they are this frame, and control paths that
//! name one of their controls: `<Keyboard>/space`,
//! `<Mouse>/leftButton`, `<Mouse>/delta`, `<Gamepad>/buttonSouth`, `<Gamepad>/leftStick`,
//! `<Gamepad>/leftStick/x`, `<Gamepad>/dpad/up`, `<Gamepad>/rightTrigger`.
//!
//! Keys are named as egui names them, lower-cased ("w", "space", "left", "f1"), plus "shift",
//! "ctrl" and "alt"; in paths camel-case names work too (`upArrow`, `leftShift`, `digit1`).
//! Gamepad buttons are named by position, Xbox style: "south" is A, "east" B.

use std::collections::{HashMap, HashSet};

use glam::Vec2;

/// A gamepad's state this frame.
#[derive(Clone, Debug, Default)]
pub struct GamepadState {
    pub connected: bool,
    pub down: HashSet<String>,
    pub pressed: HashSet<String>,
    pub released: HashSet<String>,
    /// From -1 to 1 (triggers from 0 to 1); up and right are positive.
    pub axes: HashMap<String, f32>,
}

/// A gamepad's vibration, as a script asks for it (`Input.rumble`): its two motors' strength
/// (0 to 1: the strong, low one and the weak, high one) for `seconds` (asked again, it goes on;
/// 0 stops it).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rumble {
    /// Which gamepad (0: player 1's).
    pub pad: usize,
    pub strong: f32,
    pub weak: f32,
    pub seconds: f32,
}

/// The input of one frame.
#[derive(Clone, Debug, Default)]
pub struct Input {
    pub down: HashSet<String>,
    pub pressed: HashSet<String>,
    pub released: HashSet<String>,
    /// The pointer, in points from the view's top left.
    pub mouse: [f32; 2],
    /// The view's size in points (what `Screen` tells scripts; the pointer's range).
    pub screen: [f32; 2],
    /// How far it moved this frame, in points (up is positive y).
    pub mouse_delta: [f32; 2],
    /// The wheel this frame, in notches (up is positive).
    pub wheel: f32,
    pub buttons: [bool; 3],
    /// Text typed this frame (for the interface's input fields).
    pub text: String,
    /// Connected gamepads, in the order they were plugged in: player 1's first.
    pub gamepads: Vec<GamepadState>,
}

/// A moment of a key or button: held, just pressed, just released.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Down,
    Pressed,
    Released,
}

/// Every key's name as scripts read it (egui's, lower-cased), but the mouse's buttons
/// ("mouse0", "mouse1"…).
pub const KEY_NAMES: &[&str] = &[
    "a",
    "b",
    "c",
    "d",
    "e",
    "f",
    "g",
    "h",
    "i",
    "j",
    "k",
    "l",
    "m",
    "n",
    "o",
    "p",
    "q",
    "r",
    "s",
    "t",
    "u",
    "v",
    "w",
    "x",
    "y",
    "z",
    "0",
    "1",
    "2",
    "3",
    "4",
    "5",
    "6",
    "7",
    "8",
    "9",
    "left",
    "right",
    "up",
    "down",
    "space",
    "enter",
    "escape",
    "tab",
    "backspace",
    "delete",
    "insert",
    "home",
    "end",
    "pageup",
    "pagedown",
    "minus",
    "plus",
    "equals",
    "comma",
    "period",
    "slash",
    "backslash",
    "semicolon",
    "quote",
    "backtick",
    "openbracket",
    "closebracket",
    "colon",
    "pipe",
    "questionmark",
    "exclamationmark",
    "opencurlybracket",
    "closecurlybracket",
    "copy",
    "cut",
    "paste",
    "browserback",
    "shift",
    "ctrl",
    "alt",
    "shiftleft",
    "shiftright",
    "controlleft",
    "controlright",
    "altleft",
    "altright",
    "superleft",
    "superright",
    "intlbackslash",
    "f1",
    "f2",
    "f3",
    "f4",
    "f5",
    "f6",
    "f7",
    "f8",
    "f9",
    "f10",
    "f11",
    "f12",
    "f13",
    "f14",
    "f15",
    "f16",
    "f17",
    "f18",
    "f19",
    "f20",
    "f21",
    "f22",
    "f23",
    "f24",
    "f25",
    "f26",
    "f27",
    "f28",
    "f29",
    "f30",
    "f31",
    "f32",
    "f33",
    "f34",
    "f35",
];

/// Whether a key is named so: one of [`KEY_NAMES`] (any case) or a mouse button.
pub fn is_key_name(name: &str) -> bool {
    let n = name.to_lowercase();
    if let Some(i) = n.strip_prefix("mouse") {
        return i.parse::<usize>().is_ok();
    }
    KEY_NAMES.contains(&n.as_str())
}

/// Path key names (camel case) to egui's.
fn key_alias(name: &str) -> String {
    let lower = name.to_lowercase();
    let mapped = match lower.as_str() {
        "uparrow" => "up",
        "downarrow" => "down",
        "leftarrow" => "left",
        "rightarrow" => "right",
        "leftshift" | "rightshift" => "shift",
        "leftctrl" | "rightctrl" | "control" => "ctrl",
        "leftalt" | "rightalt" => "alt",
        "return" | "numpadenter" => "enter",
        "esc" => "escape",
        "backquote" => "backtick",
        "leftbracket" => "openbracket",
        "rightbracket" => "closebracket",
        "equals" | "equal" => "equals",
        _ => {
            if let Some(d) = lower
                .strip_prefix("digit")
                .or_else(|| lower.strip_prefix("numpad"))
                && d.len() == 1
            {
                return d.to_owned();
            }
            return lower;
        }
    };
    mapped.to_owned()
}

/// egui's key names to path ones, for paths made by pressing a key.
fn path_key(name: &str) -> String {
    match name {
        "up" => "upArrow".to_owned(),
        "down" => "downArrow".to_owned(),
        "left" => "leftArrow".to_owned(),
        "right" => "rightArrow".to_owned(),
        "shift" => "leftShift".to_owned(),
        "ctrl" => "leftCtrl".to_owned(),
        "alt" => "leftAlt".to_owned(),
        n if n.len() == 1 && n.chars().all(|c| c.is_ascii_digit()) => format!("digit{n}"),
        n => n.to_owned(),
    }
}

/// Path gamepad control names to ours.
fn pad_alias(name: &str) -> String {
    let lower = name.to_lowercase();
    let mapped = match lower.as_str() {
        "buttonsouth" | "a" | "cross" => "south",
        "buttoneast" | "b" | "circle" => "east",
        "buttonwest" | "x" | "square" => "west",
        "buttonnorth" | "y" | "triangle" => "north",
        "leftshoulder" => "left_shoulder",
        "rightshoulder" => "right_shoulder",
        "lefttrigger" => "left_trigger",
        "righttrigger" => "right_trigger",
        "leftstickpress" => "left_stick",
        "rightstickpress" => "right_stick",
        "start" | "menu" => "start",
        "select" | "view" | "back" => "select",
        other => return other.replace('/', "_"),
    };
    mapped.to_owned()
}

/// The gamepad's buttons by the names [`pad_alias`] gives.
const PAD_BUTTONS: &[&str] = &[
    "south",
    "east",
    "west",
    "north",
    "left_shoulder",
    "right_shoulder",
    "left_trigger",
    "right_trigger",
    "left_stick",
    "right_stick",
    "start",
    "select",
    "dpad_up",
    "dpad_down",
    "dpad_left",
    "dpad_right",
];

/// Whether a control path names a control there is: `<Keyboard>/spcae` or
/// `<Gamepad>/buttonSoth` would never be pressed.
pub fn control_exists(path: &str) -> bool {
    let Some((device, control)) = path
        .trim()
        .strip_prefix('<')
        .and_then(|p| p.split_once('>'))
        .map(|(d, c)| (d.to_lowercase(), c.trim_start_matches('/')))
    else {
        return false;
    };
    match device.as_str() {
        "keyboard" => control.eq_ignore_ascii_case("anyKey") || is_key_name(&key_alias(control)),
        "mouse" => matches!(
            control.to_lowercase().as_str(),
            "leftbutton"
                | "rightbutton"
                | "middlebutton"
                | "delta"
                | "delta/x"
                | "delta/y"
                | "scroll"
                | "scroll/y"
        ),
        "gamepad" => {
            let lower = control.to_lowercase();
            matches!(
                lower.as_str(),
                "leftstick"
                    | "rightstick"
                    | "leftstick/x"
                    | "leftstick/y"
                    | "rightstick/x"
                    | "rightstick/y"
                    | "dpad"
            ) || PAD_BUTTONS.contains(&pad_alias(control).as_str())
        }
        _ => false,
    }
}

fn path_pad(name: &str) -> String {
    match name {
        "south" => "buttonSouth",
        "east" => "buttonEast",
        "west" => "buttonWest",
        "north" => "buttonNorth",
        "left_shoulder" => "leftShoulder",
        "right_shoulder" => "rightShoulder",
        "left_trigger" => "leftTrigger",
        "right_trigger" => "rightTrigger",
        "left_stick" => "leftStickPress",
        "right_stick" => "rightStickPress",
        "dpad_up" => "dpad/up",
        "dpad_down" => "dpad/down",
        "dpad_left" => "dpad/left",
        "dpad_right" => "dpad/right",
        other => other,
    }
    .to_owned()
}

impl Input {
    /// This frame's input with what frames before it that the game didn't see had (`skipped`,
    /// their own input gathered): their presses, releases, typing, the mouse's motion and
    /// the wheel, which only last a frame, aren't lost. What's held is this frame's.
    pub fn after(mut self, skipped: Input) -> Input {
        self.pressed.extend(skipped.pressed);
        self.released.extend(skipped.released);
        self.text.insert_str(0, &skipped.text);
        for k in 0..2 {
            self.mouse_delta[k] += skipped.mouse_delta[k];
        }
        self.wheel += skipped.wheel;
        for (pad, was) in self.gamepads.iter_mut().zip(skipped.gamepads) {
            pad.pressed.extend(was.pressed);
            pad.released.extend(was.released);
        }
        self
    }

    /// A key or mouse button ("mouse0"), in a phase.
    pub fn key(&self, name: &str, phase: Phase) -> bool {
        let name = name.to_lowercase();
        if let Some(n) = name.strip_prefix("mouse")
            && let Ok(i) = n.parse::<usize>()
        {
            // The mouse's presses and releases come as keys too.
            return match phase {
                Phase::Down => self.buttons.get(i).copied().unwrap_or(false),
                Phase::Pressed => self.pressed.contains(&name),
                Phase::Released => self.released.contains(&name),
            };
        }
        match phase {
            Phase::Down => self.down.contains(&name),
            Phase::Pressed => self.pressed.contains(&name),
            Phase::Released => self.released.contains(&name),
        }
    }

    pub fn gamepad(&self, index: usize) -> Option<&GamepadState> {
        self.gamepads.get(index).filter(|g| g.connected)
    }

    pub fn gamepad_button(&self, index: usize, name: &str, phase: Phase) -> bool {
        let Some(pad) = self.gamepad(index) else {
            return false;
        };
        let name = pad_alias(name);
        match phase {
            Phase::Down => pad.down.contains(&name),
            Phase::Pressed => pad.pressed.contains(&name),
            Phase::Released => pad.released.contains(&name),
        }
    }

    pub fn gamepad_axis(&self, index: usize, name: &str) -> f32 {
        self.gamepad(index)
            .and_then(|p| p.axes.get(&pad_alias(name)).copied())
            .unwrap_or(0.0)
    }

    /// The control a path names, as player `player` sees it (the keyboard and mouse are player
    /// 1's; each player has the gamepad of their number). A button reads 0 or 1 in x, an axis
    /// its value in x, a stick or the mouse's movement a vector. `None` for a path that names
    /// nothing.
    pub fn read(&self, player: usize, path: &str) -> Option<Vec2> {
        let (device, control) = path
            .trim()
            .strip_prefix('<')
            .and_then(|p| p.split_once('>'))
            .map(|(d, c)| (d.to_lowercase(), c.trim_start_matches('/').to_owned()))?;
        let on = |b: bool| Vec2::new(f32::from(u8::from(b)), 0.0);
        match device.as_str() {
            "keyboard" => {
                if player != 0 {
                    return Some(Vec2::ZERO);
                }
                if control.eq_ignore_ascii_case("anyKey") {
                    return Some(on(!self.down.is_empty()));
                }
                // Pressed counts too: a key let go in the frame it went down (a tap, or two
                // events between frames, as on the web) still presses its actions.
                let key = key_alias(&control);
                Some(on(self.down.contains(&key) || self.pressed.contains(&key)))
            }
            "mouse" => {
                if player != 0 {
                    return Some(Vec2::ZERO);
                }
                let [dx, dy] = self.mouse_delta;
                let button =
                    |i: usize| self.buttons[i] || self.pressed.contains(&format!("mouse{i}"));
                Some(match control.to_lowercase().as_str() {
                    "leftbutton" => on(button(0)),
                    "rightbutton" => on(button(1)),
                    "middlebutton" => on(button(2)),
                    "delta" => Vec2::new(dx, dy),
                    "delta/x" => Vec2::new(dx, 0.0),
                    "delta/y" => Vec2::new(dy, 0.0),
                    "scroll" => Vec2::new(0.0, self.wheel),
                    "scroll/y" => Vec2::new(self.wheel, 0.0),
                    _ => return None,
                })
            }
            "gamepad" => {
                let Some(pad) = self.gamepad(player) else {
                    return Some(Vec2::ZERO);
                };
                let axis = |n: &str| pad.axes.get(n).copied().unwrap_or(0.0);
                let button = |n: &str| pad.down.contains(n) || pad.pressed.contains(n);
                let lower = control.to_lowercase();
                Some(match lower.as_str() {
                    "leftstick" => Vec2::new(axis("left_x"), axis("left_y")),
                    "rightstick" => Vec2::new(axis("right_x"), axis("right_y")),
                    "leftstick/x" => Vec2::new(axis("left_x"), 0.0),
                    "leftstick/y" => Vec2::new(axis("left_y"), 0.0),
                    "rightstick/x" => Vec2::new(axis("right_x"), 0.0),
                    "rightstick/y" => Vec2::new(axis("right_y"), 0.0),
                    "lefttrigger" => Vec2::new(
                        axis("left_trigger").max(f32::from(u8::from(button("left_trigger")))),
                        0.0,
                    ),
                    "righttrigger" => Vec2::new(
                        axis("right_trigger").max(f32::from(u8::from(button("right_trigger")))),
                        0.0,
                    ),
                    "dpad" => Vec2::new(
                        f32::from(u8::from(button("dpad_right")))
                            - f32::from(u8::from(button("dpad_left"))),
                        f32::from(u8::from(button("dpad_up")))
                            - f32::from(u8::from(button("dpad_down"))),
                    ),
                    _ => on(button(&pad_alias(&control))),
                })
            }
            _ => None,
        }
    }

    /// The first control pressed this frame, as a path: what "Listen" and interactive
    /// rebinding take. Escape is left out (it cancels).
    pub fn first_pressed(&self) -> Option<String> {
        let mut keys: Vec<&String> = self.pressed.iter().filter(|k| *k != "escape").collect();
        keys.sort();
        for k in keys {
            if let Some(n) = k.strip_prefix("mouse") {
                let name = match n {
                    "0" => "leftButton",
                    "1" => "rightButton",
                    "2" => "middleButton",
                    _ => continue,
                };
                return Some(format!("<Mouse>/{name}"));
            }
            return Some(format!("<Keyboard>/{}", path_key(k)));
        }
        for pad in self.gamepads.iter().filter(|g| g.connected) {
            let mut pressed: Vec<&String> = pad.pressed.iter().collect();
            pressed.sort();
            if let Some(b) = pressed.first() {
                return Some(format!("<Gamepad>/{}", path_pad(b)));
            }
            for (axis, path) in [
                ("left_x", "leftStick/x"),
                ("left_y", "leftStick/y"),
                ("right_x", "rightStick/x"),
                ("right_y", "rightStick/y"),
                ("left_trigger", "leftTrigger"),
                ("right_trigger", "rightTrigger"),
            ] {
                if pad.axes.get(axis).is_some_and(|v| v.abs() > 0.7) {
                    return Some(format!("<Gamepad>/{path}"));
                }
            }
        }
        None
    }

    /// Whether the keyboard or mouse did something this frame (for the control scheme).
    pub fn keyboard_mouse_active(&self) -> bool {
        !self.pressed.is_empty() || self.mouse_delta != [0.0, 0.0] || self.wheel != 0.0
    }
}

/// What a path is called for people: "Space", "Left Button", "A", "Left Stick".
pub fn display_name(path: &str) -> String {
    let Some((device, control)) = path
        .trim()
        .strip_prefix('<')
        .and_then(|p| p.split_once('>'))
        .map(|(d, c)| (d.to_lowercase(), c.trim_start_matches('/').to_owned()))
    else {
        return path.to_owned();
    };
    let words = |s: &str| {
        let mut out = String::new();
        for (i, c) in s.chars().enumerate() {
            if c == '/' {
                out.push(' ');
                continue;
            }
            if i > 0 && c.is_uppercase() {
                out.push(' ');
            }
            if i == 0 || out.ends_with(' ') {
                out.extend(c.to_uppercase());
            } else {
                out.push(c);
            }
        }
        out
    };
    match device.as_str() {
        "gamepad" => match pad_alias(&control).as_str() {
            "south" => "A".to_owned(),
            "east" => "B".to_owned(),
            "west" => "X".to_owned(),
            "north" => "Y".to_owned(),
            "left_shoulder" => "LB".to_owned(),
            "right_shoulder" => "RB".to_owned(),
            "left_trigger" => "LT".to_owned(),
            "right_trigger" => "RT".to_owned(),
            "start" => "Menu".to_owned(),
            "select" => "View".to_owned(),
            _ => words(&control),
        },
        "keyboard" => {
            let k = key_alias(&control);
            if k.len() == 1 {
                k.to_uppercase()
            } else {
                words(&path_key(&k))
            }
        }
        _ => words(&control),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_after_skipped_ones_has_their_presses_and_motion() {
        let set = |k: &[&str]| k.iter().map(|s| (*s).to_owned()).collect::<HashSet<_>>();
        let mut skipped = Input {
            down: set(&["space"]),
            pressed: set(&["space"]),
            mouse_delta: [3.0, -1.0],
            wheel: 1.0,
            text: "a".to_owned(),
            ..Default::default()
        };
        skipped.gamepads.push(GamepadState {
            pressed: set(&["a"]),
            ..pad()
        });
        let mut now = Input {
            released: set(&["space"]),
            mouse_delta: [1.0, 1.0],
            text: "b".to_owned(),
            ..Default::default()
        };
        now.gamepads.push(pad());
        let i = now.after(skipped);
        assert!(i.key("space", Phase::Pressed) && i.key("space", Phase::Released));
        // What's held is now's: it was let go.
        assert!(!i.key("space", Phase::Down));
        assert_eq!(i.mouse_delta, [4.0, 0.0]);
        assert_eq!(i.wheel, 1.0);
        assert_eq!(i.text, "ab");
        assert!(i.gamepads[0].pressed.contains("a"));
    }

    fn pad() -> GamepadState {
        GamepadState {
            connected: true,
            ..Default::default()
        }
    }

    #[test]
    fn paths_read_their_controls() {
        let mut input = Input::default();
        input.down.insert("up".into());
        input.down.insert("1".into());
        input.mouse_delta = [3.0, -2.0];
        input.buttons[0] = true;
        let mut p = pad();
        p.axes.insert("left_x".into(), 0.5);
        p.axes.insert("left_y".into(), -1.0);
        p.down.insert("south".into());
        p.down.insert("dpad_left".into());
        input.gamepads.push(p);
        let r = |path: &str| input.read(0, path);
        for good in [
            "<Keyboard>/upArrow",
            "<Keyboard>/space",
            "<Keyboard>/leftShift",
            "<Keyboard>/digit1",
            "<Keyboard>/anyKey",
            "<Mouse>/leftButton",
            "<Mouse>/delta/x",
            "<Gamepad>/buttonSouth",
            "<Gamepad>/leftStick/y",
            "<Gamepad>/dpad/up",
            "<Gamepad>/rightTrigger",
            "<Gamepad>/start",
        ] {
            assert!(control_exists(good), "{good}");
        }
        for bad in [
            "<Keyboard>/spcae",
            "<Mouse>/left",
            "<Gamepad>/buttonSoth",
            "<Pad>/a",
            "space",
        ] {
            assert!(!control_exists(bad), "{bad}");
        }
        assert_eq!(r("<Keyboard>/upArrow"), Some(Vec2::X));
        assert_eq!(r("<Keyboard>/digit1"), Some(Vec2::X));
        assert_eq!(r("<Keyboard>/space"), Some(Vec2::ZERO));
        assert_eq!(r("<Mouse>/leftButton"), Some(Vec2::X));
        assert_eq!(r("<Mouse>/delta"), Some(Vec2::new(3.0, -2.0)));
        assert_eq!(r("<Gamepad>/leftStick"), Some(Vec2::new(0.5, -1.0)));
        assert_eq!(r("<Gamepad>/leftStick/y"), Some(Vec2::new(-1.0, 0.0)));
        assert_eq!(r("<Gamepad>/buttonSouth"), Some(Vec2::X));
        assert_eq!(r("<Gamepad>/dpad"), Some(Vec2::new(-1.0, 0.0)));
        assert_eq!(r("nonsense"), None);
        // The keyboard is player 1's; player 2 has no gamepad.
        assert_eq!(input.read(1, "<Keyboard>/upArrow"), Some(Vec2::ZERO));
        assert_eq!(input.read(1, "<Gamepad>/buttonSouth"), Some(Vec2::ZERO));
    }

    #[test]
    fn pressing_names_a_path_and_paths_have_names() {
        let mut input = Input::default();
        input.pressed.insert("left".into());
        assert_eq!(
            input.first_pressed().as_deref(),
            Some("<Keyboard>/leftArrow")
        );
        let mut input = Input::default();
        let mut p = pad();
        p.pressed.insert("east".into());
        input.gamepads.push(p);
        assert_eq!(
            input.first_pressed().as_deref(),
            Some("<Gamepad>/buttonEast")
        );
        assert_eq!(display_name("<Keyboard>/space"), "Space");
        assert_eq!(display_name("<Keyboard>/w"), "W");
        assert_eq!(display_name("<Keyboard>/leftArrow"), "Left Arrow");
        assert_eq!(display_name("<Gamepad>/buttonSouth"), "A");
        assert_eq!(display_name("<Gamepad>/leftStick"), "Left Stick");
        assert_eq!(display_name("<Mouse>/leftButton"), "Left Button");
    }
}
