//! Rich text: tags in the text itself (`<b>bold</b>`, `<color=#fc0>`, `<size=150%>`…) read
//! into pieces of text, each with its style. A tag it doesn't know is shown as it is, so a
//! stray `<` breaks nothing; `\<` writes a `<` always.

/// A length a tag gives: pixels (of the text's reference size) or ems (of its font size).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Len {
    Px(f32),
    Em(f32),
}

impl Len {
    /// In pixels, for a font `size` pixels big.
    pub fn px(self, size: f32) -> f32 {
        match self {
            Len::Px(v) => v,
            Len::Em(v) => v * size,
        }
    }
}

/// How text lines up across its box.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
    /// Both edges: the spaces of all but a paragraph's last line widened.
    Justify,
}

/// A piece of text's look, from the tags around it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpanStyle {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub sup: bool,
    pub sub: bool,
    /// Lines aren't broken inside it.
    pub nobr: bool,
    /// Its colour (straight sRGB bytes; none: the text's).
    pub color: Option<[u8; 4]>,
    /// Its opacity over the colour's.
    pub alpha: Option<u8>,
    /// Its size × the text's.
    pub scale: f32,
    /// A font by name (the style sheet's) or GUID; none: the text's.
    pub font: Option<String>,
    /// Every character this wide (monospaced: a timer's digits don't jump).
    pub mspace: Option<Len>,
    /// Extra space after each character.
    pub cspace: Option<Len>,
    /// A highlight behind it.
    pub mark: Option<[u8; 4]>,
    /// Clickable: its id, given to scripts.
    pub link: Option<String>,
    /// Characters bobbing up and down (ems), jittering (ems), cycling colours.
    pub wave: f32,
    pub shake: f32,
    pub rainbow: bool,
    /// The line's alignment and height (× the font's), from where it starts.
    pub align: Option<Align>,
    pub line_height: Option<f32>,
}

impl SpanStyle {
    pub fn base() -> SpanStyle {
        SpanStyle {
            scale: 1.0,
            ..Default::default()
        }
    }
}

/// What text is made of once its tags are read.
#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    Text {
        text: String,
        style: SpanStyle,
    },
    /// An inline picture by name (the style sheet's), as tall as the text.
    Sprite {
        name: String,
        style: SpanStyle,
    },
    /// A line ends here: a new paragraph (`\n`), or only a new line (`<br>`).
    Break {
        paragraph: bool,
    },
}

/// A tag's change to the style.
#[derive(Clone, Debug, PartialEq)]
enum Tag {
    Bold,
    Italic,
    Underline,
    Strike,
    Sup,
    Sub,
    Nobr,
    Color([u8; 4]),
    Alpha(u8),
    /// × the size so far, or an absolute size (reference pixels) over the text's.
    Scale(f32),
    Size(f32),
    Grow(f32),
    Font(String),
    Mspace(Len),
    Cspace(Len),
    Mark([u8; 4]),
    Link(String),
    Wave(f32),
    Shake(f32),
    Rainbow,
    Align(Align),
    LineHeight(f32),
    /// A named style's tags.
    Group(Vec<Tag>),
}

impl Tag {
    fn apply(&self, s: &mut SpanStyle, base_size: f32) {
        match self {
            Tag::Bold => s.bold = true,
            Tag::Italic => s.italic = true,
            Tag::Underline => s.underline = true,
            Tag::Strike => s.strike = true,
            Tag::Sup => s.sup = true,
            Tag::Sub => s.sub = true,
            Tag::Nobr => s.nobr = true,
            Tag::Color(c) => s.color = Some(*c),
            Tag::Alpha(a) => s.alpha = Some(*a),
            Tag::Scale(k) => s.scale *= k,
            Tag::Size(px) => s.scale = px / base_size.max(1e-3),
            Tag::Grow(px) => s.scale = (s.scale * base_size + px).max(1.0) / base_size.max(1e-3),
            Tag::Font(f) => s.font = Some(f.clone()),
            Tag::Mspace(l) => s.mspace = Some(*l),
            Tag::Cspace(l) => s.cspace = Some(*l),
            Tag::Mark(c) => s.mark = Some(*c),
            Tag::Link(id) => s.link = Some(id.clone()),
            Tag::Wave(a) => s.wave = *a,
            Tag::Shake(a) => s.shake = *a,
            Tag::Rainbow => s.rainbow = true,
            Tag::Align(a) => s.align = Some(*a),
            Tag::LineHeight(h) => s.line_height = Some(*h),
            Tag::Group(tags) => {
                for t in tags {
                    t.apply(s, base_size);
                }
            }
        }
    }
}

