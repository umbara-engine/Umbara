//! The Hierarchy panel: the scene's entities as a tree.
//!
//! - Click selects, Ctrl+click adds or removes, Shift+click selects a range.
//! - Drag moves the selection to another parent or place; double-click frames.
//! - The left gutter has each entity's visibility (eye) and pickability (pointer) in the Scene
//!   view, which only the editor sees: hiding never changes the game.
//! - Alt+click on an arrow opens or closes the whole branch. Inactive entities are greyed.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use egui::{Color32, Rect, Sense, Stroke, Ui, pos2, vec2};
use glam::Vec3;
use umbara_scene::components::{Camera, Light, LightKind, MeshRenderer, PrefabLink, Transform};
use umbara_scene::history::History;
use umbara_scene::{Entity, EntityId, Scene};

use crate::icons;
use crate::project_browser::AssetDrag;
use crate::selection::Selection;
use crate::shortcuts::{self, Command};
use crate::theme::{self, Tokens};
use crate::widgets;

/// What "Create" / "Entity" menus can make.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Create {
    Empty,
    Cube,
    Sphere,
    Capsule,
    Cylinder,
    Plane,
    ParticleSystem,
    Decal,
    WindZone,
    Text3D,
    Terrain,
    Camera,
    DirectionalLight,
    PointLight,
    SpotLight,
    AreaLight,
    ReflectionProbe,
    LightProbeGroup,
    RealtimeGiVolume,
    OcclusionArea,
    Spline,
    Road,
    GlobalVolume,
    BoxVolume,
    SphereVolume,
    AudioSource,
    ReverbZone,
    Canvas,
    Text,
    Image,
    Line,
    Button,
    Toggle,
    Slider,
    InputField,
    Dropdown,
    ScrollView,
    /// A cube that falls and is pushed: a rigid body and its collider.
    PhysicsCube,
    PhysicsSphere,
    /// A box that reports what enters it (`on_trigger_enter`) instead of colliding.
    TriggerBox,
    NavAgent,
    NavLink,
    NavObstacle,
    NavArea,
}

