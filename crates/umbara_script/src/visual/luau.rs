//! A Luau parser, enough to turn a script into a graph: its statements and expressions,
//! with where each is in the text (what has no node is kept as that text). Types are read
//! past (their text kept where a graph needs it: a local's, a cast's), comments are kept
//! for the statements they're above.

use std::fmt;

/// Where something is in the text: bytes `start..end`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    IDiv,
    Mod,
    Pow,
    Concat,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

impl BinOp {
    pub fn symbol(self) -> &'static str {
        match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::IDiv => "//",
            BinOp::Mod => "%",
            BinOp::Pow => "^",
            BinOp::Concat => "..",
            BinOp::Eq => "==",
            BinOp::Ne => "~=",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
            BinOp::And => "and",
            BinOp::Or => "or",
        }
    }

    pub fn from_symbol(s: &str) -> Option<BinOp> {
        Some(match s {
            "+" => BinOp::Add,
            "-" => BinOp::Sub,
            "*" => BinOp::Mul,
            "/" => BinOp::Div,
            "//" => BinOp::IDiv,
            "%" => BinOp::Mod,
            "^" => BinOp::Pow,
            ".." => BinOp::Concat,
            "==" => BinOp::Eq,
            "~=" => BinOp::Ne,
            "<" => BinOp::Lt,
            "<=" => BinOp::Le,
            ">" => BinOp::Gt,
            ">=" => BinOp::Ge,
            "and" => BinOp::And,
            "or" => BinOp::Or,
            _ => return None,
        })
    }

    /// (left, right) binding power: higher binds tighter; right-associative when right <
    /// left.
    fn power(self) -> (u8, u8) {
        match self {
            BinOp::Or => (1, 2),
            BinOp::And => (3, 4),
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => (5, 6),
            BinOp::Concat => (8, 7),
            BinOp::Add | BinOp::Sub => (9, 10),
            BinOp::Mul | BinOp::Div | BinOp::IDiv | BinOp::Mod => (11, 12),
            BinOp::Pow => (15, 14),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
    Len,
}

impl UnOp {
    pub fn symbol(self) -> &'static str {
        match self {
            UnOp::Neg => "-",
            UnOp::Not => "not ",
            UnOp::Len => "#",
        }
    }
}

/// Unary operators bind tighter than every binary one but `^`.
const UNARY_POWER: u8 = 13;

