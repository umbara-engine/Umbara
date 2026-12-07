//! The nodes a visual script can use. Most are read from the API's declarations
//! (`umbara.d.luau`): a node for every function of `Physics`, `Scene`…, for every method of
//! `Transform`, `Entity`…, a getter and a setter for every property, and an event for every
//! function a script can have (`update`, `on_collision_enter`…). Luau's own library (maths,
//! vectors, strings, tables) is declared the same way below; flow (branches, loops),
//! operators, variables and code are written out here.

use std::collections::HashMap;
use std::sync::OnceLock;

/// A pin's type, as Luau writes it (`number`, `vector`, `Entity?`, `{ Entity }`, `any`).
pub type Ty = String;

#[derive(Clone, Debug, PartialEq)]
pub struct Pin {
    pub name: String,
    pub ty: Ty,
    /// It can be left empty (an optional argument).
    pub optional: bool,
}

impl Pin {
    fn new(name: &str, ty: &str) -> Pin {
        let optional = ty.ends_with('?');
        Pin {
            name: name.to_owned(),
            ty: ty.to_owned(),
            optional,
        }
    }
}

/// How a node is written in Luau.
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    /// `Owner.name(args)`, or `name(args)` when there's no owner.
    Call { owner: Option<String>, name: String },
    /// `target:name(args)` (`target` its first input).
    Method { name: String },
    /// `target.name(args)` (a function in a table: `player.read("Move")`).
    FieldCall { name: String },
    /// `Owner.name` / `target.name` / `self.name` (GameScript's own).
    Get { owner: Owner, name: String },
    /// `… = value` (`value` its last input).
    Set { owner: Owner, name: String },
    /// `function Script:name(params)`.
    Event { name: String },
    /// Written by the compiler, one by one.
    Builtin(Builtin),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Owner {
    /// A global table: `Physics`, `Time`.
    Table(String),
    /// The node's first input (`target`).
    Target,
    /// The script itself: `self.entity`.
    SelfScript,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Builtin {
    Branch,
    Sequence,
    For,
    ForEach,
    While,
    Break,
    Continue,
    Return,
    /// A function of the script's own (`function Script:name(params)`).
    Function,
    /// Calls one: `self:name(args)`.
    CallFunction,
    /// Any function by its name (`helper(args)`, `math.floor`): what has no node of its own.
    CallAny,
    /// Any method by its name (`target:name(args)`).
    CallMethod,
    /// The script's fields (shown in the Inspector): `self.name`.
    GetField,
    SetField,
    /// The function's locals (and its parameters, and loop variables).
    GetLocal,
    SetLocal,
    /// A value by its name in anything: `target.name`, `target[key]`.
    GetIn,
    SetIn,
    GetIndex,
    SetIndex,
    /// `self`.
    SelfRef,
    Number,
    Str,
    Bool,
    Nil,
    Vector,
    /// `a + b`…: the operator is the node's `op` value.
    Binary,
    Unary,
    /// `if c then a else b`.
    Select,
    /// Luau as text: a statement (in the flow) or an expression.
    CodeStatement,
    CodeExpression,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NodeDef {
    /// What a graph's file calls it: `call:Physics.raycast`, `method:Transform.rotate`,
    /// `get:Transform.position`, `event:update`, `branch`…
    pub key: String,
    pub title: String,
    pub category: String,
    pub doc: String,
    /// It runs in the flow (an exec input and output), rather than making values when
    /// they're needed.
    pub exec: bool,
    pub inputs: Vec<Pin>,
    pub outputs: Vec<Pin>,
    /// Its last input can be given any number of times (`print(...)`).
    pub variadic: bool,
    /// The flows it leads on to (an exec node's is `out`).
    pub flows: Vec<String>,
    pub shape: Shape,
}

/// Luau's own library, declared as the engine's API is.
const LIBRARY: &str = r#"
declare math: {
	-- The absolute value: `x` without its sign.
	abs: (x: number) -> number,
	-- `x` rounded down to a whole number.
	floor: (x: number) -> number,
	-- `x` rounded up to a whole number.
	ceil: (x: number) -> number,
	-- `x` rounded to the nearest whole number (halves away from 0).
	round: (x: number) -> number,
	-- The square root.
	sqrt: (x: number) -> number,
	-- The sine of an angle in radians.
	sin: (x: number) -> number,
	-- The cosine of an angle in radians.
	cos: (x: number) -> number,
	-- The tangent of an angle in radians.
	tan: (x: number) -> number,
	-- The angle (in radians, -π/2 to π/2) whose sine is `x`.
	asin: (x: number) -> number,
	-- The angle (in radians, 0 to π) whose cosine is `x`.
	acos: (x: number) -> number,
	-- The angle (in radians, -π to π) of the point (`x`, `y`) around the origin.
	atan2: (y: number, x: number) -> number,
	-- Degrees turned into radians.
	rad: (degrees: number) -> number,
	-- Radians turned into degrees.
	deg: (radians: number) -> number,
	-- The smaller of the two.
	min: (a: number, b: number) -> number,
	-- The larger of the two.
	max: (a: number, b: number) -> number,
	-- `x` kept between `min` and `max`.
	clamp: (x: number, min: number, max: number) -> number,
	-- -1, 0 or 1: the sign of `x`.
	sign: (x: number) -> number,
	-- From `a` to `b` by `t` (0 gives `a`, 1 gives `b`).
	lerp: (a: number, b: number, t: number) -> number,
	-- A random number: 0 to 1 with no arguments, a whole one from 1 to `m`, or from `m` to `n`.
	random: (m: number?, n: number?) -> number,
	-- Smooth noise from -1 to 1 at a point (Perlin): nearby points give nearby values.
	noise: (x: number, y: number?, z: number?) -> number,
	-- The logarithm of `x` in `base` (e if not given).
	log: (x: number, base: number?) -> number,
	-- e to the power `x`.
	exp: (x: number) -> number,
	-- The remainder of `x` divided by `y`, with the sign of `x`.
	fmod: (x: number, y: number) -> number,
	-- π, half a turn in radians (3.14159…).
	pi: number,
	-- Infinity: larger than any number.
	huge: number,
}

declare vector: {
	-- A vector of the three numbers.
	create: (x: number, y: number, z: number) -> vector,
	-- Its length.
	magnitude: (v: vector) -> number,
	-- The same direction, 1 long.
	normalize: (v: vector) -> vector,
	-- The dot product: the lengths multiplied by the cosine of the angle between them.
	dot: (a: vector, b: vector) -> number,
	-- The cross product: square to both, its length the area they span.
	cross: (a: vector, b: vector) -> vector,
	-- The angle between them in radians (signed around `axis`, if given).
	angle: (a: vector, b: vector, axis: vector?) -> number,
	-- Each of its numbers rounded down.
	floor: (v: vector) -> vector,
	-- Each of its numbers rounded up.
	ceil: (v: vector) -> vector,
	-- Each of its numbers without its sign.
	abs: (v: vector) -> vector,
	-- The sign (-1, 0 or 1) of each of its numbers.
	sign: (v: vector) -> vector,
	-- Each of its numbers kept between those of `min` and `max`.
	clamp: (v: vector, min: vector, max: vector) -> vector,
	-- The smaller of each pair of numbers.
	min: (a: vector, b: vector) -> vector,
	-- The larger of each pair of numbers.
	max: (a: vector, b: vector) -> vector,
	-- (0, 0, 0).
	zero: vector,
	-- (1, 1, 1).
	one: vector,
}

declare string: {
	-- Text with values put in: `%d` a whole number, `%.2f` one with 2 decimals, `%s` anything.
	format: (format: string, ...: any) -> string,
	-- How many bytes (characters, for plain text) it has.
	len: (s: string) -> number,
	-- The text in capitals.
	upper: (s: string) -> string,
	-- The text in small letters.
	lower: (s: string) -> string,
	-- From character i to j (counting from 1; negative: from the end).
	sub: (s: string, i: number, j: number?) -> string,
	-- The text `n` times over.
	rep: (s: string, n: number) -> string,
	-- Where a pattern is first found (its start and end), or nil.
	find: (s: string, pattern: string, init: number?, plain: boolean?) -> (number?, number?),
	-- The parts between each `separator` (a comma if not given).
	split: (s: string, separator: string?) -> { string },
	-- The pattern's matches replaced: the text, and how many.
	gsub: (s: string, pattern: string, replacement: string) -> (string, number),
}

declare table: {
	-- Adds a value at the end.
	insert: (t: { any }, value: any) -> (),
	-- Takes the value at `position` out (the last if not given): it.
	remove: (t: { any }, position: number?) -> any,
	-- Empties it.
	clear: (t: { any }) -> (),
	-- Where a value is (or nil).
	find: (t: { any }, value: any) -> number?,
	-- Puts it in order, smallest first.
	sort: (t: { any }) -> (),
	-- Its values joined into one text, with `separator` between them.
	concat: (t: { any }, separator: string?) -> string,
}

-- Writes the values to the console.
declare function print(...: any): ()
-- Writes the values to the console as a warning.
declare function warn(...: any): ()
-- The value as text.
declare function tostring(value: any): string
-- The text read as a number, or nil if it isn't one.
declare function tonumber(value: any): number?
-- The name of the value's type: "number", "string", "vector", "Entity"…
declare function typeof(value: any): string
"#;

/// Functions of these run in the flow (they change things), whatever they give back.
const EXEC_OWNERS: &[&str] = &[
    "Scene", "Http", "Net", "Page", "Save", "Audio", "App", "Mesh", "Texture", "Model", "UI",
    "Debug", "Log", "Graphics", "Lighting", "Screen", "Shader", "Data", "table",
];

/// Libraries whose functions only work values out (`vector.create` makes a vector, it
/// doesn't create anything in the game).
const VALUE_OWNERS: &[&str] = &[
    "vector", "math", "string", "Maths", "Quat", "bit32", "utf8", "buffer", "Bounds", "Plane",
];

/// What `table` has that only reads a table.
const TABLE_QUERIES: &[&str] = &[
    "find", "concat", "unpack", "clone", "pack", "maxn", "isfrozen",
];

/// Nor do these: they're field declarators (a script's top), not things to do.
pub(crate) const SKIPPED: &[&str] = &[
    "GameScript",
    "Entity",
    "Prefab",
    "AudioClip",
    "AnimationClip",
    "DataFile",
    "Material",
    "Font",
    "AnimatorController",
    "Field",
    "List",
    "Range",
    "Enum",
    "LayerMask",
    "Graph",
];

/// Names that change things, so their functions run in the flow.
fn changes_things(name: &str) -> bool {
    const VERBS: &[&str] = &[
        "spawn",
        "instantiate",
        "clone",
        "destroy",
        "create",
        "load",
        "play",
        "stop",
        "pause",
        "resume",
        "emit",
        "add",
        "remove",
        "set",
        "send",
        "connect",
        "listen",
        "request",
        "start",
        "reset",
        "apply",
        "move",
        "warp",
        "clear",
        "fire",
        "trigger",
        "invoke",
        "write",
        "save",
        "delete",
        "open",
        "close",
        "build",
        "bake",
        "teleport",
        "push",
        "pop",
        "rebind",
        "vibrate",
        "rumble",
        "show",
        "hide",
        "enable",
        "disable",
        "wake",
        "sleep",
        "simulate",
        "raise",
        "lower",
        "flatten",
        "paint",
        "smooth",
        "cross_fade",
        "crossfade",
        "explode",
    ];
    VERBS
        .iter()
        .any(|v| name == *v || name.starts_with(&format!("{v}_")))
}

/// `a: T, b: U?` → pins (splitting only at the top level), and whether the last is `...`.
fn params(text: &str) -> (Vec<Pin>, bool) {
    let mut out = Vec::new();
    let mut variadic = false;
    for part in split_top(text, ',') {
        let part = part.trim();
        if part.is_empty() || part == "self" || part.starts_with("self:") {
            continue;
        }
        if let Some(rest) = part.strip_prefix("...") {
            let ty = rest.trim_start_matches(':').trim();
            out.push(Pin::new("...", if ty.is_empty() { "any" } else { ty }));
            variadic = true;
            continue;
        }
        match part.split_once(':') {
            Some((n, t)) => out.push(Pin::new(n.trim(), t.trim())),
            None => out.push(Pin::new(part, "any")),
        }
    }
    (out, variadic)
}

/// Splits at `sep` outside brackets.
pub(crate) fn split_top(text: &str, sep: char) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    let mut prev = ' ';
    for (i, c) in text.char_indices() {
        let arrow = prev == '-';
        prev = c;
        match c {
            '(' | '{' | '[' | '<' => depth += 1,
            // The `>` of `->` closes nothing.
            '>' if arrow => {}
            ')' | '}' | ']' | '>' => depth -= 1,
            c if c == sep && depth == 0 => {
                out.push(&text[start..i]);
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    out.push(&text[start..]);
    out
}

/// `T`, `(A, B)` or `()` → output pins.
fn returns(text: &str) -> Vec<Pin> {
    let t = text.trim();
    if t == "()" || t.is_empty() {
        return Vec::new();
    }
    let inner = if t.starts_with('(') && t.ends_with(')') && closes_at_end(t) {
        &t[1..t.len() - 1]
    } else {
        return vec![Pin::new("result", t)];
    };
    let parts: Vec<&str> = split_top(inner, ',').into_iter().map(str::trim).collect();
    if parts.len() == 1 {
        return vec![Pin::new("result", parts[0])];
    }
    parts
        .iter()
        .enumerate()
        .map(|(i, p)| Pin::new(&format!("result{}", i + 1), p))
        .collect()
}

/// Whether the `(` a text starts with closes at its very end.
fn closes_at_end(t: &str) -> bool {
    let mut depth = 0;
    for (i, c) in t.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return i == t.len() - 1;
                }
            }
            _ => {}
        }
    }
    false
}

