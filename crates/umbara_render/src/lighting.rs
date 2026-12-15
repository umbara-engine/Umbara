//! Lights on the GPU: packed for the shaders, sorted into clusters, and their shadows (the
//! directional light's cascades, and an atlas of tiles for spot and point lights).

use glam::camera::rh::proj::directx;
use glam::{Mat4, Vec3, Vec4};

use crate::types::{Light, LightKind, ShadowFilter, SkyMode, View};
use crate::util;

pub(crate) const CLUSTERS: [u32; 3] = [16, 9, 24];
pub(crate) const MAX_PER_CLUSTER: u64 = 128;
pub(crate) const MAX_LIGHTS: usize = 1024;
pub(crate) const MAX_CASCADES: u32 = 4;
/// A shadow pass's uniform: the tile's view-projection and a vec4 (x: game time).
const PASS_SIZE: u64 = 96;
/// The atlas is cut into 4×4 tiles: a spot light takes one, a point light six.
pub(crate) const ATLAS_TILES: u32 = 16;
pub(crate) const MAX_TILES: usize = (MAX_CASCADES + ATLAS_TILES) as usize;
pub(crate) const LIGHT_SIZE: usize = 28;
const TILE_SIZE: usize = 24;

/// A tile of a shadow map to draw: where, from where, and which casters.
pub(crate) struct TilePlan {
    pub view_proj: Mat4,
    /// Cascade layer, or the atlas tile's pixel rectangle.
    pub cascade: Option<u32>,
    pub atlas_rect: [u32; 4],
    /// Items that cast into it.
    pub casters: Vec<usize>,
    pub gpu: [f32; TILE_SIZE],
    /// Where the light is, for what turns to face it (`ShadowPass.eye`): xyz towards a
    /// directional light (w 1), or a spot or point light's position (w 0).
    pub eye: Vec4,
}

pub(crate) struct LightPlan {
    /// Packed lights: directional first.
    pub data: Vec<f32>,
    pub directional: u32,
    pub count: u32,
    pub tiles: Vec<TilePlan>,
    pub cascade_splits: [f32; 4],
    pub cascades: u32,
    pub shadow_distance: f32,
    /// The lights whose contact shadows are traced, in their channels' order.
    pub contact: Vec<crate::contact::ContactLight>,
}

/// Contact shadows are traced for at most this many lights (a channel each).
pub(crate) const MAX_CONTACT: usize = 4;

/// An item's bounding sphere in the world.
#[derive(Clone, Copy)]
pub(crate) struct Bounds {
    pub center: Vec3,
    pub radius: f32,
}

fn halton(i: u32, base: u32) -> f32 {
    let mut f = 1.0;
    let mut r = 0.0;
    let mut i = i;
    while i > 0 {
        f /= base as f32;
        r += f * (i % base) as f32;
        i /= base;
    }
    r
}

/// The sub-pixel offset of frame `n` (in pixels, -0.5..0.5), from a Halton (2, 3) sequence
/// `period` long.
pub(crate) fn jitter(n: u64, period: u32) -> [f32; 2] {
    let i = (n % u64::from(period.max(1))) as u32 + 1;
    [halton(i, 2) - 0.5, halton(i, 3) - 0.5]
}

/// The corners of the view between `d0` and `d1` in front of the eye, in the world.
fn frustum_slice(view: &View, d0: f32, d1: f32) -> [Vec3; 8] {
    let inv_proj = view.proj.inverse();
    let inv_view = view.view.inverse();
    let mut out = [Vec3::ZERO; 8];
    for (k, o) in out.iter_mut().enumerate() {
        let x = if k & 1 == 0 { -1.0 } else { 1.0 };
        let y = if k & 2 == 0 { -1.0 } else { 1.0 };
        let d = if k & 4 == 0 { d0 } else { d1 };
        let a = inv_proj * Vec4::new(x, y, 0.0, 1.0);
        let b = inv_proj * Vec4::new(x, y, 1.0, 1.0);
        let a = a.truncate() / a.w;
        let b = b.truncate() / b.w;
        let t = (-d - a.z) / (b.z - a.z);
        *o = inv_view.transform_point3(a.lerp(b, t));
    }
    out
}

fn up_for(dir: Vec3) -> Vec3 {
    if dir.y.abs() > 0.99 { Vec3::Z } else { Vec3::Y }
}

/// Where each of `cascades` cascades ends, from the camera's `near` out to `distance`: evenly
/// (`split` 0), each as many times further as the last (1, logarithmic: sharp close up), or a
/// blend of both. Past the last, `distance`.
pub(crate) fn cascade_splits(near: f32, distance: f32, cascades: u32, split: f32) -> [f32; 4] {
    let cascades = cascades.clamp(1, MAX_CASCADES);
    let w = if split.is_finite() {
        split.clamp(0.0, 1.0)
    } else {
        0.7
    };
    let mut splits = [distance; 4];
    for i in 0..cascades {
        let f = (i + 1) as f32 / cascades as f32;
        let log = near * (distance / near).powf(f);
        let lin = near + (distance - near) * f;
        splits[i as usize] = w * log + (1.0 - w) * lin;
    }
    splits
}

/// One of the sun's cascades: its view from the sun, the sphere round its slice of the view
/// (`radius`, which sets its depth), and the rectangle it covers seen from the sun.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Cascade {
    pub light_view: Mat4,
    pub radius: f32,
    /// The rectangle's middle and half its width and height, in `light_view`'s x and y.
    pub center: glam::Vec2,
    pub half: glam::Vec2,
}

impl Cascade {
    /// Whether a sphere at `p` (in `light_view`) casts into it: within its rectangle, and not
    /// past its far side (whatever is between it and the sun does).
    fn reaches(&self, p: Vec3, r: f32) -> bool {
        (p.x - self.center.x).abs() < self.half.x + r
            && (p.y - self.center.y).abs() < self.half.y + r
            && p.z > -2.0 * self.radius - r
    }
}

