//! The Console panel: what the editor and the scripts report, filterable by level:
//! Collapse groups repeated messages, the selected message shows whole below (an error's
//! stack trace too), a double-click opens the script it names, and Error Pause pauses the game
//! on an error.

use std::time::Instant;

use egui::{RichText, Sense, Ui, vec2};

use crate::icons;
use crate::theme::Tokens;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Info,
    Warning,
    Error,
}

impl Level {
    pub fn icon(self) -> &'static str {
        match self {
            Level::Info => "info",
            Level::Warning => "triangle-alert",
            Level::Error => "circle-x",
        }
    }

    fn index(self) -> usize {
        match self {
            Level::Info => 0,
            Level::Warning => 1,
            Level::Error => 2,
        }
    }

    pub fn color(self, t: &Tokens) -> egui::Color32 {
        match self {
            Level::Info => t.icon,
            Level::Warning => t.warning,
            Level::Error => t.danger,
        }
    }
}

pub struct Entry {
    pub level: Level,
    pub text: String,
    /// Seconds since the editor started.
    pub at: f32,
}

pub struct Console {
    /// Empty the console when Play starts.
    pub clear_on_play: bool,
    /// Pause the game when a script logs an error.
    pub error_pause: bool,
    /// Show repeated messages once, with a count.
    pub collapse: bool,
    entries: Vec<Entry>,
    shown: [bool; 3],
    started: Instant,
    selected: Option<usize>,
}

impl Default for Console {
    fn default() -> Self {
        Console {
            clear_on_play: false,
            error_pause: false,
            collapse: false,
            entries: Vec::new(),
            shown: [true; 3],
            started: Instant::now(),
            selected: None,
        }
    }
}

const ROW_H: f32 = 22.0;

impl Console {
    pub fn log(&mut self, level: Level, text: impl Into<String>) {
        self.entries.push(Entry {
            level,
            text: text.into(),
            at: self.started.elapsed().as_secs_f32(),
        });
    }

    pub fn info(&mut self, text: impl Into<String>) {
        self.log(Level::Info, text);
    }

    pub fn warn(&mut self, text: impl Into<String>) {
        self.log(Level::Warning, text);
    }

    pub fn error(&mut self, text: impl Into<String>) {
        self.log(Level::Error, text);
    }