impl Create {
    pub fn label(self) -> &'static str {
        match self {
            Create::Empty => "Create Empty",
            Create::Cube => "Cube",
            Create::Sphere => "Sphere",
            Create::Capsule => "Capsule",
            Create::Cylinder => "Cylinder",
            Create::Plane => "Plane",
            Create::ParticleSystem => "Particle System",
            Create::Decal => "Decal",
            Create::WindZone => "Wind Zone",
            Create::Text3D => "3D Text",
            Create::Terrain => "Terrain",
            Create::Camera => "Camera",
            Create::DirectionalLight => "Directional Light",
            Create::PointLight => "Point Light",
            Create::SpotLight => "Spot Light",
            Create::AreaLight => "Area Light",
            Create::ReflectionProbe => "Reflection Probe",
            Create::LightProbeGroup => "Light Probe Group",
            Create::RealtimeGiVolume => "Realtime GI Volume",
            Create::OcclusionArea => "Occlusion Area",
            Create::Spline => "Spline",
            Create::Road => "Road",
            Create::GlobalVolume => "Global Volume",
            Create::BoxVolume => "Box Volume",
            Create::SphereVolume => "Sphere Volume",
            Create::AudioSource => "Audio Source",
            Create::ReverbZone => "Reverb Zone",
            Create::Canvas => "Canvas",
            Create::Text => "Text",
            Create::Image => "Image",
            Create::Line => "Line",
            Create::Button => "Button",
            Create::Toggle => "Toggle",
            Create::Slider => "Slider",
            Create::InputField => "Input Field",
            Create::Dropdown => "Dropdown",
            Create::ScrollView => "Scroll View",
            Create::PhysicsCube => "Physics Cube",
            Create::PhysicsSphere => "Physics Sphere",
            Create::TriggerBox => "Trigger Box",
            Create::NavAgent => "Nav Agent",
            Create::NavLink => "Nav Link",
            Create::NavObstacle => "Nav Obstacle",
            Create::NavArea => "Nav Area",
        }
    }

    /// UI elements live under a canvas: one is made for them when there's none above.
    pub fn needs_canvas(self) -> bool {
        matches!(
            self,
            Create::Text
                | Create::Image
                | Create::Line
                | Create::Button
                | Create::Toggle
                | Create::Slider
                | Create::InputField
                | Create::Dropdown
                | Create::ScrollView
        )
    }

    /// Adds the entity under `parent` (at its origin) or, at the top, at `at` (new
    /// objects go where the Scene view looks), and returns it.
    pub fn spawn(self, scene: &mut Scene, parent: Option<Entity>, at: Vec3) -> Entity {
        let name = match self {
            Create::Empty => "Entity",
            other => other.label(),
        };
        let e = scene.spawn(name, parent);
        let origin = if parent.is_some() { Vec3::ZERO } else { at };
        scene.set_transform(e, Transform::from_position(origin));
        // Built-in shapes come with their collider.
        let solid = |scene: &mut Scene, mesh: &str| {
            scene.insert(e, MeshRenderer::with_mesh(mesh));
            if let Some(c) = umbara_scene::components::Collider::for_builtin(mesh) {
                scene.insert(e, c);
            }
        };
        match self {
            Create::Empty => {}
            Create::Cube => solid(scene, "builtin:cube"),
            Create::Sphere => solid(scene, "builtin:sphere"),
            Create::Capsule => solid(scene, "builtin:capsule"),
            Create::Cylinder => solid(scene, "builtin:cylinder"),
            Create::Plane => solid(scene, "builtin:plane"),
            Create::ParticleSystem => {
                scene.insert(e, umbara_scene::particles::ParticleSystem::default());
            }
            Create::Text3D => {
                scene.insert(e, umbara_scene::components::Text3D::default());
            }
            Create::Terrain => {
                // Its corner is where it's made: its middle there instead, at ground level
                // (not at the height the view looks at).
                let d = crate::terrain_tools::default_data();
                let corner = origin - glam::Vec3::new(d.size.x * 0.5, 0.0, d.size.z * 0.5);
                let corner = if parent.is_some() {
                    origin
                } else {
                    corner.round().with_y(0.0)
                };
                scene.set_transform(e, Transform::from_position(corner));
                scene.insert(e, umbara_scene::components::Terrain::default());
            }
            Create::Decal => {
                // Looking down: it lands on the floor it's made over.
                let mut t = scene.transform(e);
                t.rotation = glam::Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
                scene.set_transform(e, t);
                scene.insert(e, umbara_scene::decal::Decal::default());
            }
            Create::Camera => {
                scene.set_transform(
                    e,
                    Transform::from_position(origin + Vec3::new(0.0, 1.0, 5.0)).looking_at(origin),
                );
                scene.insert(e, Camera::default());
            }
            Create::DirectionalLight => {
                scene.set_transform(
                    e,
                    Transform::from_position(origin + Vec3::new(0.0, 3.0, 0.0))
                        .looking_at(origin + Vec3::new(-0.5, 0.0, -0.8)),
                );
                scene.insert(e, Light::default());
            }
            Create::PointLight => {
                scene.set_transform(
                    e,
                    Transform::from_position(origin + Vec3::new(0.0, 2.0, 0.0)),
                );
                scene.insert(
                    e,
                    Light {
                        kind: LightKind::Point,
                        light_size: 0.5,
                        ..Default::default()
                    },
                );
            }
            Create::AreaLight => {
                scene.set_transform(
                    e,
                    Transform::from_position(origin + Vec3::new(0.0, 2.0, 2.0)).looking_at(origin),
                );
                scene.insert(
                    e,
                    Light {
                        kind: LightKind::Area,
                        range: 10.0,
                        intensity: 2.0,
                        shadows: umbara_scene::components::ShadowType::None,
                        ..Default::default()
                    },
                );
            }
            Create::SpotLight => {
                scene.set_transform(
                    e,
                    Transform::from_position(origin + Vec3::new(0.0, 3.0, 0.0)).looking_at(origin),
                );
                scene.insert(
                    e,
                    Light {
                        kind: LightKind::Spot,
                        range: 12.0,
                        light_size: 0.5,
                        ..Default::default()
                    },
                );
            }
            Create::ReflectionProbe => {
                scene.set_transform(
                    e,
                    Transform::from_position(origin + Vec3::new(0.0, 1.0, 0.0)),
                );
                scene.insert(e, umbara_scene::components::ReflectionProbe::default());
            }
            Create::Spline => {
                scene.set_transform(e, Transform::from_position(origin));
                scene.insert(e, umbara_scene::spline::Spline::default());
            }
            Create::Road => {
                // A spline, a road laid along it, drawn and solid.
                scene.set_transform(e, Transform::from_position(origin));
                scene.insert(e, umbara_scene::spline::Spline::default());
                scene.insert(e, umbara_scene::spline::SplineMesh::default());
                scene.insert(e, MeshRenderer::with_mesh("builtin:cube"));
                scene.insert(
                    e,
                    umbara_scene::components::Collider {
                        shape: umbara_scene::components::ColliderShape::Mesh,
                        ..Default::default()
                    },
                );
            }
            Create::LightProbeGroup => {
                let group = umbara_scene::components::LightProbeGroup::default();
                // Standing on the ground, a little above it.
                scene.set_transform(
                    e,
                    Transform::from_position(origin + Vec3::new(0.0, group.size.y * 0.5, 0.0)),
                );
                scene.insert(e, group);
            }
            Create::RealtimeGiVolume => {
                let volume = umbara_scene::components::RealtimeGiVolume::default();
                // Standing on the ground.
                scene.set_transform(
                    e,
                    Transform::from_position(origin + Vec3::new(0.0, volume.size.y * 0.5, 0.0)),
                );
                scene.insert(e, volume);
            }
            Create::OcclusionArea => {
                let area = umbara_scene::components::OcclusionArea::default();
                // Standing on the ground.
                scene.set_transform(
                    e,
                    Transform::from_position(origin + Vec3::new(0.0, area.size.y * 0.5, 0.0)),
                );
                scene.insert(e, area);
            }
            Create::AudioSource => {
                scene.insert(e, umbara_scene::components::AudioSource::default());
            }
            Create::WindZone => {
                scene.insert(e, umbara_scene::components::WindZone::default());
            }
            Create::ReverbZone => {
                let zone = umbara_scene::components::ReverbZone::default();
                // Standing on the ground, like a room.
                scene.set_transform(
                    e,
                    Transform::from_position(origin + Vec3::new(0.0, zone.size.y * 0.5, 0.0)),
                );
                scene.insert(e, zone);
            }
            Create::PhysicsCube | Create::PhysicsSphere => {
                let mesh = if self == Create::PhysicsCube {
                    "builtin:cube"
                } else {
                    "builtin:sphere"
                };
                solid(scene, mesh);
                scene.insert(e, umbara_scene::components::RigidBody::default());
            }
            Create::TriggerBox => {
                scene.insert(
                    e,
                    umbara_scene::components::Collider {
                        is_trigger: true,
                        ..Default::default()
                    },
                );
            }
            Create::NavAgent => {
                // A capsule standing on the ground, walking the navmesh.
                scene.set_transform(
                    e,
                    Transform::from_position(origin + Vec3::new(0.0, 1.0, 0.0)),
                );
                scene.insert(e, MeshRenderer::with_mesh("builtin:capsule"));
                scene.insert(e, umbara_scene::navigation::NavAgent::default());
            }
            Create::NavLink => {
                scene.insert(e, umbara_scene::navigation::NavLink::default());
            }
            Create::NavObstacle => {
                solid(scene, "builtin:cube");
                scene.insert(e, umbara_scene::navigation::NavObstacle::default());
            }
            Create::NavArea => {
                scene.insert(e, umbara_scene::navigation::NavArea::default());
            }
            Create::Canvas => {
                scene.set_transform(e, Transform::default());
                scene.insert(e, umbara_scene::components::Canvas::default());
            }
            Create::Toggle
            | Create::Slider
            | Create::InputField
            | Create::Dropdown
            | Create::ScrollView => {
                use umbara_scene::components::{
                    UiImage, UiInputField, UiLayout, UiRect, UiScroll, UiSlider, UiText, UiToggle,
                };
                scene.set_transform(e, Transform::default());
                let size = match self {
                    Create::Toggle => glam::Vec2::new(240.0, 40.0),
                    Create::Slider => glam::Vec2::new(320.0, 32.0),
                    Create::InputField | Create::Dropdown => glam::Vec2::new(360.0, 56.0),
                    _ => glam::Vec2::new(400.0, 300.0),
                };
                scene.insert(
                    e,
                    UiRect {
                        size,
                        ..Default::default()
                    },
                );
                match self {
                    Create::Toggle => {
                        scene.insert(e, UiToggle::default());
                        // Its label, right of the box.
                        let label = scene.spawn("Label", Some(e));
                        scene.insert(
                            label,
                            UiRect {
                                anchor_min: glam::Vec2::ZERO,
                                anchor_max: glam::Vec2::ONE,
                                position: glam::Vec2::new(26.0, 0.0),
                                size: glam::Vec2::new(-52.0, 0.0),
                                ..Default::default()
                            },
                        );
                        scene.insert(
                            label,
                            UiText {
                                text: "Toggle".to_owned(),
                                font_size: 28.0,
                                align: umbara_scene::components::TextAlign::Left,
                                ..Default::default()
                            },
                        );
                    }
                    Create::Slider => scene.insert(e, UiSlider::default()),
                    Create::InputField => scene.insert(e, UiInputField::default()),
                    Create::Dropdown => {
                        scene.insert(e, umbara_scene::components::UiDropdown::default());
                    }
                    _ => {
                        scene.insert(
                            e,
                            UiImage {
                                color: umbara_scene::components::Rgba::rgb(0.1, 0.1, 0.12),
                                ..Default::default()
                            },
                        );
                        scene.insert(e, UiScroll::default());
                        scene.insert(e, UiLayout::default());
                    }
                }
            }
            Create::Line => {
                use umbara_scene::components::{UiLine, UiRect};
                scene.set_transform(e, Transform::default());
                scene.insert(
                    e,
                    UiRect {
                        size: glam::Vec2::new(320.0, 160.0),
                        ..Default::default()
                    },
                );
                scene.insert(e, UiLine::default());
            }
            Create::Text | Create::Image | Create::Button => {
                use umbara_scene::components::{UiButton, UiImage, UiRect, UiText};
                scene.set_transform(e, Transform::default());
                let size = match self {
                    Create::Text => glam::Vec2::new(320.0, 60.0),
                    Create::Image => glam::Vec2::new(200.0, 200.0),
                    _ => glam::Vec2::new(320.0, 80.0),
                };
                scene.insert(
                    e,
                    UiRect {
                        size,
                        ..Default::default()
                    },
                );
                match self {
                    Create::Text => scene.insert(e, UiText::default()),
                    Create::Image => scene.insert(e, UiImage::default()),
                    _ => {
                        scene.insert(e, UiImage::default());
                        scene.insert(e, UiButton::default());
                        let label = scene.spawn("Text", Some(e));
                        scene.insert(
                            label,
                            UiRect {
                                anchor_min: glam::Vec2::ZERO,
                                anchor_max: glam::Vec2::ONE,
                                size: glam::Vec2::ZERO,
                                ..Default::default()
                            },
                        );
                        scene.insert(
                            label,
                            UiText {
                                text: "Button".to_owned(),
                                ..Default::default()
                            },
                        );
                    }
                }
            }
            Create::GlobalVolume | Create::BoxVolume | Create::SphereVolume => {
                use umbara_scene::components::{Volume, VolumeMode, VolumeShape};
                let shape = if self == Create::SphereVolume {
                    VolumeShape::Sphere
                } else {
                    VolumeShape::Box
                };
                let mode = if self == Create::GlobalVolume {
                    VolumeMode::Global
                } else {
                    VolumeMode::Local
                };
                scene.insert(
                    e,
                    Volume {
                        mode,
                        shape,
                        ..Default::default()
                    },
                );
            }
        }
        e
    }
}