/// A cascade's side as seen from the sun: what its slice needs, rounded up to a sixteenth of
/// its sphere's width (and never more than it). The sphere's width doesn't change as the
/// camera turns or moves, so the side changes in steps, seldom: texels keep their size, and
/// snapped to whole ones the shadows hold still.
fn fitted_side(needed: f32, sphere: f32) -> f32 {
    const STEPS: f32 = 16.0;
    let k = (needed / sphere * STEPS).ceil().clamp(2.0, STEPS);
    k / STEPS * sphere
}

/// The sun's cascades for `view` (the sun shining along `dir`). Each covers its slice of the
/// view as closely as it can from the sun (a rectangle, not the square round its sphere): the
/// same map's texels spread over less ground.
fn sun_cascades(view: &View, dir: Vec3) -> Vec<Cascade> {
    let q = &view.quality;
    let cascades = q.shadow_cascades.clamp(1, MAX_CASCADES);
    let near = view.near.max(0.01);
    let distance = q.shadow_distance.min(view.far).max(near * 2.0);
    let splits = cascade_splits(near, distance, cascades, q.cascade_split);
    let mut d0 = near;
    let mut out = Vec::with_capacity(cascades as usize);
    for c in 0..cascades {
        let d1 = splits[c as usize];
        let corners = frustum_slice(view, d0, d1);
        let center = corners.iter().copied().sum::<Vec3>() / 8.0;
        let mut radius = corners
            .iter()
            .map(|p| p.distance(center))
            .fold(0.0f32, f32::max);
        radius = (radius * 16.0).ceil() / 16.0;
        let eye = center - dir * radius;
        let light_view = glam::camera::rh::view::look_to_mat4(eye, dir, up_for(dir));
        let (mut lo, mut hi) = (glam::Vec2::splat(f32::MAX), glam::Vec2::splat(f32::MIN));
        for p in &corners {
            let q = light_view.transform_point3(*p).truncate();
            lo = lo.min(q);
            hi = hi.max(q);
        }
        let sphere = radius * 2.0;
        let half = glam::Vec2::new(
            fitted_side(hi.x - lo.x, sphere),
            fitted_side(hi.y - lo.y, sphere),
        ) * 0.5;
        out.push(Cascade {
            light_view,
            radius,
            center: (lo + hi) * 0.5,
            half,
        });
        d0 = d1;
    }
    out
}

/// The light a view uses whose shadows the sun's cascades are: the first directional light
/// with shadows (of those the plan takes), when shadows are on.
fn shadowing_sun(view: &View) -> Option<&Light> {
    if view.quality.shadow_resolution == 0 {
        return None;
    }
    let mut lights: Vec<&Light> = view.lights.iter().collect();
    lights.sort_by_key(|l| l.kind != LightKind::Directional);
    lights.truncate(MAX_LIGHTS);
    lights
        .into_iter()
        .find(|l| l.kind == LightKind::Directional && l.shadow.is_some())
}

/// What a view can show of an object: what's in its frustum, and what casts a shadow it may
/// show (into the sun's cascades, from anywhere between them and the sun; or within reach of
/// a light with shadows). Everything else can be left out of what it's given to draw: the
/// same picture, without the CPU's work for each (thousands of trees out of view).
pub struct Reach {
    frustum: [glam::Vec4; 6],
    cascades: Vec<Cascade>,
    /// Lights with shadows other than the sun: where they are and how far they reach.
    lights: Vec<(Vec3, f32)>,
}

impl Reach {
    pub fn of(view: &View) -> Reach {
        let cascades = shadowing_sun(view).map_or_else(Vec::new, |sun| {
            sun_cascades(view, sun.direction.normalize_or(Vec3::NEG_Y))
        });
        let lights = if view.quality.shadow_resolution > 0 {
            view.lights
                .iter()
                .filter(|l| l.kind != LightKind::Directional && l.shadow.is_some())
                .map(|l| (l.position, l.range))
                .collect()
        } else {
            Vec::new()
        };
        Reach {
            frustum: crate::frustum_planes(view.view_proj()),
            cascades,
            lights,
        }
    }

    /// Whether the view may show `item` (`shadow_only`: only its shadow) or its shadow (the
    /// renderer's own tests: what it leaves out, the view wouldn't have drawn).
    pub fn keeps(&self, item: &crate::DrawItem, shadow_only: bool) -> bool {
        let b = crate::item_bounds(item);
        if !shadow_only && crate::sphere_visible(&self.frustum, &b) {
            return true;
        }
        if !item.cast_shadows || item.material.blended() {
            return false;
        }
        self.cascades
            .iter()
            .any(|c| c.reaches(c.light_view.transform_point3(b.center), b.radius))
            || self
                .lights
                .iter()
                .any(|(at, range)| b.center.distance(*at) < range + b.radius)
    }
}