    /// What it shows, oldest first.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.selected = None;
    }

    pub fn last(&self) -> Option<&Entry> {
        self.entries.last()
    }

    fn count(&self, level: Level) -> usize {
        self.entries.iter().filter(|e| e.level == level).count()
    }

    /// The buttons at the right of the panel's tab strip: clear and the level filters.
    pub fn toolbar(&mut self, ui: &mut Ui) {
        let t = Tokens::get(ui.ctx());
        // Right to left: filters (errors last on screen), then Clear.
        for level in [Level::Error, Level::Warning, Level::Info] {
            let on = self.shown[level.index()];
            let n = self.count(level);
            // Room on the left for the level's icon.
            let text = RichText::new(format!("     {n}")).size(11.5).color(if on {
                t.text
            } else {
                t.text_faint
            });
            let resp = ui.add(
                egui::Button::new(text)
                    .fill(if on {
                        t.pressed
                    } else {
                        egui::Color32::TRANSPARENT
                    })
                    .stroke(egui::Stroke::NONE)
                    .min_size(vec2(42.0, 20.0)),
            );
            let name = match level {
                Level::Info => "Show messages",
                Level::Warning => "Show warnings",
                Level::Error => "Show errors",
            };
            // Read by what it does, not by its count alone.
            resp.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::Button,
                    true,
                    on,
                    format!("{name} ({n})"),
                )
            });
            let resp = resp.on_hover_text(name);
            let icon_rect = egui::Rect::from_center_size(
                resp.rect.left_center() + vec2(10.0, 0.0),
                vec2(12.0, 12.0),
            );
            icons::paint(
                ui,
                icon_rect,
                level.icon(),
                12.0,
                if on { level.color(&t) } else { t.text_faint },
            );
            if resp.clicked() {
                self.shown[level.index()] = !on;
            }
        }
        ui.add_space(6.0);
        let toggle = |ui: &mut Ui, on: &mut bool, label: &str, tip: &str| {
            if ui
                .add(
                    egui::Button::new(RichText::new(label).size(11.5).color(if *on {
                        t.text
                    } else {
                        t.text_faint
                    }))
                    .fill(if *on {
                        t.pressed
                    } else {
                        egui::Color32::TRANSPARENT
                    })
                    .min_size(vec2(0.0, 20.0)),
                )
                .on_hover_text(tip)
                .clicked()
            {
                *on = !*on;
            }
        };
        toggle(
            ui,
            &mut self.error_pause,
            "Error Pause",
            "Pause the game when a script logs an error",
        );
        toggle(
            ui,
            &mut self.clear_on_play,
            "Clear on Play",
            "Empty the console when Play starts",
        );
        toggle(
            ui,
            &mut self.collapse,
            "Collapse",
            "Show repeated messages once, with a count",
        );
        if ui
            .add(egui::Button::new(RichText::new("Clear").size(11.5)).min_size(vec2(0.0, 20.0)))
            .clicked()
        {
            self.clear();
        }
    }

    /// The rows to show: an entry's index, and how many times it came (collapsed).
    fn rows(&self) -> Vec<(usize, usize)> {
        let shown = |e: &Entry| self.shown[e.level.index()];
        if !self.collapse {
            return (0..self.entries.len())
                .filter(|&i| self.entries.get(i).is_some_and(shown))
                .map(|i| (i, 1))
                .collect();
        }
        let mut out: Vec<(usize, usize)> = Vec::new();
        let mut seen: std::collections::HashMap<(usize, &str), usize> = Default::default();
        for (i, e) in self.entries.iter().enumerate() {
            if !shown(e) {
                continue;
            }
            match seen.get(&(e.level.index(), e.text.as_str())) {
                Some(&row) => {
                    if let Some(r) = out.get_mut(row) {
                        r.1 += 1;
                    }
                }
                None => {
                    seen.insert((e.level.index(), e.text.as_str()), out.len());
                    out.push((i, 1));
                }
            }
        }
        out
    }

    /// The list, and the selected message whole below it. Returns the script a
    /// double-clicked message names (its path in the project, and the line).
    pub fn ui(&mut self, ui: &mut Ui) -> Option<(String, u32)> {
        let t = Tokens::get(ui.ctx());
        let rows = self.rows();
        let mut open = None;
        let details_h = if self.selected.is_some() { 90.0 } else { 0.0 };
        let list_h = (ui.available_height() - details_h).max(40.0);
        ui.allocate_ui(vec2(ui.available_width(), list_h), |ui| {
            egui::ScrollArea::vertical()
                .id_salt("console")
                .auto_shrink(false)
                .stick_to_bottom(true)
                .show_rows(ui, ROW_H, rows.len(), |ui, range| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for (n, &(i, count)) in rows[range.clone()].iter().enumerate() {
                        let Some(entry) = self.entries.get(i) else {
                            continue;
                        };
                        let (rect, resp) = ui
                            .allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
                        let p = ui.painter();
                        if self.selected == Some(i) {
                            p.rect_filled(rect, 0.0, t.row_selected);
                        } else if resp.hovered() {
                            p.rect_filled(rect, 0.0, t.hover.gamma_multiply(0.5));
                        } else if (range.start + n) % 2 == 1 {
                            p.rect_filled(rect, 0.0, t.section.gamma_multiply(0.5));
                        }
                        let icon_rect = egui::Rect::from_center_size(
                            rect.left_center() + vec2(16.0, 0.0),
                            vec2(14.0, 14.0),
                        );
                        icons::paint(
                            ui,
                            icon_rect,
                            entry.level.icon(),
                            14.0,
                            entry.level.color(&t),
                        );
                        let secs = entry.at as u32;
                        let stamp = format!(
                            "[{:02}:{:02}:{:02}]",
                            secs / 3600,
                            secs / 60 % 60,
                            secs % 60
                        );
                        let x = rect.left() + 32.0;
                        let stamp_w = ui
                            .painter()
                            .text(
                                egui::pos2(x, rect.center().y),
                                egui::Align2::LEFT_CENTER,
                                stamp,
                                egui::FontId::monospace(11.5),
                                t.text_faint,
                            )
                            .width();
                        let first = entry.text.lines().next().unwrap_or_default();
                        resp.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, first)
                        });
                        ui.painter()
                            .with_clip_rect(rect.with_max_x(rect.right() - 40.0))
                            .text(
                                egui::pos2(x + stamp_w + 8.0, rect.center().y),
                                egui::Align2::LEFT_CENTER,
                                first,
                                egui::FontId::proportional(12.5),
                                t.text,
                            );
                        if count > 1 {
                            let badge = egui::Rect::from_center_size(
                                rect.right_center() - vec2(22.0, 0.0),
                                vec2(30.0, 16.0),
                            );
                            ui.painter().rect_filled(badge, 8.0, t.pressed);
                            ui.painter().text(
                                badge.center(),
                                egui::Align2::CENTER_CENTER,
                                count.to_string(),
                                egui::FontId::proportional(11.0),
                                t.text,
                            );
                        }
                        if resp.clicked() {
                            self.selected = Some(i);
                        }
                        if resp.double_clicked() {
                            open = script_location(&entry.text);
                        }
                    }
                });
        });
        if let Some(entry) = self.selected.and_then(|i| self.entries.get(i)) {
            let r = ui.available_rect_before_wrap();
            ui.painter()
                .hline(r.x_range(), r.top(), egui::Stroke::new(1.0, t.separator));
            egui::ScrollArea::vertical()
                .id_salt("console-details")
                .auto_shrink(false)
                .show(ui, |ui| {
                    egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(10, 6))
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&entry.text)
                                        .font(egui::FontId::monospace(11.5))
                                        .color(t.text_dim),
                                )
                                .selectable(true),
                            );
                        });
                });
        }
        open
    }
}

