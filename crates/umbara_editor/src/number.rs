//! Number fields: the same size whether dragged or typed in (so rows of them line up and the
//! focus outline isn't cut), and arithmetic in what's typed: `2*3+1`, or an operation on the
//! value it holds: `*2`, `/4`, `+=10`, `-=0.5`.

use egui::{Layout, Response, Ui, UiBuilder, vec2};

/// How a number field behaves.
#[derive(Clone, Copy, Debug)]
pub struct NumberOpts {
    /// How much a pixel of dragging changes the value.
    pub speed: f64,
    pub range: Option<(f64, f64)>,
    /// Decimals shown at most.
    pub decimals: usize,
    pub suffix: &'static str,
    /// Its width; the space left in the row when `None`.
    pub width: Option<f32>,
    /// The entities selected differ here: "—" shown (dragging or typing sets them all).
    pub mixed: bool,
}

impl Default for NumberOpts {
    fn default() -> Self {
        NumberOpts {
            speed: 0.02,
            range: None,
            decimals: 3,
            suffix: "",
            width: None,
            mixed: false,
        }
    }
}

/// The height every number field has.
pub const HEIGHT: f32 = 20.0;

/// A number field: drag it to scrub the value, click it to type one (or an expression).
pub fn number<N: egui::emath::Numeric>(ui: &mut Ui, value: &mut N, opts: NumberOpts) -> Response {
    let width = opts.width.unwrap_or(ui.available_width()).max(24.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, HEIGHT), egui::Sense::hover());
    // A pixel in from each side, so the outline (drawn on the border) stays inside what the
    // row lets show.
    let inner = rect.shrink2(vec2(1.0, 0.0));
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::centered_and_justified(egui::Direction::LeftToRight)),
    );
    // Dragging and typing take the same size: the field's.
    child.spacing_mut().interact_size = vec2(inner.width(), HEIGHT);
    child.spacing_mut().button_padding.x = 4.0;
    // The value it had when typing began: what an operation typed (`*2`, `+=10`) works on,
    // and what Escape puts back.
    let base = child.next_auto_id().with("base");
    let current = value.to_f64();
    let ctx = ui.ctx().clone();
    let range = opts.range;
    let integral = N::INTEGRAL;
    let mut drag = egui::DragValue::new(value)
        .speed(opts.speed)
        .max_decimals(opts.decimals)
        .suffix(opts.suffix)
        // What's typed applies as it's typed, however the field is left (Enter, a click
        // elsewhere, the Inspector showing something else): applied on leaving only, it was
        // lost where the field wasn't drawn again that frame. Worked out from the value it had
        // when typing began, an operation (`+=10`) doesn't add up key by key.
        .update_while_editing(true)
        .custom_parser(move |text| {
            let from = ctx.data(|d| d.get_temp::<f64>(base)).unwrap_or(current);
            let mut r = eval(text, from)?;
            if let Some((lo, hi)) = range {
                r = r.clamp(lo, hi);
            }
            if integral {
                r = r.round();
            }
            Some(r)
        });
    if N::INTEGRAL {
        drag = drag.fixed_decimals(0);
    }
    if opts.mixed {
        drag = drag.custom_formatter(|_, _| "—".to_owned());
    } else if !N::INTEGRAL {
        let decimals = opts.decimals;
        drag = drag.custom_formatter(move |v, _| shown(v, decimals));
    }
    if let Some((lo, hi)) = opts.range {
        drag = drag.range(lo..=hi);
    }
    let mut resp = child.add(drag);
    if resp.gained_focus() {
        ui.data_mut(|d| d.insert_temp(base, current));
    }
    // Escape: as it was before typing. (The value it began from stays until it's typed in
    // again: the field reads its text once more the frame after it's left.)
    if resp.lost_focus()
        && ui.input(|i| i.key_pressed(egui::Key::Escape))
        && let Some(before) = ui.data(|d| d.get_temp::<f64>(base))
        && (before - value.to_f64()).abs() > 0.0
    {
        *value = N::from_f64(before);
        resp.mark_changed();
    }
    resp
}

/// How a number shows: at most `decimals` decimals, without the zeros that end them (`30`,
/// `0.5`, `1.25`).
pub fn shown(v: f64, decimals: usize) -> String {
    let s = format!("{v:.decimals$}");
    let s = if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.')
    } else {
        s.as_str()
    };
    // Not "-0".
    if s == "-0" {
        "0".to_owned()
    } else {
        s.to_owned()
    }
}

/// What a typed number means: a number, an expression (`+ - * / % ^`, parentheses, `pi`), or
/// an operation on `current` (`*2`, `/2`, `^2`, `+=1`, `-=1`, `*=2`, `/=2`). Commas count as
/// decimal points, and anything after the number that isn't arithmetic (a unit) is ignored.
pub fn eval(text: &str, current: f64) -> Option<f64> {
    let text: String = text
        .trim()
        .replace(',', ".")
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let text = text.trim_end_matches(|c: char| c.is_alphabetic() && c != 'i' || c == '°');
    if text.is_empty() {
        return None;
    }
    let (apply, rest) = match text.get(..2) {
        Some(op @ ("+=" | "-=" | "*=" | "/=")) => (Some(&op[..1]), &text[2..]),
        _ => match text.get(..1) {
            Some(op @ ("*" | "/" | "^" | "%")) => (Some(op), &text[1..]),
            _ => (None, text),
        },
    };
    let mut p = Parser {
        s: rest.as_bytes(),
        i: 0,
    };
    let v = p.expr()?;
    if p.i != p.s.len() {
        return None;
    }
    let out = match apply {
        None => v,
        Some("+") => current + v,
        Some("-") => current - v,
        Some("*") => current * v,
        Some("/") => current / v,
        Some("^") => current.powf(v),
        Some(_) => current % v,
    };
    out.is_finite().then_some(out)
}

