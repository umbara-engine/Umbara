//! Visual scripts (`.uscriptgraph`): a script made of nodes joined by links instead of
//! written. The graph is the source; it's compiled to Luau when it's loaded (the runtime,
//! builds and the debugger see an ordinary script), and an existing `.luau` can be turned
//! into a graph once ([`convert`]).
//!
//! Two kinds of links: **flow** (what runs next: from an event, through the nodes that do
//! things, branching and looping) and **values** (what a node needs: from the nodes that
//! make them, worked out when they're needed). Nodes that make values without doing
//! anything (a raycast, an addition, a getter) have no flow pins.

pub mod catalog;
pub mod convert;
pub mod layout;
pub mod luau;

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use catalog::{Builtin, NodeDef, Owner, Shape, catalog};

/// One of the script's fields: shown in the Inspector, where each entity can set its own.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Field {
    pub name: String,
    /// Its Luau type (`number`, `Entity`…), for the pins that read it.
    #[serde(default)]
    pub ty: String,
    /// Its default, as Luau writes it: `5`, `"Player"`, `Entity()`, `Color(1, 0, 0)`.
    pub default: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub id: u32,
    /// What it is: a key of the catalog (`call:Physics.raycast`, `branch`…).
    pub kind: String,
    /// Where it is on the canvas.
    pub pos: [f32; 2],
    /// Its inputs' values where they have no link (as Luau writes them), and its settings
    /// (`name` of a field or local, `op` of an operator, `count` of a variadic input,
    /// `text` of code, `params` of a function or event).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub values: BTreeMap<String, String>,
    /// A note shown above it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub comment: String,
}

/// From an output (a value or a flow) to an input.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Link {
    pub from: u32,
    pub out: String,
    pub to: u32,
    #[serde(rename = "in")]
    pub input: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ScriptGraph {
    /// The name its class has in the Luau (`local Name = GameScript()`): the file's name if
    /// none (a converted script keeps its own, which its header and helpers use).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub class: String,
    #[serde(default)]
    pub fields: Vec<Field>,
    pub nodes: Vec<Node>,
    pub links: Vec<Link>,
    /// Luau put before the script's class (`require`s, helpers, constants), as written.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub header: String,
    /// Luau put after its fields, before its functions (helpers that use the class).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub after: String,
}

/// Whether a file's text is a script graph (by its first word).
pub fn is_graph(text: &str) -> bool {
    text.trim_start().starts_with("(") && text.contains("nodes:")
}

/// What a node's pins are (its variadic input counted out, a function's parameters…).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pins {
    pub inputs: Vec<catalog::Pin>,
    pub outputs: Vec<catalog::Pin>,
    /// Whether flow comes in.
    pub flow_in: bool,
    pub flows: Vec<String>,
}

fn pin(name: &str, ty: &str) -> catalog::Pin {
    catalog::Pin {
        name: name.to_owned(),
        ty: ty.to_owned(),
        optional: ty.ends_with('?'),
    }
}

/// `a, b: number` → names and types.
pub fn param_list(text: &str) -> Vec<(String, String)> {
    catalog::split_top(text, ',')
        .into_iter()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| match p.split_once(':') {
            Some((n, t)) => (n.trim().to_owned(), t.trim().to_owned()),
            None => (p.to_owned(), "any".to_owned()),
        })
        .collect()
}

impl Node {
    pub fn value(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }

    fn count(&self, default: usize) -> usize {
        self.value("count")
            .and_then(|c| c.parse().ok())
            .unwrap_or(default)
            .min(64)
    }