/// `(params) -> ret` → (params, returns), or `None` when it isn't a function type.
fn function_type(text: &str) -> Option<(Vec<Pin>, bool, Vec<Pin>)> {
    let t = text.trim();
    // Overloads (`((keys) -> G) & (() -> G)`): the one taking most, what the others don't
    // take optional.
    let overloads = split_top(t, '&');
    if overloads.len() > 1 {
        let all: Vec<_> = overloads.iter().filter_map(|o| function_type(o)).collect();
        let fewest = all.iter().map(|f| f.0.len()).min()?;
        let mut most = all.into_iter().max_by_key(|f| f.0.len())?;
        for p in most.0.iter_mut().skip(fewest) {
            p.optional = true;
        }
        return Some(most);
    }
    // Generic (`<T>(current: T, …) -> T`): its type parameters are anything.
    if let Some(rest) = t.strip_prefix('<') {
        let (names, rest) = rest.split_once('>')?;
        let (mut ps, variadic, mut rs) = function_type(rest)?;
        for name in names.split(',').map(str::trim) {
            for p in ps.iter_mut().chain(rs.iter_mut()) {
                p.ty = replace_word(&p.ty, name, "any");
            }
        }
        return Some((ps, variadic, rs));
    }
    if !t.starts_with('(') {
        return None;
    }
    // The `)` closing the parameters, then `->`.
    let mut depth = 0;
    let mut close = None;
    for (i, c) in t.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(i);
                    break;
                }
            }
            _ => {}
        }
    }
    let close = close?;
    let after = t[close + 1..].trim();
    if after.is_empty() {
        // The whole of it in brackets.
        return function_type(&t[1..close]);
    }
    let rest = after.strip_prefix("->")?;
    let (ps, variadic) = params(&t[1..close]);
    Some((ps, variadic, returns(rest)))
}