/// The lights' plan: their data for the GPU, and their shadow maps' tiles with what casts on
/// each. `casts`: per object, the light layers it casts shadows for (0: none). `traced`: with
/// the sun's shadows traced, per object whether rays meet it: those don't cast into its
/// cascades, and the sun takes a contact shadows' channel for what's traced.
pub(crate) fn plan(
    view: &View,
    bounds: &[Bounds],
    casts: &[u8],
    traced: Option<&[bool]>,
) -> LightPlan {
    let q = &view.quality;
    // Whether an object casting for `mask` casts a light's shadow.
    let layered = q.light_layers;
    let casts_for = |mask: u8, l: &Light| mask != 0 && (!layered || mask & l.layers != 0);
    let shadows_on = q.shadow_resolution > 0;
    let mut lights: Vec<&Light> = view.lights.iter().collect();
    lights.sort_by_key(|l| l.kind != LightKind::Directional);
    lights.truncate(MAX_LIGHTS);
    let directional = lights
        .iter()
        .filter(|l| l.kind == LightKind::Directional)
        .count() as u32;
    let mut tiles: Vec<TilePlan> = Vec::new();
    let mut first_tile = vec![-1.0f32; lights.len()];

    // Directional: the first with shadows gets the cascades (see `sun_cascades`).
    let cascades = q.shadow_cascades.clamp(1, MAX_CASCADES);
    let near = view.near.max(0.01);
    let distance = q.shadow_distance.min(view.far).max(near * 2.0);
    let splits = cascade_splits(near, distance, cascades, q.cascade_split);
    let res = q.shadow_resolution.max(1) as f32;
    if shadows_on
        && let Some((li, sun)) = lights
            .iter()
            .enumerate()
            .find(|(_, l)| l.kind == LightKind::Directional && l.shadow.is_some())
    {
        first_tile[li] = 0.0;
        let dir = sun.direction.normalize_or(Vec3::NEG_Y);
        for (c, cascade) in sun_cascades(view, dir).into_iter().enumerate() {
            let c = c as u32;
            let Cascade {
                light_view,
                radius,
                center,
                half,
            } = cascade;
            let proj = directx::orthographic(
                center.x - half.x,
                center.x + half.x,
                center.y - half.y,
                center.y + half.y,
                0.0,
                radius * 2.0,
            );
            let mut vp = proj * light_view;
            // Snapped to whole texels, so the shadows don't shimmer as the camera moves.
            let o = vp * Vec4::new(0.0, 0.0, 0.0, 1.0);
            let texel = glam::Vec2::new(o.x, o.y) * res * 0.5;
            let off = (texel.round() - texel) * 2.0 / res;
            vp = Mat4::from_translation(Vec3::new(off.x, off.y, 0.0)) * vp;
            // What's in its rectangle seen from the sun and not past its far side: also what's
            // between the sun and the cascade (behind the camera, with the sun behind it),
            // which pancaking (shadow.wgsl) flattens onto the near plane. Left out, its shadow
            // vanished from the view as soon as it left the cascade's sphere.
            let casters = bounds
                .iter()
                .enumerate()
                .filter(|(i, b)| {
                    casts_for(casts[*i], sun)
                        && traced.is_none_or(|t| !t.get(*i).copied().unwrap_or(false))
                        && cascade.reaches(light_view.transform_point3(b.center), b.radius)
                })
                .map(|(i, _)| i)
                .collect();
            let mut gpu = [0.0; TILE_SIZE];
            gpu[..16].copy_from_slice(&vp.to_cols_array());
            gpu[16..20].copy_from_slice(&[0.0, 0.0, 1.0, 1.0]);
            // Its width (its height, where it differs, the shader reads from its matrix).
            gpu[20..24].copy_from_slice(&[half.x * 2.0, 0.0, radius * 2.0, 1.0]);
            tiles.push(TilePlan {
                view_proj: vp,
                cascade: Some(c),
                atlas_rect: [0; 4],
                casters,
                gpu,
                eye: (-dir).extend(1.0),
            });
        }
    }
    // Cascade tiles always take the first slots.
    while tiles.len() < MAX_CASCADES as usize {
        tiles.push(TilePlan {
            view_proj: Mat4::IDENTITY,
            cascade: None,
            atlas_rect: [0; 4],
            casters: Vec::new(),
            gpu: [0.0; TILE_SIZE],
            eye: Vec4::new(0.0, 1.0, 0.0, 1.0),
        });
    }

    // Spot and point lights: the nearest get atlas tiles while there are some.
    let atlas = q.shadow_resolution.max(1);
    let tile_px = atlas / 4;
    let mut next = 0u32;
    let mut order: Vec<usize> = (0..lights.len())
        .filter(|&i| lights[i].kind != LightKind::Directional && lights[i].shadow.is_some())
        .collect();
    order.sort_by(|&a, &b| {
        let da = lights[a].position.distance(view.eye) - lights[a].range;
        let db = lights[b].position.distance(view.eye) - lights[b].range;
        da.total_cmp(&db)
    });
    for li in order {
        if !shadows_on {
            break;
        }
        let l = lights[li];
        let faces: Vec<(Vec3, Vec3)> = match l.kind {
            // A rectangle or disc: one view from its middle, the way it faces (a tube shines
            // all round, as a point light).
            LightKind::Spot
            | LightKind::Area
            | LightKind::Disc
            | LightKind::Pyramid
            | LightKind::Box => {
                vec![(l.direction.normalize_or(Vec3::NEG_Z), up_for(l.direction))]
            }
            _ => vec![
                (Vec3::X, Vec3::NEG_Y),
                (Vec3::NEG_X, Vec3::NEG_Y),
                (Vec3::Y, Vec3::Z),
                (Vec3::NEG_Y, Vec3::NEG_Z),
                (Vec3::Z, Vec3::NEG_Y),
                (Vec3::NEG_Z, Vec3::NEG_Y),
            ],
        };
        if next + faces.len() as u32 > ATLAS_TILES {
            continue;
        }
        let fov = match l.kind {
            LightKind::Spot => {
                (2.0 * l.outer_cos.clamp(-1.0, 1.0).acos() + 0.1).min(170f32.to_radians())
            }
            // It lights all in front of it, most within 70 degrees of its middle (past that,
            // its light comes in at a slant): its shadow is that wide.
            LightKind::Area | LightKind::Disc => 140f32.to_radians(),
            // As wide as its wider side, square.
            LightKind::Pyramid => {
                let (tw, th) = pyramid_slopes(l);
                (2.0 * tw.max(th).atan() + 0.1).min(170f32.to_radians())
            }
            _ => 92f32.to_radians(),
        };
        let boxed = l.kind == LightKind::Box;
        let near_ = (l.range * 0.002).max(0.02);
        let far_ = l.range.max(near_ * 2.0);
        first_tile[li] = (MAX_CASCADES + next) as f32;
        for (dir, up) in faces {
            let light_view = glam::camera::rh::view::look_to_mat4(l.position, dir, up);
            // A box: straight along it, as wide as the wider of its sides.
            let half = l.size.max_element().max(1e-3) * 0.5;
            let proj = if boxed {
                directx::orthographic(-half, half, -half, half, 0.0, far_)
            } else {
                directx::perspective(fov, 1.0, near_, far_)
            };
            let vp = proj * light_view;
            let k = next;
            next += 1;
            let rect = [(k % 4) as f32 * 0.25, (k / 4) as f32 * 0.25, 0.25, 0.25];
            // In the light's reach and in this face's view (a point light's six faces each
            // draw only what's on their side).
            let planes = crate::frustum_planes(vp);
            let casters = bounds
                .iter()
                .enumerate()
                .filter(|(i, b)| {
                    casts_for(casts[*i], l)
                        && b.center.distance(l.position) < l.range + b.radius
                        && crate::sphere_visible(&planes, b)
                })
                .map(|(i, _)| i)
                .collect();
            let mut gpu = [0.0; TILE_SIZE];
            gpu[..16].copy_from_slice(&vp.to_cols_array());
            gpu[16..20].copy_from_slice(&rect);
            gpu[20..24].copy_from_slice(&if boxed {
                [half * 2.0, 0.0, far_, 1.0]
            } else {
                [0.5 / (fov * 0.5).tan(), near_, far_, 0.0]
            });
            tiles.push(TilePlan {
                view_proj: vp,
                cascade: None,
                atlas_rect: [(k % 4) * tile_px, (k / 4) * tile_px, tile_px, tile_px],
                casters,
                gpu,
                eye: if boxed {
                    (-dir).extend(1.0)
                } else {
                    l.position.extend(0.0)
                },
            });
        }
    }

    // Contact shadows: the lights asking for them (with shadows on), directional first, then
    // the nearest to the eye; a channel each, up to four.
    // The sun whose shadows are traced: the one with the cascades.
    let traced_sun = traced.and_then(|_| {
        lights
            .iter()
            .position(|l| l.kind == LightKind::Directional && l.shadow.is_some())
            .filter(|_| shadows_on)
    });
    let mut wanting: Vec<usize> = (0..lights.len())
        .filter(|&i| {
            shadows_on
                && (traced_sun == Some(i) || lights[i].shadow.is_some_and(|s| s.contact > 0.0))
        })
        .collect();
    wanting.sort_by(|&a, &b| {
        let key = |i: usize| {
            let l = lights[i];
            (
                l.kind != LightKind::Directional,
                if l.kind == LightKind::Directional {
                    0.0
                } else {
                    l.position.distance(view.eye)
                },
            )
        };
        let (ka, kb) = (key(a), key(b));
        ka.0.cmp(&kb.0).then(ka.1.total_cmp(&kb.1))
    });
    wanting.truncate(MAX_CONTACT);
    let mut channel = vec![-1.0f32; lights.len()];
    let mut contact = Vec::new();
    for (c, &i) in wanting.iter().enumerate() {
        let l = lights[i];
        let Some(s) = l.shadow else {
            continue;
        };
        channel[i] = c as f32;
        contact.push(crate::contact::ContactLight {
            // A box's light comes straight, as the sun's.
            directional: matches!(l.kind, LightKind::Directional | LightKind::Box),
            direction: l.direction,
            position: l.position,
            range: l.range,
            length: s.contact,
            strength: s.strength,
            traced: traced_sun == Some(i),
            size: match s.filter {
                ShadowFilter::Hard => 0.0,
                // At least the real sun's (half a degree).
                _ => s.size.max(0.0093),
            },
        });
    }
    let mut data = Vec::with_capacity(lights.len() * LIGHT_SIZE);
    for (i, l) in lights.iter().enumerate() {
        let kind = l.kind.gpu_kind();
        // An area light (rectangle, disc, tube): its half width and height where a spot's
        // cone goes, its width's direction after its layers.
        let area = l.kind.is_area();
        let (cone_in, cone_out) = if area || l.kind == LightKind::Box {
            (l.size.x.max(0.0) * 0.5, l.size.y.max(0.0) * 0.5)
        } else if l.kind == LightKind::Pyramid {
            // Its sides' slopes: across (right) and up.
            pyramid_slopes(l)
        } else if l.kind == LightKind::Spot {
            // A hard edge (inner as wide as outer) a hair softer: the shaders' smoothstep
            // between two equal edges is undefined (black or not a number on some GPUs).
            (l.inner_cos.max(l.outer_cos + 1e-4), l.outer_cos)
        } else {
            (l.inner_cos, l.outer_cos)
        };
        let (strength, filter, bias, normal_bias, mut size) = match l.shadow {
            Some(s) => (
                s.strength,
                match (s.filter, q.soft_shadows) {
                    (_, false) | (ShadowFilter::Hard, _) => 0.0,
                    (ShadowFilter::Soft, _) => 1.0,
                    // A box's light comes straight: its shadows' edges as soft as Soft's.
                    (ShadowFilter::Pcss, _) if l.kind == LightKind::Box => 1.0,
                    (ShadowFilter::Pcss, _) => 2.0,
                },
                s.bias,
                s.normal_bias,
                s.size,
            ),
            None => (0.0, 0.0, 0.0, 0.0, 0.0),
        };
        let first = if l.shadow.is_some() {
            first_tile[i]
        } else {
            -1.0
        };
        // A box: its depth where a shadow's size goes, and as its reach (what clusters it's
        // in) the sphere round the box.
        let mut reach = l.range;
        if l.kind == LightKind::Box {
            size = l.range;
            reach = (l.range * l.range + cone_in * cone_in + cone_out * cone_out).sqrt();
        }
        data.extend_from_slice(&[l.position.x, l.position.y, l.position.z, reach]);
        data.extend_from_slice(&[l.direction.x, l.direction.y, l.direction.z, kind]);
        let color = if i == 0 { sun_color(view, l) } else { l.color };
        data.extend_from_slice(&[color.x, color.y, color.z, cone_in]);
        data.extend_from_slice(&[cone_out, first, strength, filter]);
        data.extend_from_slice(&[bias, normal_bias, size, channel[i]]);
        // Its light layers, 256 over the mask (none when they're off: it lights everything).
        let layers = if layered {
            256.0 + f32::from(l.layers)
        } else {
            0.0
        };
        // Its width's direction (a spot's too: which way its cookie's across).
        let r = l.right.normalize_or(Vec3::X);
        data.extend_from_slice(&[layers, r.x, r.y, r.z]);
        // Its cookie's layer + 1 (0: none), and the meters a directional light's covers. The
        // sun without one of its own: the clouds' shadow, after the cookies.
        let clouds =
            (i == 0 && l.kind == LightKind::Directional && cloud_shadows(view)).then(|| {
                let tile = crate::atmosphere::SHADOW_TILE;
                [cloud_layer(view) as f32 + 1.0, tile, tile, 0.0]
            });
        let cookie = l
            .cookie
            .filter(|c| usize::from(c.index) < crate::cookies::MAX_COOKIES)
            .map(|c| {
                [
                    f32::from(c.index) + 1.0,
                    c.size.x.max(1e-3),
                    c.size.y.max(1e-3),
                    0.0,
                ]
            })
            .or(clouds)
            .unwrap_or([0.0; 4]);
        data.extend_from_slice(&cookie);
    }
    LightPlan {
        data,
        directional,
        count: lights.len() as u32,
        tiles,
        cascade_splits: splits,
        cascades: if shadows_on { cascades } else { 1 },
        shadow_distance: if shadows_on { distance } else { 0.0 },
        contact,
    }
}

