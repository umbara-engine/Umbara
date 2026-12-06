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

/// The limits to ask a device for, given its adapter's: wgpu's defaults, with buffers as big
/// as the adapter makes them. A big scene's hierarchy for rays (realtime global illumination,
/// the path traced view, the lightmap bake) is past the default 128 MB, and one that doesn't
/// fit is left empty: the rays would meet nothing, the scene lit by its sky alone. The editor,
/// the command line and the player ask for the same, so they light a scene alike.
pub fn limits(adapter: &wgpu::Limits) -> wgpu::Limits {
    let base = wgpu::Limits::default();
    wgpu::Limits {
        max_storage_buffer_binding_size: base
            .max_storage_buffer_binding_size
            .max(adapter.max_storage_buffer_binding_size),
        max_buffer_size: base.max_buffer_size.max(adapter.max_buffer_size),
        max_color_attachment_bytes_per_sample: base
            .max_color_attachment_bytes_per_sample
            .max(adapter.max_color_attachment_bytes_per_sample),
        ..base
    }
}

/// Whether rays are traced by the GPU's ray-tracing hardware (ray queries: Vulkan, DirectX 12
/// and Metal where the GPU and its driver have them): where `adapter` has them, unless
/// `UMBARA_RAY_QUERY=0` (to compare with the compute shaders' own hierarchy, which every GPU
/// and the browser trace with).
pub fn wants_ray_query(adapter: &wgpu::Adapter) -> bool {
    adapter
        .features()
        .contains(wgpu::Features::EXPERIMENTAL_RAY_QUERY)
        && std::env::var("UMBARA_RAY_QUERY").map_or(true, |v| v.trim() != "0")
}

/// Asks `d` for what the renderer uses where the adapter has it: starting indirect draws at
/// any instance (draws sent as multi-draws), and ray queries ([`ask_ray_query`]).
pub fn ask_features(adapter: &wgpu::Adapter, d: &mut wgpu::DeviceDescriptor<'_>) {
    d.required_features |= adapter.features()
        & (wgpu::Features::INDIRECT_FIRST_INSTANCE | wgpu::Features::MULTI_DRAW_INDIRECT_COUNT);
    ask_ray_query(adapter, d);
}

/// Asks `d` for ray queries where [`wants_ray_query`] (the feature, the adapter's limits for
/// acceleration structures, and wgpu's consent to experimental features); left as it is
/// elsewhere. The renderer traces with them wherever its device has them.
pub fn ask_ray_query(adapter: &wgpu::Adapter, d: &mut wgpu::DeviceDescriptor<'_>) {
    if wants_ray_query(adapter) {
        add_ray_query(adapter, d);
    }
}

/// [`ask_ray_query`] whatever the environment says (the adapter must have them).
pub(crate) fn add_ray_query(adapter: &wgpu::Adapter, d: &mut wgpu::DeviceDescriptor<'_>) {
    d.required_features |= wgpu::Features::EXPERIMENTAL_RAY_QUERY;
    ray_query_limits(&adapter.limits(), &mut d.required_limits);
    d.experimental_features = experimental();
}

/// The adapter's limits for acceleration structures (wgpu's defaults have none).
fn ray_query_limits(adapter: &wgpu::Limits, into: &mut wgpu::Limits) {
    into.max_blas_primitive_count = adapter.max_blas_primitive_count;
    into.max_blas_geometry_count = adapter.max_blas_geometry_count;
    into.max_tlas_instance_count = adapter.max_tlas_instance_count;
    into.max_acceleration_structures_per_shader_stage =
        adapter.max_acceleration_structures_per_shader_stage;
}

/// wgpu's consent to its experimental features (ray queries among them). The engine's one
/// `unsafe`: the token is how wgpu asks callers to acknowledge that the feature's API may
/// change and may have bugs; nothing is done unsafely here.
#[allow(unsafe_code)]
fn experimental() -> wgpu::ExperimentalFeatures {
    // SAFETY: no memory is touched; the call only records the consent. Ray queries are the
    // only experimental feature the engine asks for, and it falls back to its own hierarchy
    // where they're missing (or UMBARA_RAY_QUERY=0).
    unsafe { wgpu::ExperimentalFeatures::enabled() }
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

    /// A device's buffers are as big as its adapter's (never below the defaults); its other
    /// limits are the defaults.
    #[test]
    fn devices_take_the_adapters_buffer_sizes() {
        let base = wgpu::Limits::default();
        let big = wgpu::Limits {
            max_storage_buffer_binding_size: 1 << 31,
            max_buffer_size: 1 << 32,
            max_bind_groups: 16,
            max_color_attachment_bytes_per_sample: 64,
            ..base.clone()
        };
        let l = super::limits(&big);
        assert_eq!(l.max_storage_buffer_binding_size, 1 << 31);
        assert_eq!(l.max_buffer_size, 1 << 32);
        // Reflections' and subsurface's images together.
        assert_eq!(l.max_color_attachment_bytes_per_sample, 64);
        assert_eq!(l.max_bind_groups, base.max_bind_groups);
        let small = wgpu::Limits {
            max_storage_buffer_binding_size: 1 << 20,
            ..base.clone()
        };
        assert_eq!(super::limits(&small), base);
    }

    /// Asked for ray queries, a device takes its adapter's limits for acceleration
    /// structures (wgpu's defaults allow none); the rest stay as they were.
    #[test]
    fn ray_queries_take_the_adapters_acceleration_structure_limits() {
        let adapter = wgpu::Limits {
            max_blas_primitive_count: 1 << 29,
            max_blas_geometry_count: 1 << 24,
            max_tlas_instance_count: 1 << 24,
            max_acceleration_structures_per_shader_stage: 16,
            max_bind_groups: 16,
            ..wgpu::Limits::default()
        };
        let mut l = super::limits(&adapter);
        assert_eq!(l.max_blas_primitive_count, 0);
        super::ray_query_limits(&adapter, &mut l);
        assert_eq!(l.max_blas_primitive_count, 1 << 29);
        assert_eq!(l.max_blas_geometry_count, 1 << 24);
        assert_eq!(l.max_tlas_instance_count, 1 << 24);
        assert_eq!(l.max_acceleration_structures_per_shader_stage, 16);
        assert_eq!(l.max_bind_groups, wgpu::Limits::default().max_bind_groups);
    }
}
