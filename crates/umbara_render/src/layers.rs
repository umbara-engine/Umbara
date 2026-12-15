//! Standard's optional layers ([`Layers`]): a clearcoat, a sheen, anisotropic highlights,
//! transmission and the reflectance of its non-metal part. Each is off unless set, and costs
//! nothing then: the shader branches on the material's flags (`standard.wgsl`,
//! `forward.wgsl`).

/// Standard's layers ([`crate::Material::layers`]), and its index of refraction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layers {
    /// A clear varnish over the surface: a second, sharper highlight and reflection on top
    /// (car paint, lacquered wood, carbon fibre).
    pub clearcoat: Option<Clearcoat>,
    /// A soft glow at grazing angles, from fibres standing out of the surface (velvet, cloth).
    pub sheen: Option<Sheen>,
    /// Highlights stretched along a direction (brushed metal, hair, satin).
    pub anisotropy: Option<Anisotropy>,
    /// Light going through the surface (glass, water, clear plastic), refracting the opaque
    /// scene behind it.
    pub transmission: Option<Transmission>,
    /// The reflectance of its non-metal part: tinted or dimmed (KHR_materials_specular).
    pub specular: Option<Specular>,
    /// Index of refraction: with Specular or Transmission on, the non-metal part's reflectance
    /// straight on (1.5, glass and most plastics: 4%), and how much transmission bends light.
    pub ior: f32,
}