/// A named colour, or `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`.
pub fn parse_color(v: &str) -> Option<[u8; 4]> {
    let v = v.trim().trim_matches('"');
    let named = match v.to_ascii_lowercase().as_str() {
        "white" => Some([255, 255, 255, 255]),
        "black" => Some([0, 0, 0, 255]),
        "red" => Some([255, 0, 0, 255]),
        "green" => Some([0, 255, 0, 255]),
        "blue" => Some([0, 0, 255, 255]),
        "yellow" => Some([255, 255, 0, 255]),
        "orange" => Some([255, 128, 0, 255]),
        "purple" => Some([160, 32, 240, 255]),
        "cyan" => Some([0, 255, 255, 255]),
        "magenta" => Some([255, 0, 255, 255]),
        "grey" | "gray" => Some([128, 128, 128, 255]),
        _ => None,
    };
    if named.is_some() {
        return named;
    }
    let hex = v.strip_prefix('#')?;
    let digit = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let b = hex.as_bytes();
    let short = |i: usize| digit(b[i]).map(|d| d * 17);
    let long = |i: usize| Some(digit(b[i])? * 16 + digit(b[i + 1])?);
    match b.len() {
        3 => Some([short(0)?, short(1)?, short(2)?, 255]),
        4 => Some([short(0)?, short(1)?, short(2)?, short(3)?]),
        6 => Some([long(0)?, long(2)?, long(4)?, 255]),
        8 => Some([long(0)?, long(2)?, long(4)?, long(6)?]),
        _ => None,
    }
}

fn parse_len(v: &str) -> Option<Len> {
    let v = v.trim().trim_matches('"');
    if let Some(e) = v.strip_suffix("em") {
        return e.trim().parse().ok().map(Len::Em);
    }
    v.strip_suffix("px")
        .unwrap_or(v)
        .trim()
        .parse()
        .ok()
        .map(Len::Px)
}

fn parse_percent(v: &str) -> Option<f32> {
    let v = v.trim().trim_matches('"');
    match v.strip_suffix('%') {
        Some(p) => p.trim().parse::<f32>().ok().map(|p| p / 100.0),
        None => v.parse().ok(),
    }
}

/// Named styles: tags a `<style=Name>` stands for.
pub trait Styles {
    fn style(&self, name: &str) -> Option<&str>;
}

impl Styles for () {
    fn style(&self, _: &str) -> Option<&str> {
        None
    }
}

/// A tag's name and value (`color=#fff` → ("color", "#fff")), lower-cased name.
fn split_tag(inner: &str) -> (String, Option<&str>) {
    match inner.split_once('=') {
        Some((n, v)) => (n.trim().to_ascii_lowercase(), Some(v.trim())),
        None => (inner.trim().to_ascii_lowercase(), None),
    }
}

/// An opening tag's change, if it's one this knows.
fn open_tag(name: &str, value: Option<&str>, styles: &dyn Styles, depth: u32) -> Option<Tag> {
    let num = |v: Option<&str>| v.and_then(|v| v.trim_matches('"').parse::<f32>().ok());
    Some(match (name, value) {
        ("b", None) => Tag::Bold,
        ("i", None) => Tag::Italic,
        ("u", None) => Tag::Underline,
        ("s", None) => Tag::Strike,
        ("sup", None) => Tag::Sup,
        ("sub", None) => Tag::Sub,
        ("nobr", None) => Tag::Nobr,
        ("rainbow", None) => Tag::Rainbow,
        ("color", Some(v)) => Tag::Color(parse_color(v)?),
        ("alpha", Some(v)) => {
            let hex = v.trim_matches('"').trim_start_matches('#');
            Tag::Alpha(u8::from_str_radix(hex, 16).ok()?)
        }
        ("size", Some(v)) => {
            let v = v.trim_matches('"');
            if v.ends_with('%') {
                Tag::Scale(parse_percent(v)?)
            } else if let Some(d) = v.strip_prefix('+') {
                Tag::Grow(d.parse().ok()?)
            } else if v.starts_with('-') {
                Tag::Grow(v.parse().ok()?)
            } else if let Some(e) = v.strip_suffix("em") {
                Tag::Scale(e.parse().ok()?)
            } else {
                Tag::Size(v.strip_suffix("px").unwrap_or(v).parse().ok()?)
            }
        }
        ("font", Some(v)) => Tag::Font(v.trim_matches('"').to_owned()),
        ("mspace", Some(v)) => Tag::Mspace(parse_len(v)?),
        ("cspace", Some(v)) => Tag::Cspace(parse_len(v)?),
        ("mark", Some(v)) => Tag::Mark(parse_color(v)?),
        ("link", Some(v)) => Tag::Link(v.trim_matches('"').to_owned()),
        ("wave", v) => Tag::Wave(num(v).unwrap_or(0.15)),
        ("shake", v) => Tag::Shake(num(v).unwrap_or(0.05)),
        ("align", Some(v)) => Tag::Align(match v.trim_matches('"').to_ascii_lowercase().as_str() {
            "left" => Align::Left,
            "center" | "centre" => Align::Center,
            "right" => Align::Right,
            "justify" | "justified" => Align::Justify,
            _ => return None,
        }),
        ("line-height", Some(v)) => Tag::LineHeight(parse_percent(v)?),
        ("style", Some(v)) if depth < 8 => {
            let tags = styles.style(v.trim_matches('"'))?;
            Tag::Group(group(tags, styles, depth + 1))
        }
        _ => return None,
    })
}