    /// Its pins, as its kind and settings make them.
    pub fn pins(&self) -> Option<Pins> {
        let def = catalog().get(&self.kind)?;
        let mut p = Pins {
            inputs: def.inputs.clone(),
            outputs: def.outputs.clone(),
            flow_in: def.exec,
            flows: def.flows.clone(),
        };
        if def.variadic {
            let last = p.inputs.pop().unwrap_or_else(|| pin("...", "any"));
            for k in 1..=self.count(1) {
                p.inputs.push(catalog::Pin {
                    name: format!("arg{k}"),
                    optional: true,
                    ..last.clone()
                });
            }
        }
        match &def.shape {
            Shape::Event { .. } => {
                // A parameter can be named otherwise (as the script it came from did).
                if let Some(names) = self.value("params") {
                    for (pin, (name, _)) in p.outputs.iter_mut().zip(param_list(names)) {
                        pin.name = name;
                    }
                }
            }
            Shape::Builtin(b) => match b {
                Builtin::Sequence => {
                    p.flows = (1..=self.count(2)).map(|k| format!("then{k}")).collect();
                }
                Builtin::Function => {
                    p.outputs = param_list(self.value("params").unwrap_or(""))
                        .iter()
                        .map(|(n, t)| pin(n, t))
                        .collect();
                }
                Builtin::CallFunction | Builtin::CallAny => {
                    p.inputs = (1..=self.count(0))
                        .map(|k| catalog::Pin {
                            optional: true,
                            ..pin(&format!("arg{k}"), "any")
                        })
                        .collect();
                }
                Builtin::CallMethod => {
                    p.inputs.extend((1..=self.count(0)).map(|k| catalog::Pin {
                        optional: true,
                        ..pin(&format!("arg{k}"), "any")
                    }));
                }
                Builtin::Return => {
                    p.inputs = (1..=self.count(0))
                        .map(|k| pin(&format!("value{k}"), "any"))
                        .collect();
                }
                Builtin::GetField | Builtin::SetField | Builtin::GetLocal | Builtin::SetLocal => {
                    if let Some(t) = self.value("type").filter(|t| !t.is_empty()) {
                        for x in p.inputs.iter_mut().chain(p.outputs.iter_mut()) {
                            x.ty = t.to_owned();
                        }
                    }
                }
                Builtin::Binary | Builtin::Unary => {}
                _ => {}
            },
            _ => {}
        }
        Some(p)
    }

    /// Its title on the canvas.
    pub fn title(&self) -> String {
        let Some(def) = catalog().get(&self.kind) else {
            return format!("? {}", self.kind);
        };
        let name = self.value("name").unwrap_or("");
        match &def.shape {
            Shape::Builtin(Builtin::GetField) => format!("self.{name}"),
            Shape::Builtin(Builtin::SetField) => format!("Set self.{name}"),
            Shape::Builtin(Builtin::GetLocal) => name.to_owned(),
            Shape::Builtin(Builtin::SetLocal) => format!("Set {name}"),
            Shape::Builtin(Builtin::GetIn) => format!("Get .{name}"),
            Shape::Builtin(Builtin::SetIn) => format!("Set .{name}"),
            Shape::Builtin(Builtin::Function) => format!("Function {name}"),
            Shape::Builtin(Builtin::CallFunction) => format!("self:{name}"),
            Shape::Builtin(Builtin::CallAny) => format!("{name}()"),
            Shape::Builtin(Builtin::CallMethod) => format!(":{name}()"),
            _ => def.title.clone(),
        }
    }
}

/// A problem with a node (or the graph, when `node` is 0).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphError {
    pub node: u32,
    pub message: String,
}

/// A compiled graph: its Luau, and which node each of its lines came from (0: none).
#[derive(Clone, Debug, Default)]
pub struct Compiled {
    pub code: String,
    pub lines: Vec<u32>,
}

impl ScriptGraph {
    pub fn from_ron(text: &str) -> Result<ScriptGraph, String> {
        ron::from_str(text).map_err(|e| e.to_string())
    }

