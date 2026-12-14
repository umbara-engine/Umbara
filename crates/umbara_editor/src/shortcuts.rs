//! The editor's keyboard shortcuts: every command that has one, its default keys, and the
//! keys the user chose instead (Edit > Preferences > Shortcuts). Menus read their labels from
//! here, so what they show is what works.
//!
//! Panel-local keys (F2, Ctrl+D and Delete in the Project panel, Enter in a field) stay fixed.

use std::collections::BTreeMap;

use egui::{InputState, Key, Modifiers};

/// A key with its modifiers. "Ctrl" is Cmd on macOS.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Keys {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub key: Key,
}

impl Keys {
    const fn new(key: Key) -> Keys {
        Keys {
            ctrl: false,
            shift: false,
            alt: false,
            key,
        }
    }
    const fn ctrl(key: Key) -> Keys {
        Keys {
            ctrl: true,
            ..Keys::new(key)
        }
    }
    const fn ctrl_shift(key: Key) -> Keys {
        Keys {
            ctrl: true,
            shift: true,
            ..Keys::new(key)
        }
    }
    const fn ctrl_alt(key: Key) -> Keys {
        Keys {
            ctrl: true,
            alt: true,
            ..Keys::new(key)
        }
    }
    const fn shift(key: Key) -> Keys {
        Keys {
            shift: true,
            ..Keys::new(key)
        }
    }
    const fn alt_shift(key: Key) -> Keys {
        Keys {
            alt: true,
            shift: true,
            ..Keys::new(key)
        }
    }

    /// "Ctrl+Shift+S", as menus show it (Cmd on macOS).
    pub fn text(&self) -> String {
        let mut s = String::new();
        if self.ctrl {
            s.push_str(if cfg!(target_os = "macos") {
                "Cmd+"
            } else {
                "Ctrl+"
            });
        }
        if self.alt {
            s.push_str(if cfg!(target_os = "macos") {
                "Option+"
            } else {
                "Alt+"
            });
        }
        if self.shift {
            s.push_str("Shift+");
        }
        s.push_str(key_text(self.key));
        s
    }

    /// The inverse of [`Keys::text`] (either spelling of the modifiers).
    pub fn parse(text: &str) -> Option<Keys> {
        let mut k = Keys::new(Key::Escape);
        let mut key = None;
        for part in text.split('+') {
            match part.trim() {
                "Ctrl" | "Cmd" => k.ctrl = true,
                "Shift" => k.shift = true,
                "Alt" | "Option" => k.alt = true,
                "" => return None,
                name => key = Some(key_from_text(name)?),
            }
        }
        k.key = key?;
        Some(k)
    }

    /// Whether these keys went down this frame, with exactly these modifiers.
    pub fn pressed(&self, i: &InputState) -> bool {
        (i.key_pressed(self.key) || clipboard_keys(i).contains(&self.key))
            && self.matches(i.modifiers)
    }

    pub fn matches(&self, m: Modifiers) -> bool {
        m.command == self.ctrl && m.shift == self.shift && m.alt == self.alt
    }
}

/// The keys behind this frame's Copy, Cut and Paste events. The window turns Ctrl+C, Ctrl+X
/// and Ctrl+V (and Ctrl+Insert, Shift+Delete, Shift+Insert) into those instead of key
/// presses (a paste only when the system's clipboard holds text), so shortcuts on them would
/// never fire.
pub(crate) fn clipboard_keys(i: &InputState) -> Vec<Key> {
    let command = i.modifiers.command;
    i.events
        .iter()
        .filter_map(|e| match e {
            egui::Event::Copy => Some(if command { Key::C } else { Key::Insert }),
            egui::Event::Cut => Some(if command { Key::X } else { Key::Delete }),
            egui::Event::Paste(_) => Some(if command { Key::V } else { Key::Insert }),
            _ => None,
        })
        .collect()
}

/// Digits read better as "1" than as egui's "Num1".
fn key_text(key: Key) -> &'static str {
    match key {
        Key::Num0 => "0",
        Key::Num1 => "1",
        Key::Num2 => "2",
        Key::Num3 => "3",
        Key::Num4 => "4",
        Key::Num5 => "5",
        Key::Num6 => "6",
        Key::Num7 => "7",
        Key::Num8 => "8",
        Key::Num9 => "9",
        Key::Delete => "Del",
        k => k.name(),
    }
}

fn key_from_text(text: &str) -> Option<Key> {
    match text {
        "Del" => Some(Key::Delete),
        t if t.len() == 1 && t.chars().all(|c| c.is_ascii_digit()) => {
            Key::from_name(&format!("Num{t}")).or_else(|| Key::from_name(t))
        }
        t => Key::from_name(t),
    }
}