/// The create menu's entries, grouped.
pub fn create_menu(ui: &mut Ui, picked: &mut Option<Create>) {
    if ui
        .add(
            egui::Button::new(Create::Empty.label())
                .shortcut_text(shortcuts::label(ui.ctx(), Command::CreateEmpty)),
        )
        .clicked()
    {
        *picked = Some(Create::Empty);
    }
    let mut group = |ui: &mut Ui, title: &str, items: &[Create]| {
        ui.menu_button(title, |ui| {
            for &c in items {
                if ui.button(c.label()).clicked() {
                    *picked = Some(c);
                }
            }
        });
    };
    group(
        ui,
        "3D Object",
        &[
            Create::Cube,
            Create::Sphere,
            Create::Capsule,
            Create::Cylinder,
            Create::Plane,
            Create::Text3D,
        ],
    );
    group(
        ui,
        "World",
        &[
            Create::Terrain,
            Create::Spline,
            Create::Road,
            Create::WindZone,
        ],
    );
    group(
        ui,
        "Physics",
        &[
            Create::PhysicsCube,
            Create::PhysicsSphere,
            Create::TriggerBox,
        ],
    );
    group(
        ui,
        "Navigation",
        &[
            Create::NavAgent,
            Create::NavObstacle,
            Create::NavLink,
            Create::NavArea,
        ],
    );
    group(ui, "Effects", &[Create::ParticleSystem, Create::Decal]);
    ui.menu_button("Light", |ui| {
        for c in [
            Create::DirectionalLight,
            Create::PointLight,
            Create::SpotLight,
            Create::AreaLight,
            Create::ReflectionProbe,
            Create::LightProbeGroup,
            Create::RealtimeGiVolume,
        ] {
            if ui.button(c.label()).clicked() {
                *picked = Some(c);
            }
        }
    });
    ui.menu_button("UI", |ui| {
        for c in [
            Create::Canvas,
            Create::Text,
            Create::Image,
            Create::Line,
            Create::Button,
            Create::Toggle,
            Create::Slider,
            Create::InputField,
            Create::Dropdown,
            Create::ScrollView,
        ] {
            if ui.button(c.label()).clicked() {
                *picked = Some(c);
            }
        }
    });
    ui.menu_button("Audio", |ui| {
        for c in [Create::AudioSource, Create::ReverbZone] {
            if ui.button(c.label()).clicked() {
                *picked = Some(c);
            }
        }
    });
    ui.menu_button("Volume", |ui| {
        for c in [
            Create::GlobalVolume,
            Create::BoxVolume,
            Create::SphereVolume,
            Create::OcclusionArea,
        ] {
            if ui.button(c.label()).clicked() {
                *picked = Some(c);
            }
        }
    });
    if ui.button(Create::Camera.label()).clicked() {
        *picked = Some(Create::Camera);
    }
}

#[cfg(test)]
mod icon_tests {
    use super::*;

    #[test]
    fn rows_show_their_main_components_icon() {
        let t = Tokens::for_kind(crate::theme::ThemeKind::Dark);
        let mut scene = Scene::default_3d("t");
        let icon = |scene: &Scene, name: &str| {
            scene
                .find(name)
                .map(|e| entity_icon(scene, e, &t).0)
                .unwrap_or_default()
        };
        assert_eq!(icon(&scene, "Post Process Volume"), "sliders-horizontal");
        assert_eq!(icon(&scene, "Directional Light"), "sun");
        let camera = scene.spawn("Lone Camera", None);
        scene.insert(camera, Camera::default());
        assert_eq!(icon(&scene, "Lone Camera"), "video");
        let probe = scene.spawn("Probe", None);
        scene.insert(probe, umbara_scene::components::ReflectionProbe::default());
        assert_eq!(icon(&scene, "Probe"), "globe");
        let gi = Create::RealtimeGiVolume.spawn(&mut scene, None, Vec3::ZERO);
        scene.set_name(gi, "GI");
        assert_eq!(icon(&scene, "GI"), "sparkles");
        // A probe, a camera, a light keep theirs whatever else they have.
        scene.insert(probe, MeshRenderer::default());
        assert_eq!(icon(&scene, "Probe"), "globe");
        scene.insert(camera, umbara_scene::components::AudioListener::default());
        scene.insert(
            camera,
            umbara_scene::components::Scripts {
                slots: vec![umbara_scene::components::ScriptSlot::new(
                    umbara_scene::components::ScriptRef::new("s"),
                )],
            },
        );
        assert_eq!(icon(&scene, "Lone Camera"), "video");
        // A model with a script: the entity's grey cube.
        let grey = |scene: &Scene, name: &str| {
            scene
                .find(name)
                .map(|e| entity_icon(scene, e, &t))
                .is_some_and(|(i, c)| i == "box" && c == t.text_faint)
        };
        let model = scene.spawn("Model", None);
        scene.insert(model, MeshRenderer::default());
        assert_eq!(icon(&scene, "Model"), "box");
        assert!(!grey(&scene, "Model"), "a mesh alone: the blue cube");
        scene.insert(
            model,
            umbara_scene::components::Scripts {
                slots: vec![umbara_scene::components::ScriptSlot::new(
                    umbara_scene::components::ScriptRef::new("s"),
                )],
            },
        );
        assert!(grey(&scene, "Model"));
        // A sound alone is a sound; with a script, an entity.
        let speaker = scene.spawn("Speaker", None);
        scene.insert(speaker, umbara_scene::components::AudioSource::default());
        assert_eq!(icon(&scene, "Speaker"), "music");
        scene.insert(
            speaker,
            umbara_scene::components::Scripts {
                slots: vec![umbara_scene::components::ScriptSlot::new(
                    umbara_scene::components::ScriptRef::new("s"),
                )],
            },
        );
        assert!(grey(&scene, "Speaker"));
        // A script alone is a script; two scripts, two components.
        let brain = scene.spawn("Brain", None);
        let script = || {
            umbara_scene::components::ScriptSlot::new(umbara_scene::components::ScriptRef::new("s"))
        };
        scene.insert(
            brain,
            umbara_scene::components::Scripts {
                slots: vec![script()],
            },
        );
        assert_eq!(icon(&scene, "Brain"), "scroll-text");
        scene.insert(
            brain,
            umbara_scene::components::Scripts {
                slots: vec![script(), script()],
            },
        );
        assert!(grey(&scene, "Brain"));
        // Nothing but its Transform: an entity.
        scene.spawn("Empty", None);
        assert!(grey(&scene, "Empty"));
    }
}

