//! Quick Open (Ctrl+K): one search box over the project's assets, the scene's entities and the
//! editor's commands, matched fuzzily ("plmat" finds `PlayerMaterial.umat`). Typing `>` first
//! keeps to commands, as the Command Palette (Ctrl+Shift+K) opens it. Arrows move, Enter picks,
//! Escape closes.

use egui::{Color32, Key, Rect, RichText, Sense, pos2, vec2};

use crate::icons;
use crate::theme::{self, Tokens};
use crate::widgets;

/// Something the search can find.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry<T> {
    pub title: String,
    /// Shown after the title, faint: a folder, a command's keys.
    pub detail: String,
    pub icon: &'static str,
    pub tint: Option<Color32>,
    /// A command: only these show after `>`.
    pub command: bool,
    pub value: T,
}

/// How well `query` matches `text` (`None` if it doesn't): its letters in order, case aside,
/// each after the first either right after the one before or at the start of a word
/// ("plmat" is in `PlayerMaterial`, "mat" isn't in `Command Palette`). Higher is better:
/// letters next to each other, at the start of words, early, in a short text.
pub fn score(query: &str, text: &str) -> Option<i32> {
    let q: Vec<char> = query
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect();
    if q.is_empty() {
        return Some(0);
    }
    let t: Vec<char> = text.chars().collect();
    let lower: Vec<char> = t.iter().flat_map(|c| c.to_lowercase()).collect();
    if lower.len() != t.len() {
        // Letters whose lowercase is longer: match as plain text.
        let l = text.to_lowercase();
        let ql: String = q.iter().collect();
        return l.contains(&ql).then_some(0);
    }
    let word_start = |i: usize| {
        i == 0 || !t[i - 1].is_alphanumeric() || (t[i].is_uppercase() && t[i - 1].is_lowercase())
    };
    // The first letter may be anywhere: each place it is, tried; the best kept.
    let mut best: Option<i32> = None;
    for first in (0..lower.len()).filter(|&i| lower[i] == q[0]) {
        let mut score = 10 - (first as i32).min(10);
        if word_start(first) {
            score += 8;
        }
        let mut last = first;
        let mut qi = 1;
        let mut i = first + 1;
        while qi < q.len() && i < lower.len() {
            if lower[i] == q[qi] {
                if i == last + 1 {
                    score += 16;
                } else if word_start(i) {
                    score += 18 - ((i - last - 1) as i32).min(5);
                } else {
                    i += 1;
                    continue;
                }
                last = i;
                qi += 1;
            }
            i += 1;
        }
        if qi == q.len() {
            let s = score - (t.len() as i32) / 8;
            best = Some(best.map_or(s, |b| b.max(s)));
        }
    }
    best
}

/// The search window.
#[derive(Default)]
pub struct Palette {
    pub open: bool,
    query: String,
    selected: usize,
    /// Focus the field on the next frame.
    focus: bool,
    /// The last matches: for which query and entries' version, and their indices.
    memo: Option<(String, u64, Vec<usize>)>,
}

impl Palette {
    /// Opens it, with `query` typed (`">"` for commands only).
    pub fn show(&mut self, query: &str) {
        self.open = true;
        self.query = query.to_owned();
        self.selected = 0;
        self.focus = true;
    }