macro_rules! commands {
    ($($cmd:ident: $id:literal, $label:literal, $group:literal, $keys:expr;)*) => {
        /// What a shortcut does.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum Command {
            $($cmd,)*
        }

        impl Command {
            pub const ALL: &'static [Command] = &[$(Command::$cmd,)*];

            /// A stable name, for the preferences file.
            pub fn id(self) -> &'static str {
                match self {
                    $(Command::$cmd => $id,)*
                }
            }

            pub fn label(self) -> &'static str {
                match self {
                    $(Command::$cmd => $label,)*
                }
            }

            /// The group it's listed under in Preferences.
            pub fn group(self) -> &'static str {
                match self {
                    $(Command::$cmd => $group,)*
                }
            }

            pub fn default_keys(self) -> Option<Keys> {
                match self {
                    $(Command::$cmd => $keys,)*
                }
            }
        }
    };
}

commands! {
    Play: "play.play", "Play / Stop", "Play", Some(Keys::ctrl(Key::P));
    Pause: "play.pause", "Pause", "Play", Some(Keys::ctrl_shift(Key::P));
    Step: "play.step", "Step", "Play", Some(Keys::ctrl_alt(Key::P));
    NewScene: "file.new_scene", "New Scene", "File", Some(Keys::ctrl(Key::N));
    OpenScene: "file.open_scene", "Open Scene", "File", Some(Keys::ctrl(Key::O));
    Save: "file.save", "Save", "File", Some(Keys::ctrl(Key::S));
    SaveAs: "file.save_as", "Save As", "File", Some(Keys::ctrl_shift(Key::S));
    BuildSettings: "file.build_settings", "Build Settings", "File", Some(Keys::ctrl_shift(Key::B));
    BuildAndRun: "file.build_and_run", "Build And Run", "File", Some(Keys::ctrl(Key::B));
    Undo: "edit.undo", "Undo", "Edit", Some(Keys::ctrl(Key::Z));
    Redo: "edit.redo", "Redo", "Edit", Some(Keys::ctrl(Key::Y));
    RedoAlt: "edit.redo_alt", "Redo (second keys)", "Edit", Some(Keys::ctrl_shift(Key::Z));
    Cut: "edit.cut", "Cut", "Edit", Some(Keys::ctrl(Key::X));
    Copy: "edit.copy", "Copy", "Edit", Some(Keys::ctrl(Key::C));
    Paste: "edit.paste", "Paste", "Edit", Some(Keys::ctrl(Key::V));
    PasteAsChild: "edit.paste_as_child", "Paste As Child", "Edit", Some(Keys::ctrl_shift(Key::V));
    Duplicate: "edit.duplicate", "Duplicate", "Edit", Some(Keys::ctrl(Key::D));
    Delete: "edit.delete", "Delete", "Edit", Some(Keys::new(Key::Delete));
    Rename: "edit.rename", "Rename", "Edit", Some(Keys::new(Key::F2));
    SelectAll: "edit.select_all", "Select All", "Edit", Some(Keys::ctrl(Key::A));
    Refresh: "assets.refresh", "Refresh Assets", "Assets", Some(Keys::ctrl(Key::R));
    CreateEmpty: "entity.create_empty", "Create Empty", "Entity", Some(Keys::ctrl_shift(Key::N));
    CreateEmptyChild: "entity.create_empty_child", "Create Empty Child", "Entity", Some(Keys::alt_shift(Key::N));
    ToggleActive: "entity.toggle_active", "Toggle Active State", "Entity", Some(Keys::alt_shift(Key::A));
    MoveToView: "entity.move_to_view", "Move To View", "Entity", Some(Keys::ctrl_alt(Key::F));
    AlignWithView: "entity.align_with_view", "Align With View", "Entity", Some(Keys::ctrl_shift(Key::F));
    ToolView: "tools.view", "View Tool", "Tools", Some(Keys::new(Key::Q));
    ToolMove: "tools.move", "Move Tool", "Tools", Some(Keys::new(Key::W));
    ToolRotate: "tools.rotate", "Rotate Tool", "Tools", Some(Keys::new(Key::E));
    ToolScale: "tools.scale", "Scale Tool", "Tools", Some(Keys::new(Key::R));
    ToolTransform: "tools.transform", "Transform Tool", "Tools", Some(Keys::new(Key::Y));
    TogglePivot: "tools.pivot", "Pivot / Center", "Tools", Some(Keys::new(Key::Z));
    ToggleSpace: "tools.space", "Global / Local", "Tools", Some(Keys::new(Key::X));
    Frame: "scene.frame", "Frame Selected", "Scene View", Some(Keys::new(Key::F));
    Follow: "scene.follow", "Lock View To Selected", "Scene View", Some(Keys::shift(Key::F));
    Toggle2D: "scene.2d", "2D Mode", "Scene View", Some(Keys::new(Key::Num2));
    Hide: "scene.hide", "Hide / Show", "Scene View", Some(Keys::new(Key::H));
    Isolate: "scene.isolate", "Isolate", "Scene View", Some(Keys::shift(Key::H));
    TogglePickable: "scene.pickable", "Pickable / Locked", "Scene View", Some(Keys::new(Key::L));
    WindowScene: "window.scene", "Scene", "Window", Some(Keys::ctrl(Key::Num1));
    WindowGame: "window.game", "Game", "Window", Some(Keys::ctrl(Key::Num2));
    WindowInspector: "window.inspector", "Inspector", "Window", Some(Keys::ctrl(Key::Num3));
    WindowHierarchy: "window.hierarchy", "Hierarchy", "Window", Some(Keys::ctrl(Key::Num4));
    WindowProject: "window.project", "Project", "Window", Some(Keys::ctrl(Key::Num5));
    WindowConsole: "window.console", "Console", "Window", Some(Keys::ctrl_shift(Key::C));
    Maximize: "window.maximize", "Maximize Panel", "Window", Some(Keys::shift(Key::Space));
    Preferences: "edit.preferences", "Preferences", "Edit", Some(Keys::ctrl(Key::Comma));
    QuickOpen: "edit.quick_open", "Quick Open", "Edit", Some(Keys::ctrl(Key::K));
    Palette: "edit.command_palette", "Command Palette", "Edit", Some(Keys::ctrl_shift(Key::K));
}

