//! Saved games: what scripts keep from one session to the next (`Save`), by key, in named
//! slots. A slot is RON text kept by a [`SaveStore`]: a file, `<slot>.usave`, in the host's
//! folder for them (the editor: the project's `Library/Saves`; a built game: the player's
//! settings folder), or the page's storage in a browser. Without one, saves live only in
//! memory (tests, previews).
//!
//! Values are booleans, numbers, strings, vectors, and tables of them (lists and records).
//! Changes are written by `Save.write()`, when the slot changes, and when the game stops.

use std::collections::BTreeMap;
use std::path::PathBuf;

use mlua::{Lua, Table, Value};
use serde::{Deserialize, Serialize};

/// A saved value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum SaveValue {
    Bool(bool),
    Number(f64),
    Text(String),
    Vector([f32; 3]),
    List(Vec<SaveValue>),
    Table(BTreeMap<String, SaveValue>),
}

/// The slot a game starts in.
pub const DEFAULT_SLOT: &str = "save";

/// Where slots are kept, as text.
pub trait SaveStore: std::fmt::Debug {
    /// The slot's text, if it was ever written.
    fn read(&self, slot: &str) -> Option<String>;
    fn write(&mut self, slot: &str, text: &str) -> Result<(), String>;
    /// Keeps a slot that can't be read under another name, so writing doesn't lose it; says
    /// where it went.
    fn set_aside(&mut self, slot: &str) -> String;
    /// The slots it has, in any order.
    fn slots(&self) -> Vec<String>;
    fn delete(&mut self, slot: &str) -> Result<(), String>;
}

/// Slots as files in a folder: `<slot>.usave`.
#[derive(Debug)]
pub struct SaveFolder(pub PathBuf);

impl SaveFolder {
    fn file(&self, slot: &str) -> PathBuf {
        self.0.join(format!("{slot}.usave"))
    }
}

impl SaveStore for SaveFolder {
    fn read(&self, slot: &str) -> Option<String> {
        std::fs::read_to_string(self.file(slot)).ok()
    }

    /// Through a temporary file, so a crash midway doesn't leave half a save.
    fn write(&mut self, slot: &str, text: &str) -> Result<(), String> {
        let file = self.file(slot);
        let io = |e: std::io::Error| format!("{}: {e}", file.display());
        std::fs::create_dir_all(&self.0).map_err(io)?;
        let tmp = file.with_extension("usave.tmp");
        std::fs::write(&tmp, text).map_err(io)?;
        std::fs::rename(&tmp, &file).map_err(io)
    }

    fn set_aside(&mut self, slot: &str) -> String {
        let file = self.file(slot);
        let aside = file.with_extension("usave.corrupt");
        let _ = std::fs::rename(&file, &aside);
        aside.display().to_string()
    }

    fn slots(&self) -> Vec<String> {
        std::fs::read_dir(&self.0)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                e.file_name()
                    .to_str()
                    .and_then(|n| n.strip_suffix(".usave"))
                    .map(str::to_owned)
            })
            .collect()
    }

    fn delete(&mut self, slot: &str) -> Result<(), String> {
        let file = self.file(slot);
        if file.exists() {
            std::fs::remove_file(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        }
        Ok(())
    }
}

/// The saves a game reads and writes: one slot's values at a time.
#[derive(Debug)]
pub struct Saves {
    store: Option<Box<dyn SaveStore>>,
    slot: String,
    data: BTreeMap<String, SaveValue>,
    /// Changed since read or written.
    dirty: bool,
    /// What went wrong reading the slot (reported once to the scripts' log).
    problems: Vec<String>,
}

impl Default for Saves {
    fn default() -> Self {
        Saves::in_memory()
    }
}

impl Saves {
    /// Saves that are never written: they last as long as the game runs.
    pub fn in_memory() -> Self {
        Saves {
            store: None,
            slot: DEFAULT_SLOT.to_owned(),
            data: BTreeMap::new(),
            dirty: false,
            problems: Vec::new(),
        }
    }

    /// Saves in `dir`, starting in the default slot (read now, if it exists).
    pub fn at(dir: impl Into<PathBuf>) -> Self {
        Saves::in_store(Box::new(SaveFolder(dir.into())))
    }

    /// Saves kept by `store`, starting in the default slot (read now, if it has it).
    pub fn in_store(store: Box<dyn SaveStore>) -> Self {
        let mut s = Saves::in_memory();
        s.store = Some(store);
        s.read();
        s
    }

    pub fn slot(&self) -> &str {
        &self.slot
    }

