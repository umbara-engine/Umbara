//! Sounds made as they play: synths.
//!
//! A synth (a `.usynth` file, in RON) is a short list of units — oscillators, noise, recorded
//! clips, filters, envelopes, distortion, delays, an engine's firing — wired by expressions
//! over its parameters and the units above them, and an output. It plays wherever a clip
//! does (an Audio Source, a one-shot), a sample at a time on the audio thread. Scripts move
//! its parameters (`rpm`, `throttle`, `wind`) and fire its events (`backfire`, `hit`) as it
//! plays: a parameter glides to each new value over its `smooth` seconds, so a script's
//! updates sixty times a second are heard without steps or clicks.
//!
//! ```ron
//! Synth(
//!     params: [(name: "pitch", value: 440, min: 50, max: 2000, smooth: 0.05)],
//!     nodes: [
//!         ("tone", Osc(wave: Saw, freq: "pitch")),
//!         ("soft", Filter(input: "tone", mode: LowPass, cutoff: "pitch * 4", resonance: 0.3)),
//!     ],
//!     output: "soft * 0.5",
//! )
//! ```

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use kira::Frame;
use kira::info::Info;
use kira::sound::{Sound, SoundData};
use serde::Deserialize;

/// A new synth: a tone, and what each unit is, to start from.
pub const TEMPLATE: &str = include_str!("../synths/New.usynth");

/// Ready-made synths, by name: a car's engine, wind, a siren, a laser shot and a coin.
pub const PRESETS: [(&str, &str); 5] = [
    ("V8 Engine", include_str!("../synths/V8.usynth")),
    ("Wind", include_str!("../synths/Wind.usynth")),
    ("Siren", include_str!("../synths/Siren.usynth")),
    ("Laser", include_str!("../synths/Laser.usynth")),
    ("Coin", include_str!("../synths/Coin.usynth")),
];

/// The longest a delay can be told to be, per second of its `max`, in samples: room for the
/// fastest sound devices (192 kHz).
const DELAY_RATE: f32 = 192_000.0;

/// How deep an expression's arithmetic may go.
const STACK: usize = 24;

/// Whether a clip's bytes are a synth's file (they begin with `Synth(`, after any comments).
pub fn is_synth(bytes: &[u8]) -> bool {
    let head = bytes.get(..bytes.len().min(4096)).unwrap_or(bytes);
    let text = match std::str::from_utf8(head) {
        Ok(t) => t,
        // Cut in the middle of a character, or not text: what's whole of it.
        Err(e) => {
            std::str::from_utf8(head.get(..e.valid_up_to()).unwrap_or_default()).unwrap_or_default()
        }
    };
    starts_synth(text)
}

fn starts_synth(text: &str) -> bool {
    let mut rest = text.trim_start_matches('\u{feff}');
    loop {
        rest = rest.trim_start();
        if let Some(r) = rest.strip_prefix("//") {
            rest = r.split_once('\n').map_or("", |(_, r)| r);
        } else if let Some(r) = rest.strip_prefix("/*") {
            rest = r.split_once("*/").map_or("", |(_, r)| r);
        } else if rest.starts_with("#!") {
            rest = rest.split_once('\n').map_or("", |(_, r)| r);
        } else {
            break;
        }
    }
    rest.starts_with("Synth")
        && rest
            .get(5..)
            .is_some_and(|r| r.trim_start().starts_with('('))
}

// ---------------------------------------------------------------------------------------------
// The file.

