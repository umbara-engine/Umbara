//! Text set in a box: rich text read, each run shaped in its font (kerning, ligatures,
//! complex scripts; characters a font lacks from the next that has them), broken into lines
//! (at spaces and between ideographs; anywhere in a word too long for a line), laid out
//! left to right or right to left, aligned, spaced, cut, ellipsized or sized to fit.

use std::any::Any;
use std::collections::HashMap;
use std::sync::Arc;

use super::fonts::{FaceId, Family, Fonts, Styled};
use super::rich::{self, Align, Piece, SpanStyle};

/// Where lines sit in a box taller than they are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum VAlign {
    #[default]
    Top,
    Middle,
    Bottom,
}

/// What happens to text that doesn't fit its box.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Overflow {
    /// Drawn past it.
    #[default]
    Overflow,
    /// Lines below it left out.
    Truncate,
    /// Lines below it left out, the last one ending in `…` (a line too wide too).
    Ellipsis,
}

/// What to set and how.
#[derive(Clone)]
pub struct TextSettings<'a> {
    pub text: &'a str,
    pub rich: bool,
    /// Font size (points).
    pub size: f32,
    /// Straight sRGB bytes.
    pub color: [u8; 4],
    pub family: Family,
    /// Named styles for `<style=…>` and the text's own.
    pub styles: &'a dyn rich::Styles,
    pub style: Option<&'a str>,
    pub align: Align,
    pub valign: VAlign,
    pub wrap: bool,
    pub overflow: Overflow,
    /// The biggest size between these that fits the box (points), in place of `size`.
    pub auto_size: Option<(f32, f32)>,
    /// Extra space after each character and each space (ems), between lines (× a line), and
    /// after each paragraph (points).
    pub char_spacing: f32,
    pub word_spacing: f32,
    pub line_spacing: f32,
    pub paragraph_spacing: f32,
    /// Only this many characters drawn (a typewriter): their place kept.
    pub visible: Option<usize>,
    /// Seconds, for animated tags.
    pub time: f32,
    /// The box (points); 0 or less: no limit that way.
    pub width: f32,
    pub height: f32,
}

impl Default for TextSettings<'_> {
    fn default() -> Self {
        TextSettings {
            text: "",
            rich: true,
            size: 16.0,
            color: [255, 255, 255, 255],
            family: Family {
                regular: 0,
                bold: None,
                italic: None,
                bold_italic: None,
                fallbacks: Vec::new(),
            },
            styles: &(),
            style: None,
            align: Align::Left,
            valign: VAlign::Top,
            wrap: true,
            overflow: Overflow::Overflow,
            auto_size: None,
            char_spacing: 0.0,
            word_spacing: 0.0,
            line_spacing: 0.0,
            paragraph_spacing: 0.0,
            visible: None,
            time: 0.0,
            width: 0.0,
            height: 0.0,
        }
    }
}

/// A glyph where it's drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlacedGlyph {
    pub face: FaceId,
    pub glyph: u16,
    /// Its pen position on the baseline (points, from the box's top left).
    pub origin: [f32; 2],
    /// Its font size (points).
    pub size: f32,
    /// Straight sRGB bytes.
    pub color: [u8; 4],
    pub fake_bold: bool,
    pub fake_italic: bool,
    /// The character it's of (in the text without its tags).
    pub char_index: usize,
}

/// A rectangle: x, y, width, height (points, from the box's top left).
pub type Rect4 = [f32; 4];

/// Text laid out: what to draw and where things are.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextLayout {
    pub glyphs: Vec<PlacedGlyph>,
    /// Highlights behind the text, then underlines and strikethroughs over it.
    pub marks: Vec<(Rect4, [u8; 4])>,
    pub lines: Vec<(Rect4, [u8; 4])>,
    /// Inline pictures by name.
    pub sprites: Vec<(Rect4, String, [u8; 4])>,
    /// Clickable parts, by id.
    pub links: Vec<(Rect4, String)>,
    /// What it takes (points).
    pub size: [f32; 2],
    /// The font size it was set at (auto-sized: the one that fit).
    pub font_size: f32,
    /// Each character's caret place before it, and after the last: x, the line's top and
    /// bottom.
    pub carets: Vec<[f32; 3]>,
    /// Characters in the text without its tags.
    pub chars: usize,
    /// It moves with time (wave, shake or rainbow tags): laid out again for each frame.
    pub animated: bool,
}

/// A run of shaped glyphs making one character cluster.
#[derive(Clone, Debug)]
struct Cluster {
    glyphs: Vec<Shaped>,
    /// Its first character (index in the text without tags), and how many it covers.
    first_char: usize,
    chars: usize,
    width: f32,
    style: usize,
    styled: Option<Styled>,
    size: f32,
    level: u8,
    /// A space, where a line may end (not counted at a line's end).
    space: bool,
    /// A line may break after it.
    break_after: bool,
    /// Ends a line: 1 a paragraph, 2 a line only.
    hard: u8,
    sprite: Option<String>,
    ascent: f32,
    descent: f32,
    gap: f32,
}

#[derive(Clone, Copy, Debug)]
struct Shaped {
    face: FaceId,
    glyph: u16,
    advance: f32,
    offset: [f32; 2],
}

fn is_cjk(c: char) -> bool {
    matches!(u32::from(c),
        0x2E80..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF | 0x20000..=0x2FA1F)
}