    /// The entries that match, best first (at most `limit`).
    #[cfg(test)]
    pub fn matches<'a, T>(&self, entries: &'a [Entry<T>], limit: usize) -> Vec<&'a Entry<T>> {
        self.matching(entries, limit)
            .into_iter()
            .filter_map(|i| entries.get(i))
            .collect()
    }

    /// [`Self::matches`], kept while the query and the entries (`version`) stay the same.
    fn matches_kept<'a, T>(
        &mut self,
        entries: &'a [Entry<T>],
        version: u64,
        limit: usize,
    ) -> Vec<&'a Entry<T>> {
        let fresh = self
            .memo
            .as_ref()
            .is_some_and(|(q, v, _)| *q == self.query && *v == version);
        if !fresh {
            let found = self.matching(entries, limit);
            self.memo = Some((self.query.clone(), version, found));
        }
        self.memo
            .as_ref()
            .map(|(_, _, f)| f.iter().filter_map(|&i| entries.get(i)).collect())
            .unwrap_or_default()
    }

    /// The indices of the entries that match, best first (at most `limit`).
    fn matching<T>(&self, entries: &[Entry<T>], limit: usize) -> Vec<usize> {
        let (commands, query) = match self.query.strip_prefix('>') {
            Some(rest) => (true, rest.trim()),
            None => (false, self.query.trim()),
        };
        let mut found: Vec<(i32, usize, &Entry<T>)> = entries
            .iter()
            .enumerate()
            .filter(|(_, e)| !commands || e.command)
            .filter_map(|(i, e)| {
                // Assets also by their folder; commands by their name alone.
                let s = score(query, &e.title).or_else(|| {
                    if e.command {
                        return None;
                    }
                    score(query, &format!("{} {}", e.detail, e.title)).map(|s| s - 20)
                })?;
                Some((s, i, e))
            })
            .collect();
        found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.title.cmp(&b.2.title)));
        found.into_iter().take(limit).map(|(_, i, _)| i).collect()
    }

    /// Draws it over everything while it's open; what was picked. `version` changes when
    /// the entries do (what matched is kept until then, or until the query changes).
    pub fn ui<T: Clone>(
        &mut self,
        ctx: &egui::Context,
        entries: &[Entry<T>],
        version: u64,
    ) -> Option<T> {
        if !self.open {
            return None;
        }
        let t = Tokens::get(ctx);
        let screen = ctx.content_rect();
        let width = 560.0f32.min(screen.width() - 40.0);
        let mut picked = None;
        let mut close = ctx.input(|i| i.key_pressed(Key::Escape));
        let shown = self.matches_kept(entries, version, 12);
        let (down, up, enter) = ctx.input(|i| {
            (
                i.key_pressed(Key::ArrowDown),
                i.key_pressed(Key::ArrowUp),
                i.key_pressed(Key::Enter),
            )
        });
        if down {
            self.selected = (self.selected + 1).min(shown.len().saturating_sub(1));
        }
        if up {
            self.selected = self.selected.saturating_sub(1);
        }
        self.selected = self.selected.min(shown.len().saturating_sub(1));
        if enter && let Some(e) = shown.get(self.selected) {
            picked = Some(e.value.clone());
        }
        let area = egui::Area::new(egui::Id::new("quick-open"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos2(screen.center().x - width * 0.5, screen.top() + 70.0))
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(t.panel)
                    .stroke(egui::Stroke::new(1.0, t.field_border))
                    .corner_radius(8.0)
                    .inner_margin(8.0)
                    .shadow(egui::Shadow {
                        offset: [0, 8],
                        blur: 24,
                        spread: 0,
                        color: Color32::from_black_alpha(90),
                    })
                    .show(ui, |ui| {
                        ui.set_width(width);
                        let before = self.query.clone();
                        let field = widgets::search_field(
                            ui,
                            &mut self.query,
                            "Search assets, entities and commands (> commands)",
                            width,
                        );
                        if self.focus {
                            field.request_focus();
                            self.focus = false;
                        }
                        if self.query != before {
                            self.selected = 0;
                        }
                        ui.add_space(6.0);
                        if shown.is_empty() {
                            ui.label(RichText::new("Nothing matches").color(t.text_faint));
                        }
                        for (i, e) in shown.iter().enumerate() {
                            let (rect, resp) =
                                ui.allocate_exact_size(vec2(width, 26.0), Sense::click());
                            if resp.hovered() && ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO)
                            {
                                self.selected = i;
                            }
                            if i == self.selected {
                                ui.painter().rect_filled(rect, 4.0, t.row_selected);
                            }
                            let tint = e.tint.unwrap_or(t.icon);
                            icons::paint(
                                ui,
                                Rect::from_center_size(
                                    rect.left_center() + vec2(14.0, 0.0),
                                    vec2(14.0, 14.0),
                                ),
                                e.icon,
                                14.0,
                                tint,
                            );
                            let title = ui.painter().layout_no_wrap(
                                e.title.clone(),
                                theme::semibold(13.0),
                                t.text,
                            );
                            let x = rect.left() + 30.0;
                            let tw = title.size().x;
                            ui.painter().galley(
                                pos2(x, rect.center().y - title.size().y * 0.5),
                                title,
                                t.text,
                            );
                            ui.painter().with_clip_rect(rect).text(
                                pos2(x + tw + 10.0, rect.center().y),
                                egui::Align2::LEFT_CENTER,
                                &e.detail,
                                egui::FontId::proportional(11.5),
                                t.text_faint,
                            );
                            if resp.clicked() {
                                picked = Some(e.value.clone());
                            }
                        }
                    });
            });
        // A click outside closes it.
        if ctx.input(|i| i.pointer.any_pressed())
            && let Some(p) = ctx.input(|i| i.pointer.interact_pos())
            && !area.response.rect.contains(p)
        {
            close = true;
        }
        if picked.is_some() || close {
            self.open = false;
            self.query.clear();
        }
        picked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_in_order_match_and_words_rank_first() {
        assert!(score("plmat", "PlayerMaterial.umat").is_some());
        assert!(score("xyz", "PlayerMaterial.umat").is_none());
        assert!(score("tmp", "Main.uscene").is_none(), "in order");
        // The start of words beats the middle; a short text beats a long one.
        let (good, bad) = (score("pm", "PlayerMaterial"), score("pm", "Upmost"));
        assert!(good > bad, "{good:?} {bad:?}");
        assert!(score("cube", "Cube") > score("cube", "Cube Of Many Things"));
        assert_eq!(score("", "anything"), Some(0));
        assert!(score("SAVE", "save as").is_some(), "case aside");
        // Scattered letters don't match.
        assert!(score("mat", "Command Palette").is_none());
        assert!(score("mat", "Maximize Panel").is_none());
        assert!(score("mat", "Red.umat").is_some());
        assert!(score("sav", "Paste As Child").is_none());
    }

    /// What matched is kept while the query and the entries stay the same.
    #[test]
    fn matches_are_kept_until_something_changes() {
        let entry = |title: &str| Entry {
            title: title.to_owned(),
            detail: String::new(),
            icon: "file",
            tint: None,
            command: false,
            value: title.to_owned(),
        };
        let mut entries = vec![entry("Rock.png"), entry("Road.umat")];
        let mut p = Palette::default();
        p.show("ro");
        let titles = |found: Vec<&Entry<String>>| -> Vec<String> {
            found.iter().map(|e| e.title.clone()).collect()
        };
        assert_eq!(titles(p.matches_kept(&entries, 1, 10)).len(), 2);
        entries.push(entry("Robot.prefab"));
        assert_eq!(
            titles(p.matches_kept(&entries, 1, 10)).len(),
            2,
            "the same version: kept"
        );
        assert_eq!(
            titles(p.matches_kept(&entries, 2, 10)).len(),
            3,
            "a new version"
        );
        p.show("rob");
        assert_eq!(
            titles(p.matches_kept(&entries, 2, 10)),
            vec!["Robot.prefab"]
        );
    }

    #[test]
    fn commands_only_after_a_chevron() {
        let entry = |title: &str, command| Entry {
            title: title.to_owned(),
            detail: String::new(),
            icon: "file",
            tint: None,
            command,
            value: title.to_owned(),
        };
        let entries = vec![
            entry("Save", true),
            entry("Saw.png", false),
            entry("Play / Stop", true),
        ];
        let mut p = Palette::default();
        p.show("sa");
        let all: Vec<&str> = p
            .matches(&entries, 10)
            .iter()
            .map(|e| e.title.as_str())
            .collect();
        assert_eq!(all, ["Save", "Saw.png"]);
        p.show(">sa");
        let commands: Vec<&str> = p
            .matches(&entries, 10)
            .iter()
            .map(|e| e.title.as_str())
            .collect();
        assert_eq!(commands, ["Save"]);
        p.show(">");
        assert_eq!(p.matches(&entries, 10).len(), 2);
    }
}
