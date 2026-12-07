//! The physical sky: light scattered by the air (Rayleigh), by haze (Mie) and absorbed by
//! ozone, kept in look-up tables (after Hillaire 2020): the light's transmittance through
//! the air, the light scattered many times, and the sky round the eye. The tables depend on
//! the air's settings (the first two) and the sun (the last), and are made again when they
//! change. Over the sky, volumetric clouds marched through 3D noise at half resolution, and
//! their shadow on the ground carried by the sun's cookie.

use glam::{Mat4, Vec3};

use crate::types::{Clouds, Environment, SkyMode};
use crate::util;

pub(crate) const TRANSMITTANCE_SIZE: [u32; 2] = [256, 64];
pub(crate) const MULTI_SIZE: u32 = 32;
pub(crate) const SKY_VIEW_SIZE: [u32; 2] = [192, 108];
const SHAPE_SIZE: u32 = 64;
const DETAIL_SIZE: u32 = 32;
/// The meters the clouds' shadow covers round the eye before it repeats.
pub(crate) const SHADOW_TILE: f32 = 10_000.0;
/// The sky's light for the sun's: physically 1, a little more so the air's blue lights a
/// scene as the old sky did.
pub(crate) const SKY_GAIN: f32 = 3.5;
/// Mie's anisotropy: haze scatters mostly forwards (the glow round the sun).
const MIE_G: f32 = 0.8;
const PARAMS_SIZE: u64 = 16 * 6;
const VIEW_SIZE: u64 = 64 * 2 + 16 * 4;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

pub(crate) struct Atmosphere {
    pub params: wgpu::Buffer,
    transmittance: wgpu::TextureView,
    multi: wgpu::TextureView,
    pub sky_view: wgpu::TextureView,
    /// The clouds' noise, made the first time clouds are drawn.
    noise: Option<(wgpu::TextureView, wgpu::TextureView)>,
    /// The clouds' shadow, copied into the sun's cookie.
    pub shadow: wgpu::Texture,
    shadow_view: wgpu::TextureView,
    shadow_params: wgpu::Buffer,
    pipelines: Pipelines,
    pub lut_sampler: wgpu::Sampler,
    noise_sampler: wgpu::Sampler,
    /// The air the first two tables were made for.
    key: String,
    /// Clear: no clouds (their light black, all the sky showing).
    pub no_clouds: wgpu::TextureView,
}

struct Pipelines {
    transmittance: Pass,
    multi: Pass,
    sky_view: Pass,
    shape: Pass,
    detail: Pass,
    clouds: Pass,
    shadow: Pass,
}

/// An entry point and the bindings it reads (its layout is the shader's: only those).
struct Pass {
    pipeline: wgpu::ComputePipeline,
    uses: &'static [u32],
}

