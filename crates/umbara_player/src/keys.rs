//! Keys named for scripts as the editor names them (egui's names, lower-cased): `"a"`,
//! `"space"`, `"left"`, `"f1"`. A script reads the same key in the editor and in the game.

use winit::keyboard::KeyCode;

pub fn name(code: KeyCode) -> Option<&'static str> {
    use KeyCode as K;
    Some(match code {
        K::KeyA => "a",
        K::KeyB => "b",
        K::KeyC => "c",
        K::KeyD => "d",
        K::KeyE => "e",
        K::KeyF => "f",
        K::KeyG => "g",
        K::KeyH => "h",
        K::KeyI => "i",
        K::KeyJ => "j",
        K::KeyK => "k",
        K::KeyL => "l",
        K::KeyM => "m",
        K::KeyN => "n",
        K::KeyO => "o",
        K::KeyP => "p",
        K::KeyQ => "q",
        K::KeyR => "r",
        K::KeyS => "s",
        K::KeyT => "t",
        K::KeyU => "u",
        K::KeyV => "v",
        K::KeyW => "w",
        K::KeyX => "x",
        K::KeyY => "y",
        K::KeyZ => "z",
        K::Digit0 | K::Numpad0 => "0",
        K::Digit1 | K::Numpad1 => "1",
        K::Digit2 | K::Numpad2 => "2",
        K::Digit3 | K::Numpad3 => "3",
        K::Digit4 | K::Numpad4 => "4",
        K::Digit5 | K::Numpad5 => "5",
        K::Digit6 | K::Numpad6 => "6",
        K::Digit7 | K::Numpad7 => "7",
        K::Digit8 | K::Numpad8 => "8",
        K::Digit9 | K::Numpad9 => "9",
        K::ArrowLeft => "left",
        K::ArrowRight => "right",
        K::ArrowUp => "up",
        K::ArrowDown => "down",
        K::Space => "space",
        K::Enter | K::NumpadEnter => "enter",
        K::Escape => "escape",
        K::Tab => "tab",
        K::Backspace => "backspace",
        K::Delete => "delete",
        K::Insert => "insert",
        K::Home => "home",
        K::End => "end",
        K::PageUp => "pageup",
        K::PageDown => "pagedown",
        K::Minus | K::NumpadSubtract => "minus",
        K::Equal => "equals",
        K::NumpadAdd => "plus",
        K::Comma => "comma",
        K::Period => "period",
        K::Slash => "slash",
        K::Backslash => "backslash",
        K::Semicolon => "semicolon",
        K::Quote => "quote",
        K::Backquote => "backtick",
        K::BracketLeft => "openbracket",
        K::BracketRight => "closebracket",
        K::F1 => "f1",
        K::F2 => "f2",
        K::F3 => "f3",
        K::F4 => "f4",
        K::F5 => "f5",
        K::F6 => "f6",
        K::F7 => "f7",
        K::F8 => "f8",
        K::F9 => "f9",
        K::F10 => "f10",
        K::F11 => "f11",
        K::F12 => "f12",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names scripts use in the README and the starter script.
    #[test]
    fn keys_are_named_as_scripts_know_them() {
        use KeyCode as K;
        let codes = [
            K::KeyA,
            K::KeyZ,
            K::Digit0,
            K::Numpad9,
            K::ArrowLeft,
            K::Space,
            K::NumpadEnter,
            K::Escape,
            K::Tab,
            K::Backspace,
            K::Delete,
            K::Insert,
            K::Home,
            K::End,
            K::PageUp,
            K::PageDown,
            K::Minus,
            K::Equal,
            K::NumpadAdd,
            K::Comma,
            K::Period,
            K::Slash,
            K::Backslash,
            K::Semicolon,
            K::Quote,
            K::Backquote,
            K::BracketLeft,
            K::BracketRight,
            K::F1,
            K::F12,
        ];
        for c in codes {
            let Some(n) = name(c) else {
                unreachable!("{c:?} is named");
            };
            assert!(umbara_script::input::is_key_name(n), "{n}");
        }
    }

    #[test]
    fn keys_are_named_as_in_the_editor() {
        assert_eq!(name(KeyCode::KeyW), Some("w"));
        assert_eq!(name(KeyCode::Space), Some("space"));
        assert_eq!(name(KeyCode::ArrowLeft), Some("left"));
        assert_eq!(name(KeyCode::F5), Some("f5"));
        assert_eq!(name(KeyCode::Numpad7), Some("7"));
    }
}