/// `text` with the word `word` (not part of a longer name) replaced.
fn replace_word(text: &str, word: &str, with: &str) -> String {
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find(word) {
        let before = rest[..i].chars().next_back();
        let after = rest[i + word.len()..].chars().next();
        out.push_str(&rest[..i]);
        if before.is_some_and(ident) || after.is_some_and(ident) {
            out.push_str(word);
        } else {
            out.push_str(with);
        }
        rest = &rest[i + word.len()..];
    }
    out.push_str(rest);
    out
}

struct Reader {
    defs: Vec<NodeDef>,
}

impl Reader {
    fn function(
        &mut self,
        owner: Option<&str>,
        name: &str,
        sig: (Vec<Pin>, bool, Vec<Pin>),
        doc: &str,
    ) {
        let (inputs, variadic, outputs) = sig;
        let pure = match owner {
            Some("table") => TABLE_QUERIES.contains(&name),
            Some(o) => VALUE_OWNERS.contains(&o),
            None => false,
        };
        let exec = outputs.is_empty()
            || (!pure && (changes_things(name) || owner.is_some_and(|o| EXEC_OWNERS.contains(&o))));
        let (key, category, title) = match owner {
            Some(o) => (
                format!("call:{o}.{name}"),
                o.to_owned(),
                format!("{o}.{name}"),
            ),
            None => (
                format!("call:{name}"),
                "Functions".to_owned(),
                name.to_owned(),
            ),
        };
        self.defs.push(NodeDef {
            key,
            title,
            category,
            doc: doc.to_owned(),
            exec,
            inputs,
            outputs,
            variadic,
            flows: if exec {
                vec!["out".to_owned()]
            } else {
                Vec::new()
            },
            shape: Shape::Call {
                owner: owner.map(str::to_owned),
                name: name.to_owned(),
            },
        });
    }

