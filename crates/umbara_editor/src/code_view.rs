//! Luau code coloured as the code editor colours it (its Orchard style): purple keywords,
//! green strings, orange numbers, blue functions, yellow types, cyan operators, grey
//! comments. A small tokenizer of its own: enough to read a script at a glance.

use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, FontId};

/// What a piece of code is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Token {
    Plain,
    Comment,
    /// `--!strict` and the like.
    Directive,
    Keyword,
    Operator,
    String,
    /// Numbers, and `true`, `false`, `nil`.
    Number,
    Function,
    /// Capitalised names: types, classes, modules.
    Type,
    /// `self`.
    This,
}

/// The colours for each kind, on a dark or light background (`None`: the text's own).
fn colour(token: Token, dark: bool) -> Option<Color32> {
    let rgb = |v: u32| Some(Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8));
    match (token, dark) {
        (Token::Plain, _) => None,
        (Token::Comment, true) => rgb(0x6f7782),
        (Token::Comment, false) => rgb(0x8a9099),
        (Token::Directive | Token::Operator, true) => rgb(0x5cc9c9),
        (Token::Directive | Token::Operator, false) => rgb(0x157f82),
        (Token::Keyword, true) => rgb(0xc38ae6),
        (Token::Keyword, false) => rgb(0x8a3fb8),
        (Token::String, true) => rgb(0x98c97a),
        (Token::String, false) => rgb(0x3f7f2a),
        (Token::Number, true) => rgb(0xe8a56a),
        (Token::Number, false) => rgb(0xb5600e),
        (Token::Function, true) => rgb(0x6eb4f0),
        (Token::Function, false) => rgb(0x1f64b8),
        (Token::Type, true) => rgb(0xe9c46a),
        (Token::Type, false) => rgb(0x946c00),
        (Token::This, true) => rgb(0xe87a7a),
        (Token::This, false) => rgb(0xc03d3d),
    }
}

const KEYWORDS: &[&str] = &[
    "and", "break", "continue", "do", "else", "elseif", "end", "export", "for", "function", "if",
    "in", "local", "not", "or", "repeat", "return", "then", "type", "typeof", "until", "while",
];

/// The pieces of `code`: byte ranges and what each is, covering all of it.
pub fn tokens(code: &str) -> Vec<(std::ops::Range<usize>, Token)> {
    let b = code.as_bytes();
    let mut out: Vec<(std::ops::Range<usize>, Token)> = Vec::new();
    let mut push = |r: std::ops::Range<usize>, t: Token| {
        if r.is_empty() {
            return;
        }
        match out.last_mut() {
            Some((last, lt)) if *lt == t && last.end == r.start => last.end = r.end,
            _ => out.push((r, t)),
        }
    };
    // A long bracket at `i` (`[[`, `[==[`): its level, if it opens one.
    let long_open = |i: usize| -> Option<usize> {
        if b.get(i) != Some(&b'[') {
            return None;
        }
        let mut j = i + 1;
        while b.get(j) == Some(&b'=') {
            j += 1;
        }
        (b.get(j) == Some(&b'[')).then_some(j - i - 1)
    };
    // Where the long bracket of `level` opened before `from` closes (past its end).
    let long_close = |from: usize, level: usize| -> usize {
        let close: String = format!("]{}]", "=".repeat(level));
        code[from..]
            .find(&close)
            .map_or(code.len(), |k| from + k + close.len())
    };
    let mut i = 0;
    // Just after `function` (or its `Module.` / `Class:`): the name declared.
    let mut after_function = false;
    while i < b.len() {
        let c = b[i];
        // Comments: `--` to the line's end, or a long bracket.
        if c == b'-' && b.get(i + 1) == Some(&b'-') {
            let start = i;
            if let Some(level) = long_open(i + 2) {
                i = long_close(i + 2 + level + 2, level);
                push(start..i, Token::Comment);
            } else {
                let end = code[i..].find('\n').map_or(code.len(), |k| i + k);
                let kind = if b.get(i + 2) == Some(&b'!') {
                    Token::Directive
                } else {
                    Token::Comment
                };
                push(start..end, kind);
                i = end;
            }
            continue;
        }
        // Strings: quoted (escapes skipped), or a long bracket.
        if c == b'"' || c == b'\'' || c == b'`' {
            let start = i;
            i += 1;
            while i < b.len() && b[i] != c && b[i] != b'\n' {
                if b[i] == b'\\' {
                    i += 1;
                }
                i += 1;
            }
            i = (i + 1).min(b.len());
            push(start..i, Token::String);
            continue;
        }
        if let Some(level) = long_open(i) {
            let start = i;
            i = long_close(i + level + 2, level);
            push(start..i, Token::String);
            continue;
        }
        // Numbers (hex, decimals, exponents, underscores).
        if c.is_ascii_digit() || (c == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit)) {
            let start = i;
            i += 1;
            while i < b.len() {
                let d = b[i];
                let exp_sign = (d == b'+' || d == b'-')
                    && matches!(b[i - 1], b'e' | b'E')
                    && !code[start..i].starts_with("0x");
                if d.is_ascii_alphanumeric() || d == b'.' || d == b'_' || exp_sign {
                    i += 1;
                } else {
                    break;
                }
            }
            push(start..i, Token::Number);
            continue;
        }
        // Names: keywords, constants, `self`, functions (called or declared), types.
        if c.is_ascii_alphabetic() || c == b'_' {
            let start = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            let word = &code[start..i];
            let mut j = i;
            while j < b.len() && (b[j] == b' ' || b[j] == b'\t') {
                j += 1;
            }
            let next = b.get(j).copied();
            let kind = if KEYWORDS.contains(&word) {
                Token::Keyword
            } else if matches!(word, "true" | "false" | "nil") {
                Token::Number
            } else if word == "self" {
                Token::This
            } else if next == Some(b'(')
                || (after_function && next != Some(b'.') && next != Some(b':'))
            {
                Token::Function
            } else if word.as_bytes()[0].is_ascii_uppercase() {
                Token::Type
            } else {
                Token::Plain
            };
            after_function =
                word == "function" || (after_function && matches!(next, Some(b'.' | b':')));
            push(start..i, kind);
            continue;
        }
        let start = i;
        let ch = code[i..].chars().next().map_or(1, char::len_utf8);
        i += ch;
        let kind = if "+-*/%^#=<>~&|.:".contains(c as char) {
            Token::Operator
        } else {
            Token::Plain
        };
        if kind == Token::Operator && !matches!(c, b'.' | b':') {
            after_function = false;
        }
        push(start..i, kind);
    }
    out
}

