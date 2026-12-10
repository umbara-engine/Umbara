//! The Profiler panel: where each frame's time went, on the CPU (the engine's scopes: scripts,
//! physics, animation, building and submitting frames, the editor's views) and on the GPU (each
//! view's passes), over the last few seconds of frames. It records only while it's shown.

use std::collections::VecDeque;

use egui::{Color32, Pos2, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};
use umbara_assets::profile;

use crate::theme::{self, Tokens};

/// Frames kept.
const KEEP: usize = 300;

/// A view's GPU time: the whole and each pass (none if the GPU can't tell, or the view wasn't
/// drawn).
#[derive(Clone, Debug, Default)]
pub struct GpuView {
    pub ms: Option<f32>,
    pub passes: Vec<(&'static str, f32)>,
}

/// A recorded frame.
#[derive(Clone, Debug, Default)]
pub struct Record {
    pub cpu: profile::Frame,
    pub scene: GpuView,
    pub game: GpuView,
}

pub struct Profiler {
    frames: VecDeque<Record>,
    /// Recording (while shown); off, the frames stay to look at.
    pub recording: bool,
    /// The frame looked at, by how many frames before the latest (`None`: the latest).
    selected: Option<usize>,
    /// Records the game's frames for agents (see `crate::agent_server`), shown or not: set
    /// once a frame, after it, to whether the game ran in it and an agent may ask.
    pub for_agents: bool,
    /// What the game's frames took since Play, for agents: kept while `for_agents`.
    pub session: PlaySession,
}

impl Default for Profiler {
    fn default() -> Self {
        Profiler {
            frames: VecDeque::new(),
            recording: true,
            selected: None,
            for_agents: false,
            session: PlaySession::default(),
        }
    }
}

/// The scope the editor waits in to keep within its frame rate limit: not work.
pub const WAITING: &str = "Waiting (Frame Rate Limit)";

/// A Play session's frames, as agents see them: how many and their time all told, the slowest
/// (by the time they worked, the frame rate limit's wait left out) and the last few.
#[derive(Default)]
pub struct PlaySession {
    /// Frames recorded, and the milliseconds they worked.
    pub frames: usize,
    pub busy_ms: f64,
    /// The slowest frames, slowest first, each with its number in the session.
    pub slowest: Vec<(usize, Record)>,
    /// The last frames, oldest first.
    pub last: VecDeque<Record>,
}

impl PlaySession {
    /// The slowest frames it keeps.
    pub const SLOWEST: usize = 20;

    /// A frame's time at work: the whole, less waiting for the frame rate limit.
    pub fn busy(r: &Record) -> f32 {
        let wait: f32 = r
            .cpu
            .scopes
            .iter()
            .filter(|s| s.depth == 0 && s.name == WAITING)
            .map(|s| s.ms)
            .sum();
        (r.cpu.ms - wait).max(0.0)
    }

    pub fn add(&mut self, r: Record) {
        let busy = Self::busy(&r);
        self.frames += 1;
        self.busy_ms += f64::from(busy);
        let at = self
            .slowest
            .iter()
            .position(|(_, s)| Self::busy(s) < busy)
            .unwrap_or(self.slowest.len());
        if at < Self::SLOWEST {
            self.slowest.insert(at, (self.frames, r.clone()));
            self.slowest.truncate(Self::SLOWEST);
        }
        if self.last.len() >= KEEP {
            self.last.pop_front();
        }
        self.last.push_back(r);
    }
}

/// Where the CPU's time goes besides the engine's scopes: the editor's panels, egui, drawing
/// the window.
const OTHER: &str = "Editor & Other";

impl Profiler {
    /// How many frames it keeps.
    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    /// Once a frame, first thing: ends the frame recorded since the last call and keeps it
    /// (with the views' latest GPU times), while the panel is `shown` and recording.
    /// The game's frames are kept for agents as well while [`Profiler::for_agents`].
    pub fn tick(&mut self, shown: bool, gpu: impl FnOnce() -> (GpuView, GpuView)) {
        let panel = shown && self.recording;
        let want = panel || self.for_agents;
        if want != profile::recording() {
            profile::set_recording(want);
            return;
        }
        let Some(cpu) = profile::end_frame() else {
            return;
        };
        let (scene, game) = gpu();
        let r = Record { cpu, scene, game };
        match (panel, self.for_agents) {
            (true, true) => {
                self.session.add(r.clone());
                self.push(r);
            }
            (true, false) => self.push(r),
            (false, true) => self.session.add(r),
            (false, false) => {}
        }
    }