/// The script or shader and line a message names: `Scripts/Player.luau:12: attempt to…`,
/// `Shaders/Water Ripples.ushader:8: …` (shaders' messages start with their path, which may
/// have spaces).
pub fn script_location(text: &str) -> Option<(String, u32)> {
    if let Some(i) = text.find(".ushader:") {
        let file = text[..i].rsplit('\n').next().unwrap_or_default().trim();
        let digits: String = text[i + ".ushader:".len()..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        if let Ok(line) = digits.parse() {
            return Some((format!("{file}.ushader"), line));
        }
    }
    text.split(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == '(' || c == ')')
        .find_map(|word| {
            let (file, rest) = word.split_once(".luau:")?;
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            let line = digits.parse().ok()?;
            Some((format!("{}.luau", file.trim_start_matches('@')), line))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_name_their_script() {
        assert_eq!(
            script_location("Scripts/Bad.luau:4: attempt to index nil"),
            Some(("Scripts/Bad.luau".to_owned(), 4))
        );
        assert_eq!(script_location("nothing here"), None);
        assert_eq!(
            script_location("Shaders/Water Ripples.ushader:8: unknown identifier"),
            Some(("Shaders/Water Ripples.ushader".to_owned(), 8))
        );
    }

    #[test]
    fn collapse_counts_repeats() {
        let mut c = Console::default();
        c.info("a");
        c.info("b");
        c.info("a");
        c.error("a");
        assert_eq!(c.rows().len(), 4);
        c.collapse = true;
        assert_eq!(c.rows(), vec![(0, 2), (1, 1), (3, 1)]);
    }
}