    fn property(&mut self, owner: Owner, owner_name: &str, name: &str, ty: &str, doc: &str) {
        let target = matches!(owner, Owner::Target);
        let target_pin = || Pin::new("target", owner_name);
        let mut inputs = Vec::new();
        if target {
            inputs.push(target_pin());
        }
        let (gk, sk, cat) = match &owner {
            Owner::SelfScript => (
                format!("get:self.{name}"),
                format!("set:self.{name}"),
                "Script".to_owned(),
            ),
            _ => (
                format!("get:{owner_name}.{name}"),
                format!("set:{owner_name}.{name}"),
                owner_name.to_owned(),
            ),
        };
        let shown = match &owner {
            Owner::SelfScript => format!("self.{name}"),
            Owner::Table(t) => format!("{t}.{name}"),
            Owner::Target => format!("{owner_name}.{name}"),
        };
        self.defs.push(NodeDef {
            key: gk,
            title: shown.clone(),
            category: cat.clone(),
            doc: doc.to_owned(),
            exec: false,
            inputs: inputs.clone(),
            outputs: vec![Pin::new(name, ty)],
            variadic: false,
            flows: Vec::new(),
            shape: Shape::Get {
                owner: owner.clone(),
                name: name.to_owned(),
            },
        });
        let mut set_inputs = inputs;
        set_inputs.push(Pin {
            optional: false,
            ..Pin::new(name, ty)
        });
        self.defs.push(NodeDef {
            key: sk,
            title: format!("Set {shown}"),
            category: cat,
            doc: doc.to_owned(),
            exec: true,
            inputs: set_inputs,
            outputs: Vec::new(),
            variadic: false,
            flows: vec!["out".to_owned()],
            shape: Shape::Set {
                owner,
                name: name.to_owned(),
            },
        });
    }

    fn method(
        &mut self,
        ty: &str,
        name: &str,
        sig: (Vec<Pin>, bool, Vec<Pin>),
        doc: &str,
        field: bool,
    ) {
        let (mut inputs, variadic, outputs) = sig;
        inputs.insert(0, Pin::new("target", ty));
        let exec = outputs.is_empty() || changes_things(name);
        self.defs.push(NodeDef {
            key: format!("method:{ty}.{name}"),
            title: format!("{ty}:{name}"),
            category: ty.to_owned(),
            doc: doc.to_owned(),
            exec,
            inputs,
            outputs,
            variadic,
            flows: if exec {
                vec!["out".to_owned()]
            } else {
                Vec::new()
            },
            shape: if field {
                Shape::FieldCall {
                    name: name.to_owned(),
                }
            } else {
                Shape::Method {
                    name: name.to_owned(),
                }
            },
        });
    }