#[derive(Clone, Debug, Deserialize)]
#[serde(rename = "Synth", deny_unknown_fields)]
struct SynthFile {
    #[serde(default)]
    params: Vec<ParamFile>,
    nodes: Vec<(String, NodeFile)>,
    output: Input,
    /// How long it plays (seconds); without one, until it's stopped.
    #[serde(default)]
    length: Option<f32>,
    /// Where its noise and jitter start: the same seed, the same sound.
    #[serde(default = "one_u32")]
    seed: u32,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ParamFile {
    name: String,
    #[serde(default)]
    value: Option<f32>,
    #[serde(default)]
    min: f32,
    #[serde(default = "one")]
    max: f32,
    #[serde(default = "default_smooth")]
    smooth: f32,
}

/// A number, or an expression over parameters and units (`"rpm / 60 * 4"`).
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
enum Input {
    Number(f64),
    Expr(String),
}

fn one() -> f32 {
    1.0
}
fn one_u32() -> u32 {
    1
}
fn default_smooth() -> f32 {
    0.02
}
fn yes() -> bool {
    true
}
fn n(v: f64) -> Input {
    Input::Number(v)
}
fn n0() -> Input {
    n(0.0)
}
fn n1() -> Input {
    n(1.0)
}
fn n_half() -> Input {
    n(0.5)
}
fn n16() -> Input {
    n(16.0)
}
fn n_rate() -> Input {
    n(48_000.0)
}
fn tenth() -> f32 {
    0.1
}
fn pulse() -> f32 {
    0.0015
}

/// A unit, as the file has it.
#[derive(Clone, Debug, Deserialize)]
enum NodeFile {
    Osc {
        wave: Wave,
        freq: Input,
        #[serde(default = "n_half")]
        width: Input,
    },
    Noise {
        #[serde(default)]
        color: NoiseColor,
    },
    Sample {
        clip: String,
        #[serde(default = "n1")]
        pitch: Input,
        #[serde(default = "yes")]
        looping: bool,
    },
    Filter {
        input: Input,
        mode: FilterMode,
        cutoff: Input,
        #[serde(default = "n0")]
        resonance: Input,
    },
    Envelope {
        #[serde(default = "n0")]
        attack: Input,
        #[serde(default = "n0")]
        decay: Input,
        #[serde(default = "n1")]
        sustain: Input,
        #[serde(default = "n0")]
        release: Input,
        #[serde(default)]
        gate: Option<Input>,
        #[serde(default)]
        trigger: Option<String>,
    },
    Shape {
        input: Input,
        #[serde(default)]
        kind: ShapeKind,
        #[serde(default = "n1")]
        drive: Input,
    },
    Crush {
        input: Input,
        #[serde(default = "n16")]
        bits: Input,
        #[serde(default = "n_rate")]
        rate: Input,
    },
    Delay {
        input: Input,
        time: Input,
        #[serde(default = "n0")]
        feedback: Input,
        #[serde(default = "tenth")]
        max: f32,
    },
    Lag {
        input: Input,
        time: f32,
    },
    Math(Input),
    Firing {
        rpm: Input,
        cylinders: u32,
        #[serde(default)]
        intervals: Vec<f32>,
        #[serde(default)]
        gains: Vec<f32>,
        #[serde(default = "pulse")]
        pulse: f32,
        #[serde(default)]
        jitter: f32,
    },
}

/// An oscillator's shape.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
pub enum Wave {
    Sine,
    Saw,
    Square,
    Triangle,
}

/// White noise is even across the spectrum; pink and brown fall towards the highs (rain,
/// wind, a rumble).
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
pub enum NoiseColor {
    #[default]
    White,
    Pink,
    Brown,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
pub enum FilterMode {
    LowPass,
    HighPass,
    BandPass,
    Notch,
}

/// How a Shape bends what goes through it.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
pub enum ShapeKind {
    /// Rounds the peaks off: warm, then crunchy.
    #[default]
    Tanh,
    /// Folds what passes 1 back down: metallic.
    Fold,
    /// Cuts at 1: harsh.
    Clip,
}

// ---------------------------------------------------------------------------------------------
// Expressions.

#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    Num(f32),
    Param(u16),
    Node(u16),
    Time,
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Pow,
    Neg,
    Lt,
    Gt,
    Le,
    Ge,
    F1(F1),
    F2(F2),
    F3(F3),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum F1 {
    Sin,
    Cos,
    Abs,
    Exp,
    Ln,
    Sqrt,
    Floor,
    Tanh,
    Sign,
    Db,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum F2 {
    Min,
    Max,
    Step,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum F3 {
    Clamp,
    Lerp,
    Map,
}

fn function(name: &str) -> Option<(Op, usize)> {
    Some(match name {
        "sin" => (Op::F1(F1::Sin), 1),
        "cos" => (Op::F1(F1::Cos), 1),
        "abs" => (Op::F1(F1::Abs), 1),
        "exp" => (Op::F1(F1::Exp), 1),
        "ln" => (Op::F1(F1::Ln), 1),
        "sqrt" => (Op::F1(F1::Sqrt), 1),
        "floor" => (Op::F1(F1::Floor), 1),
        "tanh" => (Op::F1(F1::Tanh), 1),
        "sign" => (Op::F1(F1::Sign), 1),
        "db" => (Op::F1(F1::Db), 1),
        "min" => (Op::F2(F2::Min), 2),
        "max" => (Op::F2(F2::Max), 2),
        "step" => (Op::F2(F2::Step), 2),
        "clamp" => (Op::F3(F3::Clamp), 3),
        "lerp" => (Op::F3(F3::Lerp), 3),
        "map" => (Op::F3(F3::Map), 3),
        _ => return None,
    })
}

/// Names an expression already gives a meaning to.
fn reserved(name: &str) -> bool {
    matches!(name, "time" | "pi") || function(name).is_some()
}

/// A compiled input: a number, a parameter, a unit, or arithmetic over them.
#[derive(Clone, Debug, PartialEq)]
enum Expr {
    Const(f32),
    Param(usize),
    Node(usize),
    Code(Arc<[Op]>),
}

/// What an expression reads.
struct Ctx<'a> {
    params: &'a [f32],
    outs: &'a [f32],
    time: f32,
}

impl Expr {
    fn eval(&self, c: &Ctx) -> f32 {
        match self {
            Expr::Const(v) => *v,
            Expr::Param(i) => c.params.get(*i).copied().unwrap_or(0.0),
            Expr::Node(i) => c.outs.get(*i).copied().unwrap_or(0.0),
            Expr::Code(ops) => run(ops, c),
        }
    }
}

fn run(ops: &[Op], c: &Ctx) -> f32 {
    let mut st = [0.0f32; STACK];
    let mut n = 0usize;
    // Compiled with its depth checked, so the stack never over- or underflows; `get` keeps a
    // mistake from panicking on the audio thread.
    macro_rules! pop {
        () => {{
            n = n.saturating_sub(1);
            st.get(n).copied().unwrap_or(0.0)
        }};
    }
    macro_rules! push {
        ($v:expr) => {{
            let v = $v;
            if let Some(s) = st.get_mut(n) {
                *s = v;
            }
            n += 1;
        }};
    }
    for op in ops {
        match *op {
            Op::Num(v) => push!(v),
            Op::Param(i) => push!(c.params.get(usize::from(i)).copied().unwrap_or(0.0)),
            Op::Node(i) => push!(c.outs.get(usize::from(i)).copied().unwrap_or(0.0)),
            Op::Time => push!(c.time),
            Op::Neg => {
                let a = pop!();
                push!(-a);
            }
            Op::F1(f) => {
                let a = pop!();
                push!(match f {
                    F1::Sin => a.sin(),
                    F1::Cos => a.cos(),
                    F1::Abs => a.abs(),
                    F1::Exp => a.exp(),
                    F1::Ln => a.max(1e-12).ln(),
                    F1::Sqrt => a.max(0.0).sqrt(),
                    F1::Floor => a.floor(),
                    F1::Tanh => a.tanh(),
                    F1::Sign => {
                        if a > 0.0 {
                            1.0
                        } else if a < 0.0 {
                            -1.0
                        } else {
                            0.0
                        }
                    }
                    F1::Db => 10f32.powf(a / 20.0),
                });
            }
            Op::F3(f) => {
                let c3 = pop!();
                let b = pop!();
                let a = pop!();
                push!(match f {
                    F3::Clamp => a.max(b).min(c3),
                    F3::Lerp => a + (b - a) * c3,
                    // Where `a` is from `b` to `c3`, 0 to 1 (clamped).
                    F3::Map => {
                        let span = c3 - b;
                        if span.abs() < 1e-12 {
                            0.0
                        } else {
                            ((a - b) / span).clamp(0.0, 1.0)
                        }
                    }
                });
            }
            _ => {
                let b = pop!();
                let a = pop!();
                push!(match *op {
                    Op::Add => a + b,
                    Op::Sub => a - b,
                    Op::Mul => a * b,
                    Op::Div => {
                        if b == 0.0 { 0.0 } else { a / b }
                    }
                    Op::Rem => {
                        if b == 0.0 { 0.0 } else { a.rem_euclid(b) }
                    }
                    Op::Pow => a.powf(b),
                    Op::Lt => f32::from(u8::from(a < b)),
                    Op::Gt => f32::from(u8::from(a > b)),
                    Op::Le => f32::from(u8::from(a <= b)),
                    Op::Ge => f32::from(u8::from(a >= b)),
                    Op::F2(F2::Min) => a.min(b),
                    Op::F2(F2::Max) => a.max(b),
                    Op::F2(F2::Step) => f32::from(u8::from(b >= a)),
                    _ => 0.0,
                });
            }
        }
    }
    let v = st.first().copied().unwrap_or(0.0);
    if v.is_finite() { v } else { 0.0 }
}

/// What names mean while compiling: the parameters, and the units above the one compiled.
struct Scope<'a> {
    params: &'a HashMap<String, usize>,
    nodes: &'a HashMap<String, usize>,
}

impl Scope<'_> {
    fn compile(&self, input: &Input, what: &str) -> Result<Expr, String> {
        match input {
            Input::Number(v) => Ok(Expr::Const(*v as f32)),
            Input::Expr(text) => {
                let mut p = Parser {
                    s: text.as_bytes(),
                    i: 0,
                    ops: Vec::new(),
                    scope: self,
                };
                p.expr()
                    .and_then(|()| {
                        p.space();
                        if p.i < p.s.len() {
                            Err(format!("unexpected \"{}\"", &text[p.i..]))
                        } else {
                            Ok(())
                        }
                    })
                    .map_err(|e| format!("{what}: \"{text}\": {e}"))?;
                let ops = p.ops;
                depth(&ops).map_err(|e| format!("{what}: \"{text}\": {e}"))?;
                Ok(match ops.as_slice() {
                    [Op::Num(v)] => Expr::Const(*v),
                    [Op::Param(i)] => Expr::Param(usize::from(*i)),
                    [Op::Node(i)] => Expr::Node(usize::from(*i)),
                    _ => Expr::Code(ops.into()),
                })
            }
        }
    }
}

/// How deep the stack goes: refused past [`STACK`].
fn depth(ops: &[Op]) -> Result<(), String> {
    let mut n: i32 = 0;
    for op in ops {
        n += match op {
            Op::Num(_) | Op::Param(_) | Op::Node(_) | Op::Time => 1,
            Op::Neg | Op::F1(_) => 0,
            Op::F3(_) => -2,
            _ => -1,
        };
        if n as usize > STACK {
            return Err("too deeply nested".to_owned());
        }
    }
    if n == 1 {
        Ok(())
    } else {
        Err("not a single value".to_owned())
    }
}

struct Parser<'a, 'b> {
    s: &'a [u8],
    i: usize,
    ops: Vec<Op>,
    scope: &'b Scope<'b>,
}

impl Parser<'_, '_> {
    fn space(&mut self) {
        while self.s.get(self.i).is_some_and(u8::is_ascii_whitespace) {
            self.i += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.space();
        self.s.get(self.i).copied()
    }

    fn eat(&mut self, text: &str) -> bool {
        self.space();
        if self.s[self.i..].starts_with(text.as_bytes()) {
            self.i += text.len();
            true
        } else {
            false
        }
    }

    fn expr(&mut self) -> Result<(), String> {
        self.sum()?;
        let op = if self.eat("<=") {
            Op::Le
        } else if self.eat(">=") {
            Op::Ge
        } else if self.eat("<") {
            Op::Lt
        } else if self.eat(">") {
            Op::Gt
        } else {
            return Ok(());
        };
        self.sum()?;
        self.ops.push(op);
        Ok(())
    }

    fn sum(&mut self) -> Result<(), String> {
        self.product()?;
        loop {
            let op = match self.peek() {
                Some(b'+') => Op::Add,
                Some(b'-') => Op::Sub,
                _ => return Ok(()),
            };
            self.i += 1;
            self.product()?;
            self.ops.push(op);
        }
    }

    fn product(&mut self) -> Result<(), String> {
        self.unary()?;
        loop {
            let op = match self.peek() {
                Some(b'*') => Op::Mul,
                Some(b'/') => Op::Div,
                Some(b'%') => Op::Rem,
                _ => return Ok(()),
            };
            self.i += 1;
            self.unary()?;
            self.ops.push(op);
        }
    }

    fn unary(&mut self) -> Result<(), String> {
        match self.peek() {
            Some(b'-') => {
                self.i += 1;
                self.unary()?;
                self.ops.push(Op::Neg);
                Ok(())
            }
            Some(b'+') => {
                self.i += 1;
                self.unary()
            }
            _ => self.power(),
        }
    }

    fn power(&mut self) -> Result<(), String> {
        self.atom()?;
        if self.peek() == Some(b'^') {
            self.i += 1;
            self.unary()?;
            self.ops.push(Op::Pow);
        }
        Ok(())
    }

    fn atom(&mut self) -> Result<(), String> {
        let Some(c) = self.peek() else {
            return Err("something is missing at the end".to_owned());
        };
        if c == b'(' {
            self.i += 1;
            self.expr()?;
            if !self.eat(")") {
                return Err("a \")\" is missing".to_owned());
            }
            return Ok(());
        }
        if c.is_ascii_digit() || c == b'.' {
            let start = self.i;
            while let Some(&c) = self.s.get(self.i) {
                let sign = matches!(c, b'+' | b'-')
                    && self.i > start
                    && matches!(self.s.get(self.i - 1), Some(b'e' | b'E'));
                if c.is_ascii_digit() || c == b'.' || matches!(c, b'e' | b'E') || sign {
                    self.i += 1;
                } else {
                    break;
                }
            }
            let text = std::str::from_utf8(&self.s[start..self.i]).unwrap_or_default();
            let v: f32 = text
                .parse()
                .map_err(|_| format!("\"{text}\" isn't a number"))?;
            self.ops.push(Op::Num(v));
            return Ok(());
        }
        if c.is_ascii_alphabetic() || c == b'_' {
            let start = self.i;
            while self
                .s
                .get(self.i)
                .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
            {
                self.i += 1;
            }
            let name = std::str::from_utf8(&self.s[start..self.i]).unwrap_or_default();
            if self.peek() == Some(b'(') {
                let Some((op, arity)) = function(name) else {
                    return Err(format!("there is no function \"{name}\""));
                };
                self.i += 1;
                for k in 0..arity {
                    if k > 0 && !self.eat(",") {
                        return Err(format!("{name} takes {arity} values"));
                    }
                    self.expr()?;
                }
                if !self.eat(")") {
                    return Err(format!("{name} takes {arity} values"));
                }
                self.ops.push(op);
                return Ok(());
            }
            let op = match name {
                "time" => Op::Time,
                "pi" => Op::Num(std::f32::consts::PI),
                _ => {
                    if let Some(&i) = self.scope.params.get(name) {
                        Op::Param(i as u16)
                    } else if let Some(&i) = self.scope.nodes.get(name) {
                        Op::Node(i as u16)
                    } else {
                        return Err(format!(
                            "\"{name}\" is neither a parameter nor a unit above this one"
                        ));
                    }
                }
            };
            self.ops.push(op);
            return Ok(());
        }
        Err(format!("unexpected \"{}\"", char::from(c)))
    }
}

// ---------------------------------------------------------------------------------------------
// Units.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Idle,
    Attack,
    Decay,
    Sustain,
    Release,
}

/// A unit and what it remembers from one sample to the next.
#[derive(Clone, Debug)]
enum Unit {
    Osc {
        wave: Wave,
        freq: Expr,
        width: Expr,
        phase: f64,
    },
    Noise {
        color: NoiseColor,
        b: [f32; 7],
    },
    Sample {
        frames: Arc<[f32]>,
        rate: f32,
        pitch: Expr,
        looping: bool,
        pos: f64,
    },
    Filter {
        input: Expr,
        mode: FilterMode,
        cutoff: Expr,
        resonance: Expr,
        ic1: f32,
        ic2: f32,
    },
    Envelope {
        attack: Expr,
        decay: Expr,
        sustain: Expr,
        release: Expr,
        gate: Option<Expr>,
        trigger: Option<usize>,
        stage: Stage,
        level: f32,
        /// Seconds a trigger still holds it open.
        hold: f32,
        on: bool,
        /// The level a release starts from.
        from: f32,
    },
    Shape {
        input: Expr,
        kind: ShapeKind,
        drive: Expr,
    },
    Crush {
        input: Expr,
        bits: Expr,
        rate: Expr,
        acc: f32,
        held: f32,
    },
    Delay {
        input: Expr,
        time: Expr,
        feedback: Expr,
        buf: Vec<f32>,
        at: usize,
    },
    Lag {
        input: Expr,
        time: f32,
        y: f32,
    },
    Math(Expr),
    Firing {
        rpm: Expr,
        /// When each cylinder fires, as a share of the four-stroke cycle (two turns), in order.
        times: Vec<f32>,
        gains: Vec<f32>,
        decay: f32,
        jitter: f32,
        /// Where the cycle is (0 to 1).
        cycle: f64,
        /// The cylinder that fires next, and when (with its jitter).
        next: usize,
        next_at: f64,
        level: f32,
    },
}

/// A random number from 0 to 1 (xorshift: fast, and the same from the same seed).
fn random(state: &mut u32) -> f32 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *state = x;
    (x >> 8) as f32 / (1u32 << 24) as f32
}