/// The shortcuts in use: the defaults, with what the user changed (an empty text: none).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Keymap {
    changed: BTreeMap<String, String>,
}

impl Keymap {
    pub fn new(changed: BTreeMap<String, String>) -> Keymap {
        Keymap { changed }
    }

    /// What the user changed, by command id, for saving.
    pub fn changed(&self) -> &BTreeMap<String, String> {
        &self.changed
    }

    pub fn get(&self, c: Command) -> Option<Keys> {
        match self.changed.get(c.id()) {
            Some(text) => Keys::parse(text),
            None => c.default_keys(),
        }
    }

    /// The keys' text, or "" if it has none.
    pub fn text(&self, c: Command) -> String {
        self.get(c).map(|k| k.text()).unwrap_or_default()
    }

    /// Gives `c` these keys (`None`: no shortcut).
    pub fn set(&mut self, c: Command, keys: Option<Keys>) {
        if keys == c.default_keys() {
            self.changed.remove(c.id());
        } else {
            self.changed.insert(
                c.id().to_owned(),
                keys.map(|k| k.text()).unwrap_or_default(),
            );
        }
    }

    pub fn reset(&mut self, c: Command) {
        self.changed.remove(c.id());
    }

    pub fn reset_all(&mut self) {
        self.changed.clear();
    }

    /// Other commands with the same keys as `c`.
    pub fn conflicts(&self, c: Command) -> Vec<Command> {
        let Some(k) = self.get(c) else {
            return Vec::new();
        };
        Command::ALL
            .iter()
            .copied()
            .filter(|&o| o != c && self.get(o) == Some(k))
            .collect()
    }

    /// The commands whose keys went down this frame.
    pub fn fired(&self, i: &InputState) -> Vec<Command> {
        Command::ALL
            .iter()
            .copied()
            .filter(|&c| self.get(c).is_some_and(|k| k.pressed(i)))
            .collect()
    }

    /// Makes this the keymap menus read their labels from.
    pub fn publish(&self, ctx: &egui::Context) {
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("umbara-keymap"), self.clone()));
    }
}

/// The keys of `c` as menus should show them.
pub fn label(ctx: &egui::Context, c: Command) -> String {
    ctx.data(|d| d.get_temp::<Keymap>(egui::Id::new("umbara-keymap")))
        .unwrap_or_default()
        .text(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_read_and_write_as_menus_show_them() {
        let k = Keys::ctrl_shift(Key::S);
        let text = k.text();
        assert!(text == "Ctrl+Shift+S" || text == "Cmd+Shift+S");
        assert_eq!(Keys::parse(&text), Some(k));
        assert_eq!(Keys::parse("Ctrl+1"), Some(Keys::ctrl(Key::Num1)));
        assert!(Keys::ctrl(Key::Num1).text().ends_with("+1"));
        assert_eq!(Keys::parse("Del"), Some(Keys::new(Key::Delete)));
        assert_eq!(Keys::parse("Alt+Shift+N"), Some(Keys::alt_shift(Key::N)));
        assert_eq!(Keys::parse("Ctrl+"), None);
        assert_eq!(Keys::parse("Ctrl+Nope"), None);
    }

    #[test]
    fn every_command_has_its_own_id_and_default_keys() {
        let mut ids: Vec<&str> = Command::ALL.iter().map(|c| c.id()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), Command::ALL.len());
        let map = Keymap::default();
        for &c in Command::ALL {
            assert!(map.conflicts(c).is_empty(), "{c:?} clashes by default");
        }
    }

    #[test]
    fn changed_keys_replace_the_defaults_and_conflicts_show() {
        let mut map = Keymap::default();
        map.set(Command::Save, Some(Keys::ctrl(Key::J)));
        assert_eq!(map.get(Command::Save), Some(Keys::ctrl(Key::J)));
        map.set(Command::Refresh, Some(Keys::ctrl(Key::J)));
        assert_eq!(map.conflicts(Command::Save), vec![Command::Refresh]);
        map.set(Command::Refresh, None);
        assert_eq!(map.get(Command::Refresh), None);
        assert_eq!(map.text(Command::Refresh), "");
        // Saved and read back.
        let again = Keymap::new(map.changed().clone());
        assert_eq!(again, map);
        // Back to the default: nothing to save.
        map.set(Command::Save, Command::Save.default_keys());
        map.reset(Command::Refresh);
        assert!(map.changed().is_empty());
    }
}
