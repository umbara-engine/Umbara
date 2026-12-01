//! Lists the graphics adapters wgpu finds and the one the editor would pick:
//! `cargo run -p umbara_editor --example gpu_info`.

use eframe::egui_wgpu::wgpu;

fn main() {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY | wgpu::Backends::GL,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all()));
    for a in &adapters {
        let i = a.get_info();
        println!("found  {:?} · {} ({:?})", i.backend, i.name, i.device_type);
    }
    match umbara_editor::gpu::pick_adapter(&adapters, None) {
        Ok(a) => {
            let i = a.get_info();
            println!("picked {:?} · {} ({:?})", i.backend, i.name, i.device_type);
        }
        Err(e) => println!("{e}"),
    }
}
