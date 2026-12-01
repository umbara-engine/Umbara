//! Which GPU and API to draw with, for the editor and the player alike: Vulkan wherever there
//! is a Vulkan driver (Windows, Linux, Android), Metal on Apple platforms, DX12 or OpenGL only
//! as fallbacks.
//!
//! `WGPU_BACKEND=dx12|gl|vulkan|metal` still restricts the choice, for testing.

fn backend_rank(b: wgpu::Backend) -> u8 {
    match b {
        wgpu::Backend::Vulkan => 4,
        wgpu::Backend::Metal => 4,
        wgpu::Backend::Dx12 => 2,
        wgpu::Backend::Gl => 1,
        _ => 0,
    }
}

fn device_rank(d: wgpu::DeviceType) -> u8 {
    match d {
        wgpu::DeviceType::DiscreteGpu => 3,
        wgpu::DeviceType::IntegratedGpu => 2,
        wgpu::DeviceType::VirtualGpu => 1,
        _ => 0,
    }
}

/// The adapter to use: one that can draw to `surface` (if given), a real GPU before a software
/// one, then Vulkan (or Metal) before the other APIs, then a discrete GPU before an integrated
/// one.
/// The instance's debugging flags: a release build's whatever the build, unless the
/// environment asks for more (`WGPU_VALIDATION=1`, `WGPU_DEBUG=1`…). wgpu's own default turns
/// on full validation in debug builds, which in a game's frame cost more than the frame
/// itself (a built game ran at a third of its speed with a debug editor's player).
pub fn instance_flags() -> wgpu::InstanceFlags {
    wgpu::InstanceFlags::VALIDATION_INDIRECT_CALL.with_env()
}

#[cfg(test)]
mod flag_tests {
    /// Whatever the build, no validation unless the environment asks (debug builds' own
    /// default would validate every call).
    #[test]
    fn instances_validate_only_when_asked() {
        if std::env::var_os("WGPU_VALIDATION").is_some() || std::env::var_os("WGPU_DEBUG").is_some()
        {
            return;
        }
        let flags = super::instance_flags();
        assert!(!flags.contains(wgpu::InstanceFlags::VALIDATION));
        assert!(!flags.contains(wgpu::InstanceFlags::DEBUG));
        assert_eq!(super::instance_descriptor().flags, flags);
    }
}

/// An instance's description as the engine makes them: [`instance_flags`], the rest wgpu's
/// defaults and the environment's.
pub fn instance_descriptor() -> wgpu::InstanceDescriptor {
    wgpu::InstanceDescriptor {
        flags: instance_flags(),
        ..wgpu::InstanceDescriptor::new_without_display_handle().with_env()
    }
}

/// How frames reach the screen: waiting for its refresh (`vsync`), or as soon as they're
/// ready (falling back to waiting where the system has no other way).
pub fn present_mode(vsync: bool) -> wgpu::PresentMode {
    if vsync {
        wgpu::PresentMode::AutoVsync
    } else {
        wgpu::PresentMode::AutoNoVsync
    }
}

pub fn pick_adapter(
    adapters: &[wgpu::Adapter],
    surface: Option<&wgpu::Surface<'_>>,
) -> Result<wgpu::Adapter, String> {
    adapters
        .iter()
        .filter(|a| surface.is_none_or(|s| a.is_surface_supported(s)))
        .max_by_key(|a| {
            let info = a.get_info();
            (
                info.device_type != wgpu::DeviceType::Cpu,
                backend_rank(info.backend),
                device_rank(info.device_type),
            )
        })
        .cloned()
        .ok_or_else(|| "No graphics adapter can draw to this window".to_owned())
}

/// "Vulkan · NVIDIA GeForce RTX 4070".
pub fn describe(info: &wgpu::AdapterInfo) -> String {
    let api = match info.backend {
        wgpu::Backend::Vulkan => "Vulkan",
        wgpu::Backend::Metal => "Metal",
        wgpu::Backend::Dx12 => "DirectX 12",
        wgpu::Backend::Gl => "OpenGL",
        wgpu::Backend::BrowserWebGpu => "WebGPU",
        _ => "Unknown API",
    };
    format!("{api} · {}", info.name.trim())
}

#[cfg(test)]
mod tests {
    #[test]
    fn vsync_picks_the_present_mode() {
        assert_eq!(super::present_mode(true), wgpu::PresentMode::AutoVsync);
        assert_eq!(super::present_mode(false), wgpu::PresentMode::AutoNoVsync);
    }
}