    fn push(&mut self, r: Record) {
        if self.frames.len() >= KEEP {
            self.frames.pop_front();
        }
        self.frames.push_back(r);
    }

    /// The kept frames' average: the whole, each scope (indented by depth, in the order they
    /// first came) and the views' GPU times, one a line.
    pub fn summary(&self) -> String {
        let n = self.frames.len().max(1) as f32;
        let scene: f32 = self.frames.iter().filter_map(|f| f.scene.ms).sum();
        let game: f32 = self.frames.iter().filter_map(|f| f.game.ms).sum();
        let mut out = profile::summary(self.frames.iter().map(|f| &f.cpu), OTHER);
        out += &format!(
            "GPU: Scene view {:.2} ms, Game view {:.2} ms\n",
            scene / n,
            game / n
        );
        out
    }

    /// The kept frames dropped.
    pub fn reset(&mut self) {
        self.clear();
    }

    fn clear(&mut self) {
        self.frames.clear();
        self.selected = None;
    }

    /// The frame looked at.
    fn current(&self) -> Option<&Record> {
        let back = self.selected.unwrap_or(0);
        self.frames
            .len()
            .checked_sub(back + 1)
            .and_then(|i| self.frames.get(i))
    }

    /// In the panel's tab strip: recording on or off, and Clear.
    pub fn toolbar(&mut self, ui: &mut Ui) {
        if ui
            .small_button("Clear")
            .on_hover_text("Forget the frames recorded")
            .clicked()
        {
            self.clear();
        }
        let (text, tip) = if self.recording {
            ("Pause", "Stop recording, to look at the frames kept")
        } else {
            ("Record", "Record frames again")
        };
        if ui.small_button(text).on_hover_text(tip).clicked() {
            self.recording = !self.recording;
            if self.recording {
                self.selected = None;
            }
        }
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        let t = Tokens::get(ui.ctx());
        if self.frames.is_empty() {
            ui.add_space(16.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(if self.recording {
                        "Recording: frames show here as they're drawn."
                    } else {
                        "Not recording."
                    })
                    .color(t.text_faint),
                );
            });
            return;
        }
        ui.add_space(6.0);
        self.graph(ui, &t);
        ui.add_space(6.0);
        let Some(r) = self.current().cloned() else {
            return;
        };
        let fps = 1000.0 / r.cpu.ms.max(0.001);
        ui.horizontal(|ui| {
            ui.add_space(10.0);
            ui.label(
                RichText::new(format!(
                    "{}: {:.2} ms ({fps:.0} FPS)",
                    if self.selected.is_some() {
                        "Selected frame"
                    } else {
                        "Latest frame"
                    },
                    r.cpu.ms
                ))
                .font(theme::semibold(12.0))
                .color(t.text),
            );
            if self.selected.is_some() && ui.small_button("Latest").clicked() {
                self.selected = None;
            }
        });
        ui.add_space(4.0);
        egui::ScrollArea::vertical()
            .id_salt("profiler-details")
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.columns(3, |cols| {
                    cpu_list(&mut cols[0], &r.cpu, &t);
                    gpu_list(&mut cols[1], "GPU: Scene View", &r.scene, &t);
                    gpu_list(&mut cols[2], "GPU: Game View", &r.game, &t);
                });
            });
    }

    /// The frames side by side, each a bar as tall as its time, coloured by where it went;
    /// lines at 60 and 30 frames a second. A click picks a frame.
    fn graph(&mut self, ui: &mut Ui, t: &Tokens) {
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 96.0), Sense::click());
        let rect = rect.shrink2(vec2(10.0, 0.0));
        let p = ui.painter_at(rect);
        p.rect_filled(rect, t.radius_sm, t.field);
        let top = self
            .frames
            .iter()
            .map(|f| f.cpu.ms)
            .fold(1000.0 / 60.0, f32::max)
            * 1.1;
        let y = |ms: f32| rect.bottom() - (ms / top).min(1.0) * rect.height();
        let n = self.frames.len();
        let w = rect.width() / KEEP as f32;
        let selected = n.checked_sub(self.selected.unwrap_or(0) + 1);
        for (i, f) in self.frames.iter().enumerate() {
            let x = rect.right() - (n - i) as f32 * w;
            let mut at = 0.0;
            let mut parts = f.cpu.totals(0);
            let known: f32 = parts.iter().map(|(_, ms)| ms).sum();
            parts.push((OTHER, (f.cpu.ms - known).max(0.0)));
            for (name, ms) in parts {
                let r = Rect::from_min_max(pos2(x, y(at + ms)), pos2(x + w.max(1.0), y(at)));
                p.rect_filled(r, 0.0, colour(name, t));
                at += ms;
            }
            if Some(i) == selected && self.selected.is_some() {
                p.rect_stroke(
                    Rect::from_min_max(pos2(x - 1.0, rect.top()), pos2(x + w + 1.0, rect.bottom())),
                    0.0,
                    Stroke::new(1.0, t.text),
                    egui::StrokeKind::Outside,
                );
            }
        }
        for (ms, label) in [(1000.0 / 60.0, "60 FPS"), (1000.0 / 30.0, "30 FPS")] {
            if ms < top {
                let yy = y(ms);
                p.hline(
                    rect.x_range(),
                    yy,
                    Stroke::new(1.0, t.text_faint.gamma_multiply(0.5)),
                );
                p.text(
                    pos2(rect.left() + 4.0, yy - 2.0),
                    egui::Align2::LEFT_BOTTOM,
                    label,
                    egui::FontId::proportional(10.5),
                    t.text_faint,
                );
            }
        }
        if let Some(pos) = resp.interact_pointer_pos().filter(|_| resp.clicked()) {
            let back = ((rect.right() - pos.x) / w).floor().max(0.0) as usize;
            if back < n {
                self.selected = Some(back);
                self.recording = false;
            }
        }
        if let Some(pos) = resp.hover_pos() {
            let back = ((rect.right() - pos.x) / w).floor().max(0.0) as usize;
            if let Some(f) = n.checked_sub(back + 1).and_then(|i| self.frames.get(i)) {
                resp.on_hover_text(format!("{:.2} ms", f.cpu.ms));
            }
        }
    }
}