/// A light's colour as it lights the scene: under a physical sky the sun's (the first
/// directional light's) as the air leaves it, reddened low and gone once it has set.
pub(crate) fn sun_color(view: &View, l: &Light) -> Vec3 {
    let env = &view.environment;
    let first = view
        .lights
        .iter()
        .position(|x| x.kind == LightKind::Directional);
    let is_sun =
        l.kind == LightKind::Directional && first.is_some_and(|f| std::ptr::eq(&view.lights[f], l));
    if env.sky == SkyMode::Physical && is_sun {
        l.color * crate::atmosphere::sun_light(l.direction, env.atmosphere, env.haze)
    } else {
        l.color
    }
}

/// Whether the clouds of a physical sky shade the ground: the sun's cookie is their shadow
/// (unless it has one of its own).
pub(crate) fn cloud_shadows(view: &View) -> bool {
    let env = &view.environment;
    env.sky == SkyMode::Physical
        && env
            .clouds
            .is_some_and(|c| c.shadows > 0.0 && c.coverage > 0.0 && c.density > 0.0)
        && view
            .lights
            .iter()
            .find(|l| l.kind == LightKind::Directional)
            .is_some_and(|l| l.cookie.is_none())
}

/// The cookies' layer the clouds' shadow is in: after the view's own.
pub(crate) fn cloud_layer(view: &View) -> usize {
    view.cookies.len().min(crate::cookies::MAX_COOKIES)
}

