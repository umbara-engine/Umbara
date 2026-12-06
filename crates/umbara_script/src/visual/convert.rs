//! A Luau script turned into a graph, once: its fields, its functions as events (or
//! functions of its own), their statements as nodes in a flow and their expressions as the
//! nodes that make the values. What has no node (a function written inline, a table, a
//! `repeat` loop) is kept as code, as it was written, so nothing is lost; comments become
//! the notes of the nodes they were above. Types are read to pick typed nodes
//! (`self.transform.position` is Transform's getter), and are otherwise left behind.

use std::collections::{HashMap, HashSet};

use super::catalog::{OPERATORS, catalog};
use super::luau::{self, BinOp, Expr, ExprKind, Stat, StatKind, UnOp};
use super::{Field, Link, Node, ScriptGraph, layout};

/// A converted script, and how much of it was kept as code.
#[derive(Clone, Debug)]
pub struct Converted {
    pub graph: ScriptGraph,
    /// Statements and expressions kept as code (they had no node).
    pub as_code: usize,
}

/// A value for an input: written in it, or linked from a node's output.
enum Val {
    Text(String),
    Link(u32, String),
}

/// Where the conversion was, to go back to when part of a statement can't have nodes after
/// all (the nodes made for it go, and it's kept as code).
struct Snap {
    nodes: usize,
    links: usize,
    cur: Option<(u32, String)>,
    as_code: usize,
}

struct Conv<'a> {
    src: &'a str,
    g: ScriptGraph,
    fields: HashMap<String, String>,
    /// The script's own functions (called `self:name()`).
    functions: Vec<String>,
    /// The file's own locals, outside its functions (read by name).
    upvalues: HashSet<String>,
    /// The function's locals and their types.
    locals: HashMap<String, String>,
    /// Where the flow is: the output the next node follows.
    cur: Option<(u32, String)>,
    next: u32,
    as_code: usize,
}

/// The type a field's declaration gives it (`Entity`, `Range(…)`, `Prefab()`).
fn declared_type(name: &str) -> Option<&'static str> {
    Some(match name {
        "Entity" => "Entity",
        "Prefab" | "AudioClip" | "AnimationClip" | "DataFile" | "Material" | "Font"
        | "AnimatorController" => "Asset",
        "Color" => "vector",
        "Range" | "LayerMask" => "number",
        "Enum" => "string",
        "Curve" => "Curve",
        _ => return None,
    })
}

/// A type with its `?` taken off.
fn bare(t: &str) -> String {
    t.trim().trim_end_matches('?').trim().to_owned()
}

/// What a list of type `{ T }` holds.
fn item_type(t: &str) -> Option<String> {
    let t = bare(t);
    let inner = t.strip_prefix('{')?.strip_suffix('}')?.trim();
    (!inner.contains(':') && !inner.contains(',') && !inner.is_empty()).then(|| inner.to_owned())
}