    fn event(&mut self, name: &str, params: Vec<Pin>, doc: &str) {
        self.defs.push(NodeDef {
            key: format!("event:{name}"),
            title: format!("Event {name}"),
            category: "Events".to_owned(),
            doc: doc.to_owned(),
            exec: false,
            inputs: Vec::new(),
            outputs: params,
            variadic: false,
            flows: vec!["out".to_owned()],
            shape: Shape::Event {
                name: name.to_owned(),
            },
        });
    }

    /// Reads declarations: `declare X: { … }`, `declare extern type T with … end`,
    /// `export type T = { … }`, `declare function f(…): R`.
    fn read(&mut self, text: &str) {
        let lines: Vec<&str> = text.lines().collect();
        let mut doc = String::new();
        let mut k = 0;
        while k < lines.len() {
            let line = lines[k];
            k += 1;
            if let Some(c) = line.trim().strip_prefix("--") {
                if !doc.is_empty() {
                    doc.push(' ');
                }
                doc.push_str(c.trim());
                continue;
            }
            let block_doc = std::mem::take(&mut doc);
            if let Some(rest) = line.strip_prefix("declare function ") {
                let Some(open) = rest.find('(') else {
                    continue;
                };
                let name = &rest[..open];
                if SKIPPED.contains(&name) || name.contains('<') {
                    continue;
                }
                let sig = rest[open..].replacen("):", ") ->", 1);
                if let Some(s) = function_type(&sig) {
                    self.function(None, name, s, &block_doc);
                }
            } else if let Some(rest) = line.strip_prefix("declare extern type ") {
                let ty = rest.trim_end_matches(" with").trim().to_owned();
                k = self.members(&lines, k, &ty, "end", true);
            } else if let Some(rest) = line.strip_prefix("export type ") {
                let Some((ty, body)) = rest.split_once(" = ") else {
                    continue;
                };
                if body.trim() == "{" && ty != "GameScript" {
                    k = self.members(&lines, k, ty.trim(), "}", false);
                } else if ty == "GameScript" {
                    k = self.script(&lines, k);
                }
            } else if let Some(rest) = line.strip_prefix("declare ") {
                let Some((name, body)) = rest.split_once(": ") else {
                    continue;
                };
                if body.trim() == "{" && !SKIPPED.contains(&name) {
                    k = self.table(&lines, k, name);
                }
            }
        }
    }

    /// A table's members, to its `}`: functions and properties.
    fn table(&mut self, lines: &[&str], mut k: usize, owner: &str) -> usize {
        let mut doc = String::new();
        while k < lines.len() {
            let line = lines[k];
            k += 1;
            if line.starts_with('}') {
                break;
            }
            let Some(entry) = line.strip_prefix('\t') else {
                continue;
            };
            if let Some(c) = entry.trim().strip_prefix("--") {
                if !doc.is_empty() {
                    doc.push(' ');
                }
                doc.push_str(c.trim());
                continue;
            }
            let d = std::mem::take(&mut doc);
            if entry.starts_with('\t') || entry.starts_with('[') {
                continue;
            }
            let Some((name, ty)) = entry.trim_end_matches(',').split_once(": ") else {
                continue;
            };
            match function_type(ty) {
                Some(sig) => self.function(Some(owner), name, sig, &d),
                None if !ty.trim().ends_with('{') => {
                    self.property(Owner::Table(owner.to_owned()), owner, name, ty.trim(), &d);
                }
                None => {}
            }
        }
        k
    }

    /// A type's members, to its end: methods (`function m(self, …)`, or `m: (self: …) ->`)
    /// and properties.
    fn members(
        &mut self,
        lines: &[&str],
        mut k: usize,
        ty: &str,
        end: &str,
        extern_: bool,
    ) -> usize {
        let mut doc = String::new();
        while k < lines.len() {
            let line = lines[k];
            k += 1;
            if line.trim() == end || line.starts_with(end) {
                break;
            }
            let Some(entry) = line.strip_prefix('\t') else {
                continue;
            };
            if let Some(c) = entry.trim().strip_prefix("--") {
                if !doc.is_empty() {
                    doc.push(' ');
                }
                doc.push_str(c.trim());
                continue;
            }
            let d = std::mem::take(&mut doc);
            if entry.starts_with('\t') || entry.starts_with('[') {
                continue;
            }
            if let Some(f) = entry.strip_prefix("function ") {
                let Some(open) = f.find('(') else {
                    continue;
                };
                let name = &f[..open];
                // Operators (`__mul`) are the operator nodes, not methods of their own.
                if name.starts_with("__") {
                    continue;
                }
                let sig = f[open..].replacen("):", ") ->", 1);
                let sig = if sig.trim_end().ends_with(')') && !sig.contains("->") {
                    format!("{sig} -> ()")
                } else {
                    sig
                };
                if let Some(s) = function_type(&sig) {
                    self.method(ty, name, s, &d, false);
                }
                continue;
            }
            let entry = entry.trim_end_matches(',');
            let Some((name, t)) = entry.split_once(": ") else {
                continue;
            };
            match function_type(t) {
                Some(s) => {
                    let method = t.trim_start_matches('(').starts_with("self");
                    self.method(ty, name, s, &d, !method);
                }
                None if !t.trim().ends_with('{') && !(extern_ && name == "exists") => {
                    self.property(Owner::Target, ty, name, t.trim(), &d);
                }
                None => {}
            }
        }
        k
    }

