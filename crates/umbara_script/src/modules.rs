//! `require`: scripts sharing code. A module is a script that returns what it shares (a
//! table of functions, usually); `require("./Maths")` runs it once and gives every script that
//! asks the same value, until another scene takes over with nothing living on ([`forget`]).
//! Paths go from the requiring script's folder (`./`, `../`), as luau-lsp reads them, with or
//! without `.luau`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use mlua::{Lua, Table, Value};

use crate::ScriptCode;

/// The scripts `require` can find, by their path under Assets/.
#[derive(Default)]
pub(crate) struct Modules {
    pub codes: HashMap<String, ScriptCode>,
    /// Read from files under this folder instead (an inspector reading one script's fields).
    pub disk: Option<PathBuf>,
    /// Being run, to tell a loop of modules requiring each other.
    loading: Vec<String>,
}

/// The paths `require(path)` from the script `caller` (its path under Assets/) may mean, the
/// likeliest first.
pub fn candidates(caller: &str, path: &str) -> Result<Vec<String>, String> {
    if !(path.starts_with("./") || path.starts_with("../")) {
        return Err(format!(
            "require({path:?}): a path from this script's folder is needed (\"./Helpers\", \
             \"../Shared/Maths\")"
        ));
    }
    let mut parts: Vec<&str> = match caller.rsplit_once('/') {
        Some((dir, _)) => dir.split('/').filter(|s| !s.is_empty()).collect(),
        None => Vec::new(),
    };
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|p| *p != "..") {
                    parts.pop();
                } else {
                    parts.push("..");
                }
            }
            s => parts.push(s),
        }
    }
    let base = parts.join("/");
    Ok(if base.ends_with(".luau") || base.ends_with(".lua") {
        vec![base]
    } else {
        vec![
            format!("{base}.luau"),
            format!("{base}.lua"),
            format!("{base}/init.luau"),
        ]
    })
}

/// The paths a script's source requires (as written: string literals in `require(...)`).
pub fn requires(source: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = source;
    while let Some(at) = rest.find("require") {
        rest = &rest[at + "require".len()..];
        let s = rest.trim_start();
        let s = s.strip_prefix('(').map_or(s, str::trim_start);
        let Some(q) = s.chars().next().filter(|c| *c == '"' || *c == '\'') else {
            continue;
        };
        if let Some(end) = s[1..].find(q) {
            out.push(s[1..1 + end].to_owned());
        }
    }
    out
}

/// Puts `require` in the state's globals (before the sandbox freezes them).
/// Where the modules run so far are kept (by path), in the registry: [`forget`] starts it over.
const LOADED: &str = "umbara.modules.loaded";

/// The modules run so far are forgotten: the next `require` of each runs it again, as on a
/// first load.
pub(crate) fn forget(lua: &Lua) -> mlua::Result<()> {
    lua.set_named_registry_value(LOADED, lua.create_table()?)
}

pub(crate) fn register(lua: &Lua, set: Rc<RefCell<Modules>>) -> mlua::Result<()> {
    forget(lua)?;
    let require = lua.create_function(move |lua, path: String| {
        let loaded: Table = lua.named_registry_value(LOADED)?;
        // The script that asked: the first chunk up the stack that is a script.
        let mut caller = String::new();
        for level in 1..8 {
            let source = lua
                .inspect_stack(level, |d| d.source().source.map(|s| s.into_owned()))
                .flatten();
            match source {
                Some(s) if s.starts_with('@') && s != "@umbara/prelude.luau" => {
                    caller = s[1..].to_owned();
                    break;
                }
                None => break,
                _ => {}
            }
        }
        let cands = candidates(&caller, &path).map_err(mlua::Error::runtime)?;
        for c in &cands {
            let v: Value = loaded.get(c.as_str())?;
            if !v.is_nil() {
                return Ok(v);
            }
        }
        let found = {
            let m = set.borrow();
            cands.iter().find_map(|c| match m.codes.get(c) {
                Some(code) => Some((c.clone(), code.code.clone())),
                None => m
                    .disk
                    .as_ref()
                    .and_then(|d| std::fs::read(d.join(c)).ok())
                    .map(|b| (c.clone(), b)),
            })
        };
        let Some((name, code)) = found else {
            return Err(mlua::Error::runtime(format!(
                "require({path:?}): there's no script {} (from {caller})",
                cands[0]
            )));
        };
        if set.borrow().loading.contains(&name) {
            return Err(mlua::Error::runtime(format!(
                "require({path:?}): {name} requires itself, through the scripts it requires"
            )));
        }
        set.borrow_mut().loading.push(name.clone());
        let result = lua
            .load(code.as_slice())
            .set_name(format!("@{name}"))
            .into_function()
            .and_then(|f| {
                crate::debugger::compiled(lua, &f, &name);
                f.call::<Value>(())
            });
        set.borrow_mut().loading.retain(|n| *n != name);
        let v = match result? {
            Value::Nil => Value::Boolean(true),
            v => v,
        };
        loaded.set(name, v.clone())?;
        Ok(v)
    })?;
    lua.globals().set("require", require)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_go_from_the_requiring_scripts_folder() {
        assert_eq!(
            candidates("Scripts/Car.luau", "./Maths").unwrap_or_default()[0],
            "Scripts/Maths.luau"
        );
        assert_eq!(
            candidates("Scripts/Cars/Car.luau", "../Shared/Maths.luau").unwrap_or_default(),
            ["Scripts/Shared/Maths.luau"]
        );
        assert_eq!(
            candidates("Car.luau", "../Shared/Maths").unwrap_or_default()[0],
            "../Shared/Maths.luau"
        );
        assert!(candidates("Car.luau", "Maths").is_err());
        assert_eq!(
            requires("local M = require(\"./Maths\")\nlocal Q = require './Quats'\n-- require"),
            ["./Maths", "./Quats"]
        );
    }
}