/// Entities dragged from the Hierarchy (to the Project panel to make prefabs, or to a
/// script's entity field).
#[derive(Clone, Debug)]
pub struct EntityDrag(pub Vec<EntityId>);

/// The icon of an entity's row: a prefab instance's top has the prefab's; a camera, a light, a
/// probe, a volume, an occlusion area, a spline or a canvas has its own, whatever else it
/// has; otherwise an entity with one component (besides its Transform; each script counts as
/// one) that component's: the blue cube of a mesh, a sound, a script…; one with several, or
/// none, the grey cube of an entity (a model with scripts, an audio source with a script).
pub fn entity_icon(scene: &Scene, e: Entity, t: &Tokens) -> (&'static str, Color32) {
    use umbara_scene::components::{AudioSource, Scripts, UiButton, UiImage, UiText};
    let components = umbara_scene::registry::ordered(scene.world(), e)
        .iter()
        .filter(|c| c.name != "Transform")
        .count()
        + scene.get::<Scripts>(e).map_or(0, |s| s.slots.len());
    if scene.get::<PrefabLink>(e).is_some_and(|l| l.root) {
        ("package", crate::inspector::PREFAB_BLUE)
    } else if let Some(key) = key_icon(scene, e, t) {
        key
    } else if components > 1 {
        ("box", t.text_faint)
    } else if scene.has::<MeshRenderer>(e) {
        ("box", Color32::from_rgb(120, 170, 235))
    } else if scene.has::<umbara_scene::components::Animation>(e)
        || scene.has::<umbara_scene::components::Animator>(e)
    {
        ("clapperboard", Color32::from_rgb(240, 170, 90))
    } else if scene.has::<AudioSource>(e) {
        ("music", Color32::from_rgb(110, 200, 190))
    } else if scene.has::<UiButton>(e)
        || scene.has::<umbara_scene::components::UiToggle>(e)
        || scene.has::<umbara_scene::components::UiSlider>(e)
        || scene.has::<umbara_scene::components::UiInputField>(e)
    {
        ("mouse-pointer-2", Color32::from_rgb(150, 200, 120))
    } else if scene.has::<umbara_scene::components::UiScroll>(e)
        || scene.has::<umbara_scene::components::UiLayout>(e)
        || scene.has::<umbara_scene::components::UiMask>(e)
    {
        ("list-tree", Color32::from_rgb(150, 200, 120))
    } else if scene.has::<umbara_scene::components::UiLine>(e) {
        ("activity", Color32::from_rgb(150, 200, 120))
    } else if scene.has::<UiText>(e) {
        ("file-text", Color32::from_rgb(150, 200, 120))
    } else if scene.has::<UiImage>(e) {
        ("image", Color32::from_rgb(150, 200, 120))
    } else if scene.get::<Scripts>(e).is_some_and(|s| !s.slots.is_empty()) {
        ("scroll-text", Color32::from_rgb(96, 160, 240))
    } else {
        ("box", t.text_faint)
    }
}

/// The icon of what makes an entity what it is (a camera, a light, a probe, a volume, an
/// occlusion area, a spline, a canvas), shown whatever else it has.
fn key_icon(scene: &Scene, e: Entity, t: &Tokens) -> Option<(&'static str, Color32)> {
    use umbara_scene::components::{
        Canvas, LightProbeGroup, OcclusionArea, RealtimeGiVolume, ReflectionProbe, ReverbZone,
        Volume, WindZone,
    };
    Some(if scene.has::<Camera>(e) {
        ("video", t.icon)
    } else if let Some(light) = scene.get::<Light>(e) {
        let icon = if light.kind == LightKind::Directional {
            "sun"
        } else {
            "lightbulb"
        };
        (icon, Color32::from_rgb(232, 196, 92))
    } else if scene.has::<ReflectionProbe>(e) {
        ("globe", Color32::from_rgb(120, 190, 230))
    } else if scene.has::<LightProbeGroup>(e) {
        ("grid-3x3", Color32::from_rgb(232, 196, 92))
    } else if scene.has::<RealtimeGiVolume>(e) {
        ("sparkles", Color32::from_rgb(232, 196, 92))
    } else if scene.has::<Volume>(e) {
        ("sliders-horizontal", Color32::from_rgb(220, 160, 210))
    } else if scene.has::<WindZone>(e) {
        ("activity", Color32::from_rgb(150, 200, 230))
    } else if scene.has::<ReverbZone>(e) {
        ("waves", Color32::from_rgb(110, 200, 190))
    } else if scene.has::<OcclusionArea>(e) {
        ("eye-off", Color32::from_rgb(150, 200, 120))
    } else if scene.has::<umbara_scene::spline::Spline>(e) {
        ("move", Color32::from_rgb(230, 170, 90))
    } else if scene.has::<Canvas>(e) {
        ("monitor", Color32::from_rgb(150, 200, 120))
    } else {
        return None;
    })
}

/// What the Scene view shows and lets be clicked, which only the editor knows: hidden
/// entities, entities that can't be picked and the isolated ones (Shift+H). Each applies to
/// everything under the entity too.
#[derive(Clone, Debug, Default)]
pub struct Visibility {
    pub hidden: HashSet<EntityId>,
    pub unpickable: HashSet<EntityId>,
    /// While isolating, only these (and what's under them) show.
    pub isolated: Option<HashSet<EntityId>>,
}

impl Visibility {
    fn any_up(scene: &Scene, e: Entity, set: &HashSet<EntityId>) -> bool {
        !set.is_empty()
            && scene
                .ancestors_and_self(e)
                .any(|a| set.contains(&scene.id(a)))
    }

    /// Whether the Scene view leaves `e` out.
    pub fn is_hidden(&self, scene: &Scene, e: Entity) -> bool {
        Self::any_up(scene, e, &self.hidden)
            || self
                .isolated
                .as_ref()
                .is_some_and(|set| !Self::any_up(scene, e, set))
    }

    /// Whether clicking in the Scene view can select `e`.
    pub fn is_pickable(&self, scene: &Scene, e: Entity) -> bool {
        !Self::any_up(scene, e, &self.unpickable) && !self.is_hidden(scene, e)
    }

    /// H: hides them, or shows them if they all were hidden.
    pub fn toggle_hidden(&mut self, ids: &[EntityId]) {
        toggle(&mut self.hidden, ids);
    }

    /// L (and the pointer in the gutter): as `toggle_hidden`, for picking.
    pub fn toggle_pickable(&mut self, ids: &[EntityId]) {
        toggle(&mut self.unpickable, ids);
    }

    /// Shift+H: shows only them, or everything again.
    pub fn toggle_isolation(&mut self, ids: &[EntityId]) {
        if self.isolated.is_some() || ids.is_empty() {
            self.isolated = None;
        } else {
            self.isolated = Some(ids.iter().copied().collect());
        }
    }
}