/// Turns a script into a graph.
pub fn convert(src: &str) -> Result<Converted, String> {
    let block = luau::parse(src).map_err(|e| e.to_string())?;
    // The class: `local X = GameScript()`.
    let class = block
        .iter()
        .find_map(|s| match &s.kind {
            StatKind::Local { names, values }
                if names.len() == 1
                    && values.len() == 1
                    && matches!(&values[0].kind, ExprKind::Call(f, a)
                        if a.is_empty() && matches!(&f.kind, ExprKind::Name(n) if n == "GameScript")) =>
            {
                Some(names[0].name.clone())
            }
            _ => None,
        })
        .ok_or("it isn't a game script (it has no `local X = GameScript()`)")?;
    let mut c = Conv {
        src,
        g: ScriptGraph {
            class: class.clone(),
            ..ScriptGraph::default()
        },
        fields: HashMap::new(),
        functions: Vec::new(),
        upvalues: HashSet::new(),
        locals: HashMap::new(),
        cur: None,
        next: 1,
        as_code: 0,
    };
    // The script's functions and the file's locals, first (they can be used before they're
    // declared, from a function).
    for s in &block {
        match &s.kind {
            StatKind::Function {
                local: false, name, ..
            } if name.path.len() == 1 && name.path[0] == class => {
                if let Some(m) = &name.method
                    && !catalog().is_event(m)
                {
                    c.functions.push(m.clone());
                }
            }
            StatKind::Function {
                local: true, name, ..
            } => {
                c.upvalues.insert(name.path[0].clone());
            }
            StatKind::Local { names, .. } => {
                for n in names {
                    if n.name != class {
                        c.upvalues.insert(n.name.clone());
                    }
                }
            }
            _ => {}
        }
    }
    let mut before_class = true;
    let mut header = Vec::new();
    let mut after = Vec::new();
    for s in &block {
        let is_class = matches!(&s.kind, StatKind::Local { names, .. }
            if before_class && names.len() == 1 && names[0].name == class);
        if is_class {
            before_class = false;
            // What the file says about itself, above its class.
            let notes: String = s
                .comments
                .iter()
                .filter(|c| !c.starts_with('!'))
                .map(|c| format!("-- {}\n", c.trim_start()))
                .collect();
            if !notes.is_empty() {
                header.push(notes.trim_end().to_owned());
            }
            continue;
        }
        match &s.kind {
            StatKind::Assign { targets, values }
                if !before_class
                    && targets.len() == 1
                    && values.len() == 1
                    && matches!(&targets[0].kind, ExprKind::Field(b, _)
                        if matches!(&b.kind, ExprKind::Name(n) if *n == class)) =>
            {
                let ExprKind::Field(_, f) = &targets[0].kind else {
                    continue;
                };
                let ty = c.field_type(&values[0]);
                c.fields.insert(f.clone(), ty.clone());
                c.g.fields.push(Field {
                    name: f.clone(),
                    ty,
                    default: c.text(values[0].span),
                });
            }
            StatKind::Function {
                local: false,
                name,
                params,
                vararg: false,
                body,
            } if name.path.len() == 1 && name.path[0] == class => {
                let Some(m) = &name.method else {
                    after.push(c.with_comments(s));
                    continue;
                };
                c.function(m, params, body, &s.comments);
            }
            StatKind::Return(v)
                if v.len() == 1 && matches!(&v[0].kind, ExprKind::Name(n) if *n == class) => {}
            _ => {
                let text = c.with_comments(s);
                if before_class {
                    header.push(text);
                } else {
                    after.push(text);
                }
            }
        }
    }
    c.g.header = header.join("\n");
    c.g.after = after.join("\n");
    layout::arrange(&mut c.g);
    Ok(Converted {
        graph: c.g,
        as_code: c.as_code,
    })
}

impl<'a> Conv<'a> {
    fn text(&self, s: luau::Span) -> String {
        self.src[s.start..s.end].to_owned()
    }

    /// A statement's text, the comments above it and all.
    fn with_comments(&self, s: &Stat) -> String {
        let comments: String = s
            .comments
            .iter()
            .filter(|c| !c.starts_with('!'))
            .map(|c| format!("-- {}\n", c.trim_start()))
            .collect();
        format!("{comments}{}", self.text(s.span))
    }

    /// A field's type, from its declaration.
    fn field_type(&self, e: &Expr) -> String {
        match &e.kind {
            ExprKind::Cast(_, t) => t.clone(),
            ExprKind::Name(n) => declared_type(n).map_or_else(|| "any".to_owned(), str::to_owned),
            ExprKind::Call(f, args) => match &f.kind {
                ExprKind::Name(n) if n == "Field" => args
                    .first()
                    .map_or_else(|| "any".to_owned(), |a| self.field_type(a)),
                ExprKind::Name(n) if n == "List" => args.first().map_or_else(
                    || "{ any }".to_owned(),
                    |a| format!("{{ {} }}", self.field_type(a)),
                ),
                ExprKind::Name(n) => {
                    declared_type(n).map_or_else(|| "any".to_owned(), str::to_owned)
                }
                _ => self.type_of(e).unwrap_or_else(|| "any".to_owned()),
            },
            _ => self.type_of(e).unwrap_or_else(|| "any".to_owned()),
        }
    }

