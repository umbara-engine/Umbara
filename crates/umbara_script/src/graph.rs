//! Graphs a script draws in the Inspector (`Graph(draw)` fields): its class loaded on its own,
//! out of any game, and `draw` called with an entity's values for `self`; the lines it returns
//! are what the Inspector plots (a car's torque and power over its revs, from its sliders).

use std::path::Path;
use std::time::{Duration, Instant};

use mlua::{Function, Lua, Table, Value, VmState};
use umbara_scene::components::{Color, ScriptValue};

use crate::wasm;

/// How tall a graph is (pixels) when its declaration doesn't say.
pub(crate) const GRAPH_HEIGHT: f32 = 150.0;
/// The longest `draw` may take.
const BUDGET: Duration = Duration::from_millis(250);
/// The most points a line keeps.
const MOST_POINTS: usize = 4096;

/// A line of a graph: its name, its unit, its colour (the Inspector's own if none) and its
/// points (x, y), in order along x.
#[derive(Clone, Debug, PartialEq)]
pub struct GraphLine {
    pub name: String,
    pub unit: String,
    pub color: Option<Color>,
    pub points: Vec<[f32; 2]>,
}

/// What a `Graph` field's `draw` returned: its lines, what its x is (`x_unit`), and a line
/// of text under it (`caption`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Graph {
    pub lines: Vec<GraphLine>,
    pub x_unit: String,
    pub caption: Option<String>,
}

/// A script's class loaded to draw its graphs, kept while the file stays the same.
pub struct ScriptPreview {
    lua: Lua,
    class: Table,
    call: Function,
    deadline: std::rc::Rc<std::cell::Cell<Instant>>,
}

const CALL: &str = r#"
local class, fields, draw = ...
local function default_of(v)
	if type(v) == "table" and rawget(v, "__field") == true then
		if v.kind == "list" then
			return {}
		end
		return v.default
	end
	return v
end
local self = setmetatable(fields, {
	__index = function(_, k)
		return default_of(class[k])
	end,
})
return draw(self)
"#;

impl ScriptPreview {
    /// The script at `path`, loaded (its modules from the files beside it).
    pub fn load(path: &Path) -> Result<ScriptPreview, String> {
        let (lua, _, api, modules) = crate::new_state().map_err(|e| e.to_string())?;
        modules.borrow_mut().disk = path.parent().map(Path::to_owned);
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let code = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let code = crate::visual::source_of(path, code).map_err(|e| format!("{name}: {e}"))?;
        if wasm::is_module(&code) {
            return Err(format!("{name}: a WebAssembly module draws no graphs"));
        }
        let deadline = std::rc::Rc::new(std::cell::Cell::new(Instant::now() + BUDGET));
        let d = deadline.clone();
        lua.set_interrupt(move |_| {
            if Instant::now() > d.get() {
                Err(mlua::Error::runtime(
                    "the graph took too long to draw (an endless loop?)",
                ))
            } else {
                Ok(VmState::Continue)
            }
        });
        let class = crate::load_class(&lua, &api, &code, &name)?;
        let call = lua
            .load(CALL)
            .set_name("@umbara/graph")
            .into_function()
            .map_err(|e| e.to_string())?;
        Ok(ScriptPreview {
            lua,
            class,
            call,
            deadline,
        })
    }

    /// The graph field `field` draws with these values for its entity's fields (those not
    /// given, their defaults).
    pub fn graph(&self, field: &str, values: &[(String, ScriptValue)]) -> Result<Graph, String> {
        let draw = match self.class.raw_get::<Value>(field) {
            Ok(Value::Table(t)) if t.raw_get::<String>("kind").ok().as_deref() == Some("graph") => {
                match t.raw_get::<Value>("draw") {
                    Ok(Value::Function(f)) => f,
                    _ => return Err(format!("{field}: Graph() takes the function that draws it")),
                }
            }
            _ => return Err(format!("{field} isn't a Graph()")),
        };
        let fields = self.lua.create_table().map_err(|e| e.to_string())?;
        for (name, v) in values {
            if let Some(v) = self.plain(v).map_err(|e| e.to_string())? {
                fields.set(name.as_str(), v).map_err(|e| e.to_string())?;
            }
        }
        self.deadline.set(Instant::now() + BUDGET);
        let out: Value = self
            .call
            .call((self.class.clone(), fields, draw))
            .map_err(|e| first_line(&e.to_string()))?;
        read_graph(&out).map_err(|e| format!("{field}: {e}"))
    }

