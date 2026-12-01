//! Data files scripts read (`Data`): JSON, CSV and plain text in the project's assets, found
//! by GUID (a `DataFile()` field) or by their path under `Assets/`. JSON becomes tables, CSV a
//! list of rows (or of records keyed by the header); `Data.parse_json`, `Data.to_json` and
//! `Data.parse_csv` work on text a script has (a saved string, a web reply).

use std::collections::HashMap;
use std::rc::Rc;

use mlua::{Lua, Table, Value};

/// A data file the game can read: its GUID, its path under `Assets/` (forward slashes) and its
/// text.
#[derive(Clone, Debug, PartialEq)]
pub struct DataFile {
    pub guid: String,
    pub path: String,
    pub text: String,
}

/// The data files, by GUID and by path (with or without `Assets/` in front).
#[derive(Debug, Default)]
pub struct DataFiles {
    by_key: HashMap<String, Rc<str>>,
}

impl DataFiles {
    pub fn new(files: Vec<DataFile>) -> Self {
        let mut by_key = HashMap::new();
        for f in files {
            let text: Rc<str> = f.text.into();
            let path = f.path.replace('\\', "/");
            by_key.insert(format!("Assets/{path}"), text.clone());
            by_key.insert(path, text.clone());
            by_key.insert(f.guid, text);
        }
        DataFiles { by_key }
    }

    /// File `key`'s text: by GUID, or by path (`Levels/one.json` or `Assets/Levels/one.json`).
    pub fn get(&self, key: &str) -> Option<Rc<str>> {
        self.by_key
            .get(key)
            .or_else(|| self.by_key.get(key.trim_start_matches(['/', '.'])))
            .cloned()
    }
}

/// JSON text as a Luau value: objects and arrays as tables (arrays from 1), null as nil.
pub fn json_to_lua(lua: &Lua, v: &serde_json::Value) -> mlua::Result<Value> {
    use serde_json::Value as J;
    Ok(match v {
        J::Null => Value::Nil,
        J::Bool(b) => Value::Boolean(*b),
        J::Number(n) => Value::Number(n.as_f64().unwrap_or(0.0)),
        J::String(s) => Value::String(lua.create_string(s)?),
        J::Array(items) => {
            let t = lua.create_table_with_capacity(items.len(), 0)?;
            for (i, item) in items.iter().enumerate() {
                t.raw_set(i + 1, json_to_lua(lua, item)?)?;
            }
            Value::Table(t)
        }
        J::Object(fields) => {
            let t = lua.create_table_with_capacity(0, fields.len())?;
            for (k, item) in fields {
                t.raw_set(k.as_str(), json_to_lua(lua, item)?)?;
            }
            Value::Table(t)
        }
    })
}

/// A Luau value as JSON: tables with keys 1, 2, 3… (and empty ones) as arrays, those with
/// string keys as objects, vectors as `[x, y, z]`.
pub fn lua_to_json(v: &Value) -> Result<serde_json::Value, String> {
    lua_to_json_at(v, 0)
}

fn lua_to_json_at(v: &Value, depth: usize) -> Result<serde_json::Value, String> {
    use serde_json::Value as J;
    if depth > 64 {
        return Err("tables nest too deep for JSON (a table inside itself?)".to_owned());
    }
    let number = |n: f64| {
        serde_json::Number::from_f64(n)
            .map(J::Number)
            .ok_or_else(|| "infinite or NaN numbers have no JSON".to_owned())
    };
    Ok(match v {
        Value::Nil => J::Null,
        Value::Boolean(b) => J::Bool(*b),
        Value::Integer(n) => J::Number((*n).into()),
        Value::Number(n) if n.fract() == 0.0 && n.abs() < 9.0e15 => J::Number((*n as i64).into()),
        Value::Number(n) => number(*n)?,
        Value::String(s) => J::String(s.to_string_lossy()),
        Value::Vector(v) => J::Array(vec![
            number(f64::from(v.x()))?,
            number(f64::from(v.y()))?,
            number(f64::from(v.z()))?,
        ]),
        Value::Table(t) => {
            let len = t.raw_len();
            let mut count = 0;
            let mut object = serde_json::Map::new();
            let mut string_keys = true;
            for pair in t.pairs::<Value, Value>() {
                let (k, v) = pair.map_err(|e| e.to_string())?;
                count += 1;
                match &k {
                    Value::String(s) => {
                        object.insert(s.to_string_lossy(), lua_to_json_at(&v, depth + 1)?);
                    }
                    _ => string_keys = false,
                }
            }
            if count == len {
                let mut items = Vec::with_capacity(len);
                for i in 1..=len {
                    let v: Value = t.raw_get(i).map_err(|e| e.to_string())?;
                    items.push(lua_to_json_at(&v, depth + 1)?);
                }
                J::Array(items)
            } else if string_keys {
                J::Object(object)
            } else {
                return Err(
                    "a table becomes JSON when its keys are all strings, or it's a list \
                     (1, 2, 3…)"
                        .to_owned(),
                );
            }
        }
        other => return Err(format!("a {} has no JSON", other.type_name())),
    })
}

/// CSV text (RFC 4180: commas, fields in double quotes may hold commas, quotes doubled and
/// line breaks) as rows of fields. Blank lines are skipped.
pub fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rows = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    let end_row = |row: &mut Vec<String>, field: &mut String, rows: &mut Vec<Vec<String>>| {
        row.push(std::mem::take(field));
        let r = std::mem::take(row);
        if !(r.len() == 1 && r[0].is_empty()) {
            rows.push(r);
        }
    };
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    field.push('"');
                    chars.next();
                }
                '"' => quoted = false,
                _ => field.push(c),
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => quoted = true,
            ',' => row.push(std::mem::take(&mut field)),
            '\r' => {}
            '\n' => end_row(&mut row, &mut field, &mut rows),
            _ => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        end_row(&mut row, &mut field, &mut rows);
    }
    rows
}