    /// `GameScript`: its properties are the script's own (`self.entity`), its functions with
    /// `self: GameScript` are events.
    fn script(&mut self, lines: &[&str], mut k: usize) -> usize {
        let mut doc = String::new();
        while k < lines.len() {
            let line = lines[k];
            k += 1;
            if line.starts_with('}') {
                break;
            }
            let Some(entry) = line.strip_prefix('\t') else {
                continue;
            };
            if let Some(c) = entry.trim().strip_prefix("--") {
                if !doc.is_empty() {
                    doc.push(' ');
                }
                doc.push_str(c.trim());
                continue;
            }
            let d = std::mem::take(&mut doc);
            let entry = entry.trim_end_matches(',');
            let Some((name, t)) = entry.split_once(": ") else {
                continue;
            };
            match function_type(t) {
                Some((ps, _, _)) if t.starts_with("(self: GameScript") => {
                    self.event(name, ps, &d);
                }
                Some(s) => self.method("GameScript", name, s, &d, false),
                None => self.property(Owner::SelfScript, "GameScript", name, t.trim(), &d),
            }
        }
        k
    }
}

#[allow(clippy::too_many_arguments)]
fn builtin(
    key: &str,
    title: &str,
    category: &str,
    doc: &str,
    b: Builtin,
    exec: bool,
    inputs: &[(&str, &str)],
    outputs: &[(&str, &str)],
    flows: &[&str],
) -> NodeDef {
    NodeDef {
        key: key.to_owned(),
        title: title.to_owned(),
        category: category.to_owned(),
        doc: doc.to_owned(),
        exec,
        inputs: inputs.iter().map(|(n, t)| Pin::new(n, t)).collect(),
        outputs: outputs.iter().map(|(n, t)| Pin::new(n, t)).collect(),
        variadic: false,
        flows: flows.iter().map(|s| (*s).to_owned()).collect(),
        shape: Shape::Builtin(b),
    }
}

/// The operators: (key, symbol, title, operand types, result type).
pub const OPERATORS: &[(&str, &str, &str, &str, &str)] = &[
    ("add", "+", "Add", "any", "any"),
    ("sub", "-", "Subtract", "any", "any"),
    ("mul", "*", "Multiply", "any", "any"),
    ("div", "/", "Divide", "any", "any"),
    ("idiv", "//", "Floor Divide", "number", "number"),
    ("mod", "%", "Modulo", "number", "number"),
    ("pow", "^", "Power", "number", "number"),
    ("concat", "..", "Join Text", "any", "string"),
    ("eq", "==", "Equal", "any", "boolean"),
    ("ne", "~=", "Not Equal", "any", "boolean"),
    ("lt", "<", "Less", "any", "boolean"),
    ("le", "<=", "Less Or Equal", "any", "boolean"),
    ("gt", ">", "Greater", "any", "boolean"),
    ("ge", ">=", "Greater Or Equal", "any", "boolean"),
    ("and", "and", "And", "any", "any"),
    ("or", "or", "Or", "any", "any"),
];

/// (key, symbol, title, operand type, result type).
pub const UNARY: &[(&str, &str, &str, &str, &str)] = &[
    ("not", "not ", "Not", "any", "boolean"),
    ("neg", "-", "Negate", "any", "any"),
    ("len", "#", "Length", "any", "number"),
];

/// What an operator of [`OPERATORS`] or [`UNARY`] gives.
fn operator_doc(key: &str) -> &'static str {
    match key {
        "add" => "a + b: numbers or vectors added.",
        "sub" => "a - b: b taken from a (numbers or vectors).",
        "mul" => "a * b: numbers multiplied, a vector scaled, or a rotation applied.",
        "div" => "a / b: a divided by b (numbers, or a vector by a number).",
        "idiv" => "a // b: a divided by b, rounded down to a whole number.",
        "mod" => "a % b: the remainder of a divided by b (0 to b).",
        "pow" => "a ^ b: a to the power b.",
        "concat" => "a .. b: the two joined as text.",
        "eq" => "Whether a and b are the same value.",
        "ne" => "Whether a and b are different values.",
        "lt" => "Whether a is less than b.",
        "le" => "Whether a is less than or equal to b.",
        "gt" => "Whether a is greater than b.",
        "ge" => "Whether a is greater than or equal to b.",
        "and" => "a and b: true if both hold (b if a holds, else a).",
        "or" => "a or b: true if either holds (a if it holds, else b).",
        "not" => "True if a doesn't hold (false or nil), false if it does.",
        "neg" => "-a: a with its sign turned round.",
        "len" => "#a: how many items a list has, or how long a text is.",
        _ => "",
    }
}