    /// A field's value for `draw`: none for entities and assets (there's no game).
    fn plain(&self, v: &ScriptValue) -> mlua::Result<Option<Value>> {
        Ok(Some(match v {
            ScriptValue::Number(n) => Value::Number(*n),
            ScriptValue::Bool(b) => Value::Boolean(*b),
            ScriptValue::Text(s) => Value::String(self.lua.create_string(s)?),
            ScriptValue::Vector(v) => crate::to_lua_vec(*v),
            ScriptValue::Color(c) => crate::to_lua_vec(glam::Vec3::new(c.r, c.g, c.b)),
            ScriptValue::Curve(c) => Value::UserData(
                self.lua
                    .create_userdata(crate::curves::LuaCurve(c.clone()))?,
            ),
            ScriptValue::Gradient(g) => Value::UserData(
                self.lua
                    .create_userdata(crate::curves::LuaGradient(g.clone()))?,
            ),
            ScriptValue::List(items) => {
                let t = self.lua.create_table()?;
                for item in items {
                    if let Some(v) = self.plain(item)? {
                        t.push(v)?;
                    }
                }
                Value::Table(t)
            }
            ScriptValue::Entity(_) | ScriptValue::Asset(_) => return Ok(None),
        }))
    }
}

/// An error's first line (where it happened and what), without the stack.
fn first_line(e: &str) -> String {
    e.lines().next().unwrap_or(e).to_owned()
}

fn number(v: &Value) -> Option<f32> {
    match v {
        Value::Number(n) => Some(*n as f32),
        Value::Integer(n) => Some(*n as f32),
        _ => None,
    }
}

/// A colour as a script gives one: a vector, or a `Color()`.
fn color(v: &Value) -> Option<Color> {
    let v = match v {
        Value::Table(t) => t.raw_get::<Value>("default").ok()?,
        other => other.clone(),
    };
    match v {
        Value::Vector(c) => Some(Color::rgb(c.x(), c.y(), c.z())),
        _ => None,
    }
}