/// `code` laid out coloured, in `font`, plain text in `text`.
pub fn layout(code: &str, font: FontId, text: Color32, dark: bool) -> LayoutJob {
    let mut job = LayoutJob::default();
    for (r, t) in tokens(code) {
        job.append(
            &code[r],
            0.0,
            TextFormat {
                font_id: font.clone(),
                color: colour(t, dark).unwrap_or(text),
                ..Default::default()
            },
        );
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(code: &str) -> Vec<(&str, Token)> {
        tokens(code)
            .into_iter()
            .map(|(r, t)| (&code[r], t))
            .filter(|(s, _)| !s.trim().is_empty())
            .collect()
    }

    /// Each kind of piece of a script gets its colour, and the pieces cover all of it.
    #[test]
    fn luau_reads_as_the_code_editor_colours_it() {
        let code = "--!strict\nlocal Car = GameScript()\nfunction Car:update(dt: number)\n    \
                    self.speed = 3.5e2 -- fast\n    print(\"hi\", [[long]], nil)\nend\n";
        let k = kinds(code);
        let find = |s: &str| k.iter().find(|(x, _)| *x == s).map(|(_, t)| *t);
        assert_eq!(find("--!strict"), Some(Token::Directive));
        assert_eq!(find("local"), Some(Token::Keyword));
        assert_eq!(find("GameScript"), Some(Token::Function));
        assert_eq!(find("update"), Some(Token::Function));
        assert_eq!(find("self"), Some(Token::This));
        assert_eq!(find("3.5e2"), Some(Token::Number));
        assert_eq!(find("-- fast"), Some(Token::Comment));
        assert_eq!(find("print"), Some(Token::Function));
        assert_eq!(find("\"hi\""), Some(Token::String));
        assert_eq!(find("[[long]]"), Some(Token::String));
        assert_eq!(find("nil"), Some(Token::Number));
        assert_eq!(find("end"), Some(Token::Keyword));
        assert_eq!(find("Car"), Some(Token::Type));
        let covered: usize = tokens(code).iter().map(|(r, _)| r.len()).sum();
        assert_eq!(covered, code.len());
    }

    #[test]
    fn long_comments_and_escapes_end_where_they_should() {
        let code = "--[==[ a ]] b ]==] x = 'it\\'s'";
        let k = kinds(code);
        assert_eq!(k[0], ("--[==[ a ]] b ]==]", Token::Comment));
        assert_eq!(k.last().copied(), Some(("'it\\'s'", Token::String)));
    }
}