/// The step a sawtooth's or square's jump is smoothed with, so it doesn't alias (PolyBLEP).
fn blep(t: f64, dt: f64) -> f64 {
    if dt <= 0.0 {
        0.0
    } else if t < dt {
        let t = t / dt;
        2.0 * t - t * t - 1.0
    } else if t > 1.0 - dt {
        let t = (t - 1.0) / dt;
        t * t + 2.0 * t + 1.0
    } else {
        0.0
    }
}

impl Unit {
    /// Back to how it was when the synth began.
    fn reset(&mut self) {
        match self {
            Unit::Osc { phase, .. } => *phase = 0.0,
            Unit::Noise { b, .. } => *b = [0.0; 7],
            Unit::Sample { pos, .. } => *pos = 0.0,
            Unit::Filter { ic1, ic2, .. } => (*ic1, *ic2) = (0.0, 0.0),
            Unit::Envelope {
                stage,
                level,
                hold,
                on,
                from,
                ..
            } => {
                (*stage, *level, *hold, *on, *from) = (Stage::Idle, 0.0, 0.0, false, 0.0);
            }
            Unit::Crush { acc, held, .. } => (*acc, *held) = (1.0, 0.0),
            Unit::Delay { buf, at, .. } => {
                buf.fill(0.0);
                *at = 0;
            }
            Unit::Lag { y, .. } => *y = 0.0,
            Unit::Firing {
                cycle,
                next,
                next_at,
                level,
                times,
                ..
            } => {
                *cycle = 0.0;
                *next = 0;
                *next_at = f64::from(times.first().copied().unwrap_or(0.0));
                *level = 0.0;
            }
            Unit::Shape { .. } | Unit::Math(_) => {}
        }
    }