    /// What type an expression has, where it can be told.
    fn type_of(&self, e: &Expr) -> Option<String> {
        let c = catalog();
        match &e.kind {
            ExprKind::Number(_) => Some("number".to_owned()),
            ExprKind::Str(_) => Some("string".to_owned()),
            ExprKind::Bool(_) => Some("boolean".to_owned()),
            ExprKind::Paren(x) => self.type_of(x),
            ExprKind::Cast(_, t) => Some(t.clone()),
            ExprKind::Name(n) if n == "self" => Some("GameScript".to_owned()),
            ExprKind::Name(n) => self.locals.get(n).cloned().filter(|t| t != "any"),
            ExprKind::Field(b, f) => {
                if let ExprKind::Name(n) = &b.kind {
                    if n == "self" {
                        if let Some(t) = self.fields.get(f) {
                            return Some(t.clone());
                        }
                        return c
                            .get(&format!("get:self.{f}"))
                            .map(|d| d.outputs[0].ty.clone());
                    }
                    if self.is_global(n)
                        && let Some(d) = c.get(&format!("get:{n}.{f}"))
                    {
                        return Some(d.outputs[0].ty.clone());
                    }
                }
                let t = bare(&self.type_of(b)?);
                c.get(&format!("get:{t}.{f}"))
                    .map(|d| d.outputs[0].ty.clone())
            }
            ExprKind::Index(b, _) => item_type(&self.type_of(b)?),
            ExprKind::Call(f, _) => {
                let key = self.call_key(f)?;
                c.get(&key)
                    .and_then(|d| d.outputs.first())
                    .map(|p| p.ty.clone())
            }
            ExprKind::Method(b, m, _) => {
                let t = bare(&self.type_of(b)?);
                c.get(&format!("method:{t}.{m}"))
                    .and_then(|d| d.outputs.first())
                    .map(|p| p.ty.clone())
            }
            ExprKind::Binary(op, a, b) => match op {
                BinOp::Concat => Some("string".to_owned()),
                BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                    Some("boolean".to_owned())
                }
                BinOp::And | BinOp::Or => None,
                _ => {
                    let (ta, tb) = (self.type_of(a), self.type_of(b));
                    if ta.as_deref() == Some("vector") || tb.as_deref() == Some("vector") {
                        Some("vector".to_owned())
                    } else if ta.as_deref() == Some("number") && tb.as_deref() == Some("number") {
                        Some("number".to_owned())
                    } else {
                        None
                    }
                }
            },
            ExprKind::Unary(UnOp::Not, _) => Some("boolean".to_owned()),
            ExprKind::Unary(UnOp::Len, _) => Some("number".to_owned()),
            ExprKind::Unary(UnOp::Neg, a) => self.type_of(a),
            _ => None,
        }
    }

    /// A name that's none of the script's (a library, the engine's API).
    fn is_global(&self, n: &str) -> bool {
        n != "self" && !self.locals.contains_key(n) && !self.upvalues.contains(n)
    }

    /// The catalog's key for calling this (`call:Physics.raycast`, `call:print`), if any.
    fn call_key(&self, f: &Expr) -> Option<String> {
        let key = match &f.kind {
            ExprKind::Field(b, name) => match &b.kind {
                ExprKind::Name(t) if self.is_global(t) => format!("call:{t}.{name}"),
                _ => return None,
            },
            ExprKind::Name(n) if self.is_global(n) => format!("call:{n}"),
            _ => return None,
        };
        catalog().get(&key).map(|_| key)
    }

    /// Whether working this out does things (its nodes would go in the flow).
    fn does_things(&self, e: &Expr) -> bool {
        let c = catalog();
        match &e.kind {
            ExprKind::Call(f, args) => {
                let exec = match self.call_key(f) {
                    Some(k) => c.get(&k).is_some_and(|d| d.exec),
                    None => true,
                };
                exec || args.iter().any(|a| self.does_things(a))
            }
            ExprKind::Method(b, m, args) => {
                let exec = match self.type_of(b).map(|t| bare(&t)) {
                    Some(t) => c.get(&format!("method:{t}.{m}")).is_none_or(|d| d.exec),
                    None => true,
                };
                exec || self.does_things(b) || args.iter().any(|a| self.does_things(a))
            }
            ExprKind::Field(b, _)
            | ExprKind::Paren(b)
            | ExprKind::Cast(b, _)
            | ExprKind::Unary(_, b) => self.does_things(b),
            ExprKind::Index(a, b) | ExprKind::Binary(_, a, b) => {
                self.does_things(a) || self.does_things(b)
            }
            ExprKind::IfElse(arms, o) => {
                arms.iter()
                    .any(|(a, b)| self.does_things(a) || self.does_things(b))
                    || self.does_things(o)
            }
            // A function written inline, a table: what's in it may do things, but making it
            // doesn't.
            _ => false,
        }
    }

    fn snap(&self) -> Snap {
        Snap {
            nodes: self.g.nodes.len(),
            links: self.g.links.len(),
            cur: self.cur.clone(),
            as_code: self.as_code,
        }
    }

    fn restore(&mut self, s: Snap) {
        self.g.nodes.truncate(s.nodes);
        self.g.links.truncate(s.links);
        self.cur = s.cur;
        self.as_code = s.as_code;
    }

    fn node(&self, id: u32) -> Option<&Node> {
        // Nodes are added in order of their ids: the newest are at the end.
        self.g.nodes.iter().rev().find(|n| n.id == id)
    }

    fn add(&mut self, kind: &str) -> u32 {
        let id = self.next;
        self.next += 1;
        self.g.nodes.push(Node {
            id,
            kind: kind.to_owned(),
            ..Node::default()
        });
        id
    }

    fn set(&mut self, id: u32, key: &str, value: impl Into<String>) {
        if let Some(n) = self.g.nodes.iter_mut().rev().find(|n| n.id == id) {
            n.values.insert(key.to_owned(), value.into());
        }
    }

    fn link(&mut self, from: u32, out: &str, to: u32, input: &str) {
        self.g.links.push(Link {
            from,
            out: out.to_owned(),
            to,
            input: input.to_owned(),
        });
    }

    /// Puts a node that does something in the flow, after what's there.
    fn flow(&mut self, id: u32) {
        if let Some((from, out)) = self.cur.take() {
            self.link(from, &out, id, "in");
        }
        self.cur = Some((id, "out".to_owned()));
    }

    fn feed(&mut self, id: u32, input: &str, v: Val) {
        match v {
            Val::Text(t) => self.set(id, input, t),
            Val::Link(from, out) => self.link(from, &out, id, input),
        }
    }

    /// The first output of a node (the value a call gives).
    fn first_out(&self, id: u32) -> String {
        self.node(id)
            .and_then(Node::pins)
            .and_then(|p| p.outputs.first().map(|o| o.name.clone()))
            .unwrap_or_else(|| "result".to_owned())
    }

    /// An expression as code, as written.
    fn code_value(&mut self, e: &Expr) -> Val {
        self.as_code += 1;
        let id = self.add("expr");
        let t = self.text(e.span);
        self.set(id, "text", t);
        Val::Link(id, "value".to_owned())
    }

    fn is_literal(e: &Expr) -> bool {
        match &e.kind {
            ExprKind::Nil | ExprKind::Bool(_) | ExprKind::Number(_) | ExprKind::Str(_) => true,
            ExprKind::Unary(UnOp::Neg, x) => matches!(x.kind, ExprKind::Number(_)),
            ExprKind::Cast(x, _) | ExprKind::Paren(x) => Self::is_literal(x),
            _ => false,
        }
    }

    /// An expression's value. `may_do`: nodes that do things can go in the flow here (it's
    /// worked out once, where the flow is); otherwise such an expression is kept as code.
    fn value(&mut self, e: &Expr, may_do: bool) -> Val {
        if !may_do && self.does_things(e) {
            return self.code_value(e);
        }
        if Self::is_literal(e) {
            let mut x = e;
            while let ExprKind::Cast(inner, _) | ExprKind::Paren(inner) = &x.kind {
                x = inner;
            }
            return Val::Text(self.text(x.span));
        }
        if matches!(e.kind, ExprKind::Other)
            && self.text(e.span).replace(char::is_whitespace, "") == "{}"
        {
            return Val::Text("{}".to_owned());
        }
        let c = catalog();
        match &e.kind {
            ExprKind::Paren(x) | ExprKind::Cast(x, _) => self.value(x, may_do),
            ExprKind::Name(n) if n == "self" => {
                let id = self.add("self");
                Val::Link(id, "self".to_owned())
            }
            ExprKind::Name(n) if !self.is_global(n) => {
                let id = self.add("getlocal");
                self.set(id, "name", n.clone());
                if let Some(t) = self.locals.get(n).cloned().filter(|t| t != "any") {
                    self.set(id, "type", t);
                }
                Val::Link(id, "value".to_owned())
            }
            ExprKind::Field(b, f) => {
                if let ExprKind::Name(n) = &b.kind {
                    if n == "self" {
                        let key = format!("get:self.{f}");
                        if !self.fields.contains_key(f) && c.get(&key).is_some() {
                            let id = self.add(&key);
                            return Val::Link(id, f.clone());
                        }
                        // A field, or something the script keeps in itself.
                        let id = self.add("getfield");
                        self.set(id, "name", f.clone());
                        if let Some(t) = self.fields.get(f).cloned().filter(|t| t != "any") {
                            self.set(id, "type", t);
                        }
                        return Val::Link(id, "value".to_owned());
                    }
                    if self.is_global(n) {
                        let key = format!("get:{n}.{f}");
                        if c.get(&key).is_some() {
                            let id = self.add(&key);
                            return Val::Link(id, f.clone());
                        }
                        // A global's field with no node: as written.
                        return self.code_value(e);
                    }
                }
                if let Some(t) = self.type_of(b).map(|t| bare(&t)) {
                    let key = format!("get:{t}.{f}");
                    if c.get(&key).is_some() {
                        let target = self.value(b, may_do);
                        let id = self.add(&key);
                        self.feed(id, "target", target);
                        return Val::Link(id, f.clone());
                    }
                }
                let target = self.value(b, may_do);
                let id = self.add("getin");
                self.feed(id, "target", target);
                self.set(id, "name", f.clone());
                Val::Link(id, "value".to_owned())
            }
            ExprKind::Index(b, k) => {
                let target = self.value(b, may_do);
                let key = self.value(k, may_do);
                let id = self.add("getindex");
                self.feed(id, "target", target);
                self.feed(id, "key", key);
                Val::Link(id, "value".to_owned())
            }
            ExprKind::Call(f, args) => {
                let snap = self.snap();
                match self.call(f, args, may_do) {
                    Some(id) => Val::Link(id, self.first_out(id)),
                    None => {
                        self.restore(snap);
                        self.code_value(e)
                    }
                }
            }
            ExprKind::Method(b, m, args) => {
                let snap = self.snap();
                match self.method(b, m, args, may_do) {
                    Some(id) => Val::Link(id, self.first_out(id)),
                    None => {
                        self.restore(snap);
                        self.code_value(e)
                    }
                }
            }
            ExprKind::Binary(op, a, b) => {
                // `and` and `or` don't work out their right side when the left decides.
                if matches!(op, BinOp::And | BinOp::Or) && self.does_things(b) {
                    return self.code_value(e);
                }
                let key = OPERATORS
                    .iter()
                    .find(|o| o.1 == op.symbol())
                    .map_or("add", |o| o.0);
                let va = self.value(a, may_do);
                let vb = self.value(b, may_do);
                let id = self.add(&format!("op:{key}"));
                self.feed(id, "a", va);
                self.feed(id, "b", vb);
                Val::Link(id, "result".to_owned())
            }
            ExprKind::Unary(op, a) => {
                let key = match op {
                    UnOp::Not => "not",
                    UnOp::Neg => "neg",
                    UnOp::Len => "len",
                };
                let va = self.value(a, may_do);
                let id = self.add(&format!("op:{key}"));
                self.feed(id, "a", va);
                Val::Link(id, "result".to_owned())
            }
            ExprKind::IfElse(arms, otherwise) if arms.len() == 1 => {
                // Only one side is worked out: neither may do things.
                if self.does_things(&arms[0].1) || self.does_things(otherwise) {
                    return self.code_value(e);
                }
                let cnd = self.value(&arms[0].0, may_do);
                let a = self.value(&arms[0].1, false);
                let b = self.value(otherwise, false);
                let id = self.add("select");
                self.feed(id, "condition", cnd);
                self.feed(id, "a", a);
                self.feed(id, "b", b);
                Val::Link(id, "result".to_owned())
            }
            _ => self.code_value(e),
        }
    }

    /// Feeds a call's arguments into its inputs (named, then `arg1`… of a variadic one).
    fn feed_args(&mut self, id: u32, names: &[String], variadic: bool, vals: Vec<Val>) {
        if variadic {
            let fixed = names.len().saturating_sub(1);
            self.set(
                id,
                "count",
                vals.len().saturating_sub(fixed).max(1).to_string(),
            );
            for (k, v) in vals.into_iter().enumerate() {
                let pin = if k < fixed {
                    names[k].clone()
                } else {
                    format!("arg{}", k - fixed + 1)
                };
                self.feed(id, &pin, v);
            }
        } else {
            for (v, n) in vals.into_iter().zip(names) {
                self.feed(id, n, v);
            }
        }
    }

    /// Arguments fed by count (`arg1`…).
    fn feed_numbered(&mut self, id: u32, vals: Vec<Val>) {
        self.set(id, "count", vals.len().to_string());
        for (k, v) in vals.into_iter().enumerate() {
            self.feed(id, &format!("arg{}", k + 1), v);
        }
    }

    fn args(&mut self, args: &[Expr], may_do: bool) -> Vec<Val> {
        args.iter().map(|a| self.value(a, may_do)).collect()
    }

    /// A call's node (in the flow if it does things): `None` if it can't have one.
    fn call(&mut self, f: &Expr, args: &[Expr], may_do: bool) -> Option<u32> {
        if args.iter().any(|a| matches!(a.kind, ExprKind::Vararg)) {
            return None;
        }
        let c = catalog();
        if let Some(key) = self.call_key(f) {
            let def = c.get(&key)?;
            let names: Vec<String> = def.inputs.iter().map(|p| p.name.clone()).collect();
            if !def.variadic && args.len() > names.len() {
                return None;
            }
            let vals = self.args(args, may_do);
            let id = self.add(&key);
            self.feed_args(id, &names, def.variadic, vals);
            if def.exec {
                self.flow(id);
            }
            return Some(id);
        }
        // A function with no node: called by its name (it does things, for all we know).
        let named = match &f.kind {
            ExprKind::Name(_) => true,
            ExprKind::Field(b, _) => matches!(b.kind, ExprKind::Name(_)),
            _ => false,
        };
        if !named || !may_do {
            return None;
        }
        let vals = self.args(args, may_do);
        let id = self.add("callany");
        let name = self.text(f.span);
        self.set(id, "name", name);
        self.feed_numbered(id, vals);
        self.flow(id);
        Some(id)
    }

    fn method(&mut self, b: &Expr, m: &str, args: &[Expr], may_do: bool) -> Option<u32> {
        if args.iter().any(|a| matches!(a.kind, ExprKind::Vararg)) {
            return None;
        }
        let c = catalog();
        if matches!(&b.kind, ExprKind::Name(n) if n == "self")
            && self.functions.iter().any(|f| f == m)
        {
            if !may_do {
                return None;
            }
            let vals = self.args(args, may_do);
            let id = self.add("callfunction");
            self.set(id, "name", m);
            self.feed_numbered(id, vals);
            self.flow(id);
            return Some(id);
        }
        if let Some(t) = self.type_of(b).map(|t| bare(&t))
            && let Some(def) = c.get(&format!("method:{t}.{m}"))
        {
            let names: Vec<String> = def.inputs.iter().skip(1).map(|p| p.name.clone()).collect();
            if (def.exec && !may_do) || (!def.variadic && args.len() > names.len()) {
                return None;
            }
            let target = self.value(b, may_do);
            let vals = self.args(args, may_do);
            let id = self.add(&def.key);
            self.feed(id, "target", target);
            self.feed_args(id, &names, def.variadic, vals);
            if def.exec {
                self.flow(id);
            }
            return Some(id);
        }
        if !may_do {
            return None;
        }
        let target = self.value(b, may_do);
        let vals = self.args(args, may_do);
        let id = self.add("callmethod");
        self.feed(id, "target", target);
        self.set(id, "name", m);
        self.feed_numbered(id, vals);
        self.flow(id);
        Some(id)
    }

    /// A function of the script: an event, or one of its own.
    fn function(
        &mut self,
        name: &str,
        params: &[luau::Binding],
        body: &[Stat],
        comments: &[String],
    ) {
        self.locals.clear();
        let c = catalog();
        let id = if c.is_event(name) {
            let id = self.add(&format!("event:{name}"));
            let declared: Vec<(String, String)> = c
                .get(&format!("event:{name}"))
                .map(|d| {
                    d.outputs
                        .iter()
                        .map(|p| (p.name.clone(), p.ty.clone()))
                        .collect()
                })
                .unwrap_or_default();
            // Its parameters named otherwise than the API's.
            if params.iter().zip(&declared).any(|(p, (d, _))| p.name != *d) {
                let given: Vec<String> = params.iter().map(|p| p.name.clone()).collect();
                self.set(id, "params", given.join(", "));
            }
            for (k, p) in params.iter().enumerate() {
                let t =
                    p.ty.clone()
                        .or_else(|| declared.get(k).map(|d| d.1.clone()))
                        .unwrap_or_else(|| "any".to_owned());
                self.locals.insert(p.name.clone(), t);
            }
            id
        } else {
            let id = self.add("function");
            self.set(id, "name", name);
            let ps: Vec<String> = params
                .iter()
                .map(|p| match &p.ty {
                    Some(t) => format!("{}: {t}", p.name),
                    None => p.name.clone(),
                })
                .collect();
            self.set(id, "params", ps.join(", "));
            for p in params {
                self.locals.insert(
                    p.name.clone(),
                    p.ty.clone().unwrap_or_else(|| "any".to_owned()),
                );
            }
            id
        };
        self.note(id, comments);
        self.cur = Some((id, "out".to_owned()));
        self.block(body);
        self.cur = None;
    }

    /// Comments as a node's note.
    fn note(&mut self, id: u32, comments: &[String]) {
        let text = comments
            .iter()
            .filter(|c| !c.starts_with('!'))
            .map(|c| c.strip_prefix(' ').unwrap_or(c))
            .collect::<Vec<_>>()
            .join("\n");
        if !text.is_empty()
            && let Some(n) = self.g.nodes.iter_mut().rev().find(|n| n.id == id)
        {
            n.comment = text;
        }
    }

    fn block(&mut self, stats: &[Stat]) {
        for s in stats {
            if self.cur.is_none() {
                // After a return, a break: nothing runs.
                break;
            }
            let before = self.g.nodes.len();
            self.stat(s);
            // The statement's comments go on the first of its nodes in the flow.
            if !s.comments.is_empty() && before < self.g.nodes.len() {
                let made: Vec<(u32, bool)> = self.g.nodes[before..]
                    .iter()
                    .map(|n| (n.id, n.pins().is_some_and(|p| p.flow_in)))
                    .collect();
                if let Some(&(id, _)) = made.iter().find(|m| m.1).or(made.first()) {
                    self.note(id, &s.comments);
                }
            }
        }
    }

    /// A statement as code, as written.
    fn code(&mut self, s: &Stat) {
        self.as_code += 1;
        let id = self.add("code");
        let t = self.text(s.span);
        self.set(id, "text", t);
        self.flow(id);
    }

    /// A function's local (named), with its type when it's known.
    fn local(&mut self, name: &str, ty: Option<String>) {
        self.locals
            .insert(name.to_owned(), ty.unwrap_or_else(|| "any".to_owned()));
    }

    fn set_local(&mut self, name: &str, v: Val) {
        let id = self.add("setlocal");
        self.set(id, "name", name);
        if let Some(t) = self.locals.get(name).cloned().filter(|t| t != "any") {
            self.set(id, "type", t);
        }
        self.feed(id, "value", v);
        self.flow(id);
    }

    fn stat(&mut self, s: &Stat) {
        match &s.kind {
            StatKind::Local { names, values } => self.local_stat(s, names, values),
            StatKind::Assign { targets, values } if targets.len() == 1 && values.len() == 1 => {
                self.assign(s, &targets[0], &values[0]);
            }
            StatKind::Compound { op, target, value } => {
                if self.does_things(target) {
                    return self.code(s);
                }
                let sum = Expr {
                    kind: ExprKind::Binary(*op, Box::new(target.clone()), Box::new(value.clone())),
                    span: s.span,
                };
                self.assign(s, target, &sum);
            }
            StatKind::Call(e) => {
                if !self.does_things(e) {
                    return self.code(s);
                }
                let snap = self.snap();
                let exec = match self.value(e, true) {
                    Val::Link(id, _) => self
                        .node(id)
                        .and_then(|n| catalog().get(&n.kind))
                        .is_some_and(|d| d.exec),
                    Val::Text(_) => false,
                };
                if !exec {
                    self.restore(snap);
                    self.code(s);
                }
            }
            StatKind::If {
                branches,
                otherwise,
            } => self.branch(branches, otherwise.as_deref()),
            StatKind::While(cond, body) => {
                // Worked out at each turn: it can't do things (they'd be done once).
                let c = self.value(cond, false);
                let id = self.add("while");
                self.feed(id, "condition", c);
                self.flow(id);
                self.cur = Some((id, "body".to_owned()));
                self.block(body);
                self.cur = Some((id, "done".to_owned()));
            }
            StatKind::NumFor {
                var,
                start,
                end,
                step,
                body,
            } => {
                let a = self.value(start, true);
                let b = self.value(end, true);
                let st = step.as_ref().map(|x| self.value(x, true));
                let id = self.add("for");
                self.feed(id, "first", a);
                self.feed(id, "last", b);
                if let Some(st) = st {
                    self.feed(id, "step", st);
                }
                self.set(id, "var", var.name.clone());
                self.local(&var.name, Some("number".to_owned()));
                self.flow(id);
                self.cur = Some((id, "body".to_owned()));
                self.block(body);
                self.cur = Some((id, "done".to_owned()));
            }
            StatKind::GenFor { vars, exprs, body } if exprs.len() == 1 && vars.len() <= 2 => {
                // `ipairs(t)` and `pairs(t)` go through t as it is.
                let list = match &exprs[0].kind {
                    ExprKind::Call(f, a)
                        if a.len() == 1
                            && matches!(&f.kind, ExprKind::Name(n)
                                if (n == "ipairs" || n == "pairs") && self.is_global(n)) =>
                    {
                        &a[0]
                    }
                    _ => &exprs[0],
                };
                let item = self.type_of(list).and_then(|t| item_type(&t));
                let l = self.value(list, true);
                let id = self.add("foreach");
                self.feed(id, "list", l);
                self.set(id, "key", vars[0].name.clone());
                let key_ty = vars[0]
                    .ty
                    .clone()
                    .or_else(|| item.as_ref().map(|_| "number".to_owned()));
                self.local(&vars[0].name, key_ty);
                if let Some(v) = vars.get(1) {
                    self.set(id, "value", v.name.clone());
                    self.local(&v.name, v.ty.clone().or(item));
                }
                self.flow(id);
                self.cur = Some((id, "body".to_owned()));
                self.block(body);
                self.cur = Some((id, "done".to_owned()));
            }
            StatKind::Do(body) => self.block(body),
            StatKind::Return(values) => {
                if values.iter().any(|v| matches!(v.kind, ExprKind::Vararg)) {
                    self.code(s);
                    self.cur = None;
                    return;
                }
                let vals: Vec<Val> = values.iter().map(|v| self.value(v, true)).collect();
                let id = self.add("return");
                self.set(id, "count", vals.len().to_string());
                for (k, v) in vals.into_iter().enumerate() {
                    self.feed(id, &format!("value{}", k + 1), v);
                }
                self.flow(id);
                self.cur = None;
            }
            StatKind::Break => {
                let id = self.add("break");
                self.flow(id);
                self.cur = None;
            }
            StatKind::Continue => {
                let id = self.add("continue");
                self.flow(id);
                self.cur = None;
            }
            StatKind::Type => {}
            _ => self.code(s),
        }
    }

    fn local_stat(&mut self, s: &Stat, names: &[luau::Binding], values: &[Expr]) {
        if values.is_empty() {
            for n in names {
                self.local(&n.name, n.ty.clone());
                self.set_local(&n.name, Val::Text("nil".to_owned()));
            }
            return;
        }
        if names.len() == values.len() {
            // Typed before they're set (a value can read the local it shadows).
            let types: Vec<Option<String>> = names
                .iter()
                .zip(values)
                .map(|(n, e)| n.ty.clone().or_else(|| self.type_of(e)))
                .collect();
            let vals: Vec<Val> = values.iter().map(|v| self.value(v, true)).collect();
            for ((n, v), t) in names.iter().zip(vals).zip(types) {
                self.local(&n.name, t);
                self.set_local(&n.name, v);
            }
            return;
        }
        if values.len() == 1 && matches!(values[0].kind, ExprKind::Call(..) | ExprKind::Method(..))
        {
            // `local a, b = f()`: its results, one each.
            let snap = self.snap();
            if let Val::Link(id, _) = self.value(&values[0], true)
                && let Some(n) = self.node(id)
                && n.kind != "expr"
                && let Some(pins) = n.pins()
                && pins.outputs.len() >= names.len()
            {
                for (n, out) in names.iter().zip(pins.outputs) {
                    self.local(&n.name, n.ty.clone().or(Some(out.ty)));
                    self.set_local(&n.name, Val::Link(id, out.name));
                }
                return;
            }
            self.restore(snap);
        }
        self.code(s);
        for n in names {
            self.local(&n.name, n.ty.clone());
        }
    }

    fn branch(&mut self, branches: &[(Expr, Vec<Stat>)], otherwise: Option<&[Stat]>) {
        let Some(((cond, body), rest)) = branches.split_first() else {
            return;
        };
        let c = self.value(cond, true);
        let id = self.add("branch");
        self.feed(id, "condition", c);
        self.flow(id);
        self.cur = Some((id, "true".to_owned()));
        self.block(body);
        if !rest.is_empty() || otherwise.is_some_and(|o| !o.is_empty()) {
            self.cur = Some((id, "false".to_owned()));
            if rest.is_empty() {
                if let Some(o) = otherwise {
                    self.block(o);
                }
            } else {
                // `elseif`: a branch on the other way.
                self.branch(rest, otherwise);
            }
        }
        self.cur = Some((id, "done".to_owned()));
    }

    fn assign(&mut self, s: &Stat, target: &Expr, value: &Expr) {
        let c = catalog();
        match &target.kind {
            ExprKind::Name(n) if self.locals.contains_key(n) => {
                let v = self.value(value, true);
                self.set_local(n, v);
            }
            ExprKind::Field(b, f) => {
                if let ExprKind::Name(n) = &b.kind {
                    if n == "self" {
                        let key = format!("set:self.{f}");
                        let v = self.value(value, true);
                        if !self.fields.contains_key(f) && c.get(&key).is_some() {
                            let id = self.add(&key);
                            self.feed(id, f, v);
                            self.flow(id);
                            return;
                        }
                        let id = self.add("setfield");
                        self.set(id, "name", f.clone());
                        if let Some(t) = self.fields.get(f).cloned().filter(|t| t != "any") {
                            self.set(id, "type", t);
                        }
                        self.feed(id, "value", v);
                        self.flow(id);
                        return;
                    }
                    if self.is_global(n) {
                        let key = format!("set:{n}.{f}");
                        if c.get(&key).is_none() {
                            return self.code(s);
                        }
                        let v = self.value(value, true);
                        let id = self.add(&key);
                        self.feed(id, f, v);
                        self.flow(id);
                        return;
                    }
                }
                if let Some(t) = self.type_of(b).map(|t| bare(&t)) {
                    let key = format!("set:{t}.{f}");
                    if c.get(&key).is_some() {
                        let tv = self.value(b, true);
                        let v = self.value(value, true);
                        let id = self.add(&key);
                        self.feed(id, "target", tv);
                        self.feed(id, f, v);
                        self.flow(id);
                        return;
                    }
                }
                let tv = self.value(b, true);
                let v = self.value(value, true);
                let id = self.add("setin");
                self.feed(id, "target", tv);
                self.set(id, "name", f.clone());
                self.feed(id, "value", v);
                self.flow(id);
            }
            ExprKind::Index(b, k) => {
                let tv = self.value(b, true);
                let kv = self.value(k, true);
                let v = self.value(value, true);
                let id = self.add("setindex");
                self.feed(id, "target", tv);
                self.feed(id, "key", kv);
                self.feed(id, "value", v);
                self.flow(id);
            }
            _ => self.code(s),
        }
    }
}