/// A pyramid light's sides' slopes (the tangents of its half angles): across its right, and
/// up; its spot angle the up one, its size's width over height their ratio.
fn pyramid_slopes(l: &Light) -> (f32, f32) {
    let up = l.outer_cos.clamp(-1.0, 1.0).acos().tan().clamp(0.0, 50.0);
    let aspect = if l.size.x > 0.0 && l.size.y > 0.0 {
        l.size.x / l.size.y
    } else {
        1.0
    };
    (up * aspect, up)
}

/// Draws a tile's casters (their indices in the frame's items) into a shadow pass: the
/// cascade's number for a cascade's tile.
pub(crate) type DrawCasters<'a> =
    dyn FnMut(&mut wgpu::RenderPass<'_>, Option<usize>, &[usize]) + 'a;

/// The shadow maps and what draws into them.
pub(crate) struct Shadows {
    pub resolution: u32,
    #[allow(dead_code)]
    pub cascades: wgpu::Texture,
    pub cascades_view: wgpu::TextureView,
    layer_views: Vec<wgpu::TextureView>,
    #[allow(dead_code)]
    pub atlas: wgpu::Texture,
    pub atlas_view: wgpu::TextureView,
    pub tiles: wgpu::Buffer,
    pass_buffer: wgpu::Buffer,
    pass_group: wgpu::BindGroup,
    pub pass_layout: wgpu::BindGroupLayout,
    stride: u64,
    /// Clears one atlas tile (depth 1 in its viewport) to draw it again.
    clear_tile: wgpu::RenderPipeline,
    /// What each atlas tile holds, as its fingerprint: tiles whose light and casters didn't
    /// change since are kept, not drawn again.
    cached: Vec<Option<u64>>,
    /// Atlas tiles drawn in the last frame (the rest came from the cache).
    pub redrawn: usize,
}

/// A vertex shader covering the viewport at the far plane: depth 1.
const CLEAR_TILE: &str = "
@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u)) * 2.0 - 1.0;
    return vec4<f32>(p, 1.0, 1.0);
}
";