impl Pass {
    fn group(
        &self,
        device: &wgpu::Device,
        all: &[(u32, wgpu::BindingResource<'_>)],
    ) -> wgpu::BindGroup {
        let used: Vec<_> = all
            .iter()
            .filter(|(b, _)| self.uses.contains(b))
            .cloned()
            .collect();
        util::bind_at(device, &self.pipeline.get_bind_group_layout(0), &used)
    }
}

/// A view's clouds: their light and what shows through, at half its size.
pub(crate) struct CloudTextures {
    size: [u32; 2],
    pub view: wgpu::TextureView,
    params: wgpu::Buffer,
}

impl CloudTextures {
    pub fn new(device: &wgpu::Device, internal: [u32; 2]) -> CloudTextures {
        let size = half(internal);
        let t = util::texture(
            device,
            "clouds",
            size,
            1,
            1,
            FORMAT,
            wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        CloudTextures {
            size,
            view: t.create_view(&Default::default()),
            params: util::uniform(device, "cloud view", VIEW_SIZE),
        }
    }

    pub fn fits(&self, internal: [u32; 2]) -> bool {
        self.size == half(internal)
    }
}

fn half(internal: [u32; 2]) -> [u32; 2] {
    [
        internal[0].div_ceil(2).max(1),
        internal[1].div_ceil(2).max(1),
    ]
}

fn storage_texture(device: &wgpu::Device, label: &str, size: [u32; 2]) -> wgpu::TextureView {
    util::texture(
        device,
        label,
        size,
        1,
        1,
        FORMAT,
        wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
    )
    .create_view(&Default::default())
}

fn noise_texture(device: &wgpu::Device, label: &str, size: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: size,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}

impl Atmosphere {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Atmosphere {
        let module = util::module(
            device,
            "atmosphere",
            &[
                include_str!("shaders/atmosphere.wgsl"),
                include_str!("shaders/atmosphere_passes.wgsl"),
            ],
        );
        let c = |entry: &str, uses: &'static [u32]| Pass {
            pipeline: util::compute(device, &module, entry),
            uses,
        };
        let pipelines = Pipelines {
            transmittance: c("cs_transmittance", &[0, 4]),
            multi: c("cs_multi", &[0, 1, 3, 4]),
            sky_view: c("cs_sky_view", &[0, 1, 2, 3, 4]),
            shape: c("cs_shape_noise", &[9]),
            detail: c("cs_detail_noise", &[9]),
            clouds: c("cs_clouds", &[0, 1, 3, 4, 5, 6, 7, 8, 10]),
            shadow: c("cs_cloud_shadow", &[0, 4, 6, 7, 8, 10]),
        };
        let sampler = |label: &str, mode: wgpu::AddressMode| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some(label),
                address_mode_u: mode,
                address_mode_v: mode,
                address_mode_w: mode,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            })
        };
        let shadow = util::texture(
            device,
            "cloud shadow",
            [crate::cookies::COOKIE_SIZE; 2],
            1,
            1,
            FORMAT,
            wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
        );
        let no_clouds = util::texture(
            device,
            "no clouds",
            [1, 1],
            1,
            1,
            FORMAT,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        let clear: Vec<u8> = [0.0f32, 0.0, 0.0, 1.0]
            .iter()
            .flat_map(|v| half::f16::from_f32(*v).to_le_bytes())
            .collect();
        queue.write_texture(
            no_clouds.as_image_copy(),
            &clear,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(8),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        Atmosphere {
            params: util::uniform(device, "atmosphere", PARAMS_SIZE),
            transmittance: storage_texture(device, "transmittance", TRANSMITTANCE_SIZE),
            multi: storage_texture(device, "multiple scattering", [MULTI_SIZE; 2]),
            sky_view: storage_texture(device, "sky view", SKY_VIEW_SIZE),
            noise: None,
            shadow_view: shadow.create_view(&Default::default()),
            shadow,
            shadow_params: util::uniform(device, "cloud shadow", VIEW_SIZE),
            pipelines,
            lut_sampler: sampler("atmosphere", wgpu::AddressMode::ClampToEdge),
            noise_sampler: sampler("cloud noise", wgpu::AddressMode::Repeat),
            key: String::new(),
            no_clouds: no_clouds.create_view(&Default::default()),
        }
    }

    pub fn transmittance_view(&self) -> &wgpu::TextureView {
        &self.transmittance
    }

    /// The air's settings for the view (its sun, where the eye is), and its tables made
    /// again if they changed. Nothing for a sky that isn't physical.
    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        env: &Environment,
        eye: Vec3,
        time: f32,
        frame: u64,
    ) {
        if env.sky != SkyMode::Physical {
            return;
        }
        queue.write_buffer(&self.params, 0, util::f32s(&params(env, eye, time, frame)));
        let key = format!(
            "{:.4}|{:.4}|{:.4},{:.4},{:.4}",
            env.atmosphere, env.haze, env.ground.x, env.ground.y, env.ground.z
        );
        let bind = |p: &Pass, out: &wgpu::TextureView| {
            p.group(
                device,
                &[
                    (0, self.params.as_entire_binding()),
                    (1, wgpu::BindingResource::TextureView(&self.transmittance)),
                    (2, wgpu::BindingResource::TextureView(&self.multi)),
                    (3, wgpu::BindingResource::Sampler(&self.lut_sampler)),
                    (4, wgpu::BindingResource::TextureView(out)),
                ],
            )
        };
        if key != self.key {
            self.key = key;
            let p = &self.pipelines;
            let g = bind(&p.transmittance, &self.transmittance);
            util::dispatch(
                encoder,
                &p.transmittance.pipeline,
                &[&g],
                [
                    util::groups(TRANSMITTANCE_SIZE[0], 8),
                    util::groups(TRANSMITTANCE_SIZE[1], 8),
                    1,
                ],
            );
            let g = bind(&p.multi, &self.multi);
            util::dispatch(
                encoder,
                &p.multi.pipeline,
                &[&g],
                [util::groups(MULTI_SIZE, 8), util::groups(MULTI_SIZE, 8), 1],
            );
        }
        let p = &self.pipelines;
        let g = bind(&p.sky_view, &self.sky_view);
        util::dispatch(
            encoder,
            &p.sky_view.pipeline,
            &[&g],
            [
                util::groups(SKY_VIEW_SIZE[0], 8),
                util::groups(SKY_VIEW_SIZE[1], 8),
                1,
            ],
        );
    }