    pub fn to_ron(&self) -> Result<String, String> {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default().struct_names(false))
            .map_err(|e| e.to_string())
    }

    pub fn node(&self, id: u32) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    pub fn node_mut(&mut self, id: u32) -> Option<&mut Node> {
        self.nodes.iter_mut().find(|n| n.id == id)
    }

    pub fn next_id(&self) -> u32 {
        self.nodes.iter().map(|n| n.id).max().unwrap_or(0) + 1
    }

    /// Adds a node of `kind` at `pos`: its id.
    pub fn add(&mut self, kind: &str, pos: [f32; 2]) -> u32 {
        let id = self.next_id();
        self.nodes.push(Node {
            id,
            kind: kind.to_owned(),
            pos,
            ..Node::default()
        });
        id
    }

    pub fn remove(&mut self, id: u32) {
        self.nodes.retain(|n| n.id != id);
        self.links.retain(|l| l.from != id && l.to != id);
    }

    /// The link into an input (a value takes one), or the links into a node's flow input.
    pub fn link_into(&self, to: u32, input: &str) -> Option<&Link> {
        self.links.iter().find(|l| l.to == to && l.input == input)
    }

    /// The link out of a flow output (a flow goes one way).
    pub fn flow_from(&self, from: u32, out: &str) -> Option<&Link> {
        self.links.iter().find(|l| l.from == from && l.out == out)
    }

    /// Links an output to an input, if their kinds and types fit: a value input takes one
    /// link, a flow output leads one way (the old link goes).
    pub fn connect(&mut self, from: u32, out: &str, to: u32, input: &str) -> Result<(), String> {
        if from == to {
            return Err("a node can't feed itself".to_owned());
        }
        let (Some(a), Some(b)) = (self.node(from), self.node(to)) else {
            return Err("no such node".to_owned());
        };
        let (Some(pa), Some(pb)) = (a.pins(), b.pins()) else {
            return Err("an unknown node".to_owned());
        };
        let flow = pa.flows.iter().any(|f| f == out);
        if flow {
            if input != "in" || !pb.flow_in {
                return Err("a flow goes into a flow input".to_owned());
            }
            self.links.retain(|l| !(l.from == from && l.out == out));
        } else {
            let Some(o) = pa.outputs.iter().find(|p| p.name == out) else {
                return Err(format!("no output {out}"));
            };
            let Some(i) = pb.inputs.iter().find(|p| p.name == input) else {
                return Err(format!("no input {input}"));
            };
            if !fits(&o.ty, &i.ty) {
                return Err(format!("{} doesn't go into {}", o.ty, i.ty));
            }
            if self.feeds(to, from) {
                return Err("that would make a loop".to_owned());
            }
            self.links.retain(|l| !(l.to == to && l.input == input));
        }
        self.links.push(Link {
            from,
            out: out.to_owned(),
            to,
            input: input.to_owned(),
        });
        Ok(())
    }

    /// Whether `a`'s values reach `b` (through value links).
    fn feeds(&self, a: u32, b: u32) -> bool {
        let mut seen = HashSet::new();
        let mut stack = vec![a];
        while let Some(n) = stack.pop() {
            if n == b {
                return true;
            }
            if !seen.insert(n) {
                continue;
            }
            let flows: Vec<String> = self
                .node(n)
                .and_then(Node::pins)
                .map(|p| p.flows)
                .unwrap_or_default();
            for l in &self.links {
                if l.from == n && !flows.contains(&l.out) {
                    stack.push(l.to);
                }
            }
        }
        false
    }

    /// The graph as Luau: a GameScript named `name`.
    pub fn compile(&self, name: &str) -> Result<Compiled, Vec<GraphError>> {
        Compiler::new(self, name).run()
    }
}

/// Whether a value of type `from` can go into an input of type `to`.
pub fn fits(from: &str, to: &str) -> bool {
    let base = |t: &str| t.trim().trim_end_matches('?').trim().to_owned();
    let (f, t) = (base(from), base(to));
    if f == t || f == "any" || t == "any" || f.is_empty() || t.is_empty() || f == "nil" {
        return true;
    }
    // Unions and literal types: let the script's own checks decide.
    if f.contains('|') || t.contains('|') || f.starts_with('"') || t.starts_with('"') {
        return true;
    }
    // Tables of anything, colours are vectors.
    let table = |s: &str| s.starts_with('{');
    if table(&f) && table(&t) {
        return true;
    }
    matches!(
        (f.as_str(), t.as_str()),
        ("Color", "vector") | ("vector", "Color")
    )
}

/// A Luau name made of any text: `Enemy AI` → `Enemy_AI`.
pub fn identifier(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    out
}

struct Compiler<'a> {
    g: &'a ScriptGraph,
    class: String,
    out: Vec<(String, u32)>,
    errors: Vec<GraphError>,
    by_id: HashMap<u32, &'a Node>,
    /// The flow links into each node.
    incoming: HashMap<u32, usize>,
    /// Exec nodes whose outputs are read: the locals they're kept in.
    kept: HashSet<u32>,
    /// Nodes made into local functions (several flows lead into them).
    shared: HashSet<u32>,
    depth: usize,
}

impl<'a> Compiler<'a> {
    fn new(g: &'a ScriptGraph, name: &str) -> Compiler<'a> {
        let by_id = g.nodes.iter().map(|n| (n.id, n)).collect();
        Compiler {
            g,
            class: identifier(if g.class.trim().is_empty() {
                name
            } else {
                g.class.trim()
            }),
            out: Vec::new(),
            errors: Vec::new(),
            by_id,
            incoming: HashMap::new(),
            kept: HashSet::new(),
            shared: HashSet::new(),
            depth: 0,
        }
    }

    fn err(&mut self, node: u32, message: impl Into<String>) {
        self.errors.push(GraphError {
            node,
            message: message.into(),
        });
    }

    fn line(&mut self, text: impl AsRef<str>, node: u32) {
        let indent = "\t".repeat(self.depth);
        for l in text.as_ref().lines() {
            self.out.push((format!("{indent}{l}"), node));
        }
    }

    fn def(&self, n: &Node) -> Option<&'static NodeDef> {
        catalog().get(&n.kind)
    }