impl Shadows {
    pub fn new(device: &wgpu::Device, resolution: u32) -> Shadows {
        let resolution = resolution.max(16);
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let cascades = util::texture(
            device,
            "shadow cascades",
            [resolution, resolution],
            MAX_CASCADES,
            1,
            util::DEPTH_FORMAT,
            usage,
        );
        let cascades_view = cascades.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let layer_views = (0..MAX_CASCADES)
            .map(|l| {
                cascades.create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_array_layer: l,
                    array_layer_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let atlas = util::texture(
            device,
            "shadow atlas",
            [resolution, resolution],
            1,
            1,
            util::DEPTH_FORMAT,
            usage,
        );
        let atlas_view = util::view(&atlas);
        let tiles =
            util::storage_buffer(device, "shadow tiles", (MAX_TILES * TILE_SIZE * 4) as u64);
        let align = u64::from(device.limits().min_uniform_buffer_offset_alignment).max(64);
        // A tile's view-projection, the game time and where its light is (`ShadowPass`).
        let stride = PASS_SIZE.next_multiple_of(align);
        let pass_buffer = util::uniform(device, "shadow passes", stride * MAX_TILES as u64);
        let pass_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shadow pass"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                // The fragment stage too: cutout materials read the time.
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: wgpu::BufferSize::new(PASS_SIZE),
                },
                count: None,
            }],
        });
        let pass_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shadow pass"),
            layout: &pass_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &pass_buffer,
                    offset: 0,
                    size: wgpu::BufferSize::new(PASS_SIZE),
                }),
            }],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("clear shadow tile"),
            source: wgpu::ShaderSource::Wgsl(CLEAR_TILE.into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("clear shadow tile"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        let clear_tile = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("clear shadow tile"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: util::DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: None,
            multiview_mask: None,
            cache: None,
        });
        Shadows {
            resolution,
            cascades,
            cascades_view,
            layer_views,
            atlas,
            atlas_view,
            tiles,
            pass_buffer,
            pass_group,
            pass_layout,
            stride,
            clear_tile,
            cached: Vec::new(),
            redrawn: 0,
        }
    }

    /// Uploads the tiles and draws every caster into its tiles. `draw` draws a tile's casters
    /// (told a cascade's tile by its number); `key` fingerprints it (its mesh, material and place). Spot and point lights' tiles
    /// whose light and casters are as when last drawn are kept.
    pub fn render(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        plan: &LightPlan,
        time: f32,
        draw: &mut DrawCasters<'_>,
        key: &dyn Fn(usize) -> u64,
    ) {
        // The atlas's tiles by what they show: one drawn before (for this view or another,
        // whose lights come in another order: split screen, a mirror, a probe's faces) is
        // kept where it is, the others drawn into slots no tile of this view keeps.
        if self.cached.len() < ATLAS_TILES as usize {
            self.cached = vec![None; ATLAS_TILES as usize];
        }
        let atlas: Vec<(usize, &TilePlan)> = plan
            .tiles
            .iter()
            .enumerate()
            .skip(MAX_CASCADES as usize)
            .take(ATLAS_TILES as usize)
            .collect();
        let prints: Vec<u64> = atlas
            .iter()
            .map(|(_, t)| {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                for v in t.view_proj.to_cols_array() {
                    v.to_bits().hash(&mut h);
                }
                t.atlas_rect[2].hash(&mut h);
                self.resolution.hash(&mut h);
                for &c in &t.casters {
                    key(c).hash(&mut h);
                }
                h.finish()
            })
            .collect();
        let mut slot_of: Vec<Option<usize>> = vec![None; atlas.len()];
        let mut taken = [false; ATLAS_TILES as usize];
        for (k, &fp) in prints.iter().enumerate() {
            if let Some(s) = (0..taken.len()).find(|&s| !taken[s] && self.cached[s] == Some(fp)) {
                taken[s] = true;
                slot_of[k] = Some(s);
            }
        }
        let mut redraw = vec![false; atlas.len()];
        for k in 0..atlas.len() {
            if slot_of[k].is_some() {
                continue;
            }
            // Its own place if free, else the first free.
            let Some(s) = std::iter::once(k)
                .chain(0..taken.len())
                .find(|&s| s < taken.len() && !taken[s])
            else {
                continue;
            };
            taken[s] = true;
            slot_of[k] = Some(s);
            redraw[k] = true;
        }
        let rect_of = |k: usize, t: &TilePlan| {
            let s = slot_of[k].unwrap_or(k) as u32;
            let px = t.atlas_rect[2];
            [(s % 4) * px, (s / 4) * px, px, px]
        };
        let mut data = Vec::with_capacity(MAX_TILES * TILE_SIZE);
        for t in plan.tiles.iter().take(MAX_TILES) {
            data.extend_from_slice(&t.gpu);
        }
        for (k, &(i, _)) in atlas.iter().enumerate() {
            let s = slot_of[k].unwrap_or(k) as u32;
            let at = i * TILE_SIZE + 16;
            if let Some(r) = data.get_mut(at..at + 4) {
                r.copy_from_slice(&[(s % 4) as f32 * 0.25, (s / 4) as f32 * 0.25, 0.25, 0.25]);
            }
        }
        if !data.is_empty() {
            queue.write_buffer(&self.tiles, 0, util::f32s(&data));
        }
        for (i, t) in plan.tiles.iter().enumerate().take(MAX_TILES) {
            let mut pass = t.view_proj.to_cols_array().to_vec();
            pass.extend_from_slice(&[time, 0.0, 0.0, 0.0]);
            pass.extend_from_slice(&t.eye.to_array());
            queue.write_buffer(&self.pass_buffer, i as u64 * self.stride, util::f32s(&pass));
        }
        fn clear(view: &wgpu::TextureView) -> wgpu::RenderPassDescriptor<'_> {
            wgpu::RenderPassDescriptor {
                label: Some("shadows"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            }
        }
        for (i, t) in plan.tiles.iter().enumerate().take(MAX_CASCADES as usize) {
            let Some(layer) = t.cascade else {
                continue;
            };
            let Some(view) = self.layer_views.get(layer as usize) else {
                continue;
            };
            let mut pass = encoder.begin_render_pass(&clear(view));
            pass.set_bind_group(0, &self.pass_group, &[(i as u64 * self.stride) as u32]);
            draw(&mut pass, Some(i), &t.casters);
        }
        // The atlas: kept, each tile drawn again only when what it shows changed.
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("shadow atlas"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.atlas_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        self.redrawn = 0;
        for (k, &(i, t)) in atlas.iter().enumerate() {
            let Some(slot) = slot_of[k].filter(|_| redraw[k]) else {
                continue;
            };
            self.cached[slot] = Some(prints[k]);
            self.redrawn += 1;
            let [x, y, w, h] = rect_of(k, t);
            pass.set_viewport(x as f32, y as f32, w as f32, h as f32, 0.0, 1.0);
            pass.set_scissor_rect(x, y, w, h);
            pass.set_pipeline(&self.clear_tile);
            pass.draw(0..3, 0..1);
            pass.set_bind_group(0, &self.pass_group, &[(i as u64 * self.stride) as u32]);
            draw(&mut pass, None, &t.casters);
        }
    }
}