fn builtins() -> Vec<NodeDef> {
    use Builtin as B;
    let mut v = vec![
        builtin(
            "branch",
            "Branch",
            "Flow",
            "Goes one way if the condition holds (true), the other if not (false); then on (done).",
            B::Branch,
            true,
            &[("condition", "boolean")],
            &[],
            &["true", "false", "done"],
        ),
        builtin(
            "sequence",
            "Sequence",
            "Flow",
            "Does each of its outputs in turn.",
            B::Sequence,
            true,
            &[],
            &[],
            &["then1", "then2"],
        ),
        builtin(
            "for",
            "For",
            "Flow",
            "Counts from first to last (by step), doing the body for each number; then goes on.",
            B::For,
            true,
            &[("first", "number"), ("last", "number"), ("step", "number?")],
            &[("index", "number")],
            &["body", "done"],
        ),
        builtin(
            "foreach",
            "For Each",
            "Flow",
            "Does the body for each item of a list (or a table's keys and values); then goes on.",
            B::ForEach,
            true,
            &[("list", "any")],
            &[("key", "any"), ("value", "any")],
            &["body", "done"],
        ),
        builtin(
            "while",
            "While",
            "Flow",
            "Does the body again and again while the condition holds; then goes on.",
            B::While,
            true,
            &[("condition", "boolean")],
            &[],
            &["body", "done"],
        ),
        builtin(
            "break",
            "Break",
            "Flow",
            "Leaves the loop it's in.",
            B::Break,
            true,
            &[],
            &[],
            &[],
        ),
        builtin(
            "continue",
            "Continue",
            "Flow",
            "Goes on to the loop's next turn.",
            B::Continue,
            true,
            &[],
            &[],
            &[],
        ),
        builtin(
            "return",
            "Return",
            "Flow",
            "Ends the function (giving back its values).",
            B::Return,
            true,
            &[],
            &[],
            &[],
        ),
        builtin(
            "function",
            "Function",
            "Events",
            "A function of the script's own, called by its name.",
            B::Function,
            false,
            &[],
            &[],
            &["out"],
        ),
        builtin(
            "callfunction",
            "Call Function",
            "Script",
            "Calls one of the script's own functions: self:name(…).",
            B::CallFunction,
            true,
            &[],
            &[("result", "any")],
            &["out"],
        ),
        builtin(
            "callany",
            "Call",
            "Code",
            "Calls a function by its name (one with no node of its own: a helper, a library's).",
            B::CallAny,
            true,
            &[],
            &[("result", "any")],
            &["out"],
        ),
        builtin(
            "callmethod",
            "Call Method",
            "Code",
            "Calls a method by its name: target:name(…).",
            B::CallMethod,
            true,
            &[("target", "any")],
            &[("result", "any")],
            &["out"],
        ),
        builtin(
            "getfield",
            "Get Field",
            "Variables",
            "One of the script's fields (shown in the Inspector).",
            B::GetField,
            false,
            &[],
            &[("value", "any")],
            &[],
        ),
        builtin(
            "setfield",
            "Set Field",
            "Variables",
            "Sets one of the script's fields.",
            B::SetField,
            true,
            &[("value", "any")],
            &[],
            &["out"],
        ),
        builtin(
            "getlocal",
            "Get Local",
            "Variables",
            "A local of the function (a parameter, a loop's variable).",
            B::GetLocal,
            false,
            &[],
            &[("value", "any")],
            &[],
        ),
        builtin(
            "setlocal",
            "Set Local",
            "Variables",
            "Sets a local of the function.",
            B::SetLocal,
            true,
            &[("value", "any")],
            &[],
            &["out"],
        ),
        builtin(
            "getin",
            "Get Value",
            "Variables",
            "A value in something by its name: target.name.",
            B::GetIn,
            false,
            &[("target", "any")],
            &[("value", "any")],
            &[],
        ),
        builtin(
            "setin",
            "Set Value",
            "Variables",
            "Sets a value in something by its name: target.name = value.",
            B::SetIn,
            true,
            &[("target", "any"), ("value", "any")],
            &[],
            &["out"],
        ),
        builtin(
            "getindex",
            "Get Item",
            "Variables",
            "An item of a list or a table: target[key].",
            B::GetIndex,
            false,
            &[("target", "any"), ("key", "any")],
            &[("value", "any")],
            &[],
        ),
        builtin(
            "setindex",
            "Set Item",
            "Variables",
            "Sets an item: target[key] = value.",
            B::SetIndex,
            true,
            &[("target", "any"), ("key", "any"), ("value", "any")],
            &[],
            &["out"],
        ),
        builtin(
            "self",
            "Self",
            "Script",
            "The script itself.",
            B::SelfRef,
            false,
            &[],
            &[("self", "any")],
            &[],
        ),
        builtin(
            "number",
            "Number",
            "Values",
            "A number, typed in.",
            B::Number,
            false,
            &[],
            &[("value", "number")],
            &[],
        ),
        builtin(
            "string",
            "Text",
            "Values",
            "A text, typed in.",
            B::Str,
            false,
            &[],
            &[("value", "string")],
            &[],
        ),
        builtin(
            "bool",
            "Boolean",
            "Values",
            "True or false, ticked or not.",
            B::Bool,
            false,
            &[],
            &[("value", "boolean")],
            &[],
        ),
        builtin(
            "nil",
            "Nil",
            "Values",
            "Nothing.",
            B::Nil,
            false,
            &[],
            &[("value", "nil")],
            &[],
        ),
        builtin(
            "vector",
            "Make Vector",
            "Values",
            "A vector made of three numbers: a position, a direction or a colour (r, g, b).",
            B::Vector,
            false,
            &[("x", "number"), ("y", "number"), ("z", "number")],
            &[("vector", "vector")],
            &[],
        ),
        builtin(
            "select",
            "Select",
            "Logic",
            "a if the condition holds, else b.",
            B::Select,
            false,
            &[("condition", "boolean"), ("a", "any"), ("b", "any")],
            &[("result", "any")],
            &[],
        ),
        builtin(
            "code",
            "Code",
            "Code",
            "Luau, as it's written (what has no node).",
            B::CodeStatement,
            true,
            &[],
            &[],
            &["out"],
        ),
        builtin(
            "expr",
            "Code Value",
            "Code",
            "A Luau expression, as it's written.",
            B::CodeExpression,
            false,
            &[],
            &[("value", "any")],
            &[],
        ),
    ];
    for &(key, _, title, operand, result) in OPERATORS {
        let category = if matches!(key, "eq" | "ne" | "lt" | "le" | "gt" | "ge" | "and" | "or") {
            "Logic"
        } else {
            "Maths"
        };
        v.push(builtin(
            &format!("op:{key}"),
            title,
            category,
            operator_doc(key),
            B::Binary,
            false,
            &[("a", operand), ("b", operand)],
            &[("result", result)],
            &[],
        ));
    }
    for &(key, _, title, operand, result) in UNARY {
        v.push(builtin(
            &format!("op:{key}"),
            title,
            if key == "not" { "Logic" } else { "Maths" },
            operator_doc(key),
            B::Unary,
            false,
            &[("a", operand)],
            &[("result", result)],
            &[],
        ));
    }
    v
}