    /// Reads the current slot (nothing if it was never written). One that can't be read is
    /// set aside (`<slot>.usave.corrupt`), so writing doesn't lose it.
    fn read(&mut self) {
        self.data.clear();
        self.dirty = false;
        let Some(store) = &mut self.store else {
            return;
        };
        let Some(text) = store.read(&self.slot) else {
            return;
        };
        match ron::from_str(&text) {
            Ok(data) => self.data = data,
            Err(e) => {
                let aside = store.set_aside(&self.slot);
                self.problems.push(format!(
                    "Save: the slot \"{}\" couldn't be read ({e}); it was moved to {aside}",
                    self.slot,
                ));
            }
        }
    }

    /// What went wrong reading slots since last asked.
    pub fn take_problems(&mut self) -> Vec<String> {
        std::mem::take(&mut self.problems)
    }

    /// Switches to the slot `name` (writing the current one's changes first).
    pub fn set_slot(&mut self, name: &str) -> Result<(), String> {
        check_slot(name)?;
        if name == self.slot {
            return Ok(());
        }
        if self.store.is_none() {
            // Only in memory: there's nothing to keep the old slot in.
            self.data.clear();
            self.slot = name.to_owned();
            return Ok(());
        }
        self.write()?;
        self.slot = name.to_owned();
        self.read();
        Ok(())
    }

    pub fn get(&self, key: &str) -> Option<&SaveValue> {
        self.data.get(key)
    }

    pub fn set(&mut self, key: &str, value: SaveValue) {
        if self.data.get(key) != Some(&value) {
            self.data.insert(key.to_owned(), value);
            self.dirty = true;
        }
    }

    pub fn delete(&mut self, key: &str) -> bool {
        let had = self.data.remove(key).is_some();
        self.dirty |= had;
        had
    }

    pub fn clear(&mut self) {
        self.dirty |= !self.data.is_empty();
        self.data.clear();
    }

    pub fn keys(&self) -> Vec<String> {
        self.data.keys().cloned().collect()
    }

    /// Writes the slot's changes.
    pub fn write(&mut self) -> Result<(), String> {
        if !self.dirty {
            return Ok(());
        }
        let Some(store) = &mut self.store else {
            self.dirty = false;
            return Ok(());
        };
        let text = ron::ser::to_string_pretty(&self.data, ron::ser::PrettyConfig::default())
            .map_err(|e| e.to_string())?;
        store.write(&self.slot, &text)?;
        self.dirty = false;
        Ok(())
    }

    /// The slots there are, in name order (the current one included).
    pub fn slots(&self) -> Vec<String> {
        let mut out: Vec<String> = self.store.as_ref().map(|s| s.slots()).unwrap_or_default();
        if !out.contains(&self.slot) && (self.dirty || !self.data.is_empty()) {
            out.push(self.slot.clone());
        }
        out.sort();
        out
    }

    /// Deletes the slot `name`; deleting the current one empties it.
    pub fn delete_slot(&mut self, name: &str) -> Result<(), String> {
        check_slot(name)?;
        if let Some(store) = &mut self.store {
            store.delete(name)?;
        }
        if name == self.slot {
            self.data.clear();
            self.dirty = false;
        }
        Ok(())
    }
}

impl Drop for Saves {
    /// What wasn't written yet is written when the saves go (the game stops).
    fn drop(&mut self) {
        let _ = self.write();
    }
}

/// Slot names become file names: letters, digits, spaces, `-` and `_`, up to 64.
fn check_slot(name: &str) -> Result<(), String> {
    let ok = !name.trim().is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'));
    if ok {
        Ok(())
    } else {
        Err(format!(
            "\"{name}\" isn't a slot name (letters, digits, spaces, - and _)"
        ))
    }
}

/// A script's value as a saved one: booleans, numbers, strings, vectors and plain tables of
/// them (`1..n` keys make a list; string keys a record).
pub fn from_lua(v: &Value) -> Result<SaveValue, String> {
    from_lua_at(v, 0)
}

fn from_lua_at(v: &Value, depth: usize) -> Result<SaveValue, String> {
    if depth > 32 {
        return Err("tables nest too deep to save (a table inside itself?)".to_owned());
    }
    Ok(match v {
        Value::Boolean(b) => SaveValue::Bool(*b),
        Value::Integer(n) => SaveValue::Number(*n as f64),
        Value::Number(n) if n.is_finite() => SaveValue::Number(*n),
        Value::Number(_) => return Err("infinite or NaN numbers can't be saved".to_owned()),
        Value::String(s) => SaveValue::Text(s.to_string_lossy()),
        Value::Vector(v) => SaveValue::Vector([v.x(), v.y(), v.z()]),
        Value::Table(t) => table_from_lua(t, depth)?,
        other => return Err(format!("a {} can't be saved", other.type_name())),
    })
}