/// Recursive descent over `+ -`, then `* / %`, then `^` (right to left), then unary signs,
/// numbers, `pi` and parentheses.
struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn expr(&mut self) -> Option<f64> {
        let mut v = self.term()?;
        while let Some(c @ (b'+' | b'-')) = self.peek() {
            self.i += 1;
            let r = self.term()?;
            v = if c == b'+' { v + r } else { v - r };
        }
        Some(v)
    }

    fn term(&mut self) -> Option<f64> {
        let mut v = self.power()?;
        while let Some(c @ (b'*' | b'/' | b'%')) = self.peek() {
            self.i += 1;
            let r = self.power()?;
            v = match c {
                b'*' => v * r,
                b'/' => v / r,
                _ => v % r,
            };
        }
        Some(v)
    }

    fn power(&mut self) -> Option<f64> {
        let base = self.unary()?;
        if self.peek() == Some(b'^') {
            self.i += 1;
            let exp = self.power()?;
            return Some(base.powf(exp));
        }
        Some(base)
    }

    fn unary(&mut self) -> Option<f64> {
        match self.peek()? {
            b'-' => {
                self.i += 1;
                Some(-self.unary()?)
            }
            b'+' => {
                self.i += 1;
                self.unary()
            }
            _ => self.atom(),
        }
    }

    fn atom(&mut self) -> Option<f64> {
        if self.peek()? == b'(' {
            self.i += 1;
            let v = self.expr()?;
            if self.peek()? != b')' {
                return None;
            }
            self.i += 1;
            return Some(v);
        }
        let rest = &self.s[self.i..];
        if rest.len() >= 2 && rest[..2].eq_ignore_ascii_case(b"pi") {
            self.i += 2;
            return Some(std::f64::consts::PI);
        }
        let start = self.i;
        while let Some(c) = self.peek() {
            let exponent_sign = matches!(c, b'+' | b'-')
                && self.i > start
                && matches!(self.s[self.i - 1], b'e' | b'E');
            if c.is_ascii_digit() || c == b'.' || matches!(c, b'e' | b'E') || exponent_sign {
                self.i += 1;
            } else {
                break;
            }
        }
        std::str::from_utf8(&self.s[start..self.i])
            .ok()?
            .parse()
            .ok()
    }
}

#[cfg(test)]
mod tests {
    use super::{eval, shown};

    /// Whole numbers show without decimals, others without the zeros that end them.
    #[test]
    fn numbers_show_without_trailing_zeros() {
        assert_eq!(shown(30.0, 3), "30");
        assert_eq!(shown(0.5, 3), "0.5");
        assert_eq!(shown(1.25, 3), "1.25");
        assert_eq!(shown(0.12345, 3), "0.123");
        assert_eq!(shown(-0.0001, 3), "0");
        assert_eq!(shown(100.0, 0), "100");
    }

    #[test]
    fn numbers_and_expressions_are_worked_out() {
        assert_eq!(eval("3", 0.0), Some(3.0));
        assert_eq!(eval(" 2.5 ", 0.0), Some(2.5));
        assert_eq!(eval("1,5", 0.0), Some(1.5));
        assert_eq!(eval("-4", 10.0), Some(-4.0));
        assert_eq!(eval("2*3+1", 0.0), Some(7.0));
        assert_eq!(eval("2*(3+1)", 0.0), Some(8.0));
        assert_eq!(eval("2^3^2", 0.0), Some(512.0));
        assert_eq!(eval("10/4", 0.0), Some(2.5));
        assert_eq!(eval("-2*-3", 0.0), Some(6.0));
        assert_eq!(eval("1e3", 0.0), Some(1000.0));
        assert_eq!(eval("90°", 0.0), Some(90.0));
        assert!(eval("pi", 0.0).is_some_and(|v| (v - std::f64::consts::PI).abs() < 1e-12));
    }

    #[test]
    fn a_leading_operator_works_on_the_value() {
        assert_eq!(eval("*2", 5.0), Some(10.0));
        assert_eq!(eval("/4", 10.0), Some(2.5));
        assert_eq!(eval("^2", 3.0), Some(9.0));
        assert_eq!(eval("+=3", 5.0), Some(8.0));
        assert_eq!(eval("-=0.5", 5.0), Some(4.5));
        assert_eq!(eval("*=2+1", 2.0), Some(6.0));
        assert_eq!(eval("/=2", 9.0), Some(4.5));
    }

    #[test]
    fn nonsense_is_refused() {
        assert_eq!(eval("", 1.0), None);
        assert_eq!(eval("abc", 1.0), None);
        assert_eq!(eval("2*", 1.0), None);
        assert_eq!(eval("(1+2", 1.0), None);
        assert_eq!(eval("1/0", 1.0), None);
        assert_eq!(eval("/0", 1.0), None);
    }
}