/// Every node: built in, Luau's library, then the engine's API.
pub struct Catalog {
    pub defs: Vec<NodeDef>,
    by_key: HashMap<String, usize>,
}

impl Catalog {
    pub fn get(&self, key: &str) -> Option<&NodeDef> {
        self.by_key.get(key).map(|&i| &self.defs[i])
    }

    /// The events a script can have, by name.
    pub fn is_event(&self, name: &str) -> bool {
        self.by_key.contains_key(&format!("event:{name}"))
    }
}

/// The catalog, read once.
pub fn catalog() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut r = Reader { defs: builtins() };
        r.read(LIBRARY);
        r.read(crate::DEFINITIONS);
        let mut by_key = HashMap::new();
        let mut defs = Vec::new();
        for d in r.defs {
            // The first of a key wins (a property declared twice).
            if !by_key.contains_key(&d.key) {
                by_key.insert(d.key.clone(), defs.len());
                defs.push(d);
            }
        }
        Catalog { defs, by_key }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_api_is_read_into_nodes() {
        let c = catalog();
        let Some(ray) = c.get("call:Physics.raycast") else {
            unreachable!("{}", c.defs.len())
        };
        assert!(!ray.exec, "a query: no flow");
        assert_eq!(ray.inputs[0].name, "origin");
        assert!(ray.inputs[2].optional);
        assert_eq!(ray.outputs[0].ty, "RaycastHit?");
        let Some(spawn) = c.get("call:Scene.spawn") else {
            unreachable!()
        };
        assert!(spawn.exec, "it changes the scene");
        let Some(rotate) = c.get("method:Transform.rotate") else {
            unreachable!()
        };
        assert!(rotate.exec);
        assert_eq!(rotate.inputs[0].ty, "Transform");
        assert_eq!(rotate.inputs[1].name, "degrees");
        let Some(pos) = c.get("set:Transform.position") else {
            unreachable!()
        };
        assert_eq!(pos.inputs.len(), 2);
        let Some(update) = c.get("event:update") else {
            unreachable!()
        };
        assert_eq!(update.outputs[0].name, "dt");
        assert!(c.get("event:on_collision_enter").is_some());
        assert!(c.get("get:self.transform").is_some());
        assert!(c.get("call:vector.magnitude").is_some());
        let Some(print) = c.get("call:print") else {
            unreachable!()
        };
        assert!(print.variadic && print.exec);
        let Some(path) = c.get("call:Navigation.path") else {
            unreachable!()
        };
        assert_eq!(path.outputs.len(), 2, "{:?}", path.outputs);
        assert!(
            c.get("call:GameScript").is_none(),
            "field declarators aren't nodes"
        );
        assert!(c.defs.len() > 400, "{}", c.defs.len());
    }

    /// Every node says what it does: the picker shows it, and a declaration's comment is
    /// where it comes from (`--` lines right above it in umbara.d.luau).
    #[test]
    fn every_node_is_described() {
        let missing: Vec<&str> = catalog()
            .defs
            .iter()
            .filter(|d| d.doc.trim().is_empty())
            .map(|d| d.key.as_str())
            .collect();
        assert!(missing.is_empty(), "no description: {missing:?}");
        assert!(
            catalog().get("method:Quat.__mul").is_none(),
            "operators aren't methods"
        );
    }
}
