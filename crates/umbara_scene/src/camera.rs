//! What a camera shows of the world, for a screen: its view and projection, and the
//! conversions between the screen's points and the world (a ray under the pointer, where a
//! point of the world shows). The renderer and scripts use the same, so they agree.

use glam::camera::rh::proj::directx;
use glam::{Mat4, Vec3, Vec4};

use crate::components::{Camera, Projection};
use crate::{Entity, Scene};

/// A camera as it looks at a screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraView {
    pub view: Mat4,
    pub proj: Mat4,
    /// Its part of the screen: x, y, width, height in the screen's units, from the top left.
    pub rect: [f32; 4],
    pub orthographic: bool,
    pub near: f32,
    pub far: f32,
    /// Vertical field of view, radians (perspective).
    pub fov: f32,
    /// Half the view's height in world units (orthographic).
    pub ortho_height: f32,
    /// Where it is and where it looks.
    pub eye: Vec3,
    pub forward: Vec3,
}

/// A camera's viewport as a part of the image: x, y, width, height from 0 to 1, from the top
/// left (its fields count y up from the bottom).
pub fn viewport(cam: &Camera) -> [f32; 4] {
    // max then min, not clamp: a NaN (from a script or a scene edited by hand) is 0 there
    // rather than a panic in the next bound.
    let unit = |v: f32| if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) };
    let (x, y) = (unit(cam.viewport_x), unit(cam.viewport_y));
    let w = cam.viewport_width.max(0.0).min(1.0 - x);
    let h = cam.viewport_height.max(0.0).min(1.0 - y);
    [x, 1.0 - y - h, w, h]
}

impl CameraView {
    /// `cam`, placed by `world` (its entity's world matrix), drawing into the part `rect`
    /// (from 0 to 1, see [`viewport`]) of a `size` screen. `None` when that part is empty.
    pub fn new(cam: &Camera, world: Mat4, size: [f32; 2], rect: [f32; 4]) -> Option<CameraView> {
        let px = [size[0] * rect[2], size[1] * rect[3]];
        if px[0] <= 0.0 || px[1] <= 0.0 {
            return None;
        }
        let aspect = (px[0] / px[1].max(1.0)).max(0.01);
        let near = cam.near.max(0.001);
        let far = cam.far.max(near * 2.0);
        let fov = cam.field_of_view.clamp(1.0, 179.0).to_radians();
        let ortho_h = cam.orthographic_size.max(0.01);
        let (proj, orthographic) = match cam.projection {
            Projection::Perspective => (directx::perspective(fov, aspect, near, far), false),
            Projection::Orthographic => (
                directx::orthographic(
                    -ortho_h * aspect,
                    ortho_h * aspect,
                    -ortho_h,
                    ortho_h,
                    near,
                    far,
                ),
                true,
            ),
        };
        let (_, rotation, eye) = world.to_scale_rotation_translation();
        let view = Mat4::from_rotation_translation(rotation, eye).inverse();
        Some(CameraView {
            view,
            proj,
            rect: [
                rect[0] * size[0],
                rect[1] * size[1],
                rect[2] * size[0],
                rect[3] * size[1],
            ],
            orthographic,
            near,
            far,
            fov,
            ortho_height: ortho_h,
            eye,
            forward: rotation * Vec3::NEG_Z,
        })
    }

    /// Camera entity `e` of `scene` on a `size` screen (its viewport's part of it).
    pub fn of(scene: &Scene, e: Entity, size: [f32; 2]) -> Option<CameraView> {
        let cam = scene.get_ref::<Camera>(e)?;
        CameraView::new(&cam, scene.global_matrix(e), size, viewport(&cam))
    }

    /// Where world point `p` shows: x and y on the screen, and how far in front of the
    /// camera it is. `None` behind it.
    pub fn world_to_screen(&self, p: Vec3) -> Option<Vec3> {
        let clip = self.proj * self.view * p.extend(1.0);
        if clip.w <= 1e-6 {
            return None;
        }
        let ndc = clip.truncate() / clip.w;
        let [x, y, w, h] = self.rect;
        let depth = (p - self.eye).dot(self.forward);
        Some(Vec3::new(
            x + (ndc.x * 0.5 + 0.5) * w,
            y + (0.5 - ndc.y * 0.5) * h,
            depth,
        ))
    }

    /// The part of the segment from `a` to `b` in front of the camera (cut at its near
    /// plane), on the screen as [`CameraView::world_to_screen`] has it; `None` if it's all
    /// behind.
    pub fn segment_to_screen(&self, a: Vec3, b: Vec3) -> Option<(Vec3, Vec3)> {
        let depth = |p: Vec3| (p - self.eye).dot(self.forward);
        let (da, db) = (depth(a), depth(b));
        if da < self.near && db < self.near {
            return None;
        }
        let cut = |p: Vec3, q: Vec3, dp: f32, dq: f32| p + (q - p) * ((self.near - dp) / (dq - dp));
        let (a2, b2) = if da < self.near {
            (cut(a, b, da, db), b)
        } else if db < self.near {
            (a, cut(b, a, db, da))
        } else {
            (a, b)
        };
        Some((self.world_to_screen(a2)?, self.world_to_screen(b2)?))
    }