/// Shapes `settings`' text at `size` into clusters in logical order, with their styles.
fn shape(
    settings: &TextSettings<'_>,
    size: f32,
    fonts: &Fonts,
    font_of: &mut dyn FnMut(&str) -> Option<Family>,
) -> (Vec<Cluster>, Vec<SpanStyle>) {
    let pieces = rich::parse(
        settings.text,
        settings.rich,
        settings.size,
        settings.styles,
        settings.style,
    );
    // The whole text as one string (sprites one character, breaks newlines), each byte's
    // style.
    let mut text = String::new();
    let mut byte_style: Vec<usize> = Vec::new();
    let mut styles: Vec<SpanStyle> = Vec::new();
    let mut hard: Vec<(usize, u8)> = Vec::new();
    let mut sprites: Vec<(usize, String)> = Vec::new();
    for p in pieces {
        let (s, style) = match p {
            Piece::Text { text, style } => (text, style),
            Piece::Sprite { name, style } => {
                sprites.push((text.len(), name));
                ("\u{fffc}".to_owned(), style)
            }
            Piece::Break { paragraph } => {
                hard.push((text.len(), if paragraph { 1 } else { 2 }));
                (
                    "\n".to_owned(),
                    styles.last().cloned().unwrap_or_else(SpanStyle::base),
                )
            }
        };
        let id = match styles.iter().position(|x| *x == style) {
            Some(i) => i,
            None => {
                styles.push(style);
                styles.len() - 1
            }
        };
        text.push_str(&s);
        byte_style.extend(std::iter::repeat_n(id, s.len()));
    }
    if styles.is_empty() {
        styles.push(SpanStyle::base());
    }
    let bidi = unicode_bidi::BidiInfo::new(&text, None);
    let char_at: Vec<usize> = {
        let mut v = vec![0; text.len() + 1];
        let mut n = 0;
        for (i, c) in text.char_indices() {
            v[i..i + c.len_utf8()].fill(n);
            n += 1;
        }
        v[text.len()] = n;
        v
    };
    // The face each character is set in.
    let mut fam_cache: Vec<Option<Family>> = vec![None; styles.len()];
    let mut family_of = |style: usize, fam_cache: &mut Vec<Option<Family>>| -> Family {
        if let Some(f) = &fam_cache[style] {
            return f.clone();
        }
        let f = styles[style]
            .font
            .as_deref()
            .and_then(&mut *font_of)
            .unwrap_or_else(|| settings.family.clone());
        fam_cache[style] = Some(f.clone());
        f
    };
    let mut out: Vec<Cluster> = Vec::new();
    // Runs: same style, level and face, not across line breaks or sprites.
    let mut start = 0;
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut i = 0;
    while i < chars.len() {
        let (b, c) = chars[i];
        let style = byte_style[b];
        let st = &styles[style];
        let px = size * st.scale * if st.sup || st.sub { 0.7 } else { 1.0 };
        let family = family_of(style, &mut fam_cache);
        let styled = Fonts::styled(&family, st.bold, st.italic);
        let level = bidi.levels[b].number();
        // A break or a sprite: a cluster of its own.
        if let Some((_, h)) = hard.iter().find(|(at, _)| *at == b) {
            let f = fonts.face(styled.face);
            out.push(Cluster {
                glyphs: Vec::new(),
                first_char: char_at[b],
                chars: 1,
                width: 0.0,
                style,
                styled: Some(styled),
                size: px,
                level,
                space: true,
                break_after: false,
                hard: *h,
                sprite: None,
                ascent: f.map_or(0.8, |f| f.ascender) * px,
                descent: f.map_or(0.2, |f| -f.descender) * px,
                gap: f.map_or(0.0, |f| f.line_gap) * px,
            });
            i += 1;
            start = i;
            continue;
        }
        if let Some((_, name)) = sprites.iter().find(|(at, _)| *at == b) {
            let f = fonts.face(styled.face);
            let asc = f.map_or(0.8, |f| f.ascender) * px;
            out.push(Cluster {
                glyphs: Vec::new(),
                first_char: char_at[b],
                chars: 1,
                width: px * 1.1,
                style,
                styled: None,
                size: px,
                level,
                space: false,
                break_after: true,
                hard: 0,
                sprite: Some(name.clone()),
                ascent: asc,
                descent: f.map_or(0.2, |f| -f.descender) * px,
                gap: 0.0,
            });
            i += 1;
            start = i;
            continue;
        }
        let chain = fonts.chain(&family, styled.face);
        let face_for = |c: char| {
            chain
                .iter()
                .copied()
                .find(|f| fonts.face(*f).is_some_and(|x| x.has(c)))
                .unwrap_or(styled.face)
        };
        let face = if c.is_whitespace() || c.is_control() {
            styled.face
        } else {
            face_for(c)
        };
        // How far the run goes.
        let mut j = i + 1;
        while j < chars.len() {
            let (bj, cj) = chars[j];
            if byte_style[bj] != style
                || bidi.levels[bj].number() != level
                || hard.iter().any(|(at, _)| *at == bj)
                || sprites.iter().any(|(at, _)| *at == bj)
            {
                break;
            }
            let fj = if cj.is_whitespace() || cj.is_control() {
                face
            } else {
                face_for(cj)
            };
            if fj != face {
                break;
            }
            j += 1;
        }
        let end = chars.get(j).map_or(text.len(), |x| x.0);
        let run = &text[b..end];
        let styled_run = Styled { face, ..styled };
        shape_run(
            run, b, level, px, style, styled_run, st, settings, fonts, &char_at, &mut out,
        );
        i = j;
        start = i;
    }
    let _ = start;
    (out, styles)
}