/// A name's colour in the graph and the lists: the same name, the same colour.
fn colour(name: &str, t: &Tokens) -> Color32 {
    const PALETTE: [Color32; 8] = [
        Color32::from_rgb(98, 160, 234),
        Color32::from_rgb(232, 151, 79),
        Color32::from_rgb(120, 196, 120),
        Color32::from_rgb(200, 120, 210),
        Color32::from_rgb(230, 200, 90),
        Color32::from_rgb(90, 200, 200),
        Color32::from_rgb(230, 110, 120),
        Color32::from_rgb(160, 150, 230),
    ];
    match name {
        OTHER => t.text_faint.gamma_multiply(0.6),
        "Waiting (Frame Rate Limit)" => t.text_faint.gamma_multiply(0.25),
        _ => {
            let h = name
                .bytes()
                .fold(5381u32, |h, b| h.wrapping_mul(33) ^ u32::from(b));
            PALETTE[h as usize % PALETTE.len()]
        }
    }
}

/// A row: a colour swatch (at `depth`'s indent), the name, its time and share of `whole`.
fn row(ui: &mut Ui, name: &str, depth: u8, ms: f32, whole: f32, t: &Tokens) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
    let p = ui.painter();
    let x = rect.left() + 4.0 + f32::from(depth) * 12.0;
    p.rect_filled(
        Rect::from_center_size(Pos2::new(x + 4.0, rect.center().y), vec2(8.0, 8.0)),
        2.0,
        colour(name, t),
    );
    let right = rect.right() - 4.0;
    p.text(
        pos2(right, rect.center().y),
        egui::Align2::RIGHT_CENTER,
        format!("{ms:.2} ms  {:>3.0}%", ms / whole.max(1e-6) * 100.0),
        egui::FontId::monospace(11.0),
        t.text_dim,
    );
    p.with_clip_rect(Rect::from_min_max(
        rect.min,
        pos2(right - 110.0, rect.bottom()),
    ))
    .text(
        pos2(x + 14.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        name,
        egui::FontId::proportional(12.0),
        t.text,
    );
}