    fn is_flow_out(&self, n: &Node, out: &str) -> bool {
        n.pins().is_some_and(|p| p.flows.iter().any(|f| f == out))
    }

    fn run(mut self) -> Result<Compiled, Vec<GraphError>> {
        for n in &self.g.nodes {
            if self.def(n).is_none() {
                self.err(n.id, format!("there's no node {:?}", n.kind));
            }
        }
        for l in &self.g.links {
            let (Some(a), Some(_)) = (self.by_id.get(&l.from), self.by_id.get(&l.to)) else {
                continue;
            };
            if self.is_flow_out(a, &l.out) {
                *self.incoming.entry(l.to).or_default() += 1;
            } else if self.def(a).is_some_and(|d| d.exec)
                && !matches!(
                    self.def(a).map(|d| &d.shape),
                    Some(Shape::Builtin(Builtin::For | Builtin::ForEach))
                )
            {
                self.kept.insert(l.from);
            }
        }
        self.shared = self
            .incoming
            .iter()
            .filter(|(_, c)| **c > 1)
            .map(|(id, _)| *id)
            .collect();
        self.line("--!nonstrict", 0);
        self.line(
            "-- Made from a visual script: change the graph, not this.",
            0,
        );
        if !self.g.header.trim().is_empty() {
            let h = self.g.header.trim_end().to_owned();
            self.line(h, 0);
        }
        let class = self.class.clone();
        self.line(format!("local {class} = GameScript()"), 0);
        let mut names = HashSet::new();
        for f in &self.g.fields {
            let n = identifier(&f.name);
            if !names.insert(n.clone()) {
                self.err(0, format!("two fields are called {n}"));
            }
            let d = if f.default.trim().is_empty() {
                "nil"
            } else {
                f.default.trim()
            };
            self.line(format!("{class}.{n} = {d}"), 0);
        }
        if !self.g.after.trim().is_empty() {
            let a = self.g.after.trim_end().to_owned();
            self.line(a, 0);
        }
        // Events and functions, in the order they are on the canvas (top to bottom).
        let mut entries: Vec<&Node> = self
            .g
            .nodes
            .iter()
            .filter(|n| {
                matches!(
                    self.def(n).map(|d| &d.shape),
                    Some(Shape::Event { .. } | Shape::Builtin(Builtin::Function))
                )
            })
            .collect();
        entries.sort_by(|a, b| {
            a.pos[1]
                .total_cmp(&b.pos[1])
                .then(a.pos[0].total_cmp(&b.pos[0]))
        });
        let mut seen = HashSet::new();
        for e in entries {
            self.entry(e, &mut seen);
        }
        self.line(format!("return {class}"), 0);
        if !self.errors.is_empty() {
            return Err(self.errors);
        }
        let mut code = String::new();
        let mut lines = Vec::new();
        for (l, n) in self.out {
            code.push_str(&l);
            code.push('\n');
            lines.push(n);
        }
        Ok(Compiled { code, lines })
    }

    /// An event or function: `function Class:name(params)` and what its flow does.
    fn entry(&mut self, e: &'a Node, seen: &mut HashSet<String>) {
        let def = self.def(e);
        let (name, params) = match def.map(|d| &d.shape) {
            Some(Shape::Event { name }) => {
                let ps = e.pins().map(|p| p.outputs).unwrap_or_default();
                (
                    name.clone(),
                    ps.iter().map(|p| p.name.clone()).collect::<Vec<_>>(),
                )
            }
            _ => {
                let name = identifier(e.value("name").unwrap_or("helper"));
                let ps = param_list(e.value("params").unwrap_or(""));
                (name, ps.into_iter().map(|(n, _)| n).collect())
            }
        };
        if !seen.insert(name.clone()) {
            self.err(e.id, format!("there are two {name}s"));
            return;
        }
        let class = self.class.clone();
        let params: Vec<String> = params.iter().map(|p| identifier(p)).collect();
        for c in e.comment.lines() {
            self.line(format!("-- {c}"), e.id);
        }
        self.line(
            format!("function {class}:{name}({})", params.join(", ")),
            e.id,
        );
        self.depth += 1;
        // Everything this function's flow reaches.
        let reached = self.reached(e.id);
        // Locals: those set, and the outputs of nodes that do things that are read.
        let mut locals: Vec<String> = Vec::new();
        for &id in &reached {
            let Some(n) = self.by_id.get(&id).copied() else {
                continue;
            };
            if matches!(
                self.def(n).map(|d| &d.shape),
                Some(Shape::Builtin(Builtin::SetLocal))
            ) && let Some(v) = n.value("name")
            {
                let v = identifier(v);
                if !params.contains(&v) && !locals.contains(&v) {
                    locals.push(v);
                }
            }
        }
        let mut kept: Vec<String> = Vec::new();
        for &id in &reached {
            if self.kept.contains(&id)
                && let Some(n) = self.by_id.get(&id)
                && self.def(n).is_some_and(|d| d.exec)
            {
                for p in n.pins().map(|p| p.outputs).unwrap_or_default() {
                    kept.push(format!("n{id}_{}", identifier(&p.name)));
                }
            }
        }
        if !locals.is_empty() {
            self.line(format!("local {}", locals.join(", ")), e.id);
        }
        if !kept.is_empty() {
            self.line(format!("local {}", kept.join(", ")), e.id);
        }
        // Nodes several flows lead into: local functions, called from each.
        let mut shared: Vec<u32> = reached
            .iter()
            .copied()
            .filter(|id| self.shared.contains(id))
            .collect();
        shared.sort_unstable();
        if !shared.is_empty() {
            let names: Vec<String> = shared.iter().map(|id| format!("_n{id}")).collect();
            self.line(format!("local {}", names.join(", ")), e.id);
            for id in &shared {
                self.line(format!("_n{id} = function()"), *id);
                self.depth += 1;
                self.chain_from(*id);
                self.depth -= 1;
                self.line("end", *id);
            }
        }
        self.follow(e.id, "out");
        self.depth -= 1;
        self.line("end", e.id);
    }