fn toggle(set: &mut HashSet<EntityId>, ids: &[EntityId]) {
    if !ids.is_empty() && ids.iter().all(|id| set.contains(id)) {
        for id in ids {
            set.remove(id);
        }
    } else {
        set.extend(ids.iter().copied());
    }
}

/// What the Hierarchy asks the editor to do (to the selection, unless it says otherwise).
pub enum Action {
    /// Frame this entity in the Scene view.
    Frame(Entity),
    Create {
        what: Create,
        parent: Option<Entity>,
    },
    Delete,
    Duplicate,
    Copy,
    Cut,
    Paste {
        as_child: bool,
    },
    /// A prefab: from this entity (into the open Project folder), or this instance's.
    CreatePrefab(Entity),
    OpenPrefab(Entity),
    SelectPrefab(Entity),
    Unpack(Entity),
    /// An asset from the Project panel dropped on an entity's row (or below the rows).
    DropAsset {
        asset: std::path::PathBuf,
        on: Option<Entity>,
    },
}

#[derive(Default)]
pub struct Hierarchy {
    pub expanded: HashSet<Entity>,
    pub filter: String,
    /// Being dragged to a new place.
    drag: Vec<Entity>,
    /// Being renamed, and the name typed so far.
    pub renaming: Option<(Entity, String)>,
    /// Where Shift+click ranges start.
    anchor: Option<Entity>,
    /// Whether the arrow keys are the hierarchy's (it has the focus, nothing's being typed).
    pub keys: bool,
    /// A row to bring into view (the arrow keys went there).
    scroll_to: Option<Entity>,
    /// A row flashing, and since when: an entity field's "Show in Hierarchy".
    pinged: Option<(Entity, Instant)>,
}

/// How long a pinged row flashes.
const PING: Duration = Duration::from_millis(1500);
/// Its outline, as the Project panel's.
const PING_COLOR: egui::Color32 = egui::Color32::from_rgb(250, 220, 80);

/// Where the arrow keys take the selection among the rows shown (each with its depth): up and
/// down a row, left to close a row (or up to its parent), right to open it (or down to its
/// first child). Returns the row to select and whether `current` opens or closes.
pub fn arrow_step<T: Copy + PartialEq>(
    rows: &[(T, usize)],
    current: Option<T>,
    key: egui::Key,
    expanded: bool,
    has_children: bool,
    parent: Option<T>,
) -> (Option<T>, Option<bool>) {
    let Some(cur) = current else {
        return (rows.first().map(|r| r.0), None);
    };
    let at = rows.iter().position(|r| r.0 == cur);
    match key {
        egui::Key::ArrowUp => (
            at.and_then(|i| i.checked_sub(1))
                .map(|i| rows[i].0)
                .or(Some(cur)),
            None,
        ),
        egui::Key::ArrowDown => (
            at.and_then(|i| rows.get(i + 1)).map(|r| r.0).or(Some(cur)),
            None,
        ),
        egui::Key::ArrowLeft if has_children && expanded => (Some(cur), Some(false)),
        egui::Key::ArrowLeft => (parent.or(Some(cur)), None),
        egui::Key::ArrowRight if has_children && !expanded => (Some(cur), Some(true)),
        egui::Key::ArrowRight if has_children => (
            at.and_then(|i| rows.get(i + 1)).map(|r| r.0).or(Some(cur)),
            None,
        ),
        _ => (Some(cur), None),
    }
}

/// Where dragged entities land.
#[derive(Clone, Copy, PartialEq)]
enum Drop {
    Before(Entity),
    After(Entity),
    Into(Entity),
    Root,
}

const ROW_H: f32 = 22.0;
const INDENT: f32 = 14.0;
/// The eye and pointer column on the left.
const GUTTER: f32 = 36.0;

impl Hierarchy {
    /// Shows `e` by opening its ancestors.
    pub fn reveal(&mut self, scene: &Scene, e: Entity) {
        let mut cur = scene.parent(e);
        while let Some(p) = cur {
            self.expanded.insert(p);
            cur = scene.parent(p);
        }
    }

    /// Scrolls to `e`'s row (when it's next drawn).
    pub fn scroll_to(&mut self, e: Entity) {
        self.scroll_to = Some(e);
    }

    /// Shows `e` (its ancestors opened, scrolled to, flashing), a "ping": the selection stays.
    pub fn ping(&mut self, scene: &Scene, e: Entity) {
        self.filter.clear();
        self.reveal(scene, e);
        self.scroll_to = Some(e);
        self.pinged = Some((e, Instant::now()));
    }

    /// The row flashing now, if one is.
    pub fn pinged(&self) -> Option<Entity> {
        self.pinged
            .filter(|(_, at)| at.elapsed() < PING)
            .map(|(e, _)| e)
    }

    pub fn ui(
        &mut self,
        ui: &mut Ui,
        scene: &mut Scene,
        selection: &mut Selection,
        vis: &mut Visibility,
        history: &mut History,
    ) -> Option<Action> {
        let t = Tokens::get(ui.ctx());
        let mut action = None;
        let mut asset_drop: Option<(std::path::PathBuf, Option<Entity>)> = None;

        // Search.
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(8, 6))
            .show(ui, |ui| {
                widgets::search_field(ui, &mut self.filter, "Search", f32::INFINITY);
            });

        let filter = self.filter.trim().to_lowercase();
        let rows: Vec<(Entity, usize)> = if filter.is_empty() {
            let mut rows = Vec::new();
            let mut stack: Vec<(Entity, usize)> =
                scene.roots().iter().rev().map(|&e| (e, 1)).collect();
            while let Some((e, depth)) = stack.pop() {
                rows.push((e, depth));
                if self.expanded.contains(&e) {
                    stack.extend(scene.children(e).into_iter().rev().map(|c| (c, depth + 1)));
                }
            }
            rows
        } else {
            scene
                .walk()
                .into_iter()
                .filter(|&e| scene.name(e).to_lowercase().contains(&filter))
                .map(|e| (e, 1))
                .collect()
        };

        // The arrow keys: through the rows, opening and closing them.
        if self.keys && self.renaming.is_none() {
            let pressed = ui.input(|i| {
                [
                    egui::Key::ArrowUp,
                    egui::Key::ArrowDown,
                    egui::Key::ArrowLeft,
                    egui::Key::ArrowRight,
                ]
                .into_iter()
                .find(|k| i.key_pressed(*k))
            });
            if let Some(key) = pressed {
                let cur = selection.primary().filter(|e| scene.contains(*e));
                let (expanded, kids, parent) = cur.map_or((false, false, None), |c| {
                    (
                        self.expanded.contains(&c),
                        !scene.children(c).is_empty(),
                        scene.parent(c),
                    )
                });
                let (next, open) = arrow_step(&rows, cur, key, expanded, kids, parent);
                if let (Some(c), Some(open)) = (cur, open) {
                    if open {
                        self.expanded.insert(c);
                    } else {
                        self.expanded.remove(&c);
                    }
                }
                if let Some(n) = next
                    && Some(n) != cur
                {
                    selection.set(Some(n));
                    self.anchor = Some(n);
                    self.scroll_to = Some(n);
                }
            }
        }

        let pointer = ui.ctx().pointer_interact_pos();
        let released = ui.input(|i| i.pointer.primary_released());
        let (ctrl, shift, alt) =
            ui.input(|i| (i.modifiers.command, i.modifiers.shift, i.modifiers.alt));
        let mut drop: Option<Drop> = None;

