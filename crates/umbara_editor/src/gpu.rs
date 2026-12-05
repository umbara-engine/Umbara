//! The editor's GPU setup: eframe creates the device, choosing the adapter as
//! [`umbara_render::gpu::pick_adapter`] does (Vulkan or Metal first, a discrete GPU first), so
//! the editor and the games it builds draw the same way.
//!
//! `WGPU_BACKEND=dx12|gl|vulkan|metal` still restricts the choice, for testing.

use std::sync::Arc;

use eframe::egui_wgpu::{self, WgpuConfiguration, WgpuSetup, WgpuSetupCreateNew};
pub use umbara_render::gpu::pick_adapter;

pub fn options() -> WgpuConfiguration {
    let mut setup = WgpuSetupCreateNew::without_display_handle();
    // No validation unless asked (WGPU_VALIDATION=1): a debug build's would slow every frame.
    setup.instance_descriptor.flags = umbara_render::gpu::instance_flags();
    setup.native_adapter_selector = Some(Arc::new(pick_adapter));
    // Timestamps, where the GPU has them: the Game view's Stats show its time. Buffers as big
    // as it takes: a big scene's hierarchy for rays (the path traced view, the lightmap bake)
    // is past the default 128 MB.
    let base = setup.device_descriptor.clone();
    setup.device_descriptor = Arc::new(move |adapter| {
        let mut d = base(adapter);
        d.required_features |= adapter.features()
            & (umbara_render::wgpu::Features::TIMESTAMP_QUERY
                | umbara_render::wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS);
        let most = umbara_render::gpu::limits(&adapter.limits());
        let l = &mut d.required_limits;
        l.max_storage_buffer_binding_size = l
            .max_storage_buffer_binding_size
            .max(most.max_storage_buffer_binding_size);
        l.max_buffer_size = l.max_buffer_size.max(most.max_buffer_size);
        // Rays by the GPU's ray-tracing hardware where it has it.
        umbara_render::gpu::ask_ray_query(adapter, &mut d);
        d
    });
    WgpuConfiguration {
        wgpu_setup: WgpuSetup::CreateNew(setup),
        // Without VSync: eframe can't change it once the window exists, and the Game view
        // must be able to run as fast as it can (the game's VSync off). The editor limits
        // itself otherwise (the Frame Rate Limit preference).
        surface: egui_wgpu::SurfaceConfig {
            present_mode: umbara_render::gpu::present_mode(false),
            desired_maximum_frame_latency: Some(1),
        },
        ..Default::default()
    }
}

/// "Vulkan · NVIDIA GeForce RTX 4070", for the status bar.
pub fn describe(state: &egui_wgpu::RenderState) -> String {
    umbara_render::gpu::describe(&state.adapter.get_info())
}