    /// The nodes the flow from `start` goes through (and the nodes feeding them values).
    fn reached(&self, start: u32) -> Vec<u32> {
        let mut seen = HashSet::new();
        let mut order = Vec::new();
        let mut stack = vec![start];
        while let Some(n) = stack.pop() {
            if !seen.insert(n) {
                continue;
            }
            order.push(n);
            for l in &self.g.links {
                if l.from == n
                    && self
                        .by_id
                        .get(&n)
                        .is_some_and(|x| self.is_flow_out(x, &l.out))
                {
                    stack.push(l.to);
                }
                // What feeds it.
                if l.to == n {
                    stack.push(l.from);
                }
            }
        }
        order
    }

    /// The flow out of `out` of node `from`, on.
    fn follow(&mut self, from: u32, out: &str) {
        let Some(l) = self.g.flow_from(from, out) else {
            return;
        };
        let to = l.to;
        if self.shared.contains(&to) {
            self.line(format!("_n{to}()"), to);
        } else {
            self.chain_from(to);
        }
    }

    /// Node `id` (one that does something) and the flow after it.
    fn chain_from(&mut self, id: u32) {
        let Some(n) = self.by_id.get(&id).copied() else {
            return;
        };
        let Some(def) = self.def(n) else {
            return;
        };
        if self.depth > 200 {
            self.err(id, "the flow goes round in a circle");
            return;
        }
        for c in n.comment.lines() {
            self.line(format!("-- {c}"), id);
        }
        match &def.shape {
            Shape::Builtin(b) => match b {
                Builtin::Branch => {
                    let c = self.input(n, "condition");
                    self.line(format!("if {c} then"), id);
                    self.block(id, "true");
                    if self.g.flow_from(id, "false").is_some() {
                        self.line("else", id);
                        self.block(id, "false");
                    }
                    self.line("end", id);
                    self.follow(id, "done");
                    return;
                }
                Builtin::Sequence => {
                    for f in n.pins().map(|p| p.flows).unwrap_or_default() {
                        self.line("do", id);
                        self.block(id, &f);
                        self.line("end", id);
                    }
                    return;
                }
                Builtin::For => {
                    let first = self.input(n, "first");
                    let last = self.input(n, "last");
                    let step = self.optional_input(n, "step");
                    let var = self.loop_var(n, "var", "index");
                    let step = step.map(|s| format!(", {s}")).unwrap_or_default();
                    self.line(format!("for {var} = {first}, {last}{step} do"), id);
                    self.block(id, "body");
                    self.line("end", id);
                    self.follow(id, "done");
                    return;
                }
                Builtin::ForEach => {
                    let list = self.input(n, "list");
                    let k = self.loop_var(n, "key", "key");
                    let v = self.loop_var(n, "value", "value");
                    self.line(format!("for {k}, {v} in {list} do"), id);
                    self.block(id, "body");
                    self.line("end", id);
                    self.follow(id, "done");
                    return;
                }
                Builtin::While => {
                    let c = self.input(n, "condition");
                    self.line(format!("while {c} do"), id);
                    self.block(id, "body");
                    self.line("end", id);
                    self.follow(id, "done");
                    return;
                }
                Builtin::Break => {
                    self.line("break", id);
                    return;
                }
                Builtin::Continue => {
                    self.line("continue", id);
                    return;
                }
                Builtin::Return => {
                    let vals: Vec<String> = n
                        .pins()
                        .map(|p| p.inputs)
                        .unwrap_or_default()
                        .iter()
                        .map(|p| self.input(n, &p.name))
                        .collect();
                    if vals.is_empty() {
                        self.line("do return end", id);
                    } else {
                        self.line(format!("do return {} end", vals.join(", ")), id);
                    }
                    return;
                }
                Builtin::SetField => {
                    let f = identifier(n.value("name").unwrap_or(""));
                    let v = self.input(n, "value");
                    self.line(format!("self.{f} = {v}"), id);
                }
                Builtin::SetLocal => {
                    let f = identifier(n.value("name").unwrap_or(""));
                    let v = self.input(n, "value");
                    self.line(format!("{f} = {v}"), id);
                }
                Builtin::SetIn => {
                    let t = self.input(n, "target");
                    let f = n.value("name").unwrap_or("").to_owned();
                    let v = self.input(n, "value");
                    self.set_in(&t, &field_access(&f), &v, id);
                }
                Builtin::SetIndex => {
                    let t = self.input(n, "target");
                    let k = self.input(n, "key");
                    let v = self.input(n, "value");
                    self.set_in(&t, &format!("[{k}]"), &v, id);
                }
                Builtin::CodeStatement => {
                    let text = n.value("text").unwrap_or("").to_owned();
                    self.line(text, id);
                }
                Builtin::CallFunction | Builtin::CallAny | Builtin::CallMethod => {
                    let call = self.call_text(n);
                    self.store(n, call);
                }
                _ => {
                    self.err(id, "this node doesn't go in a flow");
                }
            },
            Shape::Call { .. } | Shape::Method { .. } | Shape::FieldCall { .. } => {
                let call = self.call_text(n);
                self.store(n, call);
            }
            Shape::Set { owner, name } => {
                let target = match owner {
                    Owner::Table(t) => t.clone(),
                    Owner::SelfScript => "self".to_owned(),
                    Owner::Target => self.input(n, "target"),
                };
                let v = self.input(n, name);
                self.set_in(&target, &format!(".{name}"), &v, id);
            }
            Shape::Get { .. } | Shape::Event { .. } => {
                self.err(id, "this node doesn't go in a flow");
            }
        }
        self.follow(id, "out");
    }

