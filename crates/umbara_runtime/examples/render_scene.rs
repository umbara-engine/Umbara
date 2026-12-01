//! Draws a project's scene through its cameras, as a built game would, into a PNG.
//!
//! `cargo run -p umbara_runtime --example render_scene -- <project> <scene.uscene> <out.png> [width height frames]`

use umbara_assets::{AssetCache, AssetDb};
use umbara_render::{Renderer, Target, wgpu};
use umbara_runtime::frame::{self, FrameInput, FrameState};
use umbara_scene::Scene;
use umbara_scene::settings::GraphicsSettings;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [project, scene_path, out, ..] = args.as_slice() else {
        eprintln!("usage: render_scene <project> <scene.uscene> <out.png> [width height frames]");
        std::process::exit(2);
    };
    let num = |i: usize, d: u32| args.get(i).and_then(|a| a.parse().ok()).unwrap_or(d);
    let (w, h, frames) = (num(3, 960), num(4, 540), num(5, 4));
    let root = std::path::Path::new(project);
    let (db, _) = AssetDb::open(&root.join("Assets"));
    let graphics = std::fs::read_to_string(root.join("umbara.toml"))
        .ok()
        .and_then(|t| t.parse::<toml::Table>().ok())
        .and_then(|t| t.get("graphics").cloned())
        .and_then(|g| g.try_into::<GraphicsSettings>().ok())
        .unwrap_or_default();
    let text = std::fs::read_to_string(scene_path).unwrap_or_default();
    let scene = match Scene::from_ron("scene", &text) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{scene_path}: {e}");
            std::process::exit(1);
        }
    };
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    // UMBARA_BACKEND=dx12|vulkan|metal|gl picks one.
    if let Ok(b) = std::env::var("UMBARA_BACKEND") {
        desc.backends = wgpu::Backends::from_comma_list(&b);
    }
    let instance = wgpu::Instance::new(desc);
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
        eprintln!("no GPU");
        std::process::exit(1);
    };
    eprintln!("{:?}", adapter.get_info().backend);
    let Ok((device, queue)) = pollster::block_on(adapter.request_device(&Default::default()))
    else {
        eprintln!("no device");
        std::process::exit(1);
    };
    let mut renderer = Renderer::new(&device, &queue);
    let mut target = Target::new(&device, [w, h]);
    let mut state = FrameState::default();
    let mut cache = AssetCache::default();
    let started = std::time::Instant::now();
    for i in 0..frames {
        let input = FrameInput {
            size: target.size,
            dt: 1.0 / 60.0,
        };
        let cams = frame::cameras(
            &scene,
            &db,
            &mut cache,
            &mut state,
            &graphics,
            input,
            &|_| false,
        );
        frame::draw(&mut renderer, &mut target, &mut state, &cams);
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        eprintln!("frame {i}: {} cameras, {:?}", cams.len(), started.elapsed());
    }
    let Some(img) = renderer.read_pixels(&target) else {
        eprintln!("readback failed");
        std::process::exit(1);
    };
    match umbara_assets::pak::encode_png(&img)
        .and_then(|png| std::fs::write(out, png).map_err(|e| e.to_string()))
    {
        Ok(()) => eprintln!("wrote {out}"),
        Err(e) => eprintln!("{out}: {e}"),
    }
}