    /// The clouds' noise, made once.
    fn noise(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
    ) -> (wgpu::TextureView, wgpu::TextureView) {
        if let Some(n) = &self.noise {
            return n.clone();
        }
        let make = |p: &Pass, label: &str, size: u32, encoder: &mut wgpu::CommandEncoder| {
            let t = noise_texture(device, label, size);
            let view = t.create_view(&Default::default());
            let g = p.group(device, &[(9, wgpu::BindingResource::TextureView(&view))]);
            let n = util::groups(size, 4);
            util::dispatch(encoder, &p.pipeline, &[&g], [n, n, n]);
            view
        };
        let shape = make(&self.pipelines.shape, "cloud shapes", SHAPE_SIZE, encoder);
        let detail = make(&self.pipelines.detail, "cloud detail", DETAIL_SIZE, encoder);
        self.noise = Some((shape.clone(), detail.clone()));
        (shape, detail)
    }

    fn cloud_group(
        &self,
        device: &wgpu::Device,
        p: &Pass,
        noise: &(wgpu::TextureView, wgpu::TextureView),
        out: &wgpu::TextureView,
        view_params: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        let all = [
            (0, self.params.as_entire_binding()),
            (1, wgpu::BindingResource::TextureView(&self.transmittance)),
            (3, wgpu::BindingResource::Sampler(&self.lut_sampler)),
            (4, wgpu::BindingResource::TextureView(out)),
            (5, wgpu::BindingResource::TextureView(&self.sky_view)),
            (6, wgpu::BindingResource::TextureView(&noise.0)),
            (7, wgpu::BindingResource::TextureView(&noise.1)),
            (8, wgpu::BindingResource::Sampler(&self.noise_sampler)),
            (10, view_params.as_entire_binding()),
        ];
        p.group(device, &all)
    }

    /// The clouds through each of the view's pixels (at half its size), into `clouds`.
    #[allow(clippy::too_many_arguments)]
    pub fn clouds(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        clouds: &CloudTextures,
        view: Mat4,
        proj: Mat4,
        eye: Vec3,
        orthographic: Option<Vec3>,
    ) {
        let noise = self.noise(device, encoder);
        let mut v = Vec::with_capacity((VIEW_SIZE / 4) as usize);
        v.extend_from_slice(&view.inverse().to_cols_array());
        v.extend_from_slice(&proj.inverse().to_cols_array());
        v.extend_from_slice(
            &eye.extend(if orthographic.is_some() { 1.0 } else { 0.0 })
                .to_array(),
        );
        v.extend_from_slice(&[0.0; 8]);
        v.extend_from_slice(&orthographic.unwrap_or(Vec3::NEG_Z).extend(0.0).to_array());
        queue.write_buffer(&clouds.params, 0, util::f32s(&v));
        let p = &self.pipelines.clouds;
        let g = self.cloud_group(device, p, &noise, &clouds.view, &clouds.params);
        util::dispatch(
            encoder,
            &p.pipeline,
            &[&g],
            [
                util::groups(clouds.size[0], 8),
                util::groups(clouds.size[1], 8),
                1,
            ],
        );
    }

