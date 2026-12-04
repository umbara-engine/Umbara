//! Headless screenshots of the Umbara editor driven by a small script, for checking the UI
//! without a window (and without touching the real mouse). Rendered with wgpu, as the editor.
//!
//! `cargo run -p umbara_editor --example ui_shot -- <project|new:folder|-> <out-prefix> [step]...`
//!
//! Steps (coordinates in points, window is 1600×940):
//! `click:x,y`, `dclick:x,y`, `rclick:x,y`, `hover:x,y`, `drag:x1,y1,x2,y2`, `hold:x1,y1,x2,y2` (a drag not let go), `release:x,y`, `leave` (pointer off the window), `open:path` (a project folder), `latest:0.2.0` (the latest release taken as that version), `close` (back to the start page), `key:Escape`, `ckey:P` (Ctrl/Cmd+key), `cskey:F` (Ctrl+Shift+key), `skey:F3` (Shift+key), `type:text`, `wait:ms`, `shot`.
//! Each `shot` writes `<out-prefix>-<n>.png`.

use std::time::{Duration, Instant};

use egui::{Event, Key, Modifiers, PointerButton, Pos2};
use egui_kittest::Harness;

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(project), Some(out)) = (args.next(), args.next()) else {
        eprintln!(
            "usage: ui_shot <project|-> <out-prefix> [click:x,y|rclick:x,y|hover:x,y|key:K|type:text|wait:ms|shot]..."
        );
        std::process::exit(2);
    };
    let steps: Vec<String> = args.collect();

    let mut harness = Harness::builder()
        .with_size([1600.0, 940.0])
        // The real renderer on the real GPU, as the editor uses them (the harness would pick
        // a software adapter, far too slow for the 3D views).
        .wgpu_setup(gpu_setup())
        // A frame's worth of time per step, so two clicks make a double-click.
        .with_step_dt(1.0 / 60.0)
        .build_eframe(|cc| umbara_editor::app::App::new(cc));
    // `new:<folder>`: a new project made there (the folder must not exist), then opened.
    let project = match project.strip_prefix("new:") {
        Some(dir) => {
            let dir = std::path::Path::new(dir);
            let parent = dir.parent().unwrap_or(std::path::Path::new("."));
            let name = dir.file_name().map(|n| n.to_string_lossy().into_owned());
            match umbara_editor::project::Project::create(parent, &name.unwrap_or_default()) {
                Ok(p) => p.root.to_string_lossy().into_owned(),
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            }
        }
        None => project,
    };
    if project != "-" {
        harness
            .state_mut()
            .open_project(std::path::Path::new(&project));
    }
    settle(&mut harness, 1500);

    let mut shots = 0;
    for step in steps {
        let (cmd, arg) = step.split_once(':').unwrap_or((step.as_str(), ""));
        match cmd {
            "click" | "rclick" | "cclick" | "sclick" => {
                let pos = point(arg);
                let button = if cmd == "rclick" {
                    PointerButton::Secondary
                } else {
                    PointerButton::Primary
                };
                let modifiers = match cmd {
                    "cclick" => Modifiers::COMMAND,
                    "sclick" => Modifiers::SHIFT,
                    _ => Modifiers::NONE,
                };
                harness.event(Event::PointerMoved(pos));
                harness.step();
                // The modifier held down around the click, as the keyboard reports it.
                harness.event(Event::ModifiersChanged(modifiers));
                harness.step();
                for pressed in [true, false] {
                    harness.event(Event::PointerButton {
                        pos,
                        button,
                        pressed,
                        modifiers,
                    });
                }
                harness.step();
                harness.event(Event::ModifiersChanged(Modifiers::NONE));
                settle(&mut harness, 400);
            }
            "dclick" => {
                let pos = point(arg);
                harness.event(Event::PointerMoved(pos));
                harness.step();
                // Each press and release in a frame of its own, as a real double-click arrives.
                for _ in 0..2 {
                    for pressed in [true, false] {
                        harness.event(Event::PointerButton {
                            pos,
                            button: PointerButton::Primary,
                            pressed,
                            modifiers: Modifiers::NONE,
                        });
                        harness.step();
                    }
                }
                settle(&mut harness, 600);
            }
            // `open:path`: a project folder.
            "open" => {
                harness.state_mut().open_project(std::path::Path::new(arg));
                settle(&mut harness, 600);
            }
            // `latest:0.2.0`: GitHub's latest release taken as that version (the play bar's pill).
            "latest" => {
                let page = format!("https://github.com/umbara-engine/Umbara/releases/tag/v{arg}");
                harness.state_mut().learn_release(arg, &page);
                settle(&mut harness, 200);
            }
            // `close`: back to the start page.
            "close" => {
                harness.state_mut().close_project();
                settle(&mut harness, 400);
            }
            "leave" => {
                harness.remove_cursor();
                settle(&mut harness, 200);
            }
            // `wheel:x,y,dy`: the mouse wheel over a point; a negative `dy` scrolls down.
            "wheel" => {
                let n: Vec<f32> = arg
                    .split(',')
                    .map(|v| v.trim().parse().unwrap_or(0.0))
                    .collect();
                let (pos, dy) = (
                    Pos2::new(
                        n.first().copied().unwrap_or(0.0),
                        n.get(1).copied().unwrap_or(0.0),
                    ),
                    n.get(2).copied().unwrap_or(0.0),
                );
                harness.event(Event::PointerMoved(pos));
                harness.step();
                harness.event(Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, dy),
                    modifiers: Modifiers::NONE,
                    phase: egui::TouchPhase::Move,
                });
                settle(&mut harness, 600);
            }
            // `hold:x1,y1,x2,y2`: a drag that isn't let go (to see what it shows); `release:x,y`
            // drops it there.
            "hold" => {
                let n: Vec<f32> = arg
                    .split(',')
                    .map(|v| v.trim().parse().unwrap_or(0.0))
                    .collect();
                let (from, to) = match n[..] {
                    [a, b, c, d] => (Pos2::new(a, b), Pos2::new(c, d)),
                    _ => (Pos2::ZERO, Pos2::ZERO),
                };
                harness.event(Event::PointerMoved(from));
                harness.step();
                harness.event(Event::PointerButton {
                    pos: from,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                });
                harness.step();
                for k in 1..=8 {
                    harness.event(Event::PointerMoved(from + (to - from) * (k as f32 / 8.0)));
                    harness.step();
                }
                settle(&mut harness, 200);
            }
            "release" => {
                let pos = point(arg);
                harness.event(Event::PointerMoved(pos));
                harness.step();
                harness.event(Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                });
                settle(&mut harness, 300);
            }
            "drag" => {
                let n: Vec<f32> = arg
                    .split(',')
                    .map(|v| v.trim().parse().unwrap_or(0.0))
                    .collect();
                let (from, to) = match n[..] {
                    [a, b, c, d] => (Pos2::new(a, b), Pos2::new(c, d)),
                    _ => (Pos2::ZERO, Pos2::ZERO),
                };
                harness.event(Event::PointerMoved(from));
                harness.step();
                harness.event(Event::PointerButton {
                    pos: from,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                });
                harness.step();
                for k in 1..=8 {
                    harness.event(Event::PointerMoved(from + (to - from) * (k as f32 / 8.0)));
                    harness.step();
                }
                harness.event(Event::PointerButton {
                    pos: to,
                    button: PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                });
                settle(&mut harness, 300);
            }
            "hover" => {
                harness.event(Event::PointerMoved(point(arg)));
                settle(&mut harness, 200);
            }
            "key" => {
                if let Some(key) = Key::from_name(arg) {
                    harness.key_press(key);
                }
                settle(&mut harness, 200);
            }
            "ckey" | "cskey" | "skey" => {
                let mods = match cmd {
                    "ckey" => Modifiers::COMMAND,
                    "cskey" => Modifiers::COMMAND | Modifiers::SHIFT,
                    _ => Modifiers::SHIFT,
                };
                if let Some(key) = Key::from_name(arg) {
                    harness.key_press_modifiers(mods, key);
                }
                settle(&mut harness, 300);
            }
            "type" => {
                harness.event(Event::Text(arg.to_owned()));
                settle(&mut harness, 200);
            }
            "wait" => settle(&mut harness, arg.parse().unwrap_or(500)),
            "shot" => {
                shots += 1;
                let path = format!("{out}-{shots}.png");
                match harness.render() {
                    Ok(image) => match image.save(&path) {
                        Ok(()) => println!("wrote {path}"),
                        Err(e) => eprintln!("{path}: {e}"),
                    },
                    Err(e) => eprintln!("render failed: {e}"),
                }
            }
            other => eprintln!("unknown step {other}"),
        }
    }
}

