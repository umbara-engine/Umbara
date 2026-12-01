// No console window behind the editor on Windows, in debug builds too: what the editor has to
// say goes to its Console panel, and a crash to `crash.log` (see `app::install_crash_log`).
#![windows_subsystem = "windows"]

use umbara_editor::{app, gpu};

fn main() -> eframe::Result {
    // `umbara merge …`: Git's merge driver for scenes and prefabs, no window.
    let args: Vec<String> = std::env::args().collect();
    if let Some(code) = umbara_editor::vcs::merge_command(&args) {
        std::process::exit(code);
    }
    app::install_crash_log();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(umbara_editor::project::editor_title())
            // Matches an umbara.desktop, so Linux desktops show its icon and group its windows.
            .with_app_id("umbara")
            .with_inner_size([1600.0, 940.0])
            .with_min_inner_size([1000.0, 620.0])
            .with_icon(app::window_icon()),
        wgpu_options: gpu::options(),
        // Runs after eframe restored the last session's size and position. Created
        // maximized, the window shows for an instant before anything is painted (a white
        // flash on Windows): it opens restored and is maximized after its first frame.
        window_builder: Some(Box::new(|builder| {
            if cfg!(windows) && builder.maximized == Some(true) {
                app::MAXIMIZE_WHEN_SHOWN.store(true, std::sync::atomic::Ordering::Relaxed);
                builder.with_maximized(false)
            } else {
                builder
            }
        })),
        ..Default::default()
    };
    eframe::run_native(
        "umbara",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(cc)))),
    )
}