/// The opening tags in `text` (a named style's), as one group.
fn group(text: &str, styles: &dyn Styles, depth: u32) -> Vec<Tag> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        let Some(end) = rest[start..].find('>') else {
            break;
        };
        let (name, value) = split_tag(&rest[start + 1..start + end]);
        if let Some(t) = open_tag(&name, value, styles, depth) {
            out.push(t);
        }
        rest = &rest[start + end + 1..];
    }
    out
}

/// The tag name a closing tag closes (`style` for a group).
fn closes(t: &Tag) -> &'static str {
    match t {
        Tag::Bold => "b",
        Tag::Italic => "i",
        Tag::Underline => "u",
        Tag::Strike => "s",
        Tag::Sup => "sup",
        Tag::Sub => "sub",
        Tag::Nobr => "nobr",
        Tag::Color(_) => "color",
        Tag::Alpha(_) => "alpha",
        Tag::Scale(_) | Tag::Size(_) | Tag::Grow(_) => "size",
        Tag::Font(_) => "font",
        Tag::Mspace(_) => "mspace",
        Tag::Cspace(_) => "cspace",
        Tag::Mark(_) => "mark",
        Tag::Link(_) => "link",
        Tag::Wave(_) => "wave",
        Tag::Shake(_) => "shake",
        Tag::Rainbow => "rainbow",
        Tag::Align(_) => "align",
        Tag::LineHeight(_) => "line-height",
        Tag::Group(_) => "style",
    }
}

/// `text` read into pieces. With `rich` off, the text as it is (lines broken at `\n`).
/// `base_size`: the text's size (for `<size=48>`). `outer`: a named style over all of it.
pub fn parse(
    text: &str,
    rich: bool,
    base_size: f32,
    styles: &dyn Styles,
    outer: Option<&str>,
) -> Vec<Piece> {
    let mut stack: Vec<Tag> = Vec::new();
    if let Some(name) = outer
        && let Some(t) = open_tag("style", Some(name), styles, 0)
    {
        stack.push(t);
    }
    let style_of = |stack: &[Tag]| {
        let mut s = SpanStyle::base();
        for t in stack {
            t.apply(&mut s, base_size);
        }
        s
    };
    let mut out: Vec<Piece> = Vec::new();
    let mut run = String::new();
    let mut style = style_of(&stack);
    let flush = |run: &mut String, style: &SpanStyle, out: &mut Vec<Piece>| {
        if !run.is_empty() {
            out.push(Piece::Text {
                text: std::mem::take(run),
                style: style.clone(),
            });
        }
    };
    let mut i = 0;
    let bytes = text.as_bytes();
    while i < text.len() {
        let c = text[i..].chars().next().unwrap_or(' ');
        if rich && c == '\\' && bytes.get(i + 1) == Some(&b'<') {
            run.push('<');
            i += 2;
            continue;
        }
        if c == '\n' {
            flush(&mut run, &style, &mut out);
            out.push(Piece::Break { paragraph: true });
            i += 1;
            continue;
        }
        if c == '\r' {
            i += 1;
            continue;
        }
        if rich
            && c == '<'
            && let Some(len) = text[i..].find('>')
        {
            let inner = &text[i + 1..i + len];
            let known = if let Some(name) = inner.strip_prefix('/') {
                let name = name.trim().to_ascii_lowercase();
                match stack.iter().rposition(|t| closes(t) == name) {
                    Some(at) => {
                        flush(&mut run, &style, &mut out);
                        stack.remove(at);
                        style = style_of(&stack);
                        true
                    }
                    None => false,
                }
            } else {
                let (name, value) = split_tag(inner);
                match (name.as_str(), value) {
                    ("br", None) => {
                        flush(&mut run, &style, &mut out);
                        out.push(Piece::Break { paragraph: false });
                        true
                    }
                    ("sprite", Some(v)) => {
                        flush(&mut run, &style, &mut out);
                        out.push(Piece::Sprite {
                            name: v.trim_matches('"').to_owned(),
                            style: style.clone(),
                        });
                        true
                    }
                    _ => match open_tag(&name, value, styles, 0) {
                        Some(t) => {
                            flush(&mut run, &style, &mut out);
                            stack.push(t);
                            style = style_of(&stack);
                            true
                        }
                        None => false,
                    },
                }
            };
            if known {
                i += len + 1;
                continue;
            }
        }
        run.push(c);
        i += c.len_utf8();
    }
    flush(&mut run, &style, &mut out);
    out
}