pub(crate) struct Clusters {
    pub ranges: wgpu::Buffer,
    pub items: wgpu::Buffer,
    pub lights: wgpu::Buffer,
    params: wgpu::Buffer,
    pipeline: wgpu::ComputePipeline,
    group: wgpu::BindGroup,
}

impl Clusters {
    pub fn new(device: &wgpu::Device) -> Clusters {
        let total = u64::from(CLUSTERS[0] * CLUSTERS[1] * CLUSTERS[2]);
        let ranges = util::storage_buffer(device, "cluster ranges", total * 8);
        let items = util::storage_buffer(device, "cluster items", total * MAX_PER_CLUSTER * 4);
        let lights = util::storage_buffer(device, "lights", (MAX_LIGHTS * LIGHT_SIZE * 4) as u64);
        let params = util::uniform(device, "cluster params", 160);
        let module = util::module(device, "clusters", &[include_str!("shaders/cluster.wgsl")]);
        let pipeline = util::compute(device, &module, "cs_assign");
        let group = util::bind(
            device,
            &pipeline.get_bind_group_layout(0),
            &[
                params.as_entire_binding(),
                lights.as_entire_binding(),
                ranges.as_entire_binding(),
                items.as_entire_binding(),
            ],
        );
        Clusters {
            ranges,
            items,
            lights,
            params,
            pipeline,
            group,
        }
    }

    /// The far end of the clusters' depth slices, and their factor.
    pub fn slicing(view: &View) -> (f32, f32) {
        let near = view.near.max(0.01);
        let far = view.far.min(1000.0).max(near * 2.0);
        (far, CLUSTERS[2] as f32 / (far / near).log2())
    }