/// Steps frames for `ms` of real time, so background work (icon loading) can land.
fn settle(harness: &mut Harness<'_, umbara_editor::app::App>, ms: u64) {
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end {
        harness.step();
        std::thread::sleep(Duration::from_millis(30));
    }
    harness.step();
}

fn point(arg: &str) -> Pos2 {
    let mut it = arg
        .split(',')
        .map(|n| n.trim().parse::<f32>().unwrap_or(0.0));
    Pos2::new(it.next().unwrap_or(0.0), it.next().unwrap_or(0.0))
}

/// The harness's wgpu setup, choosing a hardware adapter (discrete first) over software ones.
fn gpu_setup() -> eframe::egui_wgpu::WgpuSetup {
    use eframe::egui_wgpu::{self, wgpu};
    let mut setup = egui_wgpu::WgpuSetupCreateNew::without_display_handle();
    setup.native_adapter_selector = Some(std::sync::Arc::new(|adapters, _surface| {
        let mut adapters: Vec<&wgpu::Adapter> = adapters.iter().collect();
        adapters.sort_by_key(|a| match a.get_info().device_type {
            wgpu::DeviceType::DiscreteGpu => 0,
            wgpu::DeviceType::IntegratedGpu => 1,
            wgpu::DeviceType::Other | wgpu::DeviceType::VirtualGpu => 2,
            wgpu::DeviceType::Cpu => 3,
        });
        adapters
            .first()
            .map(|a| (*a).clone())
            .ok_or_else(|| "No adapter found".to_owned())
    }));
    // Timestamps, as the editor asks for them (the Profiler's and Stats' GPU times).
    let base = setup.device_descriptor.clone();
    setup.device_descriptor = std::sync::Arc::new(move |adapter| {
        let mut d = base(adapter);
        d.required_features |= adapter.features()
            & (wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);
        d
    });
    egui_wgpu::WgpuSetup::CreateNew(setup)
}