    /// The clouds' shadow across the sun's light (its direction and right, as its cookie
    /// is laid), round the eye: into [`Atmosphere::shadow`].
    #[allow(clippy::too_many_arguments)]
    pub fn cloud_shadow(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        eye: Vec3,
        direction: Vec3,
        right: Vec3,
        strength: f32,
    ) {
        let noise = self.noise(device, encoder);
        let (f, right, up) = sun_axes(direction, right);
        let mut v = Vec::with_capacity((VIEW_SIZE / 4) as usize);
        v.extend_from_slice(&[0.0; 32]);
        v.extend_from_slice(&eye.extend(0.0).to_array());
        v.extend_from_slice(&right.extend(SHADOW_TILE).to_array());
        v.extend_from_slice(&up.extend(strength).to_array());
        v.extend_from_slice(&f.extend(0.0).to_array());
        queue.write_buffer(&self.shadow_params, 0, util::f32s(&v));
        let p = &self.pipelines.shadow;
        let g = self.cloud_group(device, p, &noise, &self.shadow_view, &self.shadow_params);
        let n = util::groups(crate::cookies::COOKIE_SIZE, 8);
        util::dispatch(encoder, &p.pipeline, &[&g], [n, n, 1]);
    }
}

/// The sun's light's axes as the shaders lay a directional light's cookie: where it goes,
/// its right, and the up between them.
pub(crate) fn sun_axes(direction: Vec3, right: Vec3) -> (Vec3, Vec3, Vec3) {
    let f = direction.normalize_or(Vec3::NEG_Y);
    let r = right.normalize_or(Vec3::X);
    let up = f.cross(r).normalize_or(Vec3::Z);
    (f, r, up)
}

/// The air's settings as the shaders read them (`AtmoParams`).
fn params(env: &Environment, eye: Vec3, time: f32, frame: u64) -> Vec<f32> {
    let toward_sun = (-env.sun.0).normalize_or(Vec3::Y);
    let c = env.clouds.unwrap_or(Clouds {
        coverage: 0.0,
        ..Clouds::default()
    });
    let wind = c.wind * time;
    // The light's colour is the sun's at noon on the ground: above the air, bluer.
    let sun = env.sun.1 * above_air(env.atmosphere, env.haze);
    vec![
        env.atmosphere.max(0.0),
        env.haze.max(0.0),
        MIE_G,
        SKY_GAIN,
        env.ground.x,
        env.ground.y,
        env.ground.z,
        0.0,
        toward_sun.x,
        toward_sun.y,
        toward_sun.z,
        (eye.y.max(0.0) / 1000.0).max(0.001),
        sun.x,
        sun.y,
        sun.z,
        env.sun_size,
        c.coverage.clamp(0.0, 1.0),
        c.density.max(0.0),
        c.height,
        c.thickness.max(1.0),
        wind.x % 1.0e6,
        wind.y % 1.0e6,
        time,
        (frame % 1024) as f32,
    ]
}

// ---- The sun through the air, on the CPU: what's left of its light where the eye is. ----

const GROUND_KM: f32 = 6360.0;
const TOP_KM: f32 = 6460.0;