/// One run (one face, style and direction) shaped into clusters, appended in logical order.
#[allow(clippy::too_many_arguments)]
fn shape_run(
    run: &str,
    at: usize,
    level: u8,
    px: f32,
    style: usize,
    styled: Styled,
    st: &SpanStyle,
    settings: &TextSettings<'_>,
    fonts: &Fonts,
    char_at: &[usize],
    out: &mut Vec<Cluster>,
) {
    let Some(face) = fonts.face(styled.face) else {
        return;
    };
    let Some(shaped) = fonts.shaped(styled.face, level % 2 == 1, run) else {
        return;
    };
    let k = px / face.upem;
    // Glyphs by cluster, in logical order.
    let mut by: Vec<(u32, Vec<Shaped>)> = Vec::new();
    for &(cluster, glyph, advance, x, y) in shaped.iter() {
        let g = Shaped {
            face: styled.face,
            glyph,
            advance: advance as f32 * k,
            offset: [x as f32 * k, y as f32 * k],
        };
        match by.iter_mut().find(|(c, _)| *c == cluster) {
            Some((_, v)) => v.push(g),
            None => by.push((cluster, vec![g])),
        }
    }
    by.sort_by_key(|(c, _)| *c);
    let ends: Vec<usize> = by
        .iter()
        .skip(1)
        .map(|(c, _)| *c as usize)
        .chain(std::iter::once(run.len()))
        .collect();
    let extra = settings.char_spacing * px + st.cspace.map_or(0.0, |l| l.px(px));
    for ((c, glyphs), end) in by.into_iter().zip(ends) {
        let s = &run[c as usize..end.max(c as usize)];
        let first = s.chars().next().unwrap_or(' ');
        let space = first.is_whitespace();
        let mut width: f32 = glyphs.iter().map(|g| g.advance).sum::<f32>() + extra;
        if space {
            width += settings.word_spacing * px;
        }
        if styled.fake_bold {
            width += px * 0.02;
        }
        let mut glyphs = glyphs;
        // Monospaced: each character as wide, its glyphs centred in it.
        if let Some(m) = st.mspace {
            let w = m.px(px);
            let natural: f32 = glyphs.iter().map(|g| g.advance).sum();
            if let Some(g) = glyphs.first_mut() {
                g.offset[0] += (w - natural) * 0.5;
            }
            width = w + extra;
        }
        let last = s.chars().last().unwrap_or(' ');
        out.push(Cluster {
            first_char: char_at[at + c as usize],
            chars: s.chars().count().max(1),
            width,
            style,
            styled: Some(styled),
            size: px,
            level,
            space,
            break_after: !st.nobr && (space || last == '-' || is_cjk(last)),
            hard: 0,
            sprite: None,
            ascent: face.ascender * px,
            descent: -face.descender * px,
            gap: face.line_gap * px,
            glyphs,
        });
    }
    // Before an ideograph a line may break too.
    let n = out.len();
    for i in 1..n {
        if out[i].styled.is_some()
            && !out[i - 1].break_after
            && out[i].hard == 0
            && out[i - 1].hard == 0
            && !st.nobr
            && let Some(f) = run.chars().next()
            && is_cjk(f)
        {
            out[i - 1].break_after = true;
        }
    }
}

/// A line: its clusters (logical order) and how it measures.
struct Line {
    clusters: std::ops::Range<usize>,
    width: f32,
    ascent: f32,
    descent: f32,
    height: f32,
    /// It ends a paragraph (or the text).
    paragraph_end: bool,
}

/// Breaks `clusters` into lines `width` wide (none: only at breaks).
fn break_lines(
    clusters: &[Cluster],
    styles: &[SpanStyle],
    width: Option<f32>,
    s: &TextSettings<'_>,
) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut start = 0;
    let measure = |r: std::ops::Range<usize>, paragraph_end: bool| {
        let cs = &clusters[r.clone()];
        // Spaces at the end don't count.
        let mut end = cs.len();
        while end > 0 && (cs[end - 1].space || cs[end - 1].hard > 0) {
            end -= 1;
        }
        let width: f32 = cs[..end].iter().map(|c| c.width).sum();
        let ascent = cs.iter().map(|c| c.ascent).fold(0.0, f32::max);
        let descent = cs.iter().map(|c| c.descent).fold(0.0, f32::max);
        let gap = cs.iter().map(|c| c.gap).fold(0.0, f32::max);
        let factor = cs
            .first()
            .and_then(|c| styles[c.style].line_height)
            .unwrap_or(1.0);
        let base = if cs.is_empty() {
            s.size * 1.2
        } else {
            ascent + descent + gap
        };
        Line {
            clusters: r,
            width,
            ascent,
            descent,
            height: base * factor * (1.0 + s.line_spacing),
            paragraph_end,
        }
    };
    let mut i = 0;
    let mut x = 0.0;
    let mut last_break: Option<usize> = None;
    while i < clusters.len() {
        let c = &clusters[i];
        if c.hard > 0 {
            lines.push(measure(start..i + 1, c.hard == 1));
            i += 1;
            start = i;
            x = 0.0;
            last_break = None;
            continue;
        }
        if let Some(w) = width
            && x + c.width > w + 0.01
            && !c.space
            && i > start
        {
            // Back to the last place a line may end; a word longer than a line, here.
            let at = match last_break {
                Some(b) if b >= start => b + 1,
                _ => i,
            };
            lines.push(measure(start..at, false));
            start = at;
            i = at;
            x = 0.0;
            last_break = None;
            continue;
        }
        x += c.width;
        if c.break_after {
            last_break = Some(i);
        }
        i += 1;
    }
    if start < clusters.len() || lines.is_empty() || clusters.last().is_some_and(|c| c.hard > 0) {
        lines.push(measure(start..clusters.len(), true));
    }
    lines
}