/// `{ { name, unit, color, points = { {x, y}, … } }, …, x_unit = "…", caption = "…" }`.
fn read_graph(v: &Value) -> Result<Graph, String> {
    let Value::Table(t) = v else {
        return Err("draw must return a table of lines".into());
    };
    let mut graph = Graph {
        x_unit: t
            .get::<Option<String>>("x_unit")
            .ok()
            .flatten()
            .unwrap_or_default(),
        caption: t.get::<Option<String>>("caption").ok().flatten(),
        lines: Vec::new(),
    };
    for (k, line) in t.clone().sequence_values::<Value>().enumerate() {
        let Ok(Value::Table(line)) = line else {
            return Err(format!("line {} isn't a table", k + 1));
        };
        let Ok(Value::Table(pts)) = line.get::<Value>("points") else {
            return Err(format!("line {} has no points", k + 1));
        };
        let mut points = Vec::new();
        for p in pts.sequence_values::<Value>().take(MOST_POINTS) {
            let xy = match p {
                Ok(Value::Table(p)) => number(&p.raw_get(1).unwrap_or(Value::Nil))
                    .zip(number(&p.raw_get(2).unwrap_or(Value::Nil))),
                Ok(Value::Vector(p)) => Some((p.x(), p.y())),
                _ => None,
            };
            let Some((x, y)) = xy.filter(|(x, y)| x.is_finite() && y.is_finite()) else {
                return Err(format!("line {}: a point isn't {{x, y}}", k + 1));
            };
            points.push([x, y]);
        }
        points.sort_by(|a, b| a[0].total_cmp(&b[0]));
        graph.lines.push(GraphLine {
            name: line
                .get::<Option<String>>("name")
                .ok()
                .flatten()
                .unwrap_or_default(),
            unit: line
                .get::<Option<String>>("unit")
                .ok()
                .flatten()
                .unwrap_or_default(),
            color: color(&line.get::<Value>("color").unwrap_or(Value::Nil)),
            points,
        });
    }
    Ok(graph)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script(tag: &str, code: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("umbara-graph-{tag}-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("Engine.luau");
        let _ = std::fs::write(&p, code);
        p
    }

    /// A graph is drawn from the values given and the defaults of those not given, through
    /// the class's own functions; it isn't a value an instance holds or the scene keeps.
    #[test]
    fn graphs_are_drawn_from_an_entitys_values() {
        let path = script(
            "draw",
            r#"local E = GameScript()
E.power = Range(100, 10, 500)
E.peak = 0.5
E.curve = Field(Graph(function(self)
	local pts = {}
	for i = 0, 10 do
		table.insert(pts, { i / 10, self:at(i / 10) })
	end
	return {
		{ name = "Power", unit = "kW", color = Color(1, 0, 0), points = pts },
		{ name = "Flat", points = { { 1, 2 }, { 0, 2 } } },
		x_unit = "share",
		caption = `{self.power} kW`,
	}
end, 200), { header = "Engine" })
function E:at(x: number): number
	return self.power * (1 - math.abs(x - self.peak))
end
return E
"#,
        );
        let fields = crate::script_fields(&path);
        let Ok(fields) = fields else {
            unreachable!("{:?}", fields.err());
        };
        let graph = fields.iter().find(|f| f.name == "curve");
        assert_eq!(
            graph.map(|f| &f.kind),
            Some(&crate::FieldKind::Graph(200.0))
        );
        assert_eq!(graph.and_then(|f| f.header.as_deref()), Some("Engine"));
        let preview = ScriptPreview::load(&path);
        let Ok(preview) = preview else {
            unreachable!("{:?}", preview.err());
        };
        let g = preview.graph("curve", &[("power".into(), ScriptValue::Number(200.0))]);
        let Ok(g) = g else {
            unreachable!("{:?}", g.err());
        };
        assert_eq!(g.lines.len(), 2);
        assert_eq!(g.lines[0].name, "Power");
        assert_eq!(g.lines[0].unit, "kW");
        assert_eq!(g.lines[0].color, Some(Color::rgb(1.0, 0.0, 0.0)));
        assert_eq!(g.lines[0].points.len(), 11);
        assert_eq!(
            g.lines[0].points[5],
            [0.5, 200.0],
            "the peak, at the default 0.5"
        );
        assert_eq!(
            g.lines[1].points,
            vec![[0.0, 2.0], [1.0, 2.0]],
            "sorted along x"
        );
        assert_eq!(g.x_unit, "share");
        assert_eq!(g.caption.as_deref(), Some("200 kW"));
        // Another value, drawn again.
        let again = preview.graph("curve", &[("peak".into(), ScriptValue::Number(0.0))]);
        assert_eq!(again.map(|g| g.lines[0].points[0]), Ok([0.0, 100.0]));
    }

    /// What goes wrong drawing is said, not thrown: a draw that errors, one that never ends,
    /// a field that isn't a graph.
    #[test]
    fn graphs_that_fail_say_why() {
        let path = script(
            "fail",
            r#"local E = GameScript()
E.speed = 1
E.broken = Graph(function(self)
	error("no curve here")
end)
E.endless = Graph(function(self)
	while true do end
end)
E.odd = Graph(function(self)
	return { { name = "A", points = { { 0, "x" } } } }
end)
return E
"#,
        );
        let Ok(preview) = ScriptPreview::load(&path) else {
            unreachable!();
        };
        let err = |f: &str| preview.graph(f, &[]).err().unwrap_or_default();
        assert!(err("broken").contains("no curve here"), "{}", err("broken"));
        assert!(err("endless").contains("too long"), "{}", err("endless"));
        assert!(err("odd").contains("isn't {x, y}"), "{}", err("odd"));
        assert!(err("speed").contains("isn't a Graph()"), "{}", err("speed"));
    }
}