/// What `text` reads as without its tags (the characters it shows): a caret's or a
/// typewriter's count.
pub fn plain(text: &str, rich: bool) -> String {
    parse(text, rich, 16.0, &(), None)
        .into_iter()
        .map(|p| match p {
            Piece::Text { text, .. } => text,
            Piece::Sprite { .. } => "\u{fffc}".to_owned(),
            Piece::Break { .. } => "\n".to_owned(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(p: &[Piece]) -> Vec<(String, SpanStyle)> {
        p.iter()
            .filter_map(|p| match p {
                Piece::Text { text, style } => Some((text.clone(), style.clone())),
                _ => None,
            })
            .collect()
    }

    /// Tags style what's between them, nested; unknown ones and escaped `<` stay as text.
    #[test]
    fn rich_text_tags_style_their_text() {
        let p = parse(
            "a <b>bold <i>both</i></b> <color=#ff0000>red</color> <nope> \\<b> 2<3",
            true,
            20.0,
            &(),
            None,
        );
        let t = texts(&p);
        assert_eq!(t[0].0, "a ");
        assert_eq!(t[1].0, "bold ");
        assert!(t[1].1.bold && !t[1].1.italic);
        assert_eq!(t[2].0, "both");
        assert!(t[2].1.bold && t[2].1.italic);
        assert_eq!(t[4].0, "red");
        assert_eq!(t[4].1.color, Some([255, 0, 0, 255]));
        let rest: String = t[5..].iter().map(|x| x.0.as_str()).collect();
        assert_eq!(rest, " <nope> <b> 2<3", "shown as they are");
        assert!(!t[5].1.bold);
        // Off: everything as it is.
        assert_eq!(
            texts(&parse("<b>x</b>", false, 20.0, &(), None))[0].0,
            "<b>x</b>"
        );
    }

    /// Sizes absolute, relative and by percentage; lengths in pixels or ems; breaks,
    /// sprites, links and named styles.
    #[test]
    fn rich_text_sizes_lengths_breaks_and_styles() {
        struct Sheet;
        impl Styles for Sheet {
            fn style(&self, name: &str) -> Option<&str> {
                (name == "Title").then_some("<b><size=200%>")
            }
        }
        let p = parse(
            "<size=40>A</size><size=150%>B<size=+5>C</size></size><mspace=0.6em>9</mspace>\nx<br><sprite=coin><link=shop>buy</link><style=Title>T</style>",
            true,
            20.0,
            &Sheet,
            None,
        );
        let t = texts(&p);
        assert_eq!(t[0].1.scale, 2.0, "40 px over 20");
        assert_eq!(t[1].1.scale, 1.5);
        assert_eq!(t[2].1.scale, (30.0 + 5.0) / 20.0);
        assert_eq!(t[3].1.mspace, Some(Len::Em(0.6)));
        assert!(matches!(p[4], Piece::Break { paragraph: true }));
        assert!(p.contains(&Piece::Break { paragraph: false }));
        assert!(
            p.iter()
                .any(|p| matches!(p, Piece::Sprite { name, .. } if name == "coin"))
        );
        let buy = t.iter().find(|x| x.0 == "buy");
        assert_eq!(buy.and_then(|b| b.1.link.clone()).as_deref(), Some("shop"));
        let title = t.iter().find(|x| x.0 == "T").map(|x| x.1.clone());
        assert!(title.as_ref().is_some_and(|s| s.bold && s.scale == 2.0));
        assert_eq!(parse_color("#0f08"), Some([0, 255, 0, 136]));
        assert_eq!(plain("<b>a</b><sprite=x>\nb", true), "a\u{fffc}\nb");
    }
}