/// Sets `s` with `fonts` (`font_of` finds a family a tag names).
pub fn layout(
    s: &TextSettings<'_>,
    fonts: &Fonts,
    font_of: &mut dyn FnMut(&str) -> Option<Family>,
) -> TextLayout {
    let width = (s.width > 0.0 && s.width.is_finite()).then_some(s.width);
    let height = (s.height > 0.0 && s.height.is_finite()).then_some(s.height);
    let size = match s.auto_size {
        Some((min, max)) if width.is_some() || height.is_some() => {
            let (mut lo, mut hi) = (min.max(1.0), max.max(min.max(1.0)));
            let fits = |size: f32, font_of: &mut dyn FnMut(&str) -> Option<Family>| {
                let (clusters, styles) = shape(s, size, fonts, font_of);
                let lines = break_lines(&clusters, &styles, width.filter(|_| s.wrap), s);
                let w = lines.iter().map(|l| l.width).fold(0.0, f32::max);
                let h: f32 = lines.iter().map(|l| l.height).sum::<f32>()
                    + s.paragraph_spacing
                        * lines
                            .iter()
                            .filter(|l| l.paragraph_end)
                            .count()
                            .saturating_sub(1) as f32;
                width.is_none_or(|bw| w <= bw + 0.01) && height.is_none_or(|bh| h <= bh + 0.01)
            };
            if fits(hi, font_of) {
                hi
            } else {
                for _ in 0..10 {
                    let mid = (lo + hi) * 0.5;
                    if fits(mid, font_of) {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                lo
            }
        }
        _ => s.size,
    };
    let (mut clusters, styles) = shape(s, size, fonts, font_of);
    let mut lines = break_lines(&clusters, &styles, width.filter(|_| s.wrap), s);
    let chars = clusters
        .iter()
        .map(|c| c.first_char + c.chars)
        .max()
        .unwrap_or(0);
    let total = |lines: &[Line]| -> f32 {
        lines.iter().map(|l| l.height).sum::<f32>()
            + s.paragraph_spacing
                * lines
                    .iter()
                    .take(lines.len().saturating_sub(1))
                    .filter(|l| l.paragraph_end)
                    .count() as f32
    };
    // Cut to the box, ending in an ellipsis if asked.
    let mut cut = false;
    if s.overflow != Overflow::Overflow {
        if let Some(h) = height {
            let mut y = 0.0;
            let mut keep = 0;
            for (n, l) in lines.iter().enumerate() {
                y += l.height;
                if y > h + 0.01 && n > 0 {
                    break;
                }
                keep = n + 1;
                if l.paragraph_end {
                    y += s.paragraph_spacing;
                }
            }
            if keep < lines.len() {
                lines.truncate(keep);
                cut = true;
            }
        }
        if s.overflow == Overflow::Ellipsis
            && let Some(last) = lines.last_mut()
        {
            let too_wide = width.is_some_and(|w| last.width > w + 0.01);
            if cut || too_wide {
                ellipsize(&mut clusters, last, width, fonts, s);
            }
        }
    }
    // Place the lines.
    let content_h = total(&lines);
    let mut y = match (height, s.valign) {
        (Some(h), VAlign::Middle) => (h - content_h) * 0.5,
        (Some(h), VAlign::Bottom) => h - content_h,
        _ => 0.0,
    };
    let mut out = TextLayout {
        font_size: size,
        chars,
        ..Default::default()
    };
    let mut carets: Vec<Option<[f32; 3]>> = vec![None; chars + 1];
    let mut max_w: f32 = 0.0;
    for line in &lines {
        let range = line.clusters.clone();
        let first_style = clusters.get(range.start).map(|c| &styles[c.style]);
        let align = first_style.and_then(|st| st.align).unwrap_or(s.align);
        let box_w = width.unwrap_or(0.0);
        // Spaces widened to fill the line when justified (not a paragraph's last line).
        let spaces = clusters[range.clone()]
            .iter()
            .filter(|c| c.space && c.hard == 0)
            .count();
        let mut stretch = 0.0;
        let mut x = match align {
            Align::Left => 0.0,
            Align::Center => (box_w - line.width) * 0.5,
            Align::Right => box_w - line.width,
            Align::Justify => {
                if !line.paragraph_end && spaces > 0 && width.is_some() {
                    stretch = (box_w - line.width).max(0.0) / spaces as f32;
                }
                0.0
            }
        };
        max_w = max_w.max(line.width);
        // The baseline: the line's ascent down, its extra height shared above and below.
        let baseline = y + (line.height - line.ascent - line.descent) * 0.5 + line.ascent;
        // Visual order: runs at odd levels reversed (from the highest level down).
        let mut order: Vec<usize> = range.clone().collect();
        let max_level = order.iter().map(|&i| clusters[i].level).max().unwrap_or(0);
        let min_odd = order
            .iter()
            .map(|&i| clusters[i].level)
            .filter(|l| l % 2 == 1)
            .min();
        if let Some(min_odd) = min_odd {
            let mut lvl = max_level;
            while lvl >= min_odd {
                let mut k = 0;
                while k < order.len() {
                    if clusters[order[k]].level >= lvl {
                        let st = k;
                        while k < order.len() && clusters[order[k]].level >= lvl {
                            k += 1;
                        }
                        order[st..k].reverse();
                    } else {
                        k += 1;
                    }
                }
                if lvl == 0 {
                    break;
                }
                lvl -= 1;
            }
        }
        let top = y;
        let bottom = y + line.height;
        for &ci in &order {
            let c = &clusters[ci];
            let st = &styles[c.style];
            let mut cx = x;
            let w = c.width + if c.space && c.hard == 0 { stretch } else { 0.0 };
            if c.hard > 0 {
                carets[c.first_char.min(chars)].get_or_insert([x, top, bottom]);
                continue;
            }
            let rtl = c.level % 2 == 1;
            for k in 0..c.chars {
                let at = (c.first_char + k).min(chars);
                let f = if rtl {
                    1.0 - k as f32 / c.chars as f32
                } else {
                    k as f32 / c.chars as f32
                };
                carets[at].get_or_insert([x + w * f, top, bottom]);
            }
            let after = (c.first_char + c.chars).min(chars);
            carets[after] = Some([if rtl { x } else { x + w }, top, bottom]);
            let shown = s.visible.is_none_or(|v| c.first_char < v);
            let shift = if st.sup {
                -c.size * 0.45
            } else if st.sub {
                c.size * 0.2
            } else {
                0.0
            };
            // A colour of its own (a `<color>` tag) still fades as the text does (its groups).
            let mut color = match st.color {
                Some(c) => [
                    c[0],
                    c[1],
                    c[2],
                    ((u16::from(c[3]) * u16::from(s.color[3])) / 255) as u8,
                ],
                None => s.color,
            };
            if let Some(a) = st.alpha {
                color[3] = ((u16::from(color[3]) * u16::from(a)) / 255) as u8;
            }
            if st.rainbow {
                let hue = (s.time * 0.5 + c.first_char as f32 * 0.07).fract();
                let rgb = egui::ecolor::Hsva::new(hue, 0.85, 1.0, 1.0).to_srgb();
                color = [rgb[0], rgb[1], rgb[2], color[3]];
            }
            let mut dy = shift;
            if st.wave != 0.0 {
                dy -= (s.time * 6.0 - c.first_char as f32 * 0.6).sin() * st.wave * c.size;
            }
            let mut dx = 0.0;
            if st.shake != 0.0 {
                let n = (s.time * 30.0).floor() + c.first_char as f32 * 13.7;
                dx = ((n * 12.9898).sin() * 43758.545).fract() - 0.5;
                dy += (((n * 78.233).sin() * 43758.545).fract() - 0.5) * st.shake * c.size * 2.0;
                dx *= st.shake * c.size * 2.0;
            }
            if let Some(m) = st.mark
                && shown
            {
                out.marks.push(([x, top, w, line.height], m));
            }
            if let Some(name) = &c.sprite {
                if shown {
                    let side = c.size;
                    out.sprites.push((
                        [
                            x + (w - side) * 0.5,
                            baseline - c.ascent * 0.9 + dy,
                            side,
                            side,
                        ],
                        name.clone(),
                        st.color.map_or([255, 255, 255, color[3]], |_| color),
                    ));
                }
            } else if shown {
                for g in &c.glyphs {
                    if let Some(styled) = c.styled {
                        out.glyphs.push(PlacedGlyph {
                            face: g.face,
                            glyph: g.glyph,
                            origin: [cx + g.offset[0] + dx, baseline - g.offset[1] + dy],
                            size: c.size,
                            color,
                            fake_bold: styled.fake_bold,
                            fake_italic: styled.fake_italic,
                            char_index: c.first_char,
                        });
                    }
                    cx += g.advance;
                }
            }
            if shown && (st.underline || st.strike) {
                let face = c.styled.and_then(|x| fonts.face(x.face));
                if st.underline {
                    let (pos, thick) = face.map_or((-0.1, 0.06), |f| f.underline);
                    out.lines.push((
                        [
                            x,
                            baseline - pos * c.size + shift,
                            w,
                            (thick * c.size).max(1.0),
                        ],
                        color,
                    ));
                }
                if st.strike {
                    let (pos, thick) = face.map_or((0.3, 0.06), |f| f.strike);
                    out.lines.push((
                        [
                            x,
                            baseline - pos * c.size + shift,
                            w,
                            (thick * c.size).max(1.0),
                        ],
                        color,
                    ));
                }
            }
            if let Some(id) = &st.link {
                match out.links.last_mut() {
                    Some((r, last))
                        if last == id && (r[0] + r[2] - x).abs() < 0.5 && r[1] == top =>
                    {
                        r[2] += w;
                    }
                    _ => out.links.push(([x, top, w, line.height], id.clone())),
                }
            }
            x += w;
        }
        y = bottom;
        if line.paragraph_end {
            y += s.paragraph_spacing;
        }
    }
    // Merge neighbouring decorations of one colour on a line.
    let merge = |v: &mut Vec<(Rect4, [u8; 4])>| {
        let mut out: Vec<(Rect4, [u8; 4])> = Vec::new();
        for (r, c) in v.drain(..) {
            match out.last_mut() {
                Some((p, pc))
                    if *pc == c
                        && (p[1] - r[1]).abs() < 0.01
                        && (p[0] + p[2] - r[0]).abs() < 0.5 =>
                {
                    p[2] = r[0] + r[2] - p[0];
                }
                _ => out.push((r, c)),
            }
        }
        *v = out;
    };
    merge(&mut out.marks);
    merge(&mut out.lines);
    let first_line_h = lines.first().map_or(size * 1.2, |l| l.height);
    let mut last = [0.0, 0.0, first_line_h];
    out.carets = carets
        .into_iter()
        .map(|c| {
            let c = c.unwrap_or(last);
            last = c;
            c
        })
        .collect();
    out.size = [max_w, content_h];
    out.animated = clusters.iter().any(|c| {
        let st = &styles[c.style];
        st.rainbow || st.wave != 0.0 || st.shake != 0.0
    });
    out
}

/// Everything a text was laid out from: its settings (but the time, which only moves
/// animated text), its style sheet (by address: the entry keeps it, so the address isn't
/// another's) and the families its `<font>` tags named.
#[derive(Clone, PartialEq, Eq, Hash)]
struct LaidKey {
    text: String,
    rich: bool,
    color: [u8; 4],
    family: Family,
    style: Option<String>,
    align: Align,
    valign: VAlign,
    wrap: bool,
    overflow: Overflow,
    visible: Option<usize>,
    /// Size, auto size (none: NaN), spacings, the box: their bits.
    numbers: [u32; 9],
    sheet: usize,
    named: Vec<(String, Family)>,
}

/// A text laid out, and the style sheet it was laid out with (kept while it's here).
struct Laid {
    layout: Arc<TextLayout>,
    _sheet: Option<Arc<dyn Any + Send + Sync>>,
}

/// Texts laid out, at most (those not asked for since are let go past it: an interface
/// shows far fewer).
const LAID_KEPT: usize = 4096;

/// Texts laid out, kept by everything they were laid out from: text shown again as it was
/// (most of an interface, every frame) isn't laid out again. Text that moves with time is
/// laid out each time.
#[derive(Default)]
pub struct LaidTexts {
    /// Asked for since the last turn over, and before it: what isn't asked for during a whole
    /// turn is let go.
    now: HashMap<LaidKey, Laid>,
    before: HashMap<LaidKey, Laid>,
    /// How many times a text was laid out (rather than found).
    pub made: usize,
}

impl LaidTexts {
    /// `s` laid out with `fonts`, as [`layout`] does it. `sheet` is what `s.styles` reads
    /// (none: no style sheet), `named` the families its `<font>` tags name.
    pub fn layout(
        &mut self,
        s: &TextSettings<'_>,
        sheet: Option<&Arc<dyn Any + Send + Sync>>,
        named: &[(String, Family)],
        fonts: &Fonts,
    ) -> Arc<TextLayout> {
        let bits = |v: Option<f32>| v.unwrap_or(f32::NAN).to_bits();
        let key = LaidKey {
            text: s.text.to_owned(),
            rich: s.rich,
            color: s.color,
            family: s.family.clone(),
            style: s.style.map(str::to_owned),
            align: s.align,
            valign: s.valign,
            wrap: s.wrap,
            overflow: s.overflow,
            visible: s.visible,
            numbers: [
                s.size.to_bits(),
                bits(s.auto_size.map(|a| a.0)),
                bits(s.auto_size.map(|a| a.1)),
                s.char_spacing.to_bits(),
                s.word_spacing.to_bits(),
                s.line_spacing.to_bits(),
                s.paragraph_spacing.to_bits(),
                s.width.to_bits(),
                s.height.to_bits(),
            ],
            sheet: sheet.map_or(0, |a| Arc::as_ptr(a).cast::<()>() as usize),
            named: named.to_vec(),
        };
        if let Some(laid) = self.now.get(&key) {
            return laid.layout.clone();
        }
        if let Some(laid) = self.before.remove(&key) {
            let out = laid.layout.clone();
            self.keep(key, laid);
            return out;
        }
        self.made += 1;
        let mut font_of = |name: &str| {
            named
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, f)| f.clone())
        };
        let layout = Arc::new(layout(s, fonts, &mut font_of));
        if !layout.animated {
            let laid = Laid {
                layout: layout.clone(),
                _sheet: sheet.cloned(),
            };
            self.keep(key, laid);
        }
        layout
    }

    fn keep(&mut self, key: LaidKey, laid: Laid) {
        if self.now.len() >= LAID_KEPT / 2 {
            self.before = std::mem::take(&mut self.now);
        }
        self.now.insert(key, laid);
    }
}