    /// The ray through screen point (`x`, `y`): where it starts (on the near plane) and its
    /// direction (unit length).
    pub fn screen_to_ray(&self, x: f32, y: f32) -> (Vec3, Vec3) {
        let [rx, ry, w, h] = self.rect;
        let nx = (x - rx) / w.max(1e-6) * 2.0 - 1.0;
        let ny = 1.0 - (y - ry) / h.max(1e-6) * 2.0;
        let inv = (self.proj * self.view).inverse();
        let at = |z: f32| {
            let p = inv * Vec4::new(nx, ny, z, 1.0);
            p.truncate() / p.w
        };
        let (a, b) = (at(0.0), at(1.0));
        (a, (b - a).normalize_or(self.forward))
    }

    /// The world point at screen point (`x`, `y`), `depth` in front of the camera.
    pub fn screen_to_world(&self, x: f32, y: f32, depth: f32) -> Vec3 {
        let (o, d) = self.screen_to_ray(x, y);
        let along = d.dot(self.forward);
        if along.abs() < 1e-6 {
            return o;
        }
        let t = (depth - (o - self.eye).dot(self.forward)) / along;
        o + d * t
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::Transform;

    /// A viewport with no number in it (NaN, from a script or a scene edited by hand) is
    /// drawn somewhere, not a panic.
    #[test]
    fn viewports_of_nan_are_still_viewports() {
        let cam = Camera {
            viewport_x: f32::NAN,
            viewport_width: f32::NAN,
            ..Camera::default()
        };
        let [x, y, w, h] = viewport(&cam);
        assert_eq!([x, w], [0.0, 0.0]);
        assert!(y.is_finite() && h.is_finite());
    }

    #[test]
    fn segments_behind_the_camera_are_cut_at_its_near_plane() {
        let mut scene = Scene::new("t");
        let e = camera_at(&mut scene, Vec3::ZERO, Camera::default());
        let Some(v) = CameraView::of(&scene, e, [200.0, 100.0]) else {
            unreachable!("a camera");
        };
        let ahead = Vec3::new(0.0, 0.0, -10.0);
        assert!(
            v.segment_to_screen(Vec3::new(0.0, 0.0, 5.0), Vec3::new(1.0, 0.0, 5.0))
                .is_none()
        );
        let Some((a, b)) = v.segment_to_screen(Vec3::new(0.0, 0.0, 5.0), ahead) else {
            unreachable!("half in front");
        };
        assert!((a.z - v.near).abs() < 1e-4, "{a}");
        assert!((b - Vec3::new(100.0, 50.0, 10.0)).length() < 1e-3, "{b}");
    }

    fn camera_at(scene: &mut Scene, at: Vec3, cam: Camera) -> Entity {
        let e = scene.spawn("Camera", None);
        scene.set_transform(
            e,
            Transform {
                position: at,
                ..Default::default()
            },
        );
        scene.insert(e, cam);
        e
    }

    /// Points go to the screen and come back along the ray through them, for both kinds of
    /// projection, in the camera's part of the screen.
    #[test]
    fn screen_and_world_points_go_both_ways() {
        let mut scene = Scene::new("t");
        let size = [800.0, 400.0];
        for projection in [Projection::Perspective, Projection::Orthographic] {
            let cam = Camera {
                projection,
                viewport_x: 0.5,
                viewport_width: 0.5,
                ..Default::default()
            };
            let e = camera_at(&mut scene, Vec3::new(0.0, 0.0, 10.0), cam);
            let Some(v) = CameraView::of(&scene, e, size) else {
                unreachable!()
            };
            assert_eq!(v.rect, [400.0, 0.0, 400.0, 400.0]);
            // The camera looks down -Z: the origin shows in the middle of its half.
            let Some(s) = v.world_to_screen(Vec3::ZERO) else {
                unreachable!()
            };
            assert!(s.distance(Vec3::new(600.0, 200.0, 10.0)) < 1e-3, "{s}");
            // Above and to the right: up and right on the screen.
            let Some(s2) = v.world_to_screen(Vec3::new(1.0, 1.0, 0.0)) else {
                unreachable!()
            };
            assert!(s2.x > 600.0 && s2.y < 200.0, "{s2}");
            // Back from the screen at that depth.
            let p = v.screen_to_world(s2.x, s2.y, s2.z);
            assert!(p.distance(Vec3::new(1.0, 1.0, 0.0)) < 1e-3, "{p}");
            let (o, d) = v.screen_to_ray(s2.x, s2.y);
            let t = (Vec3::new(1.0, 1.0, 0.0) - o).dot(d);
            assert!((o + d * t).distance(Vec3::new(1.0, 1.0, 0.0)) < 1e-3);
            scene.despawn(e);
        }
        // Behind the camera: not on the screen.
        let e = camera_at(&mut scene, Vec3::ZERO, Camera::default());
        let v = CameraView::of(&scene, e, size);
        assert!(v.is_some_and(|v| v.world_to_screen(Vec3::new(0.0, 0.0, 5.0)).is_none()));
    }
}