impl Default for Layers {
    fn default() -> Self {
        Layers {
            clearcoat: None,
            sheen: None,
            anisotropy: None,
            transmission: None,
            specular: None,
            ior: 1.5,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clearcoat {
    /// How much there is, 0 to 1.
    pub strength: f32,
    /// How smooth it is, 0 to 1 (mostly near 1).
    pub smoothness: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sheen {
    /// Its colour, linear (black: none).
    pub color: [f32; 3],
    /// 0 to 1: low, a sheen only at the very edges (satin); high, spread wider (velvet).
    pub roughness: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anisotropy {
    /// How stretched highlights are, 0 to 1.
    pub strength: f32,
    /// Its direction's turn from the mesh's tangent towards its bitangent, radians.
    pub rotation: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transmission {
    /// How much light goes through, 0 to 1 (instead of being scattered as diffuse light).
    pub amount: f32,
    /// How thick the object is under the surface, meters (scaled with it): 0 a thin sheet
    /// (a window: straight through), more a solid volume (refracts what's behind).
    pub thickness: f32,
    /// The colour white light takes after going `attenuation_distance` meters through it,
    /// linear (white: none).
    pub attenuation_color: [f32; 3],
    /// Meters (0: no attenuation).
    pub attenuation_distance: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Specular {
    /// 0 to 1: scales its reflectance (0: no reflections or highlights from the non-metal
    /// part).
    pub strength: f32,
    /// Tints its reflectance straight on, linear.
    pub color: [f32; 3],
}

impl Layers {
    /// Whether light goes through it: drawn after the opaque scene, which it shows through.
    pub fn transmits(&self) -> bool {
        self.transmission.is_some_and(|t| t.amount > 0.0)
    }

    /// Its bits of the material's flags (`MaterialParams.flags.y`).
    pub(crate) fn flags(&self) -> u32 {
        let mut f = 0;
        if self.clearcoat.is_some_and(|c| c.strength > 0.0) {
            f |= 2048;
        }
        if self.sheen.is_some_and(|s| s.color.iter().any(|&c| c > 0.0)) {
            f |= 4096;
        }
        if self.anisotropy.is_some_and(|a| a.strength > 0.0) {
            f |= 8192;
        }
        if self.transmits() {
            f |= 16384;
        }
        if self.specular.is_some() {
            f |= 32768;
        }
        f
    }

    /// Its part of the material's uniform: `MaterialParams.clearcoat` to `.specular`.
    pub(crate) fn params(&self) -> [f32; PARAMS_FLOATS] {
        let c = self.clearcoat.unwrap_or(Clearcoat {
            strength: 0.0,
            smoothness: 1.0,
        });
        let s = self.sheen.unwrap_or(Sheen {
            color: [0.0; 3],
            roughness: 0.0,
        });
        let a = self.anisotropy.unwrap_or(Anisotropy {
            strength: 0.0,
            rotation: 0.0,
        });
        let t = self.transmission.unwrap_or(Transmission {
            amount: 0.0,
            thickness: 0.0,
            attenuation_color: [1.0; 3],
            attenuation_distance: 0.0,
        });
        let sp = self.specular.unwrap_or(Specular {
            strength: 1.0,
            color: [1.0; 3],
        });
        let [ar, ag, ab] = t.attenuation_color;
        let [sr, sg, sb] = sp.color;
        [
            c.strength.clamp(0.0, 1.0),
            1.0 - c.smoothness.clamp(0.0, 1.0),
            0.0,
            0.0,
            s.color[0].max(0.0),
            s.color[1].max(0.0),
            s.color[2].max(0.0),
            s.roughness.clamp(0.0, 1.0),
            a.strength.clamp(0.0, 1.0),
            a.rotation.cos(),
            a.rotation.sin(),
            0.0,
            t.amount.clamp(0.0, 1.0),
            self.ior.max(1.0),
            t.thickness.max(0.0),
            t.attenuation_distance.max(0.0),
            ar,
            ag,
            ab,
            0.0,
            sr.max(0.0),
            sg.max(0.0),
            sb.max(0.0),
            sp.strength.clamp(0.0, 1.0),
        ]
    }
}

/// How many floats [`Layers::params`] gives: six `vec4`s.
pub(crate) const PARAMS_FLOATS: usize = 24;

/// The copy of the opaque scene transparent surfaces see behind them (`scene_color_map`),
/// with smaller levels down to a few pixels, which rough transmission reads blurred: the
/// view over all of them, and one for each.
pub(crate) fn scene_copy(
    device: &wgpu::Device,
    size: [u32; 2],
) -> (wgpu::TextureView, Vec<wgpu::TextureView>) {
    let levels = (32 - size[0].max(size[1]).max(1).leading_zeros())
        .saturating_sub(2)
        .clamp(1, 12);
    let t = crate::util::texture(
        device,
        "scene behind",
        size,
        1,
        levels,
        crate::util::HDR_FORMAT,
        wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::STORAGE_BINDING,
    );
    let each = (0..levels)
        .map(|l| {
            t.create_view(&wgpu::TextureViewDescriptor {
                base_mip_level: l,
                mip_level_count: Some(1),
                ..Default::default()
            })
        })
        .collect();
    (crate::util::view(&t), each)
}

/// Makes the copy's smaller levels from its first, each the mean of four pixels of the one
/// before (as a planar reflection's).
pub(crate) struct SceneLevels {
    down: wgpu::ComputePipeline,
}

impl SceneLevels {
    pub fn new(device: &wgpu::Device) -> SceneLevels {
        let module = crate::util::module(
            device,
            "scene levels",
            &[include_str!("shaders/planar_down.wgsl")],
        );
        SceneLevels {
            down: crate::util::compute(device, &module, "cs_down"),
        }
    }

    /// `levels` (each level's view, from the first; `size` the first's) made from the first.
    pub fn run(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        levels: &[wgpu::TextureView],
        size: [u32; 2],
    ) {
        let layout = self.down.get_bind_group_layout(0);
        for l in 1..levels.len() {
            let g = crate::util::bind_at(
                device,
                &layout,
                &[
                    (0, crate::util::tex(&levels[l - 1])),
                    (1, crate::util::tex(&levels[l])),
                ],
            );
            let (w, h) = ((size[0] >> l).max(1), (size[1] >> l).max(1));
            crate::util::dispatch(
                encoder,
                &self.down,
                &[&g],
                [crate::util::groups(w, 8), crate::util::groups(h, 8), 1],
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use glam::{Mat4, Quat, Vec3};

    use super::*;
    use crate::tests::{device, red_cube_view};
    use crate::{
        AmbientMode, AmbientOcclusion, AntiAliasing, Clear, DrawItem, Light, LightKind, Material,
        Renderer, SkyMode, Target, Tonemapper, View,
    };

    /// Pixels across (and down) the tests' images.
    const SIZE: u32 = 64;

    /// A view down -Z from z = 3, orthographic and 2 meters across, onto black: no ambient
    /// light, no sky to reflect, nothing after lighting; lit by `lights` alone. And an item to
    /// place in it (the red cube at the middle).
    fn plain_view(lights: Vec<Light>) -> (View, DrawItem) {
        let (_, items) = red_cube_view();
        let eye = Vec3::new(0.0, 0.0, 3.0);
        let look = glam::camera::rh::view::look_at_mat4(eye, Vec3::ZERO, Vec3::Y);
        let proj = glam::camera::rh::proj::directx::orthographic(-1.0, 1.0, -1.0, 1.0, 0.1, 10.0);
        let mut view = View::new(look, proj, true, 0.1, 10.0);
        view.clear = Clear::Color(Vec3::ZERO);
        view.environment.ambient = AmbientMode::Color;
        view.environment.ambient_color = Vec3::ZERO;
        view.environment.sky = SkyMode::Color;
        view.environment.sky_color = Vec3::ZERO;
        view.quality.anti_aliasing = AntiAliasing::None;
        view.quality.ambient_occlusion = AmbientOcclusion::Off;
        view.quality.ssr = false;
        view.quality.bloom = false;
        view.quality.shadow_resolution = 0;
        view.post.tonemapper = Tonemapper::None;
        view.lights = lights;
        (view, items[0].clone())
    }

    fn sun(direction: Vec3, intensity: f32) -> Light {
        Light {
            kind: LightKind::Directional,
            position: Vec3::ZERO,
            direction: direction.normalize(),
            color: Vec3::splat(intensity),
            range: 0.0,
            inner_cos: 1.0,
            outer_cos: 1.0,
            shadow: None,
            right: Vec3::X,
            size: glam::Vec2::ZERO,
            layers: u8::MAX,
            cookie: None,
        }
    }

    fn lamp(position: Vec3, intensity: f32) -> Light {
        Light {
            kind: LightKind::Point,
            position,
            range: 20.0,
            ..sun(Vec3::NEG_Z, intensity)
        }
    }

    /// `item` drawn with `mesh` (a built-in one), placed by `model`, with `material`.
    fn with(item: &DrawItem, mesh: &str, model: Mat4, id: u32, material: Material) -> DrawItem {
        let Some(m) = umbara_assets::mesh::builtin(mesh) else {
            unreachable!("the built-in {mesh}")
        };
        let mut it = item.clone();
        it.mesh_key = format!("builtin:{mesh}").into();
        it.mesh = m;
        it.model = model;
        it.prev_model = model;
        it.id = id;
        it.material = Arc::new(material);
        it
    }

    /// A plane facing the camera (+Z), 2 meters across, at depth `z`.
    fn facing(z: f32) -> Mat4 {
        Mat4::from_scale_rotation_translation(
            Vec3::splat(0.2),
            Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
            Vec3::new(0.0, 0.0, z),
        )
    }

    struct Shot {
        renderer: Renderer,
        target: Target,
    }

    impl Shot {
        fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Shot {
            Shot {
                renderer: Renderer::new(device, queue),
                target: Target::new(device, [SIZE, SIZE]),
            }
        }

        /// The picture's pixels (sRGB), as RGB.
        fn take(&mut self, view: &View, items: &[DrawItem]) -> Vec<[u32; 3]> {
            self.renderer.render(&mut self.target, view, items);
            let Some(img) = self.renderer.read_pixels(&self.target) else {
                unreachable!("the picture")
            };
            img.rgba
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| [p[0], p[1], p[2]].map(u32::from))
                .collect()
        }
    }

    fn at(img: &[[u32; 3]], x: u32, y: u32) -> [u32; 3] {
        img[(y * SIZE + x) as usize]
    }

    fn brightest(img: &[[u32; 3]]) -> u32 {
        img.iter()
            .map(|p| p[0].max(p[1]).max(p[2]))
            .max()
            .unwrap_or(0)
    }

    /// Without a layer nothing changes: no flags, nothing blended, the uniform as it was.
    #[test]
    fn layers_are_off_unless_set() {
        let none = Layers::default();
        assert_eq!(none.flags(), 0);
        assert!(!Material::default().blended() && !Material::default().transmits());
        let glass = Material {
            layers: Layers {
                transmission: Some(Transmission {
                    amount: 1.0,
                    thickness: 0.0,
                    attenuation_color: [1.0; 3],
                    attenuation_distance: 0.0,
                }),
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(
            glass.transmits() && glass.blended(),
            "glass is drawn after the opaque scene"
        );
        let unlit = Material {
            shading: crate::Shading::Unlit,
            ..glass.clone()
        };
        assert!(!unlit.transmits(), "only Standard has layers");
        // An amount of nothing is none.
        let mut nothing = glass.layers;
        nothing.transmission = nothing
            .transmission
            .map(|t| Transmission { amount: 0.0, ..t });
        assert_eq!(nothing.flags(), 0);
    }

    /// A clearcoat is a second, sharp highlight over a rough base: where the rough surface
    /// alone shows a dim, wide one, the coat's is bright.
    #[test]
    fn clearcoat_adds_a_sharp_highlight() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut shot = Shot::new(&device, &queue);
        let (view, item) = plain_view(vec![sun(Vec3::new(-0.3, -0.3, -1.0), 3.0)]);
        let ball = |clearcoat: Option<Clearcoat>| {
            let m = Material {
                key: format!("ball {clearcoat:?}"),
                base_color: [0.05, 0.05, 0.05, 1.0],
                smoothness: 0.2,
                reflections: false,
                layers: Layers {
                    clearcoat,
                    ..Default::default()
                },
                ..Default::default()
            };
            with(&item, "sphere", Mat4::from_scale(Vec3::splat(1.6)), 9, m)
        };
        let bare = brightest(&shot.take(&view, &[ball(None)]));
        let coat = Clearcoat {
            strength: 1.0,
            smoothness: 0.7,
        };
        let coated = brightest(&shot.take(&view, &[ball(Some(coat))]));
        assert!(bare < 90, "the rough base's highlight is dim ({bare})");
        assert!(
            coated > 200,
            "the coat's is bright ({coated}, {bare} without)"
        );
    }

    /// Sheen brightens a surface where it turns away from the view (cloth's soft rim), not
    /// where it faces it.
    #[test]
    fn sheen_brightens_grazing_angles() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut shot = Shot::new(&device, &queue);
        let (view, item) = plain_view(vec![sun(Vec3::NEG_Z, 3.0)]);
        let ball = |sheen: Option<Sheen>| {
            let m = Material {
                key: format!("cloth {sheen:?}"),
                base_color: [0.02, 0.02, 0.02, 1.0],
                smoothness: 0.0,
                specular_highlights: false,
                reflections: false,
                layers: Layers {
                    sheen,
                    ..Default::default()
                },
                ..Default::default()
            };
            with(&item, "sphere", Mat4::from_scale(Vec3::splat(1.8)), 9, m)
        };
        // Its middle, and near its edge (0.85 of its radius out).
        let (middle, edge) = ((32, 32), (32 + 24, 32));
        let plain = shot.take(&view, &[ball(None)]);
        let cloth = shot.take(
            &view,
            &[ball(Some(Sheen {
                color: [1.0; 3],
                roughness: 0.5,
            }))],
        );
        let [plain_edge, ..] = at(&plain, edge.0, edge.1);
        let [cloth_edge, ..] = at(&cloth, edge.0, edge.1);
        let [cloth_middle, ..] = at(&cloth, middle.0, middle.1);
        assert!(
            cloth_edge > plain_edge + 40,
            "brighter at the edge ({cloth_edge}, {plain_edge} without)"
        );
        assert!(
            cloth_edge > cloth_middle + 30,
            "more at the edge than facing the view ({cloth_edge}, {cloth_middle})"
        );
    }

    /// The extent of the bright part of a highlight through the middle of the picture: across
    /// and down (pixels at least half the brightest).
    fn spread(img: &[[u32; 3]]) -> (usize, usize) {
        let peak = brightest(img);
        let bright = |p: [u32; 3]| p[0] * 2 >= peak && peak > 0;
        let across = (0..SIZE).filter(|&x| bright(at(img, x, SIZE / 2))).count();
        let down = (0..SIZE).filter(|&y| bright(at(img, SIZE / 2, y))).count();
        (across, down)
    }

    /// Anisotropy stretches highlights along a direction (the mesh's tangent, turned by its
    /// rotation): round without it.
    #[test]
    fn anisotropy_stretches_highlights() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut shot = Shot::new(&device, &queue);
        let (view, item) = plain_view(vec![lamp(Vec3::new(0.0, 0.0, 0.6), 0.08)]);
        let metal = |anisotropy: Option<Anisotropy>| {
            let m = Material {
                key: format!("metal {anisotropy:?}"),
                metallic: 1.0,
                smoothness: 0.6,
                reflections: false,
                layers: Layers {
                    anisotropy,
                    ..Default::default()
                },
                ..Default::default()
            };
            with(&item, "plane", facing(0.0), 9, m)
        };
        let (a, d) = spread(&shot.take(&view, &[metal(None)]));
        assert!(
            a > 2 && a.abs_diff(d) <= 2,
            "round without anisotropy ({a} × {d})"
        );
        let along = Anisotropy {
            strength: 1.0,
            rotation: 0.0,
        };
        let (a0, d0) = spread(&shot.take(&view, &[metal(Some(along))]));
        let turned = Anisotropy {
            rotation: std::f32::consts::FRAC_PI_2,
            ..along
        };
        let (a1, d1) = spread(&shot.take(&view, &[metal(Some(turned))]));
        assert!(a0 >= d0 * 2, "stretched along the tangent ({a0} × {d0})");
        assert!(
            d1 >= a1 * 2,
            "turned a quarter, along the bitangent ({a1} × {d1})"
        );
    }

    /// Specular scales and tints a non-metal's reflectance, and the index of refraction sets
    /// it: none at 0 strength or at 1 (air's), coloured by its colour, stronger the higher.
    #[test]
    fn specular_and_ior_set_the_reflectance() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut shot = Shot::new(&device, &queue);
        let (view, item) = plain_view(vec![lamp(Vec3::new(0.0, 0.0, 0.6), 1.0)]);
        let mut shine = |specular: Option<Specular>, ior: f32| {
            let m = Material {
                key: format!("plastic {specular:?} {ior}"),
                base_color: [0.0, 0.0, 0.0, 1.0],
                smoothness: 0.6,
                reflections: false,
                layers: Layers {
                    specular,
                    ior,
                    ..Default::default()
                },
                ..Default::default()
            };
            at(
                &shot.take(&view, &[with(&item, "plane", facing(0.0), 9, m)]),
                SIZE / 2,
                SIZE / 2,
            )
        };
        let full = Specular {
            strength: 1.0,
            color: [1.0; 3],
        };
        let [plain, ..] = shine(None, 1.5);
        let [same, ..] = shine(Some(full), 1.5);
        assert!(plain > 60, "a plastic's highlight ({plain})");
        assert!(
            same.abs_diff(plain) <= 3,
            "Specular at full is Standard ({same}, {plain})"
        );
        let [none, ..] = shine(
            Some(Specular {
                strength: 0.0,
                ..full
            }),
            1.5,
        );
        assert!(none < 5, "no reflectance at 0 ({none})");
        let [r, g, _] = shine(
            Some(Specular {
                color: [1.0, 0.0, 0.0],
                ..full
            }),
            1.5,
        );
        assert!(r > 60 && g < 5, "red reflectance ({r}, {g})");
        let [air, ..] = shine(Some(full), 1.0);
        assert!(air < 5, "an index of 1 reflects nothing ({air})");
        let [dense, ..] = shine(Some(full), 2.5);
        assert!(
            dense > plain + 40,
            "a higher index reflects more ({dense}, {plain})"
        );
    }

    fn glass(smoothness: f32, transmission: Option<Transmission>) -> Material {
        Material {
            key: format!("glass {smoothness} {transmission:?}"),
            smoothness,
            specular_highlights: false,
            reflections: false,
            layers: Layers {
                transmission,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn clear(amount: f32) -> Transmission {
        Transmission {
            amount,
            thickness: 0.0,
            attenuation_color: [1.0; 3],
            attenuation_distance: 0.0,
        }
    }

    /// Transmission shows what's behind (here a red cube through a white pane); an opaque
    /// pane hides it; a thick one dims it by its attenuation colour.
    #[test]
    fn transmission_shows_what_is_behind() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut shot = Shot::new(&device, &queue);
        let (mut view, cube) = plain_view(vec![sun(Vec3::NEG_Z, 3.0)]);
        // In any order too: glass is still drawn back to front, after the copy.
        view.quality.oit = true;
        let pane = |m: Material| with(&cube, "plane", facing(1.0), 9, m);
        let middle = |shot: &mut Shot, m: Material| {
            at(
                &shot.take(&view, &[cube.clone(), pane(m)]),
                SIZE / 2,
                SIZE / 2,
            )
        };
        let [bare_r, bare_g, _] = at(
            &shot.take(&view, std::slice::from_ref(&cube)),
            SIZE / 2,
            SIZE / 2,
        );
        let [r, g, _] = middle(&mut shot, glass(1.0, None));
        assert!(
            g > 150 && r.abs_diff(g) < 10,
            "an opaque white pane ({r}, {g})"
        );
        let [r, g, _] = middle(&mut shot, glass(1.0, Some(clear(1.0))));
        assert!(
            r > 150 && r.abs_diff(bare_r) < 12 && g.abs_diff(bare_g) < 12,
            "the red cube through glass ({r}, {g}; {bare_r}, {bare_g} without the pane)"
        );
        // A meter thick: five in the pane's own space (it's scaled a fifth).
        let thick = Transmission {
            amount: 1.0,
            thickness: 5.0,
            attenuation_color: [0.2; 3],
            attenuation_distance: 0.5,
        };
        let [dim, ..] = middle(&mut shot, glass(1.0, Some(thick)));
        assert!(
            dim * 3 < r,
            "dimmed through a thick volume ({dim}, {r} thin)"
        );
        // Half through: half the pane's own light, half the cube's.
        let [r, g, _] = middle(&mut shot, glass(1.0, Some(clear(0.5))));
        assert!(r > g + 30 && g > 60, "half through ({r}, {g})");
    }

    /// Rough transmission blurs what's behind: the edge of a cube seen through frosted glass
    /// is soft, through clear glass sharp.
    #[test]
    fn rough_transmission_blurs_what_is_behind() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut shot = Shot::new(&device, &queue);
        let (view, mut cube) = plain_view(vec![sun(Vec3::NEG_Z, 3.0)]);
        // Its left edge down the middle of the picture.
        cube.model = Mat4::from_translation(Vec3::new(0.5, 0.0, 0.0));
        cube.prev_model = cube.model;
        let pane = |m: Material| with(&cube, "plane", facing(1.0), 9, m);
        // Pixels across the middle neither dark nor as red as the cube.
        let mut soft = |m: Material| {
            let img = shot.take(&view, &[cube.clone(), pane(m)]);
            let peak = brightest(&img);
            (0..SIZE)
                .map(|x| at(&img, x, SIZE / 2)[0])
                .filter(|&r| r * 5 > peak && r * 5 < peak * 4)
                .count()
        };
        let sharp = soft(glass(1.0, Some(clear(1.0))));
        let frosted = soft(glass(0.3, Some(clear(1.0))));
        assert!(
            sharp <= 2,
            "clear glass: a sharp edge ({sharp} pixels between)"
        );
        assert!(
            frosted >= 6,
            "frosted glass: a soft one ({frosted} pixels between)"
        );
    }

    /// The frame's pipelines for glass are those prewarming makes (it's drawn in the sorted
    /// transparent pass, even with order-independent transparency on).
    #[test]
    fn prewarm_makes_what_glass_is_drawn_with() {
        let Some((device, queue, _gpu)) = device() else {
            return;
        };
        let mut shot = Shot::new(&device, &queue);
        let (mut view, cube) = plain_view(vec![sun(Vec3::NEG_Z, 3.0)]);
        view.quality.oit = true;
        let items = [
            cube.clone(),
            with(&cube, "plane", facing(1.0), 9, glass(1.0, Some(clear(1.0)))),
        ];
        shot.renderer.prewarm(&view, &items);
        let warmed = shot.renderer.pipeline_count();
        shot.take(&view, &items);
        assert_eq!(shot.renderer.pipeline_count(), warmed);
    }
}