/// The last line's tail replaced by `…` so it fits `width` (when there is one).
fn ellipsize(
    clusters: &mut Vec<Cluster>,
    line: &mut Line,
    width: Option<f32>,
    fonts: &Fonts,
    s: &TextSettings<'_>,
) {
    let Some(last) = clusters[line.clusters.clone()]
        .iter()
        .rev()
        .find(|c| c.styled.is_some())
        .cloned()
    else {
        return;
    };
    let Some(styled) = last.styled else {
        return;
    };
    let Some(face) = fonts.face(styled.face) else {
        return;
    };
    let ttf = face.ttf();
    let Some(gid) = ttf.glyph_index('…').or_else(|| ttf.glyph_index('.')) else {
        return;
    };
    let dots = if ttf.glyph_index('…').is_some() {
        1
    } else {
        3
    };
    let adv = f32::from(ttf.glyph_hor_advance(gid).unwrap_or(0)) / face.upem * last.size;
    let ell_w = adv * dots as f32;
    let mut end = line.clusters.end;
    // Its hard break kept out of the measure.
    while end > line.clusters.start && clusters[end - 1].hard > 0 {
        end -= 1;
    }
    let mut w: f32 = clusters[line.clusters.start..end]
        .iter()
        .map(|c| c.width)
        .sum();
    if let Some(limit) = width {
        while end > line.clusters.start && w + ell_w > limit + 0.01 {
            end -= 1;
            w -= clusters[end].width;
        }
    }
    while end > line.clusters.start && clusters[end - 1].space {
        end -= 1;
        w -= clusters[end].width;
    }
    let ellipsis = Cluster {
        glyphs: (0..dots)
            .map(|_| Shaped {
                face: styled.face,
                glyph: gid.0,
                advance: adv,
                offset: [0.0, 0.0],
            })
            .collect(),
        first_char: clusters.get(end).map_or(last.first_char, |c| c.first_char),
        chars: 1,
        width: ell_w,
        hard: 0,
        space: false,
        break_after: false,
        sprite: None,
        ..last
    };
    let _ = s;
    clusters.insert(end, ellipsis);
    // What came after it on the line (and below) isn't shown.
    clusters.truncate(end + 1);
    line.clusters = line.clusters.start..end + 1;
    line.width = w + ell_w;
    line.paragraph_end = true;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A label of an interface, as most are: a few words, a tag or two, in a box.
    const LABEL: &str = "<b>Score</b> 12,480 \u{b7} Lap 2/3 \u{b7} Best 1:12.384, press \
                         <color=#ffcc00>Start</color> to go on";

    /// The best of five runs of `n` calls of `run`: the time of one call. Timings are noisy
    /// on a busy machine; the best run is the one least disturbed.
    fn best_of(n: u32, mut run: impl FnMut()) -> std::time::Duration {
        (0..5)
            .map(|_| {
                let start = std::time::Instant::now();
                for _ in 0..n {
                    run();
                }
                start.elapsed() / n
            })
            .min()
            .unwrap_or_default()
    }

    /// What a face's "has it this character" and a label laid out cost (a timing, run by
    /// hand in release: `cargo test --release -p umbara_runtime text_cost -- --ignored
    /// --nocapture`).
    #[test]
    #[ignore = "a timing, run by hand"]
    fn text_cost() {
        let fonts = Fonts::new();
        let Some(face) = fonts.face(fonts.engine_family().regular) else {
            unreachable!("the engine's face");
        };
        let mut c = 0u8;
        let has = best_of(100_000, || {
            c = c.wrapping_add(1);
            std::hint::black_box(face.has(char::from(b'A' + c % 26)));
        });
        println!("face.has: {has:?}");
        let s = TextSettings {
            text: LABEL,
            rich: true,
            size: 20.0,
            family: fonts.engine_family(),
            width: 360.0,
            ..Default::default()
        };
        // Its runs shaped already, as from a label's second frame.
        let _ = layout(&s, &fonts, &mut |_| None);
        let laid = best_of(2_000, || {
            std::hint::black_box(layout(&s, &fonts, &mut |_| None));
        });
        println!("a label laid out: {laid:?}");
        let mut kept = LaidTexts::default();
        let found = best_of(20_000, || {
            std::hint::black_box(kept.layout(&s, None, &[], &fonts));
        });
        println!("a label found laid out: {found:?} ({} laid out)", kept.made);
    }

    /// A face answers whether it has a character as its tables say (read once, as it's
    /// loaded).
    #[test]
    fn faces_know_their_characters() {
        let fonts = Fonts::new();
        let Some(face) = fonts.face(fonts.engine_family().regular) else {
            unreachable!("the engine's face");
        };
        let Ok(fresh) = ttf_parser::Face::parse(crate::ui::INTER, 0) else {
            unreachable!("Inter parses");
        };
        for c in ['A', 'z', '1', '\u{e9}', '\u{2026}', '\u{4e2d}', '\u{1f600}'] {
            assert_eq!(face.has(c), fresh.glyph_index(c).is_some(), "{c}");
        }
        assert!(face.has('A'));
        assert!(!face.has('\u{4e2d}'), "Inter has no ideographs");
    }

    /// A text is laid out once while nothing it's laid out from changes (its text, its
    /// settings, its family, its style sheet); text that moves with time each time.
    #[test]
    fn texts_are_laid_out_again_only_when_changed() {
        let fonts = Fonts::new();
        let mut kept = LaidTexts::default();
        let s = TextSettings {
            text: "Lap 1:12.384",
            size: 20.0,
            family: fonts.engine_family(),
            width: 200.0,
            ..Default::default()
        };
        let first = kept.layout(&s, None, &[], &fonts);
        let again = kept.layout(&s, None, &[], &fonts);
        assert!(Arc::ptr_eq(&first, &again), "laid out again");
        assert_eq!(kept.made, 1);
        assert_eq!(
            *first,
            layout(&s, &fonts, &mut |_| None),
            "as laid out fresh"
        );
        // Its text, its box, its family: laid out again.
        let other = kept.layout(
            &TextSettings {
                text: "Lap 2:12.384",
                ..s.clone()
            },
            None,
            &[],
            &fonts,
        );
        assert_eq!(kept.made, 2);
        assert_ne!(other.glyphs, first.glyphs);
        let _ = kept.layout(
            &TextSettings {
                width: 100.0,
                ..s.clone()
            },
            None,
            &[],
            &fonts,
        );
        assert_eq!(kept.made, 3);
        let mut family = fonts.engine_family();
        family.fallbacks.push(1);
        let _ = kept.layout(
            &TextSettings {
                family,
                ..s.clone()
            },
            None,
            &[],
            &fonts,
        );
        assert_eq!(kept.made, 4);
        // Another style sheet (one for the same file, read again after it changed).
        let sheet: Arc<dyn Any + Send + Sync> = Arc::new(());
        let _ = kept.layout(&s, Some(&sheet), &[], &fonts);
        let _ = kept.layout(&s, Some(&sheet), &[], &fonts);
        assert_eq!(kept.made, 5);
        let changed: Arc<dyn Any + Send + Sync> = Arc::new(());
        let _ = kept.layout(&s, Some(&changed), &[], &fonts);
        assert_eq!(kept.made, 6);
        // As it was: found.
        let back = kept.layout(&s, None, &[], &fonts);
        assert!(Arc::ptr_eq(&first, &back));
        assert_eq!(kept.made, 6);
        // Waving: laid out each time (it moves with time).
        let wave = TextSettings {
            text: "<wave>Hello</wave>",
            rich: true,
            ..s.clone()
        };
        let a = kept.layout(&wave, None, &[], &fonts);
        let b = kept.layout(&wave, None, &[], &fonts);
        assert!(a.animated);
        assert!(!Arc::ptr_eq(&a, &b));
        assert_eq!(kept.made, 8);
    }

    fn set(text: &str, width: f32, f: impl FnOnce(&mut TextSettings<'_>)) -> TextLayout {
        let fonts = Fonts::new();
        let mut s = TextSettings {
            text,
            size: 20.0,
            family: fonts.engine_family(),
            width,
            ..Default::default()
        };
        f(&mut s);
        layout(&s, &fonts, &mut |_| None)
    }

    /// A run is shaped once (the same text shown again, as an interface is every frame, is
    /// laid out from what was kept), and lays out the same either way.
    #[test]
    fn shaped_runs_are_kept_and_lay_out_the_same() {
        let fonts = Fonts::new();
        let face = fonts.engine_family().regular;
        let (Some(a), Some(b)) = (
            fonts.shaped(face, false, "Lap 1:12.384"),
            fonts.shaped(face, false, "Lap 1:12.384"),
        ) else {
            unreachable!("the engine's face shapes")
        };
        assert!(std::sync::Arc::ptr_eq(&a, &b), "shaped once");
        assert_eq!(a.len(), "Lap 1:12.384".len(), "a glyph a letter");
        let Some(other) = fonts.shaped(face, false, "Lap 2:12.384") else {
            unreachable!()
        };
        assert!(!std::sync::Arc::ptr_eq(&a, &other));
        let lay = |fonts: &Fonts| {
            let s = TextSettings {
                text: "<b>Best</b> lap <mspace=0.6em>1:12</mspace>",
                rich: true,
                size: 20.0,
                family: fonts.engine_family(),
                ..Default::default()
            };
            layout(&s, fonts, &mut |_| None)
        };
        let first = lay(&fonts);
        assert!(!first.glyphs.is_empty());
        assert_eq!(
            lay(&fonts),
            first,
            "laid out again from what was kept: the same"
        );
        assert_eq!(
            lay(&Fonts::new()),
            first,
            "and as fonts that kept nothing do"
        );
    }

    /// Lines break at spaces to fit the width (a word too long anywhere), and at `\n`.
    /// A `<color>` tag's colour fades as the text's own does (a group fading it): its alpha
    /// times the text's.
    #[test]
    fn coloured_runs_fade_with_their_text() {
        let alpha_of = |text_alpha: u8| {
            let laid = set("plain <color=#ff0000>red</color>", 400.0, |s| {
                s.rich = true;
                s.color = [255, 255, 255, text_alpha];
            });
            let (plain, red): (Vec<&PlacedGlyph>, Vec<&PlacedGlyph>) = laid
                .glyphs
                .iter()
                .partition(|g| g.color[0] == 255 && g.color[1] == 255);
            assert!(!plain.is_empty() && !red.is_empty());
            (plain[0].color[3], red[0].color)
        };
        assert_eq!(alpha_of(255), (255, [255, 0, 0, 255]));
        assert_eq!(alpha_of(0), (0, [255, 0, 0, 0]), "faded out, the red too");
        assert_eq!(alpha_of(128).1[3], 128);
    }

    #[test]
    fn text_wraps_at_spaces_and_breaks() {
        let one = set("hello world again", 0.0, |_| {});
        let lines = |l: &TextLayout| {
            let mut ys: Vec<i32> = l
                .glyphs
                .iter()
                .map(|g| g.origin[1].round() as i32)
                .collect();
            ys.dedup();
            ys.len()
        };
        assert_eq!(lines(&one), 1);
        let w = one.size[0];
        let two = set("hello world again", w * 0.7, |_| {});
        assert_eq!(lines(&two), 2, "{:?}", two.size);
        assert!(two.size[0] <= w * 0.7 + 0.5);
        let long = set("abcdefghijklmnopqrstuvwxyz", w * 0.3, |_| {});
        assert!(lines(&long) >= 2, "a word too long breaks anywhere");
        assert_eq!(lines(&set("a\nb", 0.0, |_| {})), 2);
        assert_eq!(lines(&set("a<br>b", 0.0, |_| {})), 2);
    }

    /// Alignment within the width; justified lines reach both edges.
    #[test]
    fn text_aligns_in_its_box() {
        let l = set("hi", 200.0, |s| s.align = Align::Right);
        let last = l.glyphs.last().map_or(0.0, |g| g.origin[0]);
        assert!(last > 150.0, "{last}");
        let c = set("hi", 200.0, |s| s.align = Align::Center);
        let x0 = c.glyphs.first().map_or(0.0, |g| g.origin[0]);
        assert!(x0 > 80.0 && x0 < 100.0, "{x0}");
        let text = "aaa bbb ccc ddd eee fff ggg hhh";
        let j = set(text, 150.0, |s| s.align = Align::Justify);
        let l = set(text, 150.0, |_| {});
        let first_line_end = |l: &TextLayout| {
            let y = l.glyphs[0].origin[1];
            l.glyphs
                .iter()
                .filter(|g| g.origin[1] == y)
                .map(|g| g.origin[0])
                .fold(0.0, f32::max)
        };
        assert!(first_line_end(&j) > first_line_end(&l) + 1.0);
    }

    /// Too much for the box: cut, ellipsized; or sized down to fit.
    #[test]
    fn text_fits_its_box() {
        let text = "one two three four five six seven eight nine ten";
        let all = set(text, 100.0, |_| {});
        let cut = set(text, 100.0, |s| {
            s.height = 30.0;
            s.overflow = Overflow::Truncate;
        });
        assert!(cut.glyphs.len() < all.glyphs.len());
        assert!(cut.size[1] <= 30.0);
        let ell = set(text, 100.0, |s| {
            s.height = 30.0;
            s.overflow = Overflow::Ellipsis;
        });
        assert!(ell.size[0] <= 100.5);
        let fonts = Fonts::new();
        let dots = fonts
            .face(0)
            .and_then(|f| f.ttf().glyph_index('…'))
            .map(|g| g.0);
        assert_eq!(
            ell.glyphs.last().map(|g| g.glyph),
            dots,
            "ends in an ellipsis"
        );
        let line = set("a long single line of text", 60.0, |s| {
            s.wrap = false;
            s.overflow = Overflow::Ellipsis;
        });
        assert!(line.size[0] <= 60.5, "{:?}", line.size);
        let auto = set(text, 100.0, |s| {
            s.height = 40.0;
            s.auto_size = Some((4.0, 72.0));
        });
        assert!(
            auto.font_size < 20.0 && auto.font_size >= 4.0,
            "{}",
            auto.font_size
        );
        assert!(auto.size[1] <= 40.5);
        let grow = set("hi", 200.0, |s| {
            s.height = 200.0;
            s.auto_size = Some((4.0, 72.0));
        });
        assert_eq!(grow.font_size, 72.0, "as big as allowed");
    }

    /// Fixed-width characters, spacing, styles' decorations, links, sprites, the typewriter,
    /// carets, and right-to-left text.
    #[test]
    fn text_spacing_decorations_and_directions() {
        let digits = |t: &str| {
            let l = set(&format!("<mspace=0.6em>{t}</mspace>"), 0.0, |_| {});
            l.size[0]
        };
        assert!((digits("111") - digits("888")).abs() < 0.01, "monospaced");
        let tight = set("abc", 0.0, |_| {}).size[0];
        let wide = set("abc", 0.0, |s| s.char_spacing = 0.2).size[0];
        assert!((wide - tight - 0.2 * 20.0 * 3.0).abs() < 0.5);
        let deco = set(
            "<u>under</u> <s>struck</s> <mark=#ff000080>marked</mark>",
            0.0,
            |_| {},
        );
        assert_eq!(deco.lines.len(), 2);
        assert_eq!(deco.marks.len(), 1);
        let link = set("go <link=shop>to the shop</link>!", 0.0, |_| {});
        assert_eq!(link.links.len(), 1);
        assert_eq!(link.links[0].1, "shop");
        let sprite = set("x<sprite=coin>y", 0.0, |_| {});
        assert_eq!(sprite.sprites.len(), 1);
        let typed = set("hello", 0.0, |s| s.visible = Some(2));
        assert_eq!(typed.glyphs.len(), 2);
        assert_eq!(typed.size, set("hello", 0.0, |_| {}).size, "its place kept");
        assert_eq!(typed.carets.len(), 6);
        assert!(typed.carets[5][0] > typed.carets[0][0]);
        // Hebrew: right to left, its first letter rightmost.
        let rtl = set("\u{5D0}\u{5D1}\u{5D2}", 0.0, |_| {});
        let xs: Vec<f32> = rtl.glyphs.iter().map(|g| g.origin[0]).collect();
        assert_eq!(xs.len(), 3);
        assert!(rtl.carets[0][0] > rtl.carets[3][0], "{:?}", rtl.carets);
        // A character Inter lacks comes from a fallback: an emoji.
        let emoji = set("a\u{1F600}", 0.0, |_| {});
        assert!(
            emoji.glyphs.iter().any(|g| g.face != 0),
            "{:?}",
            emoji.glyphs
        );
    }
}