    /// A call's statement: kept in its locals when its results are read.
    fn store(&mut self, n: &Node, call: String) {
        if self.kept.contains(&n.id) {
            let outs: Vec<String> = n
                .pins()
                .map(|p| p.outputs)
                .unwrap_or_default()
                .iter()
                .map(|p| format!("n{}_{}", n.id, identifier(&p.name)))
                .collect();
            if !outs.is_empty() {
                self.statement(format!("{} = {call}", outs.join(", ")), n.id);
                return;
            }
        }
        self.statement(call, n.id);
    }

    /// A statement made here. One starting with a bracket would read as a call of the line
    /// before (and Luau has no empty statement to put between): a call's result is put
    /// nowhere, what's set is set through a local.
    fn statement(&mut self, text: String, node: u32) {
        if text.starts_with('(') {
            self.line(format!("local _ = {text}"), node);
        } else {
            self.line(text, node);
        }
    }

    /// `target.name = value`, `target[key] = value`.
    fn set_in(&mut self, target: &str, access: &str, value: &str, node: u32) {
        if is_prefix(target) && !target.starts_with('(') {
            self.line(format!("{target}{access} = {value}"), node);
        } else {
            self.line(
                format!("do local _t = {target} _t{access} = {value} end"),
                node,
            );
        }
    }

    fn loop_var(&self, n: &Node, key: &str, what: &str) -> String {
        n.value(key)
            .filter(|v| !v.trim().is_empty())
            .map(identifier)
            .unwrap_or_else(|| format!("n{}_{what}", n.id))
    }

    fn block(&mut self, id: u32, out: &str) {
        self.depth += 1;
        self.follow(id, out);
        self.depth -= 1;
    }

    fn optional_input(&mut self, n: &Node, input: &str) -> Option<String> {
        if self.g.link_into(n.id, input).is_none()
            && n.value(input).is_none_or(|v| v.trim().is_empty())
        {
            return None;
        }
        Some(self.input(n, input))
    }