#[derive(Clone, Debug, PartialEq)]
pub enum ExprKind {
    Nil,
    Bool(bool),
    /// As written.
    Number(String),
    /// As written, quotes and all.
    Str(String),
    Vararg,
    Name(String),
    Field(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    Call(Box<Expr>, Vec<Expr>),
    Method(Box<Expr>, String, Vec<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Unary(UnOp, Box<Expr>),
    Paren(Box<Expr>),
    /// `e :: T`: the type as written.
    Cast(Box<Expr>, String),
    /// `if c then a elseif … else b`.
    IfElse(Vec<(Expr, Expr)>, Box<Expr>),
    /// A function, a table, an interpolated string: kept as written.
    Other,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

/// A name a function is declared under: `a.b.c` or `a.b:c`.
#[derive(Clone, Debug, PartialEq)]
pub struct FuncName {
    pub path: Vec<String>,
    pub method: Option<String>,
}

/// A parameter or a local: its name and type (as written).
#[derive(Clone, Debug, PartialEq)]
pub struct Binding {
    pub name: String,
    pub ty: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum StatKind {
    Local {
        names: Vec<Binding>,
        values: Vec<Expr>,
    },
    Assign {
        targets: Vec<Expr>,
        values: Vec<Expr>,
    },
    Compound {
        op: BinOp,
        target: Expr,
        value: Expr,
    },
    Call(Expr),
    If {
        branches: Vec<(Expr, Block)>,
        otherwise: Option<Block>,
    },
    While(Expr, Block),
    Repeat(Block, Expr),
    NumFor {
        var: Binding,
        start: Expr,
        end: Expr,
        step: Option<Expr>,
        body: Block,
    },
    GenFor {
        vars: Vec<Binding>,
        exprs: Vec<Expr>,
        body: Block,
    },
    Do(Block),
    Function {
        local: bool,
        name: FuncName,
        params: Vec<Binding>,
        vararg: bool,
        body: Block,
    },
    Return(Vec<Expr>),
    Break,
    Continue,
    /// `type X = …`, `export type …`.
    Type,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Stat {
    pub kind: StatKind,
    pub span: Span,
    /// The comments on the lines just above it, without their `--`.
    pub comments: Vec<String>,
}

pub type Block = Vec<Stat>;

/// A text's tokens, and its comments (where, and what they say).
type Lexed = (Vec<Token>, Vec<(Span, String)>);

/// What went wrong, and where (a line, from 1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Name(String),
    Number(String),
    Str(String),
    /// An interpolated string (backticks).
    Interp,
    Sym(&'static str),
    Eof,
}

#[derive(Clone, Debug)]
struct Token {
    tok: Tok,
    span: Span,
}

const SYMBOLS: &[&str] = &[
    "...", "//=", "..=", "==", "~=", "<=", ">=", "//", "..", "::", "->", "+=", "-=", "*=", "/=",
    "%=", "^=", "+", "-", "*", "/", "%", "^", "#", "&", "|", "<", ">", "=", "(", ")", "{", "}",
    "[", "]", ";", ":", ",", ".", "?", "~",
];

const KEYWORDS: &[&str] = &[
    "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "if", "in", "local",
    "nil", "not", "or", "repeat", "return", "then", "true", "until", "while",
];

struct Lexer<'a> {
    src: &'a str,
    pos: usize,
    tokens: Vec<Token>,
    /// Comments: where each is, and its text.
    comments: Vec<(Span, String)>,
}

impl<'a> Lexer<'a> {
    fn bytes(&self) -> &[u8] {
        self.src.as_bytes()
    }

    fn at(&self, k: usize) -> u8 {
        self.bytes().get(self.pos + k).copied().unwrap_or(0)
    }

    fn err(&self, message: &str) -> ParseError {
        ParseError {
            line: line_of(self.src, self.pos),
            message: message.to_owned(),
        }
    }

    /// `[[`, `[=[`…: how many `=`, if a long bracket opens here.
    fn long_open(&self) -> Option<usize> {
        if self.at(0) != b'[' {
            return None;
        }
        let mut n = 0;
        while self.at(1 + n) == b'=' {
            n += 1;
        }
        (self.at(1 + n) == b'[').then_some(n)
    }

    fn skip_long(&mut self, level: usize) -> Result<(), ParseError> {
        let close = format!("]{}]", "=".repeat(level));
        self.pos += level + 2;
        match self.src[self.pos..].find(&close) {
            Some(k) => {
                self.pos += k + close.len();
                Ok(())
            }
            None => Err(self.err("a long string or comment isn't closed")),
        }
    }

    fn run(mut self) -> Result<Lexed, ParseError> {
        loop {
            let c = self.at(0);
            if c == 0 && self.pos >= self.src.len() {
                break;
            }
            if c.is_ascii_whitespace() {
                self.pos += 1;
                continue;
            }
            let start = self.pos;
            if c == b'-' && self.at(1) == b'-' {
                self.pos += 2;
                if let Some(level) = self.long_open() {
                    let body = self.pos;
                    self.skip_long(level)?;
                    let text = &self.src[body + level + 2..self.pos - level - 2];
                    self.comments.push((
                        Span {
                            start,
                            end: self.pos,
                        },
                        text.trim().to_owned(),
                    ));
                } else {
                    let end = self.src[self.pos..]
                        .find('\n')
                        .map_or(self.src.len(), |k| self.pos + k);
                    let text = self.src[self.pos..end].trim().to_owned();
                    self.pos = end;
                    self.comments.push((
                        Span {
                            start,
                            end: self.pos,
                        },
                        text,
                    ));
                }
                continue;
            }
            let tok = if c.is_ascii_alphabetic() || c == b'_' {
                while self.at(0).is_ascii_alphanumeric() || self.at(0) == b'_' {
                    self.pos += 1;
                }
                Tok::Name(self.src[start..self.pos].to_owned())
            } else if c.is_ascii_digit() || (c == b'.' && self.at(1).is_ascii_digit()) {
                self.number();
                Tok::Number(self.src[start..self.pos].to_owned())
            } else if c == b'"' || c == b'\'' {
                self.quoted(c)?;
                Tok::Str(self.src[start..self.pos].to_owned())
            } else if c == b'`' {
                self.interpolated()?;
                Tok::Interp
            } else if let Some(level) = self.long_open() {
                self.skip_long(level)?;
                Tok::Str(self.src[start..self.pos].to_owned())
            } else {
                let rest = &self.src[self.pos..];
                let Some(s) = SYMBOLS.iter().find(|s| rest.starts_with(**s)) else {
                    return Err(self.err(&format!(
                        "unexpected character {:?}",
                        rest.chars().next().unwrap_or(' ')
                    )));
                };
                self.pos += s.len();
                Tok::Sym(s)
            };
            self.tokens.push(Token {
                tok,
                span: Span {
                    start,
                    end: self.pos,
                },
            });
        }
        self.tokens.push(Token {
            tok: Tok::Eof,
            span: Span {
                start: self.src.len(),
                end: self.src.len(),
            },
        });
        Ok((self.tokens, self.comments))
    }

    fn number(&mut self) {
        if self.at(0) == b'0' && matches!(self.at(1), b'x' | b'X' | b'b' | b'B') {
            self.pos += 2;
            while self.at(0).is_ascii_hexdigit() || self.at(0) == b'_' {
                self.pos += 1;
            }
            return;
        }
        while self.at(0).is_ascii_digit() || self.at(0) == b'.' || self.at(0) == b'_' {
            if self.at(0) == b'.' && self.at(1) == b'.' {
                break;
            }
            self.pos += 1;
        }
        if matches!(self.at(0), b'e' | b'E') {
            self.pos += 1;
            if matches!(self.at(0), b'+' | b'-') {
                self.pos += 1;
            }
            while self.at(0).is_ascii_digit() {
                self.pos += 1;
            }
        }
    }

    fn quoted(&mut self, q: u8) -> Result<(), ParseError> {
        self.pos += 1;
        loop {
            match self.at(0) {
                0 if self.pos >= self.src.len() => return Err(self.err("a string isn't closed")),
                b'\\' => self.pos += 2,
                b'\n' => return Err(self.err("a string isn't closed")),
                c if c == q => {
                    self.pos += 1;
                    return Ok(());
                }
                _ => self.pos += 1,
            }
        }
    }

    /// A backtick string, its `{expressions}` (with strings and braces in them) skipped.
    fn interpolated(&mut self) -> Result<(), ParseError> {
        self.pos += 1;
        loop {
            match self.at(0) {
                0 if self.pos >= self.src.len() => return Err(self.err("a string isn't closed")),
                b'\\' => self.pos += 2,
                b'`' => {
                    self.pos += 1;
                    return Ok(());
                }
                b'{' => {
                    self.pos += 1;
                    let mut depth = 1;
                    while depth > 0 {
                        match self.at(0) {
                            0 if self.pos >= self.src.len() => {
                                return Err(self.err("a string isn't closed"));
                            }
                            b'{' => {
                                depth += 1;
                                self.pos += 1;
                            }
                            b'}' => {
                                depth -= 1;
                                self.pos += 1;
                            }
                            q @ (b'"' | b'\'') => self.quoted(q)?,
                            b'`' => self.interpolated()?,
                            _ => self.pos += 1,
                        }
                    }
                }
                _ => self.pos += 1,
            }
        }
    }
}

/// The line (from 1) byte `pos` of `src` is on.
pub fn line_of(src: &str, pos: usize) -> usize {
    src.as_bytes()[..pos.min(src.len())]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
        + 1
}

struct Parser<'a> {
    src: &'a str,
    toks: Vec<Token>,
    k: usize,
    comments: Vec<(Span, String)>,
    /// Where the last statement ended (comments after it and before the next are the
    /// next's).
    last_end: usize,
}

/// Parses a script.
pub fn parse(src: &str) -> Result<Block, ParseError> {
    let lexer = Lexer {
        src,
        pos: 0,
        tokens: Vec::new(),
        comments: Vec::new(),
    };
    let (toks, comments) = lexer.run()?;
    let mut p = Parser {
        src,
        toks,
        k: 0,
        comments,
        last_end: 0,
    };
    let block = p.block()?;
    if p.peek() != &Tok::Eof {
        return Err(p.err("expected the end of the script"));
    }
    Ok(block)
}

impl<'a> Parser<'a> {
    fn peek(&self) -> &Tok {
        &self.toks[self.k.min(self.toks.len() - 1)].tok
    }

    fn peek_at(&self, n: usize) -> &Tok {
        &self.toks[(self.k + n).min(self.toks.len() - 1)].tok
    }

    fn span(&self) -> Span {
        self.toks[self.k.min(self.toks.len() - 1)].span
    }

    /// Where the token before this one ended.
    fn prev_end(&self) -> usize {
        if self.k == 0 {
            0
        } else {
            self.toks[self.k - 1].span.end
        }
    }

    fn next(&mut self) -> Token {
        let t = self.toks[self.k.min(self.toks.len() - 1)].clone();
        if self.k < self.toks.len() - 1 {
            self.k += 1;
        }
        t
    }

    fn err(&self, message: &str) -> ParseError {
        ParseError {
            line: line_of(self.src, self.span().start),
            message: message.to_owned(),
        }
    }

    fn is_sym(&self, s: &str) -> bool {
        matches!(self.peek(), Tok::Sym(x) if *x == s)
    }

    fn is_kw(&self, s: &str) -> bool {
        matches!(self.peek(), Tok::Name(x) if x == s)
    }

    fn eat_sym(&mut self, s: &str) -> bool {
        if self.is_sym(s) {
            self.next();
            true
        } else {
            false
        }
    }

    fn eat_kw(&mut self, s: &str) -> bool {
        if self.is_kw(s) {
            self.next();
            true
        } else {
            false
        }
    }

    fn expect_sym(&mut self, s: &str) -> Result<(), ParseError> {
        if self.eat_sym(s) {
            Ok(())
        } else {
            Err(self.err(&format!("expected '{s}'")))
        }
    }

    fn expect_kw(&mut self, s: &str) -> Result<(), ParseError> {
        if self.eat_kw(s) {
            Ok(())
        } else {
            Err(self.err(&format!("expected '{s}'")))
        }
    }

    fn name(&mut self) -> Result<String, ParseError> {
        match self.peek().clone() {
            Tok::Name(n) if !KEYWORDS.contains(&n.as_str()) => {
                self.next();
                Ok(n)
            }
            _ => Err(self.err("expected a name")),
        }
    }

    /// Ends a block: `end`, `else`, `elseif`, `until`, or the end of the text.
    fn block_ends(&self) -> bool {
        matches!(self.peek(), Tok::Eof)
            || ["end", "else", "elseif", "until"]
                .iter()
                .any(|k| self.is_kw(k))
    }

    fn block(&mut self) -> Result<Block, ParseError> {
        let mut out = Vec::new();
        while !self.block_ends() {
            if self.eat_sym(";") {
                continue;
            }
            let start = self.span().start;
            let comments: Vec<String> = self
                .comments
                .iter()
                .filter(|(s, _)| s.start >= self.last_end && s.end <= start)
                .map(|(_, t)| t.clone())
                .collect();
            let kind = self.statement()?;
            let end = self.prev_end();
            self.last_end = end;
            out.push(Stat {
                kind,
                span: Span { start, end },
                comments,
            });
            let last = matches!(
                out.last().map(|s| &s.kind),
                Some(StatKind::Return(_) | StatKind::Break | StatKind::Continue)
            );
            self.eat_sym(";");
            if last && self.block_ends() {
                break;
            }
        }
        Ok(out)
    }

    fn statement(&mut self) -> Result<StatKind, ParseError> {
        if let Tok::Name(n) = self.peek().clone() {
            match n.as_str() {
                "local" => {
                    self.next();
                    if self.eat_kw("function") {
                        let name = self.name()?;
                        let (params, vararg, body) = self.func_body()?;
                        return Ok(StatKind::Function {
                            local: true,
                            name: FuncName {
                                path: vec![name],
                                method: None,
                            },
                            params,
                            vararg,
                            body,
                        });
                    }
                    let mut names = vec![self.binding()?];
                    while self.eat_sym(",") {
                        names.push(self.binding()?);
                    }
                    let values = if self.eat_sym("=") {
                        self.expr_list()?
                    } else {
                        Vec::new()
                    };
                    return Ok(StatKind::Local { names, values });
                }
                "function" => {
                    self.next();
                    let mut path = vec![self.name()?];
                    while self.eat_sym(".") {
                        path.push(self.name()?);
                    }
                    let method = if self.eat_sym(":") {
                        Some(self.name()?)
                    } else {
                        None
                    };
                    let (params, vararg, body) = self.func_body()?;
                    return Ok(StatKind::Function {
                        local: false,
                        name: FuncName { path, method },
                        params,
                        vararg,
                        body,
                    });
                }
                "if" => {
                    self.next();
                    let mut branches = Vec::new();
                    let cond = self.expr()?;
                    self.expect_kw("then")?;
                    branches.push((cond, self.block()?));
                    let mut otherwise = None;
                    loop {
                        if self.eat_kw("elseif") {
                            let c = self.expr()?;
                            self.expect_kw("then")?;
                            branches.push((c, self.block()?));
                        } else if self.eat_kw("else") {
                            otherwise = Some(self.block()?);
                        } else {
                            self.expect_kw("end")?;
                            break;
                        }
                    }
                    return Ok(StatKind::If {
                        branches,
                        otherwise,
                    });
                }
                "while" => {
                    self.next();
                    let c = self.expr()?;
                    self.expect_kw("do")?;
                    let body = self.block()?;
                    self.expect_kw("end")?;
                    return Ok(StatKind::While(c, body));
                }
                "repeat" => {
                    self.next();
                    let body = self.block()?;
                    self.expect_kw("until")?;
                    let c = self.expr()?;
                    return Ok(StatKind::Repeat(body, c));
                }
                "do" => {
                    self.next();
                    let body = self.block()?;
                    self.expect_kw("end")?;
                    return Ok(StatKind::Do(body));
                }
                "for" => {
                    self.next();
                    let first = self.binding()?;
                    if self.eat_sym("=") {
                        let start = self.expr()?;
                        self.expect_sym(",")?;
                        let end = self.expr()?;
                        let step = if self.eat_sym(",") {
                            Some(self.expr()?)
                        } else {
                            None
                        };
                        self.expect_kw("do")?;
                        let body = self.block()?;
                        self.expect_kw("end")?;
                        return Ok(StatKind::NumFor {
                            var: first,
                            start,
                            end,
                            step,
                            body,
                        });
                    }
                    let mut vars = vec![first];
                    while self.eat_sym(",") {
                        vars.push(self.binding()?);
                    }
                    self.expect_kw("in")?;
                    let exprs = self.expr_list()?;
                    self.expect_kw("do")?;
                    let body = self.block()?;
                    self.expect_kw("end")?;
                    return Ok(StatKind::GenFor { vars, exprs, body });
                }
                "return" => {
                    self.next();
                    let values = if self.block_ends() || self.is_sym(";") {
                        Vec::new()
                    } else {
                        self.expr_list()?
                    };
                    return Ok(StatKind::Return(values));
                }
                "break" => {
                    self.next();
                    return Ok(StatKind::Break);
                }
                "continue" if !matches!(self.peek_at(1), Tok::Sym("=" | "(" | "." | ":" | "[")) => {
                    self.next();
                    return Ok(StatKind::Continue);
                }
                "type" | "export"
                    if matches!(self.peek_at(1), Tok::Name(_))
                        && (n == "type"
                            || matches!(self.peek_at(1), Tok::Name(t) if t == "type")) =>
                {
                    if n == "export" {
                        self.next();
                    }
                    self.next();
                    self.name()?;
                    if self.is_sym("<") {
                        self.skip_generics()?;
                    }
                    self.expect_sym("=")?;
                    self.skip_type()?;
                    return Ok(StatKind::Type);
                }
                _ => {}
            }
        }
        // An assignment or a call.
        let first = self.suffixed()?;
        for (sym, op) in [
            ("+=", BinOp::Add),
            ("-=", BinOp::Sub),
            ("*=", BinOp::Mul),
            ("/=", BinOp::Div),
            ("//=", BinOp::IDiv),
            ("%=", BinOp::Mod),
            ("^=", BinOp::Pow),
            ("..=", BinOp::Concat),
        ] {
            if self.eat_sym(sym) {
                let value = self.expr()?;
                return Ok(StatKind::Compound {
                    op,
                    target: first,
                    value,
                });
            }
        }
        if self.is_sym("=") || self.is_sym(",") {
            let mut targets = vec![first];
            while self.eat_sym(",") {
                targets.push(self.suffixed()?);
            }
            self.expect_sym("=")?;
            let values = self.expr_list()?;
            return Ok(StatKind::Assign { targets, values });
        }
        match first.kind {
            ExprKind::Call(..) | ExprKind::Method(..) => Ok(StatKind::Call(first)),
            _ => Err(self.err("expected a call or an assignment")),
        }
    }

    fn binding(&mut self) -> Result<Binding, ParseError> {
        let name = self.name()?;
        let ty = if self.eat_sym(":") {
            Some(self.type_text()?)
        } else {
            None
        };
        Ok(Binding { name, ty })
    }

    /// `(params) [: ret] body end`.
    fn func_body(&mut self) -> Result<(Vec<Binding>, bool, Block), ParseError> {
        if self.is_sym("<") {
            self.skip_generics()?;
        }
        self.expect_sym("(")?;
        let mut params = Vec::new();
        let mut vararg = false;
        if !self.is_sym(")") {
            loop {
                if self.eat_sym("...") {
                    vararg = true;
                    if self.eat_sym(":") {
                        self.skip_type()?;
                    }
                    break;
                }
                params.push(self.binding()?);
                if !self.eat_sym(",") {
                    break;
                }
            }
        }
        self.expect_sym(")")?;
        if self.eat_sym(":") {
            self.skip_type()?;
        }
        let saved = self.last_end;
        self.last_end = self.prev_end();
        let body = self.block()?;
        self.last_end = saved;
        self.expect_kw("end")?;
        Ok((params, vararg, body))
    }

    fn expr_list(&mut self) -> Result<Vec<Expr>, ParseError> {
        let mut v = vec![self.expr()?];
        while self.eat_sym(",") {
            v.push(self.expr()?);
        }
        Ok(v)
    }

    pub fn expr(&mut self) -> Result<Expr, ParseError> {
        self.binary(0)
    }

    fn binary(&mut self, min: u8) -> Result<Expr, ParseError> {
        let start = self.span().start;
        let mut left = if let Some(op) = self.unary_op() {
            self.next();
            let operand = self.binary(UNARY_POWER)?;
            Expr {
                kind: ExprKind::Unary(op, Box::new(operand)),
                span: Span {
                    start,
                    end: self.prev_end(),
                },
            }
        } else {
            self.simple()?
        };
        loop {
            let op = match self.peek() {
                Tok::Sym(s) => BinOp::from_symbol(s),
                Tok::Name(n) if n == "and" || n == "or" => BinOp::from_symbol(n),
                _ => None,
            };
            let Some(op) = op else {
                break;
            };
            let (l, r) = op.power();
            if l < min {
                break;
            }
            self.next();
            let right = self.binary(r)?;
            left = Expr {
                kind: ExprKind::Binary(op, Box::new(left), Box::new(right)),
                span: Span {
                    start,
                    end: self.prev_end(),
                },
            };
        }
        Ok(left)
    }

    fn unary_op(&self) -> Option<UnOp> {
        match self.peek() {
            Tok::Sym("-") => Some(UnOp::Neg),
            Tok::Sym("#") => Some(UnOp::Len),
            Tok::Name(n) if n == "not" => Some(UnOp::Not),
            _ => None,
        }
    }

    /// A simple expression and its `:: T`.
    fn simple(&mut self) -> Result<Expr, ParseError> {
        let start = self.span().start;
        let kind = match self.peek().clone() {
            Tok::Number(n) => {
                self.next();
                ExprKind::Number(n)
            }
            Tok::Str(s) => {
                self.next();
                ExprKind::Str(s)
            }
            Tok::Interp => {
                self.next();
                ExprKind::Other
            }
            Tok::Sym("...") => {
                self.next();
                ExprKind::Vararg
            }
            Tok::Sym("{") => {
                self.skip_balanced("{", "}")?;
                ExprKind::Other
            }
            Tok::Name(n) if n == "nil" => {
                self.next();
                ExprKind::Nil
            }
            Tok::Name(n) if n == "true" || n == "false" => {
                self.next();
                ExprKind::Bool(n == "true")
            }
            Tok::Name(n) if n == "function" => {
                self.next();
                self.func_body()?;
                ExprKind::Other
            }
            Tok::Name(n) if n == "if" => {
                self.next();
                let mut arms = Vec::new();
                let c = self.expr()?;
                self.expect_kw("then")?;
                let a = self.expr()?;
                arms.push((c, a));
                let otherwise = loop {
                    if self.eat_kw("elseif") {
                        let c = self.expr()?;
                        self.expect_kw("then")?;
                        let a = self.expr()?;
                        arms.push((c, a));
                    } else {
                        self.expect_kw("else")?;
                        break self.expr()?;
                    }
                };
                ExprKind::IfElse(arms, Box::new(otherwise))
            }
            _ => return self.cast(start, |p| p.suffixed()),
        };
        let e = Expr {
            kind,
            span: Span {
                start,
                end: self.prev_end(),
            },
        };
        self.cast(start, move |_| Ok(e))
    }

    fn cast(
        &mut self,
        start: usize,
        inner: impl FnOnce(&mut Self) -> Result<Expr, ParseError>,
    ) -> Result<Expr, ParseError> {
        let mut e = inner(self)?;
        while self.eat_sym("::") {
            let ty = self.type_text()?;
            e = Expr {
                kind: ExprKind::Cast(Box::new(e), ty),
                span: Span {
                    start,
                    end: self.prev_end(),
                },
            };
        }
        Ok(e)
    }

    /// A name or `( expr )`, then its fields, indexes and calls.
    fn suffixed(&mut self) -> Result<Expr, ParseError> {
        let start = self.span().start;
        let mut e = if self.eat_sym("(") {
            let inner = self.expr()?;
            self.expect_sym(")")?;
            Expr {
                kind: ExprKind::Paren(Box::new(inner)),
                span: Span {
                    start,
                    end: self.prev_end(),
                },
            }
        } else {
            let n = self.name()?;
            Expr {
                kind: ExprKind::Name(n),
                span: Span {
                    start,
                    end: self.prev_end(),
                },
            }
        };
        loop {
            let kind = if self.eat_sym(".") {
                let f = self.name_or_keyword()?;
                ExprKind::Field(Box::new(e), f)
            } else if self.is_sym("[") {
                self.next();
                let i = self.expr()?;
                self.expect_sym("]")?;
                ExprKind::Index(Box::new(e), Box::new(i))
            } else if self.is_sym(":") && matches!(self.peek_at(1), Tok::Name(_)) {
                // A method call (a `:` before a type is a statement's business, not ours).
                self.next();
                let m = self.name_or_keyword()?;
                let args = self.call_args()?;
                ExprKind::Method(Box::new(e), m, args)
            } else if self.is_sym("(") || self.is_sym("{") || matches!(self.peek(), Tok::Str(_)) {
                let args = self.call_args()?;
                ExprKind::Call(Box::new(e), args)
            } else {
                break;
            };
            e = Expr {
                kind,
                span: Span {
                    start,
                    end: self.prev_end(),
                },
            };
        }
        Ok(e)
    }

    /// A field's name can be a keyword (`t.end`).
    fn name_or_keyword(&mut self) -> Result<String, ParseError> {
        match self.peek().clone() {
            Tok::Name(n) => {
                self.next();
                Ok(n)
            }
            _ => Err(self.err("expected a name")),
        }
    }

    fn call_args(&mut self) -> Result<Vec<Expr>, ParseError> {
        let start = self.span().start;
        if let Tok::Str(s) = self.peek().clone() {
            self.next();
            return Ok(vec![Expr {
                kind: ExprKind::Str(s),
                span: Span {
                    start,
                    end: self.prev_end(),
                },
            }]);
        }
        if self.is_sym("{") {
            self.skip_balanced("{", "}")?;
            return Ok(vec![Expr {
                kind: ExprKind::Other,
                span: Span {
                    start,
                    end: self.prev_end(),
                },
            }]);
        }
        self.expect_sym("(")?;
        if self.eat_sym(")") {
            return Ok(Vec::new());
        }
        let args = self.expr_list()?;
        self.expect_sym(")")?;
        Ok(args)
    }

    fn skip_balanced(&mut self, open: &str, close: &str) -> Result<(), ParseError> {
        self.expect_sym(open)?;
        let mut depth = 1;
        while depth > 0 {
            match self.next().tok {
                Tok::Eof => return Err(self.err(&format!("expected '{close}'"))),
                Tok::Sym(s) if s == open => depth += 1,
                Tok::Sym(s) if s == close => depth -= 1,
                _ => {}
            }
        }
        Ok(())
    }

    fn skip_generics(&mut self) -> Result<(), ParseError> {
        self.skip_balanced("<", ">")
    }

    /// A type, read past: its text.
    fn type_text(&mut self) -> Result<String, ParseError> {
        let start = self.span().start;
        self.skip_type()?;
        Ok(self.src[start..self.prev_end()].trim().to_owned())
    }

    fn skip_type(&mut self) -> Result<(), ParseError> {
        self.eat_sym("|");
        self.eat_sym("&");
        loop {
            self.skip_simple_type()?;
            while self.eat_sym("?") {}
            if !(self.eat_sym("|") || self.eat_sym("&")) {
                return Ok(());
            }
        }
    }

    fn skip_simple_type(&mut self) -> Result<(), ParseError> {
        match self.peek().clone() {
            Tok::Sym("{") => self.skip_balanced("{", "}"),
            Tok::Sym("(") => {
                self.skip_balanced("(", ")")?;
                if self.eat_sym("->") {
                    self.skip_type()?;
                }
                Ok(())
            }
            Tok::Sym("<") => {
                // A generic function type: `<T>(T) -> T`.
                self.skip_generics()?;
                self.skip_simple_type()
            }
            Tok::Sym("...") => {
                self.next();
                self.skip_simple_type()
            }
            Tok::Str(_) => {
                self.next();
                Ok(())
            }
            Tok::Name(n) if n == "typeof" => {
                self.next();
                self.skip_balanced("(", ")")
            }
            Tok::Name(_) => {
                self.next();
                while self.eat_sym(".") {
                    self.name_or_keyword()?;
                }
                if self.is_sym("<") {
                    self.skip_generics()?;
                }
                Ok(())
            }
            _ => Err(self.err("expected a type")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(src: &str) -> StatKind {
        match parse(src) {
            Ok(mut b) if b.len() == 1 => b.remove(0).kind,
            other => unreachable!("{other:?}"),
        }
    }

    #[test]
    fn operators_bind_as_luau_binds_them() {
        let StatKind::Local { values, .. } = one("local x = 1 + 2 * 3 ^ 2 ^ 1 .. 'a' .. 'b'")
        else {
            unreachable!()
        };
        // ((1 + (2 * (3 ^ (2 ^ 1)))) .. ('a' .. 'b'))
        let ExprKind::Binary(BinOp::Concat, l, r) = &values[0].kind else {
            unreachable!("{values:?}")
        };
        assert!(matches!(r.kind, ExprKind::Binary(BinOp::Concat, ..)));
        let ExprKind::Binary(BinOp::Add, _, m) = &l.kind else {
            unreachable!()
        };
        let ExprKind::Binary(BinOp::Mul, _, p) = &m.kind else {
            unreachable!()
        };
        let ExprKind::Binary(BinOp::Pow, _, p2) = &p.kind else {
            unreachable!()
        };
        assert!(matches!(p2.kind, ExprKind::Binary(BinOp::Pow, ..)));
        let StatKind::Local { values, .. } = one("local y = not a == b and -c < d or e") else {
            unreachable!()
        };
        // (((not a) == b) and ((-c) < d)) or e
        let ExprKind::Binary(BinOp::Or, l, _) = &values[0].kind else {
            unreachable!()
        };
        let ExprKind::Binary(BinOp::And, a, _) = &l.kind else {
            unreachable!()
        };
        let ExprKind::Binary(BinOp::Eq, n, _) = &a.kind else {
            unreachable!()
        };
        assert!(matches!(n.kind, ExprKind::Unary(UnOp::Not, _)));
    }

    #[test]
    fn a_game_script_is_read_with_its_types_and_comments() {
        let src = r#"--!strict
-- Moves things.
local Mover = GameScript()
Mover.speed = 5 :: number
type Hit = { entity: Entity, point: vector }

-- Each frame.
function Mover:update(dt: number): ()
    local p: vector = self.transform.position
    self.transform.position = p + vector.create(0, self.speed * dt, 0)
    if Input.pressed("Jump") then
        self.rigidbody:add_force(vector.create(0, 5, 0), "impulse")
    elseif p.y > 10 then
        return
    else
        for i = 1, 3 do print(i) end
    end
    for _, child in self.entity.children do
        child.name ..= "!"
    end
    local f = function(x: number) return x * 2 end
    local t = { a = 1, [2] = { 3 } }
    print(`{p.x} and {f(2)}`, #t, t.a :: number)
    local v = if dt > 1 then "slow" elseif dt > 0.5 then "ok" else "fast"
    continue = 3
end

return Mover
"#;
        let block = match parse(src) {
            Ok(b) => b,
            Err(e) => unreachable!("{e}"),
        };
        assert_eq!(block.len(), 5, "{block:#?}");
        assert_eq!(block[0].comments, ["!strict", "Moves things."]);
        assert!(matches!(block[2].kind, StatKind::Type));
        let StatKind::Function {
            name, params, body, ..
        } = &block[3].kind
        else {
            unreachable!()
        };
        assert_eq!(block[3].comments, ["Each frame."]);
        assert_eq!(name.method.as_deref(), Some("update"));
        assert_eq!(params[0].ty.as_deref(), Some("number"));
        assert_eq!(body.len(), 9, "{body:#?}");
        let StatKind::Local { names, .. } = &body[0].kind else {
            unreachable!()
        };
        assert_eq!(names[0].ty.as_deref(), Some("vector"));
        let StatKind::If {
            branches,
            otherwise,
        } = &body[2].kind
        else {
            unreachable!()
        };
        assert_eq!(branches.len(), 2);
        assert!(otherwise.is_some());
        assert!(matches!(body[3].kind, StatKind::GenFor { .. }));
        let StatKind::Local { values, .. } = &body[4].kind else {
            unreachable!()
        };
        assert_eq!(values[0].kind, ExprKind::Other);
        assert_eq!(
            &src[values[0].span.start..values[0].span.end],
            "function(x: number) return x * 2 end"
        );
        let StatKind::Call(call) = &body[6].kind else {
            unreachable!()
        };
        let ExprKind::Call(_, args) = &call.kind else {
            unreachable!()
        };
        assert_eq!(args.len(), 3);
        assert!(matches!(args[2].kind, ExprKind::Cast(_, ref t) if t == "number"));
        assert!(matches!(body[7].kind, StatKind::Local { .. }));
        // `continue` as a name.
        assert!(matches!(body[8].kind, StatKind::Assign { .. }));
        assert!(matches!(block[4].kind, StatKind::Return(_)));
    }

    #[test]
    fn mistakes_say_where_they_are() {
        let Err(e) = parse("local x = \nif then") else {
            unreachable!()
        };
        assert_eq!(e.line, 2);
        assert!(parse("print('a)").is_err());
        assert!(parse("x = [[open").is_err());
    }
}