fn heading(ui: &mut Ui, text: &str, t: &Tokens) {
    ui.label(
        RichText::new(text)
            .font(theme::semibold(11.5))
            .color(t.text_dim),
    );
    ui.add_space(2.0);
}

fn cpu_list(ui: &mut Ui, f: &profile::Frame, t: &Tokens) {
    heading(ui, "CPU", t);
    for s in &f.scopes {
        row(ui, s.name, s.depth, s.ms, f.ms, t);
    }
    let known: f32 = f.scopes.iter().filter(|s| s.depth == 0).map(|s| s.ms).sum();
    row(ui, OTHER, 0, (f.ms - known).max(0.0), f.ms, t);
}

fn gpu_list(ui: &mut Ui, title: &str, v: &GpuView, t: &Tokens) {
    match v.ms {
        Some(ms) => {
            heading(ui, &format!("{title}: {ms:.2} ms"), t);
            for (name, pass_ms) in &v.passes {
                row(ui, name, 0, *pass_ms, ms, t);
            }
        }
        None => {
            heading(ui, title, t);
            ui.label(
                RichText::new("Not drawn, or this GPU can't time its work.")
                    .size(11.5)
                    .color(t.text_faint),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_kept_while_shown_and_recording() {
        let mut p = Profiler::default();
        let gpu = || (GpuView::default(), GpuView::default());
        // Hidden: nothing.
        p.tick(false, gpu);
        assert!(!profile::recording());
        // Shown: recording starts, then each tick keeps the frame since the last.
        p.tick(true, gpu);
        assert!(profile::recording());
        {
            let _s = profile::scope("Physics");
        }
        p.tick(true, gpu);
        p.tick(true, gpu);
        assert_eq!(p.frames.len(), 2);
        assert_eq!(p.frames[0].cpu.scopes[0].name, "Physics");
        // Paused: no more, those kept stay.
        p.recording = false;
        p.tick(true, gpu);
        p.tick(true, gpu);
        assert!(!profile::recording());
        assert_eq!(p.frames.len(), 2);
        // At most KEEP.
        p.recording = true;
        for _ in 0..KEEP + 20 {
            p.tick(true, gpu);
        }
        assert_eq!(p.frames.len(), KEEP);
        p.tick(false, gpu);
        assert!(!profile::recording());
    }

    /// The summary averages the kept frames: the whole, each scope by depth, the rest.
    #[test]
    fn the_summary_averages_the_frames_kept() {
        let mut p = Profiler::default();
        for ms in [2.0, 4.0] {
            p.push(Record {
                cpu: profile::Frame {
                    ms: ms * 2.0,
                    scopes: vec![
                        profile::Scope {
                            name: "Game",
                            depth: 0,
                            start_ms: 0.0,
                            ms,
                        },
                        profile::Scope {
                            name: "Physics",
                            depth: 1,
                            start_ms: 0.0,
                            ms: ms / 2.0,
                        },
                    ],
                },
                ..Record::default()
            });
        }
        let s = p.summary();
        assert!(s.starts_with("CPU frame 6.00 ms (2 frames)"), "{s}");
        assert!(s.contains("  3.00 ms  Game\n    1.50 ms  Physics\n"), "{s}");
        assert!(s.contains(&format!("  3.00 ms  {OTHER}")), "{s}");
        p.reset();
        assert!(p.summary().contains("(0 frames)"));
    }
}