    /// What goes into an input: its link's value, its own, or nil when it may be empty.
    fn input(&mut self, n: &Node, input: &str) -> String {
        if let Some(l) = self.g.link_into(n.id, input) {
            let (from, out) = (l.from, l.out.clone());
            return self.value_of(from, &out, 0);
        }
        if let Some(v) = n.value(input).filter(|v| !v.trim().is_empty()) {
            return v.trim().to_owned();
        }
        let optional = n
            .pins()
            .and_then(|p| p.inputs.into_iter().find(|p| p.name == input))
            .is_some_and(|p| p.optional || p.ty == "any" || p.ty == "nil");
        if !optional {
            self.err(n.id, format!("{input} needs a value or a link"));
        }
        "nil".to_owned()
    }

    /// An output's value: an expression (nodes that make values, worked out here), or the
    /// local a node that did something kept it in.
    fn value_of(&mut self, id: u32, out: &str, depth: usize) -> String {
        let Some(n) = self.by_id.get(&id).copied() else {
            return "nil".to_owned();
        };
        let Some(def) = self.def(n) else {
            return "nil".to_owned();
        };
        if depth > 100 {
            self.err(id, "values go round in a circle");
            return "nil".to_owned();
        }
        match &def.shape {
            Shape::Event { .. } => return identifier(out),
            Shape::Builtin(Builtin::Function) => return identifier(out),
            Shape::Builtin(Builtin::For) => return self.loop_var(n, "var", "index"),
            Shape::Builtin(Builtin::ForEach) => {
                return if out == "key" {
                    self.loop_var(n, "key", "key")
                } else {
                    self.loop_var(n, "value", "value")
                };
            }
            _ => {}
        }
        if def.exec {
            return format!("n{id}_{}", identifier(out));
        }
        let outputs = n.pins().map(|p| p.outputs).unwrap_or_default();
        let multi = outputs.len() > 1;
        let expr = match &def.shape {
            Shape::Call { .. } | Shape::Method { .. } | Shape::FieldCall { .. } => {
                self.call_text(n)
            }
            Shape::Get { owner, name } => match owner {
                Owner::Table(t) => format!("{t}.{name}"),
                Owner::SelfScript => format!("self.{name}"),
                Owner::Target => {
                    let t = self.input(n, "target");
                    format!("{}.{name}", paren(&t))
                }
            },
            Shape::Builtin(b) => match b {
                Builtin::GetField => format!("self.{}", identifier(n.value("name").unwrap_or(""))),
                Builtin::GetLocal => identifier(n.value("name").unwrap_or("")),
                Builtin::GetIn => {
                    let t = self.input(n, "target");
                    format!(
                        "{}{}",
                        paren(&t),
                        field_access(n.value("name").unwrap_or(""))
                    )
                }
                Builtin::GetIndex => {
                    let t = self.input(n, "target");
                    let k = self.input(n, "key");
                    format!("{}[{k}]", paren(&t))
                }
                Builtin::SelfRef => "self".to_owned(),
                Builtin::Number => n.value("value").unwrap_or("0").to_owned(),
                Builtin::Str => n.value("value").unwrap_or("\"\"").to_owned(),
                Builtin::Bool => n.value("value").unwrap_or("false").to_owned(),
                Builtin::Nil => "nil".to_owned(),
                Builtin::Vector => {
                    let (x, y, z) = (self.input(n, "x"), self.input(n, "y"), self.input(n, "z"));
                    format!("vector.create({x}, {y}, {z})")
                }
                Builtin::Binary => {
                    let op = n.kind.trim_start_matches("op:");
                    let sym = catalog::OPERATORS
                        .iter()
                        .find(|o| o.0 == op)
                        .map_or("+", |o| o.1);
                    let (a, b) = (self.input(n, "a"), self.input(n, "b"));
                    format!("({a} {sym} {b})")
                }
                Builtin::Unary => {
                    let op = n.kind.trim_start_matches("op:");
                    let sym = catalog::UNARY
                        .iter()
                        .find(|o| o.0 == op)
                        .map_or("-", |o| o.1);
                    let a = self.input(n, "a");
                    format!("({sym}{a})")
                }
                Builtin::Select => {
                    let (c, a, b) = (
                        self.input(n, "condition"),
                        self.input(n, "a"),
                        self.input(n, "b"),
                    );
                    format!("(if {c} then {a} else {b})")
                }
                Builtin::CodeExpression => format!("({})", n.value("text").unwrap_or("nil")),
                _ => {
                    self.err(id, "this node's values come from its flow");
                    "nil".to_owned()
                }
            },
            _ => "nil".to_owned(),
        };
        if multi {
            // Several results: the one wanted.
            let k = outputs.iter().position(|p| p.name == out).unwrap_or(0) + 1;
            if k == 1 {
                format!("({expr})")
            } else {
                format!("(select({k}, {expr}))")
            }
        } else {
            expr
        }
    }