fn table_from_lua(t: &Table, depth: usize) -> Result<SaveValue, String> {
    if t.metatable().is_some() {
        return Err("only plain tables can be saved (not entities or assets)".to_owned());
    }
    let len = t.raw_len();
    let mut count = 0;
    let mut record = BTreeMap::new();
    let mut string_keys = true;
    for pair in t.pairs::<Value, Value>() {
        let (k, v) = pair.map_err(|e| e.to_string())?;
        count += 1;
        match &k {
            Value::String(s) => {
                record.insert(s.to_string_lossy(), from_lua_at(&v, depth + 1)?);
            }
            _ => string_keys = false,
        }
    }
    if count == len && len > 0 {
        let list = (1..=len)
            .map(|i| {
                let v: Value = t.raw_get(i).map_err(|e| e.to_string())?;
                from_lua_at(&v, depth + 1)
            })
            .collect::<Result<_, _>>()?;
        return Ok(SaveValue::List(list));
    }
    if !string_keys {
        return Err("a saved table's keys are all strings, or it's a list (1, 2, 3…)".to_owned());
    }
    Ok(SaveValue::Table(record))
}

/// A saved value as the script sees it.
pub fn to_lua(lua: &Lua, v: &SaveValue) -> mlua::Result<Value> {
    Ok(match v {
        SaveValue::Bool(b) => Value::Boolean(*b),
        SaveValue::Number(n) => Value::Number(*n),
        SaveValue::Text(s) => Value::String(lua.create_string(s)?),
        SaveValue::Vector([x, y, z]) => Value::Vector(mlua::Vector::new(*x, *y, *z)),
        SaveValue::List(items) => {
            let t = lua.create_table_with_capacity(items.len(), 0)?;
            for (i, item) in items.iter().enumerate() {
                t.raw_set(i + 1, to_lua(lua, item)?)?;
            }
            Value::Table(t)
        }
        SaveValue::Table(fields) => {
            let t = lua.create_table_with_capacity(0, fields.len())?;
            for (k, item) in fields {
                t.raw_set(k.as_str(), to_lua(lua, item)?)?;
            }
            Value::Table(t)
        }
    })
}