    pub fn assign(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        view: &View,
        plan: &LightPlan,
    ) {
        if !plan.data.is_empty() {
            queue.write_buffer(&self.lights, 0, util::f32s(&plan.data));
        }
        let (far, factor) = Self::slicing(view);
        let mut p: Vec<f32> = Vec::with_capacity(40);
        p.extend_from_slice(&view.proj.inverse().to_cols_array());
        p.extend_from_slice(&view.view.to_cols_array());
        let mut bytes = util::f32s(&p).to_vec();
        bytes.extend_from_slice(bytemuck::cast_slice(&[
            CLUSTERS[0],
            CLUSTERS[1],
            CLUSTERS[2],
            plan.count,
        ]));
        bytes.extend_from_slice(util::f32s(&[
            view.near.max(0.01),
            far,
            factor,
            plan.directional as f32,
        ]));
        queue.write_buffer(&self.params, 0, &bytes);
        let total = CLUSTERS[0] * CLUSTERS[1] * CLUSTERS[2];
        util::dispatch(
            encoder,
            &self.pipeline,
            &[&self.group],
            [util::groups(total, 64), 1, 1],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::LightShadow;

    /// The lights' record: the clusters' copy of it has the same fields as the shaders',
    /// as many floats as each light is packed into.
    #[test]
    fn the_light_record_agrees_everywhere() {
        let fields = |src: &str| -> Vec<String> {
            let Some(start) = src.find("struct GpuLight {") else {
                return Vec::new();
            };
            src[start..]
                .lines()
                .skip(1)
                .take_while(|l| !l.starts_with('}'))
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with("//"))
                .map(str::to_owned)
                .collect()
        };
        let shared = fields(include_str!("shaders/structs.wgsl"));
        assert_eq!(fields(include_str!("shaders/cluster.wgsl")), shared);
        assert!(shared.iter().all(|f| f.ends_with("vec4<f32>,")));
        assert_eq!(shared.len() * 4, LIGHT_SIZE);
    }

    /// Cascades split evenly (0), logarithmically (1) or between; as many as asked (up to
    /// four), the last at the shadow distance.
    #[test]
    fn cascades_split_as_asked() {
        let even = cascade_splits(0.1, 60.0, 3, 0.0);
        assert!((even[0] - (0.1 + 59.9 / 3.0)).abs() < 1e-3, "{even:?}");
        assert!((even[2] - 60.0).abs() < 1e-3);
        let log = cascade_splits(0.1, 60.0, 3, 1.0);
        assert!(
            (log[0] - 0.1 * 600f32.powf(1.0 / 3.0)).abs() < 1e-3,
            "{log:?}"
        );
        assert!(
            log[0] < even[0] && log[1] < even[1],
            "closer splits, sharper close up"
        );
        let mid = cascade_splits(0.1, 60.0, 3, 0.5);
        assert!(mid[0] > log[0] && mid[0] < even[0]);
        assert_eq!(cascade_splits(0.1, 60.0, 9, 0.7)[3], 60.0, "four at most");
        let one = cascade_splits(0.1, 60.0, 1, 0.7);
        assert!(
            one.iter().all(|&s| (s - 60.0).abs() < 1e-3),
            "one covers it all"
        );
    }

    /// A spot whose inner cone is as wide as its outer one goes to the shaders with an inner
    /// edge a hair inside the outer (their smoothstep needs two edges apart).
    #[test]
    fn hard_edged_spots_keep_their_edges_apart() {
        let proj = directx::perspective(1.0, 1.0, 0.1, 100.0);
        let mut view = View::new(Mat4::IDENTITY, proj, false, 0.1, 100.0);
        view.lights = vec![Light {
            kind: LightKind::Spot,
            position: Vec3::ZERO,
            direction: Vec3::NEG_Z,
            color: Vec3::ONE,
            range: 10.0,
            inner_cos: 0.9,
            outer_cos: 0.9,
            right: Vec3::X,
            size: glam::Vec2::ZERO,
            shadow: None,
            layers: u8::MAX,
            cookie: None,
        }];
        let plan = plan(&view, &[], &[], None);
        // Its third row's w is the inner edge, the fourth's x the outer.
        let (inner, outer) = (plan.data[11], plan.data[12]);
        assert_eq!(outer, 0.9);
        assert!(inner > outer && inner - outer < 1e-3, "{inner} {outer}");
    }

    /// A low sun behind the camera: what's behind the camera, between the sun and what it
    /// sees, casts into its cascades however far back it is; what's beyond the cascades from
    /// the sun, or to their side, doesn't.
    #[test]
    fn casters_between_the_sun_and_the_view_cast() {
        let eye = Vec3::new(0.0, 1.0, 0.0);
        // Looking along -Z; the sun shining along -Z too, low, from behind the camera.
        let proj = directx::perspective(1.0, 1.0, 0.1, 500.0);
        let mut view = View::new(Mat4::from_translation(-eye), proj, false, 0.1, 500.0);
        view.quality.shadow_resolution = 1024;
        view.quality.shadow_distance = 40.0;
        view.quality.shadow_cascades = 2;
        view.lights = vec![Light {
            kind: LightKind::Directional,
            position: Vec3::ZERO,
            direction: Vec3::new(0.0, -0.2, -1.0).normalize(),
            color: Vec3::ONE,
            range: 0.0,
            inner_cos: 1.0,
            outer_cos: 1.0,
            right: Vec3::X,
            size: glam::Vec2::ZERO,
            shadow: Some(LightShadow {
                filter: ShadowFilter::Hard,
                strength: 1.0,
                bias: 0.0,
                normal_bias: 0.0,
                size: 0.0,
                contact: 0.0,
            }),
            layers: u8::MAX,
            cookie: None,
        }];
        let at = |center: Vec3, radius: f32| Bounds { center, radius };
        let bounds = [
            // Behind the camera, well outside the cascades' spheres, toward the sun.
            at(Vec3::new(0.0, 15.0, 60.0), 4.0),
            // In front, in view.
            at(Vec3::new(0.0, 0.5, -10.0), 1.0),
            // Far to the side: not in any cascade's square.
            at(Vec3::new(400.0, 0.0, 60.0), 1.0),
            // Far beyond the view along the sun: past the cascades' far side.
            at(Vec3::new(0.0, -100.0, -600.0), 1.0),
        ];
        let plan = plan(&view, &bounds, &[u8::MAX; 4], None);
        let cascades: Vec<&TilePlan> = plan.tiles.iter().filter(|t| t.cascade.is_some()).collect();
        assert_eq!(cascades.len(), 2);
        for t in &cascades {
            assert!(
                t.casters.contains(&0),
                "behind, toward the sun: {:?}",
                t.casters
            );
            assert!(!t.casters.contains(&2), "to the side");
            assert!(!t.casters.contains(&3), "beyond");
        }
        assert!(cascades[0].casters.contains(&1), "in view");
        // With light layers on, only what's on the light's layers casts its shadow.
        view.lights[0].layers = 0b10;
        let first = |view: &View| {
            let plan = super::plan(view, &bounds, &[0b01, 0b11, 0, 0], None);
            let first = plan.tiles.iter().find(|t| t.cascade == Some(0));
            first.map(|t| t.casters.clone()).unwrap_or_default()
        };
        view.quality.light_layers = true;
        let casters = first(&view);
        assert!(!casters.contains(&0), "on layer 1 only: {casters:?}");
        assert!(casters.contains(&1), "on layer 2 too: {casters:?}");
        view.quality.light_layers = false;
        assert!(first(&view).contains(&0), "layers off: it casts");
    }

    /// Each cascade covers its whole slice of the view, on a rectangle fitted to it seen from
    /// the sun: never wider than the square round its sphere, narrower for a low sun (finer
    /// texels on the same map). Moved without turning, the camera keeps its cascades' sizes
    /// (so their texels hold still).
    #[test]
    fn cascades_fit_their_slices() {
        let look = |eye: Vec3| {
            let proj = directx::perspective(1.0, 16.0 / 9.0, 0.1, 500.0);
            let turn = Mat4::from_rotation_x(-0.2) * Mat4::from_rotation_y(0.3);
            let mut view = View::new(turn * Mat4::from_translation(-eye), proj, false, 0.1, 500.0);
            view.quality.shadow_distance = 60.0;
            view.quality.shadow_cascades = 3;
            view
        };
        let view = look(Vec3::new(0.0, 1.5, 0.0));
        let dir = Vec3::new(1.0, -0.27, 0.3).normalize();
        let cascades = sun_cascades(&view, dir);
        let splits = cascade_splits(0.1, 60.0, 3, view.quality.cascade_split);
        let mut d0 = 0.1;
        let mut narrower = 0;
        for (c, cascade) in cascades.iter().enumerate() {
            let proj = directx::orthographic(
                cascade.center.x - cascade.half.x,
                cascade.center.x + cascade.half.x,
                cascade.center.y - cascade.half.y,
                cascade.center.y + cascade.half.y,
                0.0,
                cascade.radius * 2.0,
            );
            let vp = proj * cascade.light_view;
            for p in frustum_slice(&view, d0, splits[c]) {
                let q = vp.project_point3(p);
                assert!(
                    q.x.abs() <= 1.0 + 1e-4 && q.y.abs() <= 1.0 + 1e-4,
                    "{c}: {q}"
                );
                assert!((-1e-4..=1.0 + 1e-4).contains(&q.z), "{c}: {q}");
            }
            assert!(cascade.half.max_element() <= cascade.radius + 1e-4);
            if cascade.half.min_element() < cascade.radius * 0.8 {
                narrower += 1;
            }
            d0 = splits[c];
        }
        assert_eq!(narrower, cascades.len(), "a low sun: every one narrower");
        let moved = sun_cascades(&look(Vec3::new(37.3, 1.5, -12.9)), dir);
        for (a, b) in cascades.iter().zip(&moved) {
            assert!((a.half - b.half).abs().max_element() < 1e-4, "{a:?} {b:?}");
        }
    }
}