        egui::ScrollArea::vertical()
            .id_salt("hierarchy")
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let area = ui.max_rect();

                // The scene itself.
                let (rect, resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
                if resp.hovered() {
                    ui.painter()
                        .rect_filled(rect, 0.0, t.hover.gamma_multiply(0.4));
                }
                let y = rect.center().y;
                icons::paint(
                    ui,
                    Rect::from_center_size(pos2(rect.left() + GUTTER + 6.0, y), vec2(12.0, ROW_H)),
                    "chevron-down",
                    12.0,
                    t.text_faint,
                );
                icons::paint(
                    ui,
                    Rect::from_center_size(pos2(rect.left() + GUTTER + 22.0, y), vec2(14.0, 14.0)),
                    "clapperboard",
                    14.0,
                    t.icon,
                );
                ui.painter().text(
                    pos2(rect.left() + GUTTER + 34.0, y),
                    egui::Align2::LEFT_CENTER,
                    &scene.name,
                    theme::medium(12.5),
                    t.text,
                );
                if !self.drag.is_empty() && pointer.is_some_and(|p| rect.contains(p)) {
                    drop = Some(Drop::Root);
                }

                let pinged = self.pinged();
                if pinged.is_some() {
                    ui.ctx().request_repaint();
                } else {
                    self.pinged = None;
                }
                // Rows out of view only take their room (a parent with thousands of children
                // open stays cheap), save the one to scroll to, the one being renamed and those
                // being dragged.
                let clip = ui.clip_rect();
                let mut skipped = 0.0;
                for &(e, depth) in &rows {
                    let top = ui.cursor().min.y + skipped;
                    let needed = self.scroll_to == Some(e)
                        || self.renaming.as_ref().is_some_and(|(r, _)| *r == e)
                        || self.drag.contains(&e);
                    if !needed && (top + ROW_H < clip.top() || top > clip.bottom()) {
                        skipped += ROW_H;
                        continue;
                    }
                    if skipped > 0.0 {
                        ui.add_space(skipped);
                        skipped = 0.0;
                    }
                    let (rect, resp) = ui.allocate_exact_size(
                        vec2(ui.available_width(), ROW_H),
                        Sense::click_and_drag(),
                    );
                    let is_selected = selection.contains(e);
                    if self.scroll_to == Some(e) {
                        resp.scroll_to_me(None);
                        self.scroll_to = None;
                    }
                    let active = scene.active_in_hierarchy(e);
                    // Its name, for screen readers (and tests).
                    let label = scene.name(e);
                    resp.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::WidgetType::SelectableLabel,
                            true,
                            is_selected,
                            &label,
                        )
                    });
                    let p = ui.painter();
                    if is_selected {
                        p.rect_filled(rect, 0.0, t.row_selected);
                    } else if resp.hovered() && self.drag.is_empty() {
                        p.rect_filled(rect, 0.0, t.hover.gamma_multiply(0.6));
                    }
                    if pinged == Some(e) {
                        p.rect_stroke(
                            rect.shrink(1.0),
                            t.radius_sm,
                            egui::Stroke::new(2.0, PING_COLOR),
                            egui::StrokeKind::Inside,
                        );
                    }

                    // The gutter: visibility and pickability.
                    let id = scene.id(e);
                    let mut gutter_hit = false;
                    for (k, (on_set, off_icon, on_icon)) in [
                        (vis.hidden.contains(&id), "eye-off", "eye"),
                        (
                            vis.unpickable.contains(&id),
                            "mouse-pointer-off",
                            "mouse-pointer-2",
                        ),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let inherited = if k == 0 {
                            vis.is_hidden(scene, e)
                        } else {
                            !vis.is_pickable(scene, e) && !vis.is_hidden(scene, e)
                        };
                        let r = Rect::from_center_size(
                            pos2(rect.left() + 10.0 + k as f32 * 16.0, rect.center().y),
                            vec2(15.0, ROW_H),
                        );
                        let g = ui.interact(r, resp.id.with(("gutter", k)), Sense::click());
                        let (icon, color) = if on_set {
                            (off_icon, t.icon)
                        } else if inherited {
                            (off_icon, t.text_faint.gamma_multiply(0.6))
                        } else if g.hovered() || resp.hovered() {
                            (on_icon, t.text_faint)
                        } else {
                            ("", t.text_faint)
                        };
                        if !icon.is_empty() {
                            icons::paint(ui, r, icon, 12.0, color);
                        }
                        if g.clicked() {
                            gutter_hit = true;
                            if k == 0 {
                                vis.toggle_hidden(&[id]);
                            } else {
                                vis.toggle_pickable(&[id]);
                            }
                        }
                    }

                    let x = rect.left() + GUTTER + (depth as f32 - 1.0) * INDENT + 6.0;
                    let y = rect.center().y;
                    let has_children = scene.has_children(e);
                    let open = self.expanded.contains(&e);
                    let chevron = Rect::from_center_size(pos2(x, y), vec2(14.0, ROW_H));
                    let mut toggled = gutter_hit;
                    if has_children && filter.is_empty() {
                        icons::paint(
                            ui,
                            chevron,
                            if open {
                                "chevron-down"
                            } else {
                                "chevron-right"
                            },
                            12.0,
                            t.text_faint,
                        );
                        let c = ui.interact(chevron, resp.id.with("chevron"), Sense::click());
                        if c.clicked() {
                            toggled = true;
                            // Alt+click: the whole branch.
                            let branch = if alt { scene.subtree(e) } else { vec![e] };
                            for b in branch {
                                if open {
                                    self.expanded.remove(&b);
                                } else {
                                    self.expanded.insert(b);
                                }
                            }
                        }
                    }
                    let (icon, color) = entity_icon(scene, e, &t);
                    let dim = |c: Color32| if active { c } else { c.gamma_multiply(0.45) };
                    icons::paint(
                        ui,
                        Rect::from_center_size(pos2(x + 16.0, y), vec2(14.0, 14.0)),
                        icon,
                        14.0,
                        dim(color),
                    );
                    let text_x = x + 28.0;
                    let renaming = self.renaming.as_ref().is_some_and(|(r, _)| *r == e);
                    if renaming {
                        let edit_rect = Rect::from_min_max(
                            pos2(text_x - 3.0, rect.top() + 1.0),
                            pos2(rect.right() - 6.0, rect.bottom() - 1.0),
                        );
                        let mut done = None;
                        if let Some((_, text)) = self.renaming.as_mut() {
                            let edit = ui.put(
                                edit_rect,
                                egui::TextEdit::singleline(text)
                                    .margin(egui::Margin::symmetric(6, 1)),
                            );
                            if !edit.has_focus() && !edit.lost_focus() {
                                edit.request_focus();
                            }
                            if edit.lost_focus() {
                                let commit = !ui.input(|i| i.key_pressed(egui::Key::Escape));
                                done = Some(commit.then(|| text.clone()));
                            }
                        }
                        if let Some(result) = done {
                            if let Some(name) = result.filter(|n| !n.trim().is_empty()) {
                                history.touch(scene, e);
                                scene.set_name(e, name.trim());
                            }
                            self.renaming = None;
                        }
                    } else {
                        let linked = scene.has::<PrefabLink>(e);
                        let color = match (active, linked, is_selected) {
                            (false, _, _) => t.text_faint,
                            (true, true, _) => crate::inspector::PREFAB_BLUE,
                            (true, false, true) => t.text,
                            (true, false, false) => t.text_dim,
                        };
                        ui.painter().text(
                            pos2(text_x, y),
                            egui::Align2::LEFT_CENTER,
                            scene.name(e),
                            egui::FontId::proportional(12.5),
                            color,
                        );
                    }

                    if resp.clicked() && !toggled {
                        if ctrl {
                            selection.toggle(e);
                            self.anchor = Some(e);
                        } else if shift && let Some(anchor) = self.anchor {
                            let pos = |x: Entity| rows.iter().position(|&(r, _)| r == x);
                            if let (Some(a), Some(b)) = (pos(anchor), pos(e)) {
                                let (lo, hi) = (a.min(b), a.max(b));
                                selection.set_all(
                                    rows[lo..=hi]
                                        .iter()
                                        .map(|&(r, _)| r)
                                        .filter(|&r| r != e)
                                        .chain([e]),
                                );
                            }
                        } else {
                            selection.set(Some(e));
                            self.anchor = Some(e);
                        }
                    }
                    if resp.double_clicked() && !toggled {
                        action = Some(Action::Frame(e));
                    }
                    // A long press renames it.
                    if crate::widgets::long_press(ui, &resp) && !toggled {
                        selection.set(Some(e));
                        self.anchor = Some(e);
                        self.renaming = Some((e, scene.name(e)));
                    }
                    if resp.drag_started() && filter.is_empty() {
                        // The selection's tops, or just this one: the selection stays (the
                        // Inspector keeps showing what may be dropped on).
                        self.drag = if selection.contains(e) {
                            selection.tops(scene)
                        } else {
                            vec![e]
                        };
                        let ids = self.drag.iter().map(|&d| scene.id(d)).collect();
                        egui::DragAndDrop::set_payload(ui.ctx(), EntityDrag(ids));
                    }

                    // Dropping: the row's top quarter goes before it, the bottom quarter after
                    // it, the middle into it.
                    let droppable = !self.drag.is_empty()
                        && self.drag.iter().all(|&d| !scene.is_ancestor(d, e));
                    if droppable
                        && let Some(p) = pointer
                        && rect.contains(p)
                    {
                        let f = (p.y - rect.top()) / rect.height();
                        let target = if f < 0.25 {
                            Drop::Before(e)
                        } else if f > 0.75 && !(open && has_children) {
                            Drop::After(e)
                        } else {
                            Drop::Into(e)
                        };
                        let line = |y: f32| {
                            ui.painter().hline(
                                (x + 4.0)..=rect.right() - 4.0,
                                y,
                                Stroke::new(2.0, t.accent),
                            );
                        };
                        match target {
                            Drop::Before(_) => line(rect.top()),
                            Drop::After(_) => line(rect.bottom()),
                            _ => {
                                ui.painter().rect_stroke(
                                    rect.shrink(1.0),
                                    t.radius_sm,
                                    Stroke::new(1.5, t.accent),
                                    egui::StrokeKind::Inside,
                                );
                            }
                        }
                        drop = Some(target);
                    }

                    if resp.dnd_hover_payload::<AssetDrag>().is_some() {
                        ui.painter().rect_stroke(
                            rect.shrink(1.0),
                            t.radius_sm,
                            Stroke::new(1.5, t.accent),
                            egui::StrokeKind::Inside,
                        );
                    }
                    if let Some(p) = crate::widgets::dropped::<AssetDrag>(&resp) {
                        asset_drop = Some((p.0.clone(), Some(e)));
                    }

                    let menu_e = e;
                    egui::Popup::context_menu(&resp)
                        .style(theme::menu_style)
                        .show(|ui| {
                            if !selection.contains(menu_e) {
                                selection.set(Some(menu_e));
                            }
                            let item = |ui: &mut Ui, label: &str, c: Command| {
                                let keys = shortcuts::label(ui.ctx(), c);
                                ui.add(egui::Button::new(label).shortcut_text(keys))
                                    .clicked()
                            };
                            if item(ui, "Copy", Command::Copy) {
                                action = Some(Action::Copy);
                            }
                            if item(ui, "Cut", Command::Cut) {
                                action = Some(Action::Cut);
                            }
                            if item(ui, "Paste", Command::Paste) {
                                action = Some(Action::Paste { as_child: false });
                            }
                            if item(ui, "Paste As Child", Command::PasteAsChild) {
                                action = Some(Action::Paste { as_child: true });
                            }
                            ui.separator();
                            if item(ui, "Rename", Command::Rename) {
                                self.renaming = Some((menu_e, scene.name(menu_e)));
                            }
                            if item(ui, "Duplicate", Command::Duplicate) {
                                action = Some(Action::Duplicate);
                            }
                            if item(ui, "Delete", Command::Delete) {
                                action = Some(Action::Delete);
                            }
                            ui.separator();
                            if let Some(link) = scene.get::<PrefabLink>(menu_e) {
                                ui.menu_button("Prefab", |ui| {
                                    if ui.button("Open Asset").clicked() {
                                        action = Some(Action::OpenPrefab(menu_e));
                                    }
                                    if ui.button("Select Asset").clicked() {
                                        action = Some(Action::SelectPrefab(menu_e));
                                    }
                                    if link.root && ui.button("Unpack Completely").clicked() {
                                        action = Some(Action::Unpack(menu_e));
                                    }
                                });
                            } else if ui.button("Create Prefab").clicked() {
                                action = Some(Action::CreatePrefab(menu_e));
                            }
                            let mut picked = None;
                            ui.menu_button("Create Child", |ui| create_menu(ui, &mut picked));
                            if let Some(what) = picked {
                                action = Some(Action::Create {
                                    what,
                                    parent: Some(menu_e),
                                });
                            }
                        });
                }
                if skipped > 0.0 {
                    ui.add_space(skipped);
                }

                // Under the rows: drop to the end of the roots, click to deselect, right-click
                // to create.
                let rest = Rect::from_min_max(pos2(area.left(), ui.cursor().top()), area.max);
                if rest.height() > 0.0 {
                    let resp = ui.interact(rest, ui.id().with("rest"), Sense::click());
                    if resp.clicked() {
                        selection.clear();
                    }
                    if !self.drag.is_empty() && pointer.is_some_and(|p| rest.contains(p)) {
                        drop = Some(Drop::Root);
                    }
                    if let Some(p) = crate::widgets::dropped::<AssetDrag>(&resp) {
                        asset_drop = Some((p.0.clone(), None));
                    }
                    let mut picked = None;
                    egui::Popup::context_menu(&resp)
                        .style(theme::menu_style)
                        .show(|ui| {
                            if ui
                                .add(
                                    egui::Button::new("Paste")
                                        .shortcut_text(shortcuts::label(ui.ctx(), Command::Paste)),
                                )
                                .clicked()
                            {
                                action = Some(Action::Paste { as_child: false });
                            }
                            ui.separator();
                            create_menu(ui, &mut picked);
                        });
                    if let Some(what) = picked {
                        action = Some(Action::Create { what, parent: None });
                    }
                }
            });

        if !self.drag.is_empty() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            if released {
                let dragged = std::mem::take(&mut self.drag);
                self.drop(scene, history, &dragged, drop);
            }
        }
        if let Some((asset, on)) = asset_drop {
            action = Some(Action::DropAsset { asset, on });
        }
        action
    }

    /// Moves `dragged` (in hierarchy order) to where they were dropped, keeping their order.
    fn drop(
        &mut self,
        scene: &mut Scene,
        history: &mut History,
        dragged: &[Entity],
        drop: Option<Drop>,
    ) {
        // Where `x` is among its siblings, and their parent.
        let place = |scene: &Scene, x: Entity| {
            let parent = scene.parent(x);
            let list = match parent {
                Some(p) => scene.children(p),
                None => scene.roots().to_vec(),
            };
            (
                parent,
                list.iter().position(|&s| s == x).unwrap_or(list.len()),
            )
        };
        // Each one goes right before the target, or right after the one placed before it, so
        // they keep their order whatever moved out of the way.
        let mut after = match drop {
            Some(Drop::After(s)) => Some(s),
            _ => None,
        };
        for &e in dragged {
            history.touch(scene, e);
            match drop {
                Some(Drop::Before(s)) => {
                    let (parent, i) = place(scene, s);
                    scene.set_parent(e, parent, Some(i));
                }
                Some(Drop::After(_)) => {
                    if let Some(anchor) = after {
                        let (parent, i) = place(scene, anchor);
                        scene.set_parent(e, parent, Some(i + 1));
                        after = Some(e);
                    }
                }
                Some(Drop::Into(p)) => {
                    self.expanded.insert(p);
                    scene.set_parent(e, Some(p), None);
                }
                Some(Drop::Root) => {
                    scene.set_parent(e, None, None);
                }
                None => return,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A terrain is made round where the view looks, its corner on the ground (not at the
    /// height the view looks at); under a parent, at its origin.
    #[test]
    fn terrains_are_made_on_the_ground() {
        let mut scene = Scene::new("t");
        let e = Create::Terrain.spawn(&mut scene, None, Vec3::new(10.0, 7.5, -4.0));
        let p = scene.transform(e).position;
        assert_eq!(p, Vec3::new(10.0 - 64.0, 0.0, -4.0 - 64.0));
        let parent = scene.spawn("World", None);
        let child = Create::Terrain.spawn(&mut scene, Some(parent), Vec3::new(10.0, 7.5, -4.0));
        assert_eq!(scene.transform(child).position, Vec3::ZERO);
    }

    /// A realtime GI volume is made standing on the ground, its box as big as its default.
    #[test]
    fn gi_volumes_are_made_on_the_ground() {
        use umbara_scene::components::RealtimeGiVolume;
        let mut scene = Scene::new("t");
        let e = Create::RealtimeGiVolume.spawn(&mut scene, None, Vec3::new(3.0, 0.0, -2.0));
        let v = scene.get::<RealtimeGiVolume>(e).unwrap_or_default();
        assert!(v.enabled && v.size == RealtimeGiVolume::default().size);
        assert_eq!(
            scene.transform(e).position,
            Vec3::new(3.0, v.size.y * 0.5, -2.0)
        );
        assert_eq!(scene.name(e), "Realtime GI Volume");
    }

    /// A ping opens the entity's parents, clears the search and flashes its row, leaving the
    /// selection alone.
    #[test]
    fn a_ping_shows_an_entity_without_selecting_it() {
        let mut scene = Scene::new("t");
        let top = scene.spawn("Car", None);
        let mid = scene.spawn("Body", Some(top));
        let wheel = scene.spawn("Wheel", Some(mid));
        let mut h = Hierarchy {
            filter: "zzz".into(),
            ..Default::default()
        };
        assert_eq!(h.pinged(), None);
        h.ping(&scene, wheel);
        assert!(h.expanded.contains(&top) && h.expanded.contains(&mid));
        assert!(!h.expanded.contains(&wheel));
        assert!(h.filter.is_empty());
        assert_eq!(h.pinged(), Some(wheel));
        assert_eq!(h.scroll_to, Some(wheel));
        h.pinged = Some((wheel, Instant::now() - PING));
        assert_eq!(h.pinged(), None, "it stops flashing");
    }

    /// Built-in shapes made from the Create menu come with the collider of their shape; the
    /// new scene's ground and cube have theirs; anything else, none.
    #[test]
    fn built_in_shapes_come_with_their_collider() {
        use umbara_scene::components::{Collider, ColliderShape};
        let mut scene = Scene::default_3d("t");
        let shape = |s: &Scene, e: Entity| s.get::<Collider>(e).map(|c| c.shape);
        for (c, want) in [
            (Create::Cube, ColliderShape::Box),
            (Create::Sphere, ColliderShape::Sphere),
            (Create::Capsule, ColliderShape::Capsule),
            (Create::Cylinder, ColliderShape::Cylinder),
            (Create::Plane, ColliderShape::Box),
        ] {
            let e = c.spawn(&mut scene, None, Vec3::ZERO);
            assert_eq!(shape(&scene, e), Some(want), "{}", c.label());
        }
        let empty = Create::Empty.spawn(&mut scene, None, Vec3::ZERO);
        assert!(scene.get::<Collider>(empty).is_none());
        for name in ["Ground", "Cube"] {
            let e = scene.find(name);
            assert!(
                e.is_some_and(|e| scene.get::<Collider>(e).is_some()),
                "{name}"
            );
        }
        // The plane's: a slab under it, not a sheet.
        let plane =
            Collider::for_builtin("builtin:plane").map(|c| (c.fit_to_mesh, c.size.y, c.center));
        assert_eq!(
            plane,
            Some((false, 0.01, glam::Vec3::ZERO)),
            "thin, on the plane"
        );
        assert!(Collider::for_builtin("abc#m0").is_none());
    }

    #[test]
    fn hiding_a_parent_hides_its_children_and_isolation_shows_only_some() {
        let mut s = Scene::new("t");
        let a = s.spawn("a", None);
        let child = s.spawn("child", Some(a));
        let b = s.spawn("b", None);
        let mut vis = Visibility::default();
        vis.toggle_hidden(&[s.id(a)]);
        assert!(vis.is_hidden(&s, child) && !vis.is_hidden(&s, b));
        assert!(!vis.is_pickable(&s, child));
        vis.toggle_hidden(&[s.id(a)]);
        assert!(!vis.is_hidden(&s, child));

        vis.toggle_isolation(&[s.id(b)]);
        assert!(vis.is_hidden(&s, a) && !vis.is_hidden(&s, b));
        vis.toggle_isolation(&[s.id(b)]);
        assert!(!vis.is_hidden(&s, a));

        vis.toggle_pickable(&[s.id(b)]);
        assert!(!vis.is_pickable(&s, b) && !vis.is_hidden(&s, b));
    }

    #[test]
    fn several_entities_drop_together_in_order() {
        let mut s = Scene::new("t");
        let a = s.spawn("a", None);
        let b = s.spawn("b", None);
        let c = s.spawn("c", None);
        let d = s.spawn("d", None);
        let mut h = Hierarchy::default();
        let mut history = History::default();
        h.drop(&mut s, &mut history, &[a, b], Some(Drop::Before(d)));
        assert_eq!(s.roots(), &[c, a, b, d]);
        h.drop(&mut s, &mut history, &[c, a], Some(Drop::After(d)));
        assert_eq!(s.roots(), &[b, d, c, a]);
        h.drop(&mut s, &mut history, &[b, d], Some(Drop::Into(c)));
        assert_eq!(s.children(c), vec![b, d]);
    }
}