    /// Its next sample.
    fn next(&mut self, c: &Ctx, dt: f32, rng: &mut u32, triggered: &[bool]) -> f32 {
        match self {
            Unit::Osc {
                wave,
                freq,
                width,
                phase,
            } => {
                let f = f64::from(freq.eval(c));
                let step = (f * f64::from(dt)).abs().min(0.5);
                let t = *phase;
                let v = match wave {
                    Wave::Sine => (t * std::f64::consts::TAU).sin(),
                    Wave::Saw => 2.0 * t - 1.0 - blep(t, step),
                    Wave::Square => {
                        let w = f64::from(width.eval(c)).clamp(0.01, 0.99);
                        let raw = if t < w { 1.0 } else { -1.0 };
                        raw + blep(t, step) - blep((t - w).rem_euclid(1.0), step)
                    }
                    Wave::Triangle => 1.0 - 4.0 * (t - 0.5).abs(),
                };
                *phase = (t + f * f64::from(dt)).rem_euclid(1.0);
                v as f32
            }
            Unit::Noise { color, b } => {
                let w = random(rng) * 2.0 - 1.0;
                match color {
                    NoiseColor::White => w,
                    // Paul Kellet's filter: -3 dB an octave.
                    NoiseColor::Pink => {
                        b[0] = 0.99886 * b[0] + w * 0.0555179;
                        b[1] = 0.99332 * b[1] + w * 0.0750759;
                        b[2] = 0.96900 * b[2] + w * 0.153_852;
                        b[3] = 0.86650 * b[3] + w * 0.3104856;
                        b[4] = 0.55000 * b[4] + w * 0.5329522;
                        b[5] = -0.7616 * b[5] - w * 0.0168980;
                        let p = b[0] + b[1] + b[2] + b[3] + b[4] + b[5] + b[6] + w * 0.5362;
                        b[6] = w * 0.115926;
                        p * 0.11
                    }
                    // Summed white, leaking back to 0: -6 dB an octave.
                    NoiseColor::Brown => {
                        b[0] = (b[0] + w * 0.02) * 0.998;
                        (b[0] * 3.5).clamp(-1.0, 1.0)
                    }
                }
            }
            Unit::Sample {
                frames,
                rate,
                pitch,
                looping,
                pos,
            } => {
                let len = frames.len();
                if len == 0 {
                    return 0.0;
                }
                let p = *pos;
                let i = p.floor() as usize;
                let v = if i < len {
                    let a = frames.get(i).copied().unwrap_or(0.0);
                    let b = match frames.get(i + 1) {
                        Some(b) => *b,
                        None if *looping => frames.first().copied().unwrap_or(0.0),
                        None => 0.0,
                    };
                    a + (b - a) * (p - p.floor()) as f32
                } else {
                    0.0
                };
                *pos += f64::from(pitch.eval(c).max(0.0) * *rate * dt);
                if *looping {
                    *pos = pos.rem_euclid(len as f64);
                }
                v
            }
            Unit::Filter {
                input,
                mode,
                cutoff,
                resonance,
                ic1,
                ic2,
            } => {
                // Andrew Simper's state variable filter: stable however its cutoff moves.
                let x = input.eval(c);
                let rate = 1.0 / dt.max(1e-9);
                let fc = cutoff.eval(c).clamp(5.0, rate * 0.49);
                let g = (std::f32::consts::PI * fc / rate).tan();
                let k = 1.414 * (1.0 - resonance.eval(c).clamp(0.0, 1.0) * 0.99);
                let a1 = 1.0 / (1.0 + g * (g + k));
                let a2 = g * a1;
                let a3 = g * a2;
                let v3 = x - *ic2;
                let v1 = a1 * *ic1 + a2 * v3;
                let v2 = *ic2 + a2 * *ic1 + a3 * v3;
                *ic1 = 2.0 * v1 - *ic1;
                *ic2 = 2.0 * v2 - *ic2;
                if !ic1.is_finite() || !ic2.is_finite() {
                    (*ic1, *ic2) = (0.0, 0.0);
                }
                match mode {
                    FilterMode::LowPass => v2,
                    FilterMode::BandPass => v1,
                    FilterMode::HighPass => x - k * v1 - v2,
                    FilterMode::Notch => x - k * v1,
                }
            }
            Unit::Envelope {
                attack,
                decay,
                sustain,
                release,
                gate,
                trigger,
                stage,
                level,
                hold,
                on,
                from,
            } => {
                // Its times and level can follow parameters (a synth's knobs): read each sample.
                let attack = &attack.eval(c).max(0.0);
                let decay = &decay.eval(c).max(0.0);
                let sustain = &sustain.eval(c);
                let release = &release.eval(c).max(0.0);
                if trigger.is_some_and(|t| triggered.get(t).copied().unwrap_or(false)) {
                    // A trigger: from the attack again, held open through it and the decay
                    // (a sample at least: at its top, however short).
                    *hold = (*attack + *decay).max(dt * 0.5);
                    *stage = Stage::Attack;
                    *on = true;
                }
                let gated = gate.as_ref().is_some_and(|g| g.eval(c) > 0.5);
                let open = gated || *hold > 0.0;
                *hold = (*hold - dt).max(0.0);
                if open && !*on {
                    *stage = Stage::Attack;
                } else if !open && *on {
                    *stage = Stage::Release;
                    *from = *level;
                }
                *on = open;
                match stage {
                    Stage::Idle => *level = 0.0,
                    Stage::Attack => {
                        if *attack <= 0.0 {
                            *level = 1.0;
                        } else {
                            *level += dt / *attack;
                        }
                        if *level >= 1.0 {
                            *level = 1.0;
                            *stage = Stage::Decay;
                        }
                    }
                    Stage::Decay => {
                        let s = sustain.clamp(0.0, 1.0);
                        if *decay <= 0.0 {
                            *level = s;
                        } else {
                            *level -= (1.0 - s) * dt / *decay;
                        }
                        if *level <= s {
                            *level = s;
                            *stage = Stage::Sustain;
                        }
                    }
                    Stage::Sustain => *level = sustain.clamp(0.0, 1.0),
                    Stage::Release => {
                        if *release <= 0.0 {
                            *level = 0.0;
                        } else {
                            *level -= *from * dt / *release;
                        }
                        if *level <= 0.0 {
                            *level = 0.0;
                            *stage = Stage::Idle;
                        }
                    }
                }
                *level
            }
            Unit::Shape { input, kind, drive } => {
                let x = input.eval(c) * drive.eval(c);
                match kind {
                    ShapeKind::Tanh => x.tanh(),
                    ShapeKind::Clip => x.clamp(-1.0, 1.0),
                    // Reflected back each time it passes ±1.
                    ShapeKind::Fold => {
                        let t = (x + 1.0).rem_euclid(4.0);
                        if t < 2.0 { t - 1.0 } else { 3.0 - t }
                    }
                }
            }
            Unit::Crush {
                input,
                bits,
                rate,
                acc,
                held,
            } => {
                let x = input.eval(c);
                *acc += rate.eval(c).max(0.0) * dt;
                if *acc >= 1.0 {
                    *acc = acc.fract();
                    let levels = 2f32.powf(bits.eval(c).clamp(1.0, 24.0) - 1.0);
                    *held = (x * levels).round() / levels;
                }
                *held
            }
            Unit::Delay {
                input,
                time,
                feedback,
                buf,
                at,
            } => {
                let x = input.eval(c);
                let len = buf.len();
                if len < 2 {
                    return x;
                }
                let back = (time.eval(c).max(0.0) / dt).clamp(1.0, (len - 1) as f32);
                let read = (*at as f32 - back).rem_euclid(len as f32);
                let i = read.floor() as usize % len;
                let j = (i + 1) % len;
                let fr = read - read.floor();
                let a = buf.get(i).copied().unwrap_or(0.0);
                let b = buf.get(j).copied().unwrap_or(0.0);
                let delayed = a + (b - a) * fr;
                let y = x + feedback.eval(c).clamp(-0.995, 0.995) * delayed;
                let y = if y.is_finite() {
                    y.clamp(-64.0, 64.0)
                } else {
                    0.0
                };
                if let Some(s) = buf.get_mut(*at) {
                    *s = y;
                }
                *at = (*at + 1) % len;
                y
            }
            Unit::Lag { input, time, y } => {
                let x = input.eval(c);
                if *time <= 0.0 {
                    *y = x;
                } else {
                    *y += (x - *y) * (1.0 - (-dt / *time).exp());
                }
                *y
            }
            Unit::Math(e) => e.eval(c),
            Unit::Firing {
                rpm,
                times,
                gains,
                decay,
                jitter,
                cycle,
                next,
                next_at,
                level,
            } => {
                let n = times.len();
                if n == 0 {
                    return 0.0;
                }
                *level *= (-dt / decay.max(1e-5)).exp();
                // Four strokes: a cycle every two turns of the crank.
                *cycle += f64::from(rpm.eval(c).max(0.0)) / 120.0 * f64::from(dt);
                let spacing = 1.0 / n as f64;
                // However fast it turns, a bounded number of firings a sample.
                for _ in 0..64 {
                    if *cycle < *next_at {
                        break;
                    }
                    let k = *next;
                    let gain = gains.get(k).copied().unwrap_or(1.0);
                    *level += gain * (1.0 + *jitter * (random(rng) * 2.0 - 1.0));
                    *next += 1;
                    if *next >= n {
                        *next = 0;
                        *cycle -= 1.0;
                    }
                    let base = f64::from(times.get(*next).copied().unwrap_or(0.0));
                    let wobble = f64::from(*jitter) * spacing * 0.25 * f64::from(random(rng) - 0.5);
                    *next_at = base + wobble;
                }
                *level
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Programs and voices.

/// A parameter scripts move.
#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub name: String,
    pub value: f32,
    pub min: f32,
    pub max: f32,
    /// Seconds it takes to glide most of the way (63 %) to a new value.
    pub smooth: f32,
}

/// A synth read from its file and checked: what each of its voices plays.
#[derive(Clone, Debug)]
pub struct Program {
    params: Vec<Param>,
    /// Its events: `start` (fired as it begins) first, then those its envelopes listen to.
    events: Vec<String>,
    units: Vec<Unit>,
    names: Vec<String>,
    output: Expr,
    length: Option<f32>,
    seed: u32,
}

/// What a recorded clip a synth plays holds: its samples (one channel) and their rate.
pub type Samples = (Arc<[f32]>, u32);

fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

impl Program {
    /// Reads a synth's file. `samples` gives the recorded clips it plays (by GUID).
    pub fn parse(
        text: &str,
        samples: &mut dyn FnMut(&str) -> Option<Samples>,
    ) -> Result<Program, String> {
        let file: SynthFile = ron::Options::default()
            .with_default_extension(ron::extensions::Extensions::IMPLICIT_SOME)
            .from_str(text)
            .map_err(|e| e.to_string())?;
        let mut params = Vec::new();
        let mut param_ids = HashMap::new();
        for p in &file.params {
            if !valid_name(&p.name) || reserved(&p.name) {
                return Err(format!(
                    "\"{}\" can't name a parameter (letters, digits and _, not a function's name)",
                    p.name
                ));
            }
            if param_ids.insert(p.name.clone(), params.len()).is_some() {
                return Err(format!("two parameters are called \"{}\"", p.name));
            }
            let (min, max) = (p.min.min(p.max), p.min.max(p.max));
            params.push(Param {
                name: p.name.clone(),
                value: p.value.unwrap_or(min).clamp(min, max),
                min,
                max,
                smooth: p.smooth.max(0.0),
            });
        }
        if file.nodes.is_empty() {
            return Err("a synth needs at least one node".to_owned());
        }
        let mut events = vec!["start".to_owned()];
        let mut node_ids: HashMap<String, usize> = HashMap::new();
        let mut units = Vec::new();
        let mut names = Vec::new();
        for (name, node) in &file.nodes {
            if !valid_name(name) || reserved(name) {
                return Err(format!(
                    "\"{name}\" can't name a node (letters, digits and _, not a function's name)"
                ));
            }
            if param_ids.contains_key(name) || node_ids.contains_key(name) {
                return Err(format!("\"{name}\" names two things"));
            }
            let scope = Scope {
                params: &param_ids,
                nodes: &node_ids,
            };
            let at = |field: &str| format!("{name}'s {field}");
            let unit = match node {
                NodeFile::Osc { wave, freq, width } => Unit::Osc {
                    wave: *wave,
                    freq: scope.compile(freq, &at("freq"))?,
                    width: scope.compile(width, &at("width"))?,
                    phase: 0.0,
                },
                NodeFile::Noise { color } => Unit::Noise {
                    color: *color,
                    b: [0.0; 7],
                },
                NodeFile::Sample {
                    clip,
                    pitch,
                    looping,
                } => {
                    let Some((frames, rate)) = samples(clip) else {
                        return Err(format!("{}: there is no audio clip {clip}", at("clip")));
                    };
                    Unit::Sample {
                        frames,
                        rate: rate as f32,
                        pitch: scope.compile(pitch, &at("pitch"))?,
                        looping: *looping,
                        pos: 0.0,
                    }
                }
                NodeFile::Filter {
                    input,
                    mode,
                    cutoff,
                    resonance,
                } => Unit::Filter {
                    input: scope.compile(input, &at("input"))?,
                    mode: *mode,
                    cutoff: scope.compile(cutoff, &at("cutoff"))?,
                    resonance: scope.compile(resonance, &at("resonance"))?,
                    ic1: 0.0,
                    ic2: 0.0,
                },
                NodeFile::Envelope {
                    attack,
                    decay,
                    sustain,
                    release,
                    gate,
                    trigger,
                } => {
                    if gate.is_none() && trigger.is_none() {
                        return Err(format!(
                            "{name}: an envelope needs a gate, a trigger or both"
                        ));
                    }
                    let trigger = match trigger {
                        Some(t) if !valid_name(t) => {
                            return Err(format!("{}: \"{t}\" can't name an event", at("trigger")));
                        }
                        Some(t) => Some(match events.iter().position(|e| e == t) {
                            Some(i) => i,
                            None => {
                                events.push(t.clone());
                                events.len() - 1
                            }
                        }),
                        None => None,
                    };
                    Unit::Envelope {
                        attack: scope.compile(attack, &at("attack"))?,
                        decay: scope.compile(decay, &at("decay"))?,
                        sustain: scope.compile(sustain, &at("sustain"))?,
                        release: scope.compile(release, &at("release"))?,
                        gate: gate
                            .as_ref()
                            .map(|g| scope.compile(g, &at("gate")))
                            .transpose()?,
                        trigger,
                        stage: Stage::Idle,
                        level: 0.0,
                        hold: 0.0,
                        on: false,
                        from: 0.0,
                    }
                }
                NodeFile::Shape { input, kind, drive } => Unit::Shape {
                    input: scope.compile(input, &at("input"))?,
                    kind: *kind,
                    drive: scope.compile(drive, &at("drive"))?,
                },
                NodeFile::Crush { input, bits, rate } => Unit::Crush {
                    input: scope.compile(input, &at("input"))?,
                    bits: scope.compile(bits, &at("bits"))?,
                    rate: scope.compile(rate, &at("rate"))?,
                    acc: 1.0,
                    held: 0.0,
                },
                NodeFile::Delay {
                    input,
                    time,
                    feedback,
                    max,
                } => {
                    if !(0.0..=10.0).contains(max) {
                        return Err(format!("{}: from 0 to 10 seconds", at("max")));
                    }
                    Unit::Delay {
                        input: scope.compile(input, &at("input"))?,
                        time: scope.compile(time, &at("time"))?,
                        feedback: scope.compile(feedback, &at("feedback"))?,
                        buf: vec![0.0; (max * DELAY_RATE) as usize + 2],
                        at: 0,
                    }
                }
                NodeFile::Lag { input, time } => Unit::Lag {
                    input: scope.compile(input, &at("input"))?,
                    time: time.max(0.0),
                    y: 0.0,
                },
                NodeFile::Math(e) => Unit::Math(scope.compile(e, name)?),
                NodeFile::Firing {
                    rpm,
                    cylinders,
                    intervals,
                    gains,
                    pulse,
                    jitter,
                } => {
                    let n = *cylinders as usize;
                    if !(1..=32).contains(&n) {
                        return Err(format!("{}: from 1 to 32", at("cylinders")));
                    }
                    let times: Vec<f32> = if intervals.is_empty() {
                        (0..n).map(|i| i as f32 / n as f32).collect()
                    } else if intervals.len() != n {
                        return Err(format!("{}: one for each cylinder ({n})", at("intervals")));
                    } else {
                        // The gaps between firings, in degrees of the crank (720 a cycle).
                        let total: f32 = intervals.iter().sum();
                        if intervals.iter().any(|g| *g <= 0.0) || total <= 0.0 {
                            return Err(format!("{}: gaps above 0 degrees", at("intervals")));
                        }
                        let mut t = 0.0;
                        intervals
                            .iter()
                            .map(|g| {
                                let at = t / total;
                                t += g;
                                at
                            })
                            .collect()
                    };
                    if !gains.is_empty() && gains.len() != n {
                        return Err(format!("{}: one for each cylinder ({n})", at("gains")));
                    }
                    Unit::Firing {
                        rpm: scope.compile(rpm, &at("rpm"))?,
                        next_at: f64::from(times.first().copied().unwrap_or(0.0)),
                        times,
                        gains: if gains.is_empty() {
                            vec![1.0; n]
                        } else {
                            gains.clone()
                        },
                        decay: pulse.max(1e-5),
                        jitter: jitter.clamp(0.0, 1.0),
                        cycle: 0.0,
                        next: 0,
                        level: 0.0,
                    }
                }
            };
            node_ids.insert(name.clone(), units.len());
            units.push(unit);
            names.push(name.clone());
        }
        let scope = Scope {
            params: &param_ids,
            nodes: &node_ids,
        };
        let output = scope.compile(&file.output, "output")?;
        if let Some(l) = file.length
            && (!l.is_finite() || l <= 0.0)
        {
            return Err("length: above 0 seconds".to_owned());
        }
        Ok(Program {
            params,
            events,
            units,
            names,
            output,
            length: file.length,
            seed: file.seed.max(1),
        })
    }

    pub fn params(&self) -> &[Param] {
        &self.params
    }

    /// Its events: `start` first.
    pub fn events(&self) -> &[String] {
        &self.events
    }

    /// Its nodes' names, in order.
    pub fn nodes(&self) -> &[String] {
        &self.names
    }

    /// How long it plays, if it ends by itself.
    pub fn length(&self) -> Option<f32> {
        self.length
    }

    pub fn param(&self, name: &str) -> Option<usize> {
        self.params.iter().position(|p| p.name == name)
    }

    pub fn event(&self, name: &str) -> Option<usize> {
        self.events.iter().position(|e| e == name)
    }
}

/// A synth playing: its units' state, its parameters as they glide.
#[derive(Clone, Debug)]
pub struct Voice {
    program: Arc<Program>,
    units: Vec<Unit>,
    outs: Vec<f32>,
    params: Vec<f32>,
    targets: Vec<f32>,
    /// How much of the way to its target each parameter goes a sample, for `coef_dt`.
    coefs: Vec<f32>,
    coef_dt: f32,
    triggered: Vec<bool>,
    rng: u32,
    time: f64,
}

impl Voice {
    pub fn new(program: Arc<Program>) -> Voice {
        let params: Vec<f32> = program.params.iter().map(|p| p.value).collect();
        let mut triggered = vec![false; program.events.len()];
        if let Some(t) = triggered.first_mut() {
            *t = true;
        }
        Voice {
            units: program.units.clone(),
            outs: vec![0.0; program.units.len()],
            targets: params.clone(),
            coefs: vec![1.0; params.len()],
            params,
            coef_dt: 0.0,
            triggered,
            rng: program.seed,
            time: 0.0,
            program,
        }
    }

    pub fn program(&self) -> &Arc<Program> {
        &self.program
    }

    /// Seconds since it began.
    pub fn time(&self) -> f64 {
        self.time
    }

    /// Sets parameter `i` to glide to `v` (kept within its range).
    pub fn set(&mut self, i: usize, v: f32) {
        if let (Some(t), Some(p)) = (self.targets.get_mut(i), self.program.params.get(i))
            && v.is_finite()
        {
            *t = v.clamp(p.min, p.max);
        }
    }

    /// Sets parameter `i` at once, without gliding.
    pub fn jump(&mut self, i: usize, v: f32) {
        self.set(i, v);
        if let (Some(p), Some(t)) = (self.params.get_mut(i), self.targets.get(i)) {
            *p = *t;
        }
    }

    /// Where parameter `i` is now.
    pub fn value(&self, i: usize) -> Option<f32> {
        self.params.get(i).copied()
    }

    /// Fires event `i` (on the next sample).
    pub fn trigger(&mut self, i: usize) {
        if let Some(t) = self.triggered.get_mut(i) {
            *t = true;
        }
    }

    /// From the beginning again (its parameters stay where they are; `start` fires).
    pub fn restart(&mut self) {
        for u in &mut self.units {
            u.reset();
        }
        self.outs.fill(0.0);
        self.time = 0.0;
        self.rng = self.program.seed;
        self.trigger(0);
    }

    /// Whether it has played its length (never, without one).
    pub fn ended(&self) -> bool {
        // Within a microsecond: its time is a sum of steps that don't come out exact.
        self.program
            .length
            .is_some_and(|l| self.time + 1e-6 >= f64::from(l))
    }

    /// Its next sample, `dt` seconds after the last.
    pub fn next(&mut self, dt: f32) -> f32 {
        if dt != self.coef_dt {
            self.coef_dt = dt;
            for (c, p) in self.coefs.iter_mut().zip(&self.program.params) {
                *c = if p.smooth <= 0.0 {
                    1.0
                } else {
                    1.0 - (-dt / p.smooth).exp()
                };
            }
        }
        for ((p, t), c) in self.params.iter_mut().zip(&self.targets).zip(&self.coefs) {
            *p += (*t - *p) * *c;
        }
        let time = self.time as f32;
        for i in 0..self.units.len() {
            let ctx = Ctx {
                params: &self.params,
                outs: &self.outs,
                time,
            };
            let v = match self.units.get_mut(i) {
                Some(u) => u.next(&ctx, dt, &mut self.rng, &self.triggered),
                None => 0.0,
            };
            if let Some(o) = self.outs.get_mut(i) {
                *o = if v.is_finite() { v } else { 0.0 };
            }
        }
        self.triggered.fill(false);
        let out = self.program.output.eval(&Ctx {
            params: &self.params,
            outs: &self.outs,
            time,
        });
        self.time += f64::from(dt);
        out.clamp(-4.0, 4.0)
    }

    /// `seconds` of it at `rate` samples a second (its length at most, if it has one).
    pub fn render(&mut self, rate: u32, seconds: f32) -> Vec<f32> {
        let rate = rate.max(1);
        let seconds = self.program.length.map_or(seconds, |l| l.min(seconds));
        let n = (seconds.max(0.0) * rate as f32) as usize;
        let dt = 1.0 / rate as f32;
        (0..n).map(|_| self.next(dt)).collect()
    }
}

// ---------------------------------------------------------------------------------------------
// Playing one with kira.

fn load(a: &AtomicU32) -> f32 {
    f32::from_bits(a.load(Ordering::Acquire))
}

fn store(a: &AtomicU32, v: f32) {
    a.store(v.to_bits(), Ordering::Release);
}

/// What the game and the audio thread share about a synth playing: written by one, read by
/// the other, without locks.
#[derive(Debug)]
struct Shared {
    targets: Box<[AtomicU32]>,
    /// How many times each event was fired.
    events: Box<[AtomicU32]>,
    volume: AtomicU32,
    /// Over how many seconds the last volume is reached, and a count that goes up with each.
    volume_seconds: AtomicU32,
    volume_count: AtomicU32,
    pitch: AtomicU32,
    looping: AtomicBool,
    paused: AtomicBool,
    stop_seconds: AtomicU32,
    stop: AtomicBool,
    finished: AtomicBool,
    time: AtomicU64,
}

/// A synth to play, as kira plays sounds.
pub struct SynthData {
    voice: Voice,
    volume: f32,
    pitch: f32,
    looping: bool,
    fade_in: f32,
}

impl SynthData {
    pub fn new(program: Arc<Program>) -> SynthData {
        SynthData {
            voice: Voice::new(program),
            volume: 1.0,
            pitch: 1.0,
            looping: false,
            fade_in: 0.0,
        }
    }

    /// 0 to 1.
    pub fn volume(mut self, v: f32) -> Self {
        self.volume = v.max(0.0);
        self
    }

    /// How fast it plays: every frequency and time in it, scaled.
    pub fn pitch(mut self, p: f32) -> Self {
        // (What isn't a number plays as it is.)
        self.pitch = if p.is_finite() {
            p.clamp(0.05, 8.0)
        } else {
            1.0
        };
        self
    }

    /// A synth with a length starts over at its end.
    pub fn looping(mut self, l: bool) -> Self {
        self.looping = l;
        self
    }

    /// Rises from silence over `seconds`.
    pub fn fade_in(mut self, seconds: f32) -> Self {
        self.fade_in = seconds.max(0.0);
        self
    }

    /// Starts with parameter `name` at `v` (no glide); unknown names are ignored.
    pub fn with(mut self, name: &str, v: f32) -> Self {
        if let Some(i) = self.voice.program.param(name) {
            self.voice.jump(i, v);
        }
        self
    }
}

impl SoundData for SynthData {
    type Error = ();
    type Handle = SynthHandle;

    fn into_sound(self) -> Result<(Box<dyn Sound>, SynthHandle), ()> {
        let program = self.voice.program.clone();
        let shared = Arc::new(Shared {
            targets: self
                .voice
                .targets
                .iter()
                .map(|v| AtomicU32::new(v.to_bits()))
                .collect(),
            events: program.events.iter().map(|_| AtomicU32::new(0)).collect(),
            volume: AtomicU32::new(self.volume.to_bits()),
            volume_seconds: AtomicU32::new(0f32.to_bits()),
            volume_count: AtomicU32::new(0),
            pitch: AtomicU32::new(self.pitch.to_bits()),
            looping: AtomicBool::new(self.looping),
            paused: AtomicBool::new(false),
            stop_seconds: AtomicU32::new(0f32.to_bits()),
            stop: AtomicBool::new(false),
            finished: AtomicBool::new(false),
            time: AtomicU64::new(0),
        });
        let sound = SynthSound {
            seen_events: vec![0; program.events.len()],
            voice: self.voice,
            shared: shared.clone(),
            // From silence, over the fade in (and a few milliseconds at least: no click).
            gain: 0.0,
            gain_to: self.volume,
            gain_step: 0.0,
            gain_seconds: self.fade_in.max(0.003),
            seen_volume: 0,
            run: 1.0,
            stopping: None,
            done: false,
        };
        Ok((Box::new(sound), SynthHandle { shared, program }))
    }
}

/// The game's hold on a synth playing.
#[derive(Debug)]
pub struct SynthHandle {
    shared: Arc<Shared>,
    program: Arc<Program>,
}

impl SynthHandle {
    pub fn program(&self) -> &Arc<Program> {
        &self.program
    }

    /// Moves a parameter (it glides there); `false` if it has none of that name.
    pub fn set(&self, name: &str, v: f32) -> bool {
        let Some(i) = self.program.param(name) else {
            return false;
        };
        if let (Some(t), Some(p)) = (self.shared.targets.get(i), self.program.params.get(i))
            && v.is_finite()
        {
            store(t, v.clamp(p.min, p.max));
        }
        true
    }

    /// Where a parameter was last set to.
    pub fn get(&self, name: &str) -> Option<f32> {
        let i = self.program.param(name)?;
        self.shared.targets.get(i).map(load)
    }

    /// Fires an event; `false` if it has none of that name.
    pub fn trigger(&self, name: &str) -> bool {
        let Some(e) = self
            .program
            .event(name)
            .and_then(|i| self.shared.events.get(i))
        else {
            return false;
        };
        e.fetch_add(1, Ordering::AcqRel);
        true
    }

    /// Its volume (0 to 1), reached over `seconds`.
    pub fn set_volume(&self, v: f32, seconds: f32) {
        store(&self.shared.volume, v.max(0.0));
        store(&self.shared.volume_seconds, seconds.max(0.0));
        self.shared.volume_count.fetch_add(1, Ordering::AcqRel);
    }

    /// The volume it was last set to (0 to 1), and over how many seconds.
    pub fn volume(&self) -> (f32, f32) {
        (load(&self.shared.volume), load(&self.shared.volume_seconds))
    }

    pub fn set_pitch(&self, p: f32) {
        if p.is_finite() {
            store(&self.shared.pitch, p.clamp(0.05, 8.0));
        }
    }

    pub fn set_looping(&self, l: bool) {
        self.shared.looping.store(l, Ordering::Release);
    }

    pub fn pause(&self, pause: bool) {
        self.shared.paused.store(pause, Ordering::Release);
    }

    pub fn is_paused(&self) -> bool {
        self.shared.paused.load(Ordering::Acquire)
    }

    /// Stops it, going silent over `seconds`.
    pub fn stop(&self, seconds: f32) {
        store(&self.shared.stop_seconds, seconds.max(0.0));
        self.shared.stop.store(true, Ordering::Release);
    }

    /// Whether it was told to stop (it may still be fading out).
    pub fn stopping(&self) -> bool {
        self.shared.stop.load(Ordering::Acquire)
    }

    /// Whether it ended (stopped, or played its length).
    pub fn finished(&self) -> bool {
        self.shared.finished.load(Ordering::Acquire)
    }

    /// Seconds since it began (since it last started over, looping).
    pub fn time(&self) -> f64 {
        f64::from_bits(self.shared.time.load(Ordering::Acquire))
    }
}

/// A synth on the audio thread.
struct SynthSound {
    voice: Voice,
    shared: Arc<Shared>,
    seen_events: Vec<u32>,
    /// Its volume as heard, and where it's going.
    gain: f32,
    gain_to: f32,
    gain_step: f32,
    gain_seconds: f32,
    seen_volume: u32,
    /// 1 playing, 0 paused (gliding between, so a pause doesn't click).
    run: f32,
    /// Stopping: how much is left (1 to 0) and how much goes a second.
    stopping: Option<(f32, f32)>,
    done: bool,
}

impl Sound for SynthSound {
    fn on_start_processing(&mut self) {
        let s = &self.shared;
        for (i, t) in s.targets.iter().enumerate() {
            self.voice.set(i, load(t));
        }
        for (i, (e, seen)) in s.events.iter().zip(&mut self.seen_events).enumerate() {
            let n = e.load(Ordering::Acquire);
            if n != *seen {
                *seen = n;
                self.voice.trigger(i);
            }
        }
        let count = s.volume_count.load(Ordering::Acquire);
        if count != self.seen_volume {
            self.seen_volume = count;
            self.gain_to = load(&s.volume);
            self.gain_seconds = load(&s.volume_seconds).max(0.003);
            self.gain_step = 0.0;
        }
        if self.stopping.is_none() && s.stop.load(Ordering::Acquire) {
            self.stopping = Some((1.0, 1.0 / load(&s.stop_seconds).max(0.005)));
        }
    }

    fn process(&mut self, out: &mut [Frame], dt: f64, _info: &Info) {
        let dt = dt as f32;
        let pitch = load(&self.shared.pitch).clamp(0.05, 8.0);
        let paused = self.shared.paused.load(Ordering::Acquire);
        let looping = self.shared.looping.load(Ordering::Acquire);
        if self.gain_step == 0.0 && self.gain != self.gain_to {
            self.gain_step = (self.gain_to - self.gain).abs() * dt / self.gain_seconds;
        }
        for f in out.iter_mut() {
            if self.done {
                *f = Frame::ZERO;
                continue;
            }
            // Pausing and resuming glide over 10 ms.
            let want = if paused { 0.0 } else { 1.0 };
            if self.run != want {
                let step = dt / 0.01;
                self.run = if want > self.run {
                    (self.run + step).min(1.0)
                } else {
                    (self.run - step).max(0.0)
                };
            }
            if paused && self.run <= 0.0 {
                *f = Frame::ZERO;
                continue;
            }
            if self.gain != self.gain_to {
                let step = self.gain_step.max(1e-7);
                self.gain = if self.gain_to > self.gain {
                    (self.gain + step).min(self.gain_to)
                } else {
                    (self.gain - step).max(self.gain_to)
                };
            } else {
                self.gain_step = 0.0;
            }
            let mut amp = self.gain * self.run;
            if let Some((left, per_second)) = &mut self.stopping {
                *left -= *per_second * dt;
                if *left <= 0.0 {
                    self.done = true;
                    *f = Frame::ZERO;
                    continue;
                }
                amp *= *left;
            }
            let s = self.voice.next(dt * pitch) * amp;
            *f = Frame { left: s, right: s };
            if self.voice.ended() {
                if looping {
                    self.voice.restart();
                } else {
                    self.done = true;
                }
            }
        }
        self.shared
            .time
            .store(self.voice.time().to_bits(), Ordering::Release);
        if self.done {
            self.shared.finished.store(true, Ordering::Release);
        }
    }

    fn finished(&self) -> bool {
        self.done
    }
}

#[cfg(test)]
mod tests;