/// What's left of sunlight shining along `direction` (where it goes) after crossing the air
/// down to the ground: white overhead, reddened low, black once the sun has set. `air` and
/// `haze` as the physical sky's.
pub fn sun_transmittance(direction: Vec3, air: f32, haze: f32) -> Vec3 {
    let up = (-direction).normalize_or(Vec3::Y);
    let o = Vec3::new(0.0, GROUND_KM + 0.001, 0.0);
    let d = Vec3::new((1.0 - up.y * up.y).max(0.0).sqrt(), up.y, 0.0);
    // Past the horizon's edge (the planet in the way): none; just below it the sun's still
    // a sliver over the curve, gone by a degree or so.
    let b = o.dot(d);
    let c = o.length_squared() - GROUND_KM * GROUND_KM;
    let disc = b * b - c;
    if disc > 0.0 && -b - disc.sqrt() > 0.0 {
        return Vec3::ZERO;
    }
    let c_top = o.length_squared() - TOP_KM * TOP_KM;
    let t_max = (-b + (b * b - c_top).max(0.0).sqrt()).max(0.0);
    let n = 64;
    let dt = t_max / n as f32;
    let mut depth = Vec3::ZERO;
    for i in 0..n {
        let p = o + d * ((i as f32 + 0.5) * dt);
        let h = (p.length() - GROUND_KM).max(0.0);
        let rayleigh = Vec3::new(5.802, 13.558, 33.1) * 1e-3 * (-h / 8.0).exp() * air.max(0.0);
        let mie = 4.44e-3 * (-h / 1.2).exp() * haze.max(0.0);
        let ozone = Vec3::new(0.65, 1.881, 0.085)
            * 1e-3
            * (1.0 - (h - 25.0).abs() / 15.0).max(0.0)
            * air.max(0.0);
        depth += (rayleigh + Vec3::splat(mie) + ozone) * dt;
    }
    Vec3::new((-depth.x).exp(), (-depth.y).exp(), (-depth.z).exp())
}

/// The sun's light where it reaches the ground, for a light whose colour is the sun's at
/// noon (straight overhead): white then, whiter than what's left of it low down, reddened as
/// it sets.
pub fn sun_light(direction: Vec3, air: f32, haze: f32) -> Vec3 {
    sun_transmittance(direction, air, haze) * above_air(air, haze)
}

/// The sun's light above the air for a light whose colour is the sun's at noon: what the air
/// takes straight down given back (bluer).
pub(crate) fn above_air(air: f32, haze: f32) -> Vec3 {
    let t = sun_transmittance(Vec3::NEG_Y, air, haze).max(Vec3::splat(1e-3));
    Vec3::ONE / t
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sun_at(elevation_deg: f32) -> Vec3 {
        let e = elevation_deg.to_radians();
        -Vec3::new(e.cos(), e.sin(), 0.0)
    }

    #[test]
    fn the_sun_reddens_as_it_sets_and_is_gone_below_the_horizon() {
        let noon = sun_transmittance(sun_at(80.0), 1.0, 1.0);
        let low = sun_transmittance(sun_at(5.0), 1.0, 1.0);
        let set = sun_transmittance(sun_at(-3.0), 1.0, 1.0);
        assert!(noon.min_element() > 0.6, "white overhead: {noon}");
        assert!(noon.x > noon.z && noon.x - noon.z < 0.25, "{noon}");
        assert!(
            low.x > low.y * 1.5 && low.y > low.z,
            "red and orange low: {low}"
        );
        assert!(low.x < noon.x);
        assert_eq!(set, Vec3::ZERO);
        // No air: nothing taken.
        let none = sun_transmittance(sun_at(5.0), 0.0, 0.0);
        assert!((none - Vec3::ONE).abs().max_element() < 1e-4, "{none}");
        // Haze dims it more evenly than air does.
        let hazy = sun_transmittance(sun_at(30.0), 1.0, 4.0);
        let clear = sun_transmittance(sun_at(30.0), 1.0, 1.0);
        assert!(hazy.max_element() < clear.max_element());
        // The light's colour is the sun's at noon: white overhead, reddened low.
        let white = sun_light(Vec3::NEG_Y, 1.0, 1.0);
        assert!((white - Vec3::ONE).abs().max_element() < 1e-4, "{white}");
        let afternoon = sun_light(sun_at(50.0), 1.0, 1.0);
        assert!(afternoon.min_element() > 0.85, "still white: {afternoon}");
        let evening = sun_light(sun_at(5.0), 1.0, 1.0);
        assert!(evening.x > evening.z * 2.0, "{evening}");
    }
}