    /// A call node's call: `Owner.f(args)`, `target:m(args)`, `self:f(args)`…
    fn call_text(&mut self, n: &Node) -> String {
        let Some(def) = self.def(n) else {
            return "nil".to_owned();
        };
        let pins = n.pins().map(|p| p.inputs).unwrap_or_default();
        // What it's called on (`target:m()`, `target.f()`); elsewhere a pin named so is an
        // argument like the others (`Maths.move_towards(current, target, max_delta)`).
        let receiver = matches!(
            def.shape,
            Shape::Method { .. } | Shape::FieldCall { .. } | Shape::Builtin(Builtin::CallMethod)
        );
        let mut args: Vec<String> = Vec::new();
        let mut target = None;
        for p in &pins {
            if receiver && p.name == "target" {
                target = Some(self.input(n, "target"));
                continue;
            }
            args.push(self.input(n, &p.name));
        }
        // Trailing nils say nothing.
        while args.last().is_some_and(|a| a == "nil") {
            args.pop();
        }
        let args = args.join(", ");
        match &def.shape {
            Shape::Call { owner, name } => match owner {
                Some(o) => format!("{o}.{name}({args})"),
                None => format!("{name}({args})"),
            },
            Shape::Method { name } => {
                format!("{}:{name}({args})", paren(&target.unwrap_or_default()))
            }
            Shape::FieldCall { name } => {
                format!("{}.{name}({args})", paren(&target.unwrap_or_default()))
            }
            Shape::Builtin(Builtin::CallFunction) => {
                format!("self:{}({args})", identifier(n.value("name").unwrap_or("")))
            }
            Shape::Builtin(Builtin::CallAny) => {
                format!("{}({args})", n.value("name").unwrap_or("print").trim())
            }
            Shape::Builtin(Builtin::CallMethod) => format!(
                "{}:{}({args})",
                paren(&target.unwrap_or_default()),
                identifier(n.value("name").unwrap_or(""))
            ),
            _ => "nil".to_owned(),
        }
    }
}

/// `.name`, or `["name"]` when it isn't one.
fn field_access(name: &str) -> String {
    if identifier(name) == name && !luau_keyword(name) {
        format!(".{name}")
    } else {
        format!("[{name:?}]")
    }
}

fn luau_keyword(s: &str) -> bool {
    [
        "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "if", "in",
        "local", "nil", "not", "or", "repeat", "return", "then", "true", "until", "while",
    ]
    .contains(&s)
}

/// An expression ready to have `.x` or `:m()` after it: names, calls and fields as they
/// are, anything else in brackets.
fn paren(e: &str) -> String {
    if is_prefix(e) {
        e.to_owned()
    } else {
        format!("({e})")
    }
}

/// Whether an expression can have `.x`, `[k]` or `:m()` after it as it is: a name with
/// fields, indexes and calls after it, or something in brackets.
fn is_prefix(e: &str) -> bool {
    let mut chars = e.chars().peekable();
    let Some(&first) = chars.peek() else {
        return false;
    };
    if !(first.is_alphabetic() || first == '_' || first == '(') {
        return false;
    }
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for c in chars {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' | '`' => quote = Some(c),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            _ if depth > 0 => {}
            c if c.is_alphanumeric() || c == '_' || c == '.' || c == ':' => {}
            _ => return false,
        }
    }
    depth == 0 && quote.is_none()
}

/// The Luau a script file holds: a `.luau` as it is, a `.uscriptgraph` compiled (named after
/// its file).
pub fn source_of(path: &std::path::Path, bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("uscriptgraph"))
    {
        return Ok(bytes);
    }
    let text = String::from_utf8(bytes).map_err(|_| "not text".to_owned())?;
    let g = ScriptGraph::from_ron(&text)?;
    let name = path
        .file_stem()
        .map_or_else(|| "Script".to_owned(), |s| s.to_string_lossy().into_owned());
    g.compile(&name)
        .map(|c| c.code.into_bytes())
        .map_err(|errs| {
            errs.iter()
                .map(|e| match g.node(e.node) {
                    Some(n) => format!("{}: {}", n.title(), e.message),
                    None => e.message.clone(),
                })
                .collect::<Vec<_>>()
                .join("; ")
        })
}

#[cfg(test)]
mod tests;