/// A CSV field as Luau sees it: a number if it reads as one, else the text.
fn csv_value(lua: &Lua, s: &str) -> mlua::Result<Value> {
    let t = s.trim();
    if !t.is_empty()
        && let Ok(n) = t.parse::<f64>()
        && n.is_finite()
    {
        return Ok(Value::Number(n));
    }
    Ok(Value::String(lua.create_string(s)?))
}

/// CSV rows as a Luau list: of lists of fields, or (with `header`) of records keyed by the
/// first row's names.
pub fn csv_to_lua(lua: &Lua, text: &str, header: bool) -> mlua::Result<Table> {
    let rows = parse_csv(text);
    let out = lua.create_table()?;
    if header {
        let Some((names, rest)) = rows.split_first() else {
            return Ok(out);
        };
        for (i, row) in rest.iter().enumerate() {
            let rec = lua.create_table()?;
            for (name, v) in names.iter().zip(row) {
                rec.raw_set(name.trim(), csv_value(lua, v)?)?;
            }
            out.raw_set(i + 1, rec)?;
        }
    } else {
        for (i, row) in rows.iter().enumerate() {
            let r = lua.create_table()?;
            for (j, v) in row.iter().enumerate() {
                r.raw_set(j + 1, csv_value(lua, v)?)?;
            }
            out.raw_set(i + 1, r)?;
        }
    }
    Ok(out)
}

/// The engine functions behind `Data`.
pub(crate) fn register(lua: &Lua, engine: &Table, files: &Rc<DataFiles>) -> mlua::Result<()> {
    let missing = |key: &str| {
        mlua::Error::runtime(format!(
            "no data file \"{key}\" (a GUID, or a path under Assets/: is it a .json, .csv or \
             .txt the game uses?)"
        ))
    };
    let f = files.clone();
    engine.set(
        "data_text",
        lua.create_function(move |_, key: String| Ok(f.get(&key).map(|t| t.to_string())))?,
    )?;
    let f = files.clone();
    engine.set(
        "data_json",
        lua.create_function(move |lua, key: String| {
            let text = f.get(&key).ok_or_else(|| missing(&key))?;
            let v: serde_json::Value = serde_json::from_str(&text)
                .map_err(|e| mlua::Error::runtime(format!("{key}: {e}")))?;
            json_to_lua(lua, &v)
        })?,
    )?;
    let f = files.clone();
    engine.set(
        "data_csv",
        lua.create_function(move |lua, (key, header): (String, Option<bool>)| {
            let text = f.get(&key).ok_or_else(|| missing(&key))?;
            csv_to_lua(lua, &text, header.unwrap_or(false))
        })?,
    )?;
    engine.set(
        "parse_json",
        lua.create_function(|lua, text: String| {
            let v: serde_json::Value = serde_json::from_str(&text)
                .map_err(|e| mlua::Error::runtime(format!("Data.parse_json: {e}")))?;
            json_to_lua(lua, &v)
        })?,
    )?;
    engine.set(
        "to_json",
        lua.create_function(|_, (value, pretty): (Value, Option<bool>)| {
            let v = lua_to_json(&value)
                .map_err(|e| mlua::Error::runtime(format!("Data.to_json: {e}")))?;
            let text = if pretty.unwrap_or(false) {
                serde_json::to_string_pretty(&v)
            } else {
                serde_json::to_string(&v)
            };
            text.map_err(|e| mlua::Error::runtime(e.to_string()))
        })?,
    )?;
    engine.set(
        "parse_csv",
        lua.create_function(|lua, (text, header): (String, Option<bool>)| {
            csv_to_lua(lua, &text, header.unwrap_or(false))
        })?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_fields_quote_commas_quotes_and_lines() {
        let rows =
            parse_csv("\u{feff}name,line\r\nAna,\"Hi, there\"\n\nBo,\"say \"\"hey\"\"\nnow\"\nCy,");
        assert_eq!(
            rows,
            [
                vec!["name", "line"],
                vec!["Ana", "Hi, there"],
                vec!["Bo", "say \"hey\"\nnow"],
                vec!["Cy", ""],
            ]
        );
    }

    #[test]
    fn json_round_trips_through_tables() {
        let lua = Lua::new();
        let v: serde_json::Value = serde_json::from_str(
            r#"{"name": "Ana", "hp": 3, "tags": ["a", "b"], "inner": {"x": 1.5}, "none": []}"#,
        )
        .unwrap_or_default();
        let Ok(t) = json_to_lua(&lua, &v) else {
            unreachable!()
        };
        assert_eq!(lua_to_json(&t), Ok(v));
        let mixed = lua.load("{ 1, 2, x = 3 }").eval::<Value>();
        assert!(mixed.is_ok_and(|m| lua_to_json(&m).is_err()));
    }

    #[test]
    fn files_are_found_by_guid_or_path() {
        let files = DataFiles::new(vec![DataFile {
            guid: "g1".into(),
            path: "Levels/one.json".into(),
            text: "{}".into(),
        }]);
        for key in [
            "g1",
            "Levels/one.json",
            "Assets/Levels/one.json",
            "/Levels/one.json",
        ] {
            assert!(files.get(key).is_some(), "{key}");
        }
        assert!(files.get("two.json").is_none());
    }
}