/// The engine functions behind `Save`, working on `saves`.
pub(crate) fn register(
    lua: &Lua,
    engine: &Table,
    saves: &std::rc::Rc<std::cell::RefCell<Saves>>,
    logs: &std::rc::Rc<std::cell::RefCell<Vec<crate::LogLine>>>,
) -> mlua::Result<()> {
    let s = saves.clone();
    engine.set(
        "save_get",
        lua.create_function(move |lua, (key, default): (String, Value)| {
            match s.borrow().get(&key) {
                Some(v) => to_lua(lua, v),
                None => Ok(default),
            }
        })?,
    )?;
    let s = saves.clone();
    engine.set(
        "save_set",
        lua.create_function(move |_, (key, value): (String, Value)| {
            if value.is_nil() {
                s.borrow_mut().delete(&key);
                return Ok(());
            }
            let v = from_lua(&value)
                .map_err(|e| mlua::Error::runtime(format!("Save.set(\"{key}\"): {e}")))?;
            s.borrow_mut().set(&key, v);
            Ok(())
        })?,
    )?;
    let s = saves.clone();
    engine.set(
        "save_has",
        lua.create_function(move |_, key: String| Ok(s.borrow().get(&key).is_some()))?,
    )?;
    let s = saves.clone();
    engine.set(
        "save_delete",
        lua.create_function(move |_, key: String| Ok(s.borrow_mut().delete(&key)))?,
    )?;
    let s = saves.clone();
    engine.set(
        "save_clear",
        lua.create_function(move |_, ()| {
            s.borrow_mut().clear();
            Ok(())
        })?,
    )?;
    let s = saves.clone();
    engine.set(
        "save_keys",
        lua.create_function(move |_, ()| Ok(s.borrow().keys()))?,
    )?;
    let s = saves.clone();
    engine.set(
        "save_write",
        lua.create_function(move |_, ()| {
            s.borrow_mut()
                .write()
                .map_err(|e| mlua::Error::runtime(format!("Save.write: {e}")))
        })?,
    )?;
    let s = saves.clone();
    let logs = logs.clone();
    engine.set(
        "save_slot",
        lua.create_function(move |_, name: Option<String>| {
            if let Some(name) = name {
                let mut saves = s.borrow_mut();
                saves
                    .set_slot(&name)
                    .map_err(|e| mlua::Error::runtime(format!("Save.slot: {e}")))?;
                for text in saves.take_problems() {
                    logs.borrow_mut().push(crate::LogLine {
                        level: crate::Level::Warning,
                        text,
                    });
                }
            }
            Ok(s.borrow().slot().to_owned())
        })?,
    )?;
    let s = saves.clone();
    engine.set(
        "save_slots",
        lua.create_function(move |_, ()| Ok(s.borrow().slots()))?,
    )?;
    let s = saves.clone();
    engine.set(
        "save_delete_slot",
        lua.create_function(move |_, name: String| {
            s.borrow_mut()
                .delete_slot(&name)
                .map_err(|e| mlua::Error::runtime(format!("Save.delete_slot: {e}")))
        })?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Slots in a map, as the browser keeps them (shared, to look inside after the saves go).
    #[derive(Debug, Default, Clone)]
    struct Shared(std::rc::Rc<std::cell::RefCell<BTreeMap<String, String>>>);

    impl SaveStore for Shared {
        fn read(&self, slot: &str) -> Option<String> {
            self.0.borrow().get(slot).cloned()
        }
        fn write(&mut self, slot: &str, text: &str) -> Result<(), String> {
            self.0.borrow_mut().insert(slot.to_owned(), text.to_owned());
            Ok(())
        }
        fn set_aside(&mut self, slot: &str) -> String {
            let text = self.0.borrow_mut().remove(slot).unwrap_or_default();
            let aside = format!("{slot}.corrupt");
            self.0.borrow_mut().insert(aside.clone(), text);
            aside
        }
        fn slots(&self) -> Vec<String> {
            self.0.borrow().keys().cloned().collect()
        }
        fn delete(&mut self, slot: &str) -> Result<(), String> {
            self.0.borrow_mut().remove(slot);
            Ok(())
        }
    }

    #[test]
    fn saves_go_to_any_store() {
        let store = Shared::default();
        let mut saves = Saves::in_store(Box::new(store.clone()));
        saves.set("coins", SaveValue::Number(12.0));
        assert!(saves.write().is_ok());
        assert!(
            store
                .0
                .borrow()
                .get("save")
                .is_some_and(|t| t.contains("coins"))
        );
        assert!(saves.set_slot("second").is_ok());
        saves.set("level", SaveValue::Text("2-1".into()));
        assert_eq!(saves.slots(), ["save", "second"]);
        drop(saves);
        // Read back as the next session would.
        let mut again = Saves::in_store(Box::new(store.clone()));
        assert_eq!(again.get("coins"), Some(&SaveValue::Number(12.0)));
        assert!(again.set_slot("second").is_ok());
        assert_eq!(again.get("level"), Some(&SaveValue::Text("2-1".into())));
        assert!(again.delete_slot("save").is_ok());
        assert_eq!(again.slots(), ["second"]);
        // A slot that can't be read is set aside, and said so.
        store
            .0
            .borrow_mut()
            .insert("broken".into(), "{ not ron".into());
        assert!(again.set_slot("broken").is_ok());
        assert!(again.keys().is_empty());
        let problems = again.take_problems();
        assert!(
            problems.iter().any(|p| p.contains("broken.corrupt")),
            "{problems:?}"
        );
    }

    fn temp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("umbara-save-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn slots_are_written_and_read_back() -> Result<(), String> {
        let dir = temp("slots");
        {
            let mut s = Saves::at(&dir);
            s.set("coins", SaveValue::Number(12.0));
            s.set_slot("slot 2")?;
            assert!(s.get("coins").is_none(), "another slot");
            s.set("name", SaveValue::Text("Ada".into()));
            // Dropped: what wasn't written is written.
        }
        let mut s = Saves::at(&dir);
        assert_eq!(s.get("coins"), Some(&SaveValue::Number(12.0)));
        assert_eq!(s.slots(), ["save", "slot 2"]);
        s.set_slot("slot 2")?;
        assert_eq!(s.get("name"), Some(&SaveValue::Text("Ada".into())));
        s.delete_slot("slot 2")?;
        assert!(s.get("name").is_none());
        assert_eq!(s.slots(), ["save"]);
        assert!(
            s.set_slot("../escape").is_err(),
            "slot names stay in the folder"
        );
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn unreadable_slots_are_set_aside() -> Result<(), String> {
        let dir = temp("corrupt");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        std::fs::write(dir.join("save.usave"), "{ not ron").map_err(|e| e.to_string())?;
        let mut s = Saves::at(&dir);
        assert_eq!(s.take_problems().len(), 1);
        assert!(dir.join("save.usave.corrupt").exists());
        s.set("a", SaveValue::Bool(true));
        s.write()?;
        assert!(Saves::at(&dir).get("a").is_some());
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }
}
