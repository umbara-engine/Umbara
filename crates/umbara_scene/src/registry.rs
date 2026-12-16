//! The component types the editor can list, add, edit through reflection, remove and save.
//!
//! hecs stores components by Rust type; this table is what turns "the components of entity E"
//! into something the inspector and the scene files can walk without knowing the types.

use bevy_reflect::{PartialReflect, Reflect, ReflectMut, ReflectRef};
use hecs::{Entity, World};
use serde::{Deserialize, Serialize};

use crate::components::{
    Animation, Animator, AudioListener, AudioSource, BlendShapes, Camera, CameraTarget, Canvas,
    CharacterController, Collider, ComponentOrder, EntityId, Joint, Light, LightProbeGroup,
    LodGroup, MeshRenderer, OcclusionArea, PlanarReflection, PrefabLink, RealtimeGiVolume,
    ReflectionProbe, ReverbZone, RigidBody, Scripts, Skin, Terrain, Text3D, Transform, UiButton,
    UiDropdown, UiEffects, UiGroup, UiImage, UiInputField, UiLayout, UiLine, UiMask, UiRect,
    UiScroll, UiSlider, UiText, UiToggle, Volume, WindZone,
};
use crate::decal::Decal;
use crate::deform::{Cloth, SurfaceAttachment, VertexCache};
use crate::lines::{LineRenderer, TrailRenderer};
use crate::navigation::{NavAgent, NavArea, NavLink, NavObstacle};
use crate::particles::ParticleSystem;
use crate::rig::{LookAt, TwoBoneIk};
use crate::spline::{Spline, SplineMesh};
use crate::wheel::{AntiRollBar, WheelCollider};

/// A component as a scene file stores it: its type's name, then its fields.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ComponentData {
    Transform(Transform),
    Camera(Camera),
    Light(Light),
    MeshRenderer(MeshRenderer),
    Scripts(Scripts),
    PrefabLink(PrefabLink),
    CameraTarget(CameraTarget),
    Volume(Volume),
    ReflectionProbe(ReflectionProbe),
    OcclusionArea(OcclusionArea),
    RealtimeGiVolume(RealtimeGiVolume),
    LightProbeGroup(LightProbeGroup),
    PlanarReflection(PlanarReflection),
    LodGroup(LodGroup),
    RigidBody(RigidBody),
    Collider(Collider),
    CharacterController(CharacterController),
    Joint(Joint),
    ComponentOrder(ComponentOrder),
    AudioSource(AudioSource),
    AudioListener(AudioListener),
    ReverbZone(ReverbZone),
    Canvas(Canvas),
    UiRect(UiRect),
    UiText(UiText),
    UiImage(UiImage),
    UiEffects(UiEffects),
    Text3D(Text3D),
    UiButton(UiButton),
    Animation(Animation),
    Skin(Skin),
    BlendShapes(BlendShapes),
    VertexCache(VertexCache),
    SurfaceAttachment(SurfaceAttachment),
    Cloth(Box<Cloth>),
    Animator(Animator),
    UiToggle(UiToggle),
    UiSlider(UiSlider),
    UiInputField(UiInputField),
    UiLayout(UiLayout),
    UiScroll(UiScroll),
    UiMask(UiMask),
    UiLine(Box<UiLine>),
    Terrain(Terrain),
    UiGroup(UiGroup),
    UiDropdown(Box<UiDropdown>),
    /// Boxed: much larger than the others.
    ParticleSystem(Box<ParticleSystem>),
    Decal(Decal),
    LineRenderer(Box<LineRenderer>),
    WheelCollider(WheelCollider),
    NavAgent(NavAgent),
    NavArea(NavArea),
    NavLink(NavLink),
    NavObstacle(NavObstacle),
    AntiRollBar(AntiRollBar),
    Spline(Box<Spline>),
    SplineMesh(Box<SplineMesh>),
    TrailRenderer(Box<TrailRenderer>),
    TwoBoneIk(TwoBoneIk),
    LookAt(LookAt),
    WindZone(WindZone),
}

impl ComponentData {
    /// The component, as reflection data.
    pub fn as_reflect_mut(&mut self) -> &mut dyn Reflect {
        match self {
            ComponentData::Transform(c) => c,
            ComponentData::Camera(c) => c,
            ComponentData::Light(c) => c,
            ComponentData::MeshRenderer(c) => c,
            ComponentData::Scripts(c) => c,
            ComponentData::PrefabLink(c) => c,
            ComponentData::CameraTarget(c) => c,
            ComponentData::Volume(c) => c,
            ComponentData::ReflectionProbe(c) => c,
            ComponentData::OcclusionArea(c) => c,
            ComponentData::RealtimeGiVolume(c) => c,
            ComponentData::LightProbeGroup(c) => c,
            ComponentData::PlanarReflection(c) => c,
            ComponentData::LodGroup(c) => c,
            ComponentData::RigidBody(c) => c,
            ComponentData::Collider(c) => c,
            ComponentData::CharacterController(c) => c,
            ComponentData::Joint(c) => c,
            ComponentData::ComponentOrder(c) => c,
            ComponentData::AudioSource(c) => c,
            ComponentData::AudioListener(c) => c,
            ComponentData::ReverbZone(c) => c,
            ComponentData::Canvas(c) => c,
            ComponentData::UiRect(c) => c,
            ComponentData::UiText(c) => c,
            ComponentData::UiImage(c) => c,
            ComponentData::UiEffects(c) => c,
            ComponentData::Text3D(c) => c,
            ComponentData::UiButton(c) => c,
            ComponentData::Animation(c) => c,
            ComponentData::Skin(c) => c,
            ComponentData::BlendShapes(c) => c,
            ComponentData::VertexCache(c) => c,
            ComponentData::SurfaceAttachment(c) => c,
            ComponentData::Cloth(c) => &mut **c,
            ComponentData::Animator(c) => c,
            ComponentData::UiToggle(c) => c,
            ComponentData::UiSlider(c) => c,
            ComponentData::UiInputField(c) => c,
            ComponentData::UiLayout(c) => c,
            ComponentData::UiScroll(c) => c,
            ComponentData::UiMask(c) => c,
            ComponentData::UiLine(c) => &mut **c,
            ComponentData::Terrain(c) => c,
            ComponentData::UiGroup(c) => c,
            ComponentData::UiDropdown(c) => &mut **c,
            ComponentData::ParticleSystem(c) => &mut **c,
            ComponentData::Decal(c) => c,
            ComponentData::LineRenderer(c) => &mut **c,
            ComponentData::WheelCollider(c) => c,
            ComponentData::NavAgent(c) => c,
            ComponentData::NavArea(c) => c,
            ComponentData::NavLink(c) => c,
            ComponentData::NavObstacle(c) => c,
            ComponentData::AntiRollBar(c) => c,
            ComponentData::Spline(c) => &mut **c,
            ComponentData::SplineMesh(c) => &mut **c,
            ComponentData::TrailRenderer(c) => &mut **c,
            ComponentData::TwoBoneIk(c) => c,
            ComponentData::LookAt(c) => c,
            ComponentData::WindZone(c) => c,
        }
    }

    /// Calls `f` on every reference to another entity it holds (see [`entity_refs_mut`]); a
    /// prefab link's ids are the prefab's own, and left alone.
    pub fn entity_refs_mut(&mut self, f: &mut dyn FnMut(&mut EntityId)) {
        if !matches!(self, ComponentData::PrefabLink(_)) {
            entity_refs_mut(self.as_reflect_mut().as_partial_reflect_mut(), f);
        }
    }

    /// Adds (or replaces) the component on `e`.
    pub fn insert(self, world: &mut World, e: Entity) {
        let _ = match self {
            ComponentData::Transform(c) => world.insert_one(e, c),
            ComponentData::Camera(c) => world.insert_one(e, c),
            ComponentData::Light(c) => world.insert_one(e, c),
            ComponentData::MeshRenderer(c) => world.insert_one(e, c),
            ComponentData::Scripts(c) => world.insert_one(e, c),
            ComponentData::PrefabLink(c) => world.insert_one(e, c),
            ComponentData::CameraTarget(c) => world.insert_one(e, c),
            ComponentData::Volume(c) => world.insert_one(e, c),
            ComponentData::ReflectionProbe(c) => world.insert_one(e, c),
            ComponentData::OcclusionArea(c) => world.insert_one(e, c),
            ComponentData::RealtimeGiVolume(c) => world.insert_one(e, c),
            ComponentData::LightProbeGroup(c) => world.insert_one(e, c),
            ComponentData::WindZone(c) => world.insert_one(e, c),
            ComponentData::PlanarReflection(c) => world.insert_one(e, c),
            ComponentData::LodGroup(c) => world.insert_one(e, c),
            ComponentData::RigidBody(c) => world.insert_one(e, c),
            ComponentData::Collider(c) => world.insert_one(e, c),
            ComponentData::CharacterController(c) => world.insert_one(e, c),
            ComponentData::Joint(c) => world.insert_one(e, c),
            ComponentData::ComponentOrder(c) => world.insert_one(e, c),
            ComponentData::AudioSource(c) => world.insert_one(e, c),
            ComponentData::AudioListener(c) => world.insert_one(e, c),
            ComponentData::ReverbZone(c) => world.insert_one(e, c),
            ComponentData::Canvas(c) => world.insert_one(e, c),
            ComponentData::UiRect(c) => world.insert_one(e, c),
            ComponentData::UiText(c) => world.insert_one(e, c),
            ComponentData::UiImage(c) => world.insert_one(e, c),
            ComponentData::UiEffects(c) => world.insert_one(e, c),
            ComponentData::Text3D(c) => world.insert_one(e, c),
            ComponentData::UiButton(c) => world.insert_one(e, c),
            ComponentData::Animation(c) => world.insert_one(e, c),
            ComponentData::Skin(c) => world.insert_one(e, c),
            ComponentData::BlendShapes(c) => world.insert_one(e, c),
            ComponentData::VertexCache(c) => world.insert_one(e, c),
            ComponentData::SurfaceAttachment(c) => world.insert_one(e, c),
            ComponentData::Cloth(c) => world.insert_one(e, *c),
            ComponentData::ParticleSystem(c) => world.insert_one(e, *c),
            ComponentData::Decal(c) => world.insert_one(e, c),
            ComponentData::LineRenderer(c) => world.insert_one(e, *c),
            ComponentData::WheelCollider(c) => world.insert_one(e, c),
            ComponentData::NavAgent(c) => world.insert_one(e, c),
            ComponentData::NavArea(c) => world.insert_one(e, c),
            ComponentData::NavLink(c) => world.insert_one(e, c),
            ComponentData::NavObstacle(c) => world.insert_one(e, c),
            ComponentData::AntiRollBar(c) => world.insert_one(e, c),
            ComponentData::Spline(c) => world.insert_one(e, *c),
            ComponentData::SplineMesh(c) => world.insert_one(e, *c),
            ComponentData::TrailRenderer(c) => world.insert_one(e, *c),
            ComponentData::TwoBoneIk(c) => world.insert_one(e, c),
            ComponentData::LookAt(c) => world.insert_one(e, c),
            ComponentData::Animator(c) => world.insert_one(e, c),
            ComponentData::UiToggle(c) => world.insert_one(e, c),
            ComponentData::UiSlider(c) => world.insert_one(e, c),
            ComponentData::UiInputField(c) => world.insert_one(e, c),
            ComponentData::UiLayout(c) => world.insert_one(e, c),
            ComponentData::UiScroll(c) => world.insert_one(e, c),
            ComponentData::UiMask(c) => world.insert_one(e, c),
            ComponentData::UiLine(c) => world.insert_one(e, *c),
            ComponentData::Terrain(c) => world.insert_one(e, c),
            ComponentData::UiGroup(c) => world.insert_one(e, c),
            ComponentData::UiDropdown(c) => world.insert_one(e, *c),
        };
    }

    /// The name of its component type, as the registry has it.
    pub fn name(&self) -> &'static str {
        match self {
            ComponentData::Transform(_) => "Transform",
            ComponentData::Camera(_) => "Camera",
            ComponentData::Light(_) => "Light",
            ComponentData::MeshRenderer(_) => "Mesh Renderer",
            ComponentData::Scripts(_) => "Script",
            ComponentData::PrefabLink(_) => "Prefab Link",
            ComponentData::CameraTarget(_) => "Camera Target",
            ComponentData::Volume(_) => "Volume",
            ComponentData::ReflectionProbe(_) => "Reflection Probe",
            ComponentData::OcclusionArea(_) => "Occlusion Area",
            ComponentData::RealtimeGiVolume(_) => "Realtime GI Volume",
            ComponentData::LightProbeGroup(_) => "Light Probe Group",
            ComponentData::WindZone(_) => "Wind Zone",
            ComponentData::PlanarReflection(_) => "Planar Reflection",
            ComponentData::LodGroup(_) => "LOD Group",
            ComponentData::RigidBody(_) => "Rigid Body",
            ComponentData::Collider(_) => "Collider",
            ComponentData::CharacterController(_) => "Character Controller",
            ComponentData::Joint(_) => "Joint",
            ComponentData::ComponentOrder(_) => "Component Order",
            ComponentData::AudioSource(_) => "Audio Source",
            ComponentData::AudioListener(_) => "Audio Listener",
            ComponentData::ReverbZone(_) => "Reverb Zone",
            ComponentData::Canvas(_) => "Canvas",
            ComponentData::UiRect(_) => "UI Rect",
            ComponentData::UiText(_) => "UI Text",
            ComponentData::UiImage(_) => "UI Image",
            ComponentData::UiEffects(_) => "UI Effects",
            ComponentData::Text3D(_) => "3D Text",
            ComponentData::UiButton(_) => "UI Button",
            ComponentData::Animation(_) => "Animation",
            ComponentData::Skin(_) => "Skin",
            ComponentData::BlendShapes(_) => "Blend Shapes",
            ComponentData::VertexCache(_) => "Vertex Cache",
            ComponentData::SurfaceAttachment(_) => "Surface Attachment",
            ComponentData::Cloth(_) => "Cloth",
            ComponentData::ParticleSystem(_) => "Particle System",
            ComponentData::Decal(_) => "Decal",
            ComponentData::LineRenderer(_) => "Line Renderer",
            ComponentData::WheelCollider(_) => "Wheel Collider",
            ComponentData::NavAgent(_) => "Nav Agent",
            ComponentData::NavArea(_) => "Nav Area",
            ComponentData::NavLink(_) => "Nav Link",
            ComponentData::NavObstacle(_) => "Nav Obstacle",
            ComponentData::AntiRollBar(_) => "Anti-Roll Bar",
            ComponentData::Spline(_) => "Spline",
            ComponentData::SplineMesh(_) => "Spline Mesh",
            ComponentData::TrailRenderer(_) => "Trail Renderer",
            ComponentData::TwoBoneIk(_) => "Two Bone IK",
            ComponentData::LookAt(_) => "Look At",
            ComponentData::Animator(_) => "Animator",
            ComponentData::UiToggle(_) => "UI Toggle",
            ComponentData::UiSlider(_) => "UI Slider",
            ComponentData::UiInputField(_) => "UI Input Field",
            ComponentData::UiLayout(_) => "UI Layout",
            ComponentData::UiScroll(_) => "UI Scroll",
            ComponentData::UiMask(_) => "UI Mask",
            ComponentData::UiLine(_) => "UI Line",
            ComponentData::Terrain(_) => "Terrain",
            ComponentData::UiGroup(_) => "UI Group",
            ComponentData::UiDropdown(_) => "UI Dropdown",
        }
    }
}

/// Calls the closure with an entity's component, as reflection data.
type EditFn = fn(&World, Entity, &mut dyn FnMut(&mut dyn Reflect));

/// A component type the editor knows about.
pub struct ComponentInfo {
    /// Shown as the inspector section's title and in "Add Component".
    pub name: &'static str,
    /// Its type's name, as a scene's file writes it (`MeshRenderer`, `Scripts`).
    pub type_name: &'static str,
    /// Transform is part of every entity; the rest can be removed.
    pub removable: bool,
    /// Kept by the editor itself (prefab links): not shown or added in the inspector.
    pub hidden: bool,
    has: fn(&World, Entity) -> bool,
    edit: EditFn,
    insert_default: fn(&mut World, Entity),
    remove: fn(&mut World, Entity),
    copy: fn(&mut World, Entity, Entity),
    save: fn(&World, Entity) -> Option<ComponentData>,
    default_value: fn() -> Box<dyn Reflect>,
}

impl ComponentInfo {
    fn of<T: hecs::Component + Reflect + Default + Clone>(
        name: &'static str,
        removable: bool,
        save: fn(&World, Entity) -> Option<ComponentData>,
    ) -> Self {
        let full = std::any::type_name::<T>();
        ComponentInfo {
            name,
            type_name: full.rsplit("::").next().unwrap_or(full),
            removable,
            hidden: false,
            has: |world, e| world.satisfies::<&T>(e),
            edit: |world, e, f| {
                if let Ok(mut c) = world.get::<&mut T>(e) {
                    f(&mut *c);
                }
            },
            insert_default: |world, e| {
                let _ = world.insert_one(e, T::default());
            },
            remove: |world, e| {
                let _ = world.remove_one::<T>(e);
            },
            copy: |world, from, to| {
                let value = world.get::<&T>(from).ok().map(|c| (*c).clone());
                if let Some(value) = value {
                    let _ = world.insert_one(to, value);
                }
            },
            save,
            default_value: || Box::new(T::default()),
        }
    }

    /// A new component of this kind as it's added (its fields' defaults, for Reset).
    pub fn default_value(&self) -> Box<dyn Reflect> {
        (self.default_value)()
    }

    pub fn has(&self, world: &World, e: Entity) -> bool {
        (self.has)(world, e)
    }

    /// Calls `f` with the component of `e`, if it has one.
    pub fn edit(&self, world: &World, e: Entity, f: &mut dyn FnMut(&mut dyn Reflect)) {
        (self.edit)(world, e, f);
    }

    pub fn insert_default(&self, world: &mut World, e: Entity) {
        (self.insert_default)(world, e);
    }

    pub fn remove(&self, world: &mut World, e: Entity) {
        if self.removable {
            (self.remove)(world, e);
        }
    }

    pub(crate) fn copy(&self, world: &mut World, from: Entity, to: Entity) {
        (self.copy)(world, from, to);
    }

    /// The component of `e` as a scene file stores it.
    pub fn save(&self, world: &World, e: Entity) -> Option<ComponentData> {
        (self.save)(world, e)
    }
}

fn get<T: hecs::Component + Clone>(world: &World, e: Entity) -> Option<T> {
    world.get::<&T>(e).ok().map(|c| (*c).clone())
}

/// Every component type, in the order the inspector shows them.
pub fn components() -> &'static [ComponentInfo] {
    static LIST: std::sync::OnceLock<Vec<ComponentInfo>> = std::sync::OnceLock::new();
    LIST.get_or_init(|| {
        vec![
            ComponentInfo::of::<Transform>("Transform", false, |w, e| {
                get(w, e).map(ComponentData::Transform)
            }),
            ComponentInfo::of::<Camera>("Camera", true, |w, e| {
                get(w, e).map(ComponentData::Camera)
            }),
            ComponentInfo::of::<Light>("Light", true, |w, e| get(w, e).map(ComponentData::Light)),
            ComponentInfo::of::<MeshRenderer>("Mesh Renderer", true, |w, e| {
                get(w, e).map(ComponentData::MeshRenderer)
            }),
            ComponentInfo::of::<Scripts>("Script", true, |w, e| {
                get(w, e).map(ComponentData::Scripts)
            }),
            ComponentInfo::of::<CameraTarget>("Camera Target", true, |w, e| {
                get(w, e).map(ComponentData::CameraTarget)
            }),
            ComponentInfo::of::<Volume>("Volume", true, |w, e| {
                get(w, e).map(ComponentData::Volume)
            }),
            ComponentInfo::of::<ReflectionProbe>("Reflection Probe", true, |w, e| {
                get(w, e).map(ComponentData::ReflectionProbe)
            }),
            ComponentInfo::of::<PlanarReflection>("Planar Reflection", true, |w, e| {
                get(w, e).map(ComponentData::PlanarReflection)
            }),
            ComponentInfo::of::<LightProbeGroup>("Light Probe Group", true, |w, e| {
                get(w, e).map(ComponentData::LightProbeGroup)
            }),
            ComponentInfo::of::<WindZone>("Wind Zone", true, |w, e| {
                get(w, e).map(ComponentData::WindZone)
            }),
            ComponentInfo::of::<OcclusionArea>("Occlusion Area", true, |w, e| {
                get(w, e).map(ComponentData::OcclusionArea)
            }),
            ComponentInfo::of::<RealtimeGiVolume>("Realtime GI Volume", true, |w, e| {
                get(w, e).map(ComponentData::RealtimeGiVolume)
            }),
            ComponentInfo::of::<LodGroup>("LOD Group", true, |w, e| {
                get(w, e).map(ComponentData::LodGroup)
            }),
            ComponentInfo::of::<RigidBody>("Rigid Body", true, |w, e| {
                get(w, e).map(ComponentData::RigidBody)
            }),
            ComponentInfo::of::<Collider>("Collider", true, |w, e| {
                get(w, e).map(ComponentData::Collider)
            }),
            ComponentInfo::of::<CharacterController>("Character Controller", true, |w, e| {
                get(w, e).map(ComponentData::CharacterController)
            }),
            ComponentInfo::of::<Joint>("Joint", true, |w, e| get(w, e).map(ComponentData::Joint)),
            ComponentInfo::of::<AudioSource>("Audio Source", true, |w, e| {
                get(w, e).map(ComponentData::AudioSource)
            }),
            ComponentInfo::of::<AudioListener>("Audio Listener", true, |w, e| {
                get(w, e).map(ComponentData::AudioListener)
            }),
            ComponentInfo::of::<ReverbZone>("Reverb Zone", true, |w, e| {
                get(w, e).map(ComponentData::ReverbZone)
            }),
            ComponentInfo::of::<Canvas>("Canvas", true, |w, e| {
                get(w, e).map(ComponentData::Canvas)
            }),
            ComponentInfo::of::<UiRect>("UI Rect", true, |w, e| {
                get(w, e).map(ComponentData::UiRect)
            }),
            ComponentInfo::of::<UiImage>("UI Image", true, |w, e| {
                get(w, e).map(ComponentData::UiImage)
            }),
            ComponentInfo::of::<UiText>("UI Text", true, |w, e| {
                get(w, e).map(ComponentData::UiText)
            }),
            ComponentInfo::of::<UiEffects>("UI Effects", true, |w, e| {
                get(w, e).map(ComponentData::UiEffects)
            }),
            ComponentInfo::of::<Text3D>("3D Text", true, |w, e| {
                get(w, e).map(ComponentData::Text3D)
            }),
            ComponentInfo::of::<UiButton>("UI Button", true, |w, e| {
                get(w, e).map(ComponentData::UiButton)
            }),
            ComponentInfo::of::<UiToggle>("UI Toggle", true, |w, e| {
                get(w, e).map(ComponentData::UiToggle)
            }),
            ComponentInfo::of::<UiSlider>("UI Slider", true, |w, e| {
                get(w, e).map(ComponentData::UiSlider)
            }),
            ComponentInfo::of::<UiInputField>("UI Input Field", true, |w, e| {
                get(w, e).map(ComponentData::UiInputField)
            }),
            ComponentInfo::of::<UiLayout>("UI Layout", true, |w, e| {
                get(w, e).map(ComponentData::UiLayout)
            }),
            ComponentInfo::of::<UiGroup>("UI Group", true, |w, e| {
                get(w, e).map(ComponentData::UiGroup)
            }),
            ComponentInfo::of::<UiDropdown>("UI Dropdown", true, |w, e| {
                get(w, e).map(|c| ComponentData::UiDropdown(Box::new(c)))
            }),
            ComponentInfo::of::<UiScroll>("UI Scroll", true, |w, e| {
                get(w, e).map(ComponentData::UiScroll)
            }),
            ComponentInfo::of::<UiMask>("UI Mask", true, |w, e| {
                get(w, e).map(ComponentData::UiMask)
            }),
            ComponentInfo::of::<UiLine>("UI Line", true, |w, e| {
                get(w, e).map(|c| ComponentData::UiLine(Box::new(c)))
            }),
            ComponentInfo::of::<Terrain>("Terrain", true, |w, e| {
                get(w, e).map(ComponentData::Terrain)
            }),
            ComponentInfo::of::<Animation>("Animation", true, |w, e| {
                get(w, e).map(ComponentData::Animation)
            }),
            ComponentInfo::of::<Animator>("Animator", true, |w, e| {
                get(w, e).map(ComponentData::Animator)
            }),
            ComponentInfo::of::<Skin>("Skin", true, |w, e| get(w, e).map(ComponentData::Skin)),
            ComponentInfo::of::<BlendShapes>("Blend Shapes", true, |w, e| {
                get(w, e).map(ComponentData::BlendShapes)
            }),
            ComponentInfo::of::<VertexCache>("Vertex Cache", true, |w, e| {
                get(w, e).map(ComponentData::VertexCache)
            }),
            ComponentInfo::of::<SurfaceAttachment>("Surface Attachment", true, |w, e| {
                get(w, e).map(ComponentData::SurfaceAttachment)
            }),
            ComponentInfo::of::<Cloth>("Cloth", true, |w, e| {
                get(w, e).map(|c| ComponentData::Cloth(Box::new(c)))
            }),
            ComponentInfo::of::<TwoBoneIk>("Two Bone IK", true, |w, e| {
                get(w, e).map(ComponentData::TwoBoneIk)
            }),
            ComponentInfo::of::<LookAt>("Look At", true, |w, e| {
                get(w, e).map(ComponentData::LookAt)
            }),
            ComponentInfo::of::<ParticleSystem>("Particle System", true, |w, e| {
                get(w, e).map(|c| ComponentData::ParticleSystem(Box::new(c)))
            }),
            ComponentInfo::of::<Decal>("Decal", true, |w, e| get(w, e).map(ComponentData::Decal)),
            ComponentInfo::of::<WheelCollider>("Wheel Collider", true, |w, e| {
                get(w, e).map(ComponentData::WheelCollider)
            }),
            ComponentInfo::of::<AntiRollBar>("Anti-Roll Bar", true, |w, e| {
                get(w, e).map(ComponentData::AntiRollBar)
            }),
            ComponentInfo::of::<NavAgent>("Nav Agent", true, |w, e| {
                get(w, e).map(ComponentData::NavAgent)
            }),
            ComponentInfo::of::<NavArea>("Nav Area", true, |w, e| {
                get(w, e).map(ComponentData::NavArea)
            }),
            ComponentInfo::of::<NavLink>("Nav Link", true, |w, e| {
                get(w, e).map(ComponentData::NavLink)
            }),
            ComponentInfo::of::<NavObstacle>("Nav Obstacle", true, |w, e| {
                get(w, e).map(ComponentData::NavObstacle)
            }),
            ComponentInfo::of::<Spline>("Spline", true, |w, e| {
                get(w, e).map(|c| ComponentData::Spline(Box::new(c)))
            }),
            ComponentInfo::of::<SplineMesh>("Spline Mesh", true, |w, e| {
                get(w, e).map(|c| ComponentData::SplineMesh(Box::new(c)))
            }),
            ComponentInfo::of::<LineRenderer>("Line Renderer", true, |w, e| {
                get(w, e).map(|c| ComponentData::LineRenderer(Box::new(c)))
            }),
            ComponentInfo::of::<TrailRenderer>("Trail Renderer", true, |w, e| {
                get(w, e).map(|c| ComponentData::TrailRenderer(Box::new(c)))
            }),
            ComponentInfo {
                hidden: true,
                ..ComponentInfo::of::<PrefabLink>("Prefab Link", true, |w, e| {
                    get(w, e).map(ComponentData::PrefabLink)
                })
            },
            ComponentInfo {
                hidden: true,
                ..ComponentInfo::of::<ComponentOrder>("Component Order", true, |w, e| {
                    get(w, e).map(ComponentData::ComponentOrder)
                })
            },
        ]
    })
}

/// The components the Inspector shows for `e`, in its order: Transform, then as its
/// [`ComponentOrder`] says, then the rest in the registry's order. Scripts are shown apart.
pub fn ordered(world: &World, e: Entity) -> Vec<&'static ComponentInfo> {
    let order: Vec<String> = world
        .get::<&ComponentOrder>(e)
        .map(|o| o.names.clone())
        .unwrap_or_default();
    let mut shown: Vec<(usize, &'static ComponentInfo)> = components()
        .iter()
        .enumerate()
        .filter(|(_, c)| !c.hidden && c.name != "Script" && c.has(world, e))
        .map(|(i, c)| {
            let key = if c.name == "Transform" {
                0
            } else {
                match order.iter().position(|n| n == c.name) {
                    Some(p) => 1 + p,
                    None => 1 + order.len() + i,
                }
            };
            (key, c)
        })
        .collect();
    shown.sort_by_key(|(k, _)| *k);
    shown.into_iter().map(|(_, c)| c).collect()
}

/// Moves component `name` of `e` one place up (`-1`) or down (`1`) in the Inspector's order
/// (Transform stays first). False when it can't go further.
pub fn move_component(world: &mut World, e: Entity, name: &str, by: i32) -> bool {
    let mut names: Vec<&str> = ordered(world, e)
        .into_iter()
        .map(|c| c.name)
        .filter(|n| *n != "Transform")
        .collect();
    let Some(i) = names.iter().position(|n| *n == name) else {
        return false;
    };
    let j = i as i64 + i64::from(by);
    if j < 0 || j >= names.len() as i64 {
        return false;
    }
    names.swap(i, j as usize);
    let order = ComponentOrder {
        names: names.into_iter().map(str::to_owned).collect(),
    };
    let _ = world.insert_one(e, order);
    true
}

/// Moves component `name` of `e` just before component `before` in the Inspector's order (last
/// when `before` is none or isn't there). Transform stays first.
pub fn move_component_before(world: &mut World, e: Entity, name: &str, before: Option<&str>) {
    let mut names: Vec<&str> = ordered(world, e)
        .into_iter()
        .map(|c| c.name)
        .filter(|n| *n != "Transform" && *n != name)
        .collect();
    if ordered(world, e).iter().all(|c| c.name != name) {
        return;
    }
    let at = before
        .and_then(|b| names.iter().position(|n| *n == b))
        .unwrap_or(names.len());
    names.insert(at, name);
    let order = ComponentOrder {
        names: names.into_iter().map(str::to_owned).collect(),
    };
    let _ = world.insert_one(e, order);
}

/// Puts component `name` of `e` last in the Inspector's order: where a component just added
/// goes.
pub fn put_last(world: &mut World, e: Entity, name: &str) {
    let mut names: Vec<String> = ordered(world, e)
        .into_iter()
        .map(|c| c.name)
        .filter(|n| *n != "Transform" && *n != name)
        .map(str::to_owned)
        .collect();
    names.push(name.to_owned());
    let _ = world.insert_one(e, ComponentOrder { names });
}

/// The registered component named `name`.
pub fn component(name: &str) -> Option<&'static ComponentInfo> {
    components().iter().find(|c| c.name == name)
}

/// A component by its name as shown (`Mesh Renderer`, `Script`) or as a scene's file writes
/// it (`MeshRenderer`, `Scripts`), whatever the case: what the command line takes.
pub fn component_named(name: &str) -> Option<&'static ComponentInfo> {
    let plain = |s: &str| -> String {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let want = plain(name);
    component(name).or_else(|| {
        components()
            .iter()
            .find(|c| plain(c.name) == want || plain(c.type_name) == want)
    })
}

/// Calls `f` on every reference to an entity inside `value` (its fields, their fields, lists,
/// options and script values, however deep): what has to follow entities given new ids, as
/// copies, prefabs and their instances are. Every component's are found this way, so a new
/// one holding an `EntityId` needs nothing of its own. Lists of plain values (a terrain's
/// heights) are skipped whole.
pub fn entity_refs_mut(value: &mut dyn PartialReflect, f: &mut dyn FnMut(&mut EntityId)) {
    if let Some(id) = value.try_downcast_mut::<EntityId>() {
        f(id);
        return;
    }
    let plain = |v: Option<&dyn PartialReflect>| {
        v.is_some_and(|v| matches!(v.reflect_ref(), ReflectRef::Opaque(_)))
    };
    match value.reflect_mut() {
        ReflectMut::Struct(s) => {
            for i in 0..s.field_len() {
                if let Some(v) = s.field_at_mut(i) {
                    entity_refs_mut(v, f);
                }
            }
        }
        ReflectMut::TupleStruct(s) => {
            for i in 0..s.field_len() {
                if let Some(v) = s.field_mut(i) {
                    entity_refs_mut(v, f);
                }
            }
        }
        ReflectMut::Tuple(t) => {
            for i in 0..t.field_len() {
                if let Some(v) = t.field_mut(i) {
                    entity_refs_mut(v, f);
                }
            }
        }
        ReflectMut::List(l) => {
            if !plain(l.get(0)) {
                for i in 0..l.len() {
                    if let Some(v) = l.get_mut(i) {
                        entity_refs_mut(v, f);
                    }
                }
            }
        }
        ReflectMut::Array(a) => {
            if !plain(a.get(0)) {
                for i in 0..a.len() {
                    if let Some(v) = a.get_mut(i) {
                        entity_refs_mut(v, f);
                    }
                }
            }
        }
        ReflectMut::Enum(e) => {
            for i in 0..e.field_len() {
                if let Some(v) = e.field_at_mut(i) {
                    entity_refs_mut(v, f);
                }
            }
        }
        _ => {}
    }
}

/// Calls `f` on every reference to another entity the components of `e` hold (see
/// [`entity_refs_mut`]); prefab links' ids are their prefab's own, and left alone.
pub fn entity_refs_in(world: &World, e: Entity, f: &mut dyn FnMut(&mut EntityId)) {
    for info in components() {
        if info.type_name != "PrefabLink" {
            info.edit(world, e, &mut |c| {
                entity_refs_mut(c.as_partial_reflect_mut(), f)
            });
        }
    }
}

/// The paths of the leaf fields that differ between two values of a type (`position.x`),
/// each after `prefix`: what an edit touched, or what a prefab instance overrides.
pub fn changed_paths(
    a: &dyn bevy_reflect::PartialReflect,
    b: &dyn bevy_reflect::PartialReflect,
    prefix: &str,
    out: &mut Vec<String>,
) {
    use bevy_reflect::ReflectRef;
    if let (ReflectRef::Struct(sa), ReflectRef::Struct(sb)) = (a.reflect_ref(), b.reflect_ref()) {
        for i in 0..sb.field_len() {
            let (Some(name), Some(fb)) = (sb.name_at(i), sb.field_at(i)) else {
                continue;
            };
            let Some(fa) = sa.field(name) else {
                continue;
            };
            let sub = if prefix.is_empty() {
                name.to_owned()
            } else {
                format!("{prefix}.{name}")
            };
            changed_paths(fa, fb, &sub, out);
        }
    } else if a.reflect_partial_eq(b) != Some(true) && !prefix.is_empty() {
        out.push(prefix.to_owned());
    }
}

/// Copies the fields at `paths` from `src` into `dst` (values of the same type).
pub fn apply_paths(dst: &mut dyn Reflect, src: &dyn Reflect, paths: &[&str]) {
    use bevy_reflect::GetPath;
    for path in paths {
        if let (Ok(s), Ok(d)) = (src.reflect_path(*path), dst.reflect_path_mut(*path)) {
            let _ = d.try_apply(s);
        }
    }
}

#[cfg(test)]
mod order_tests {
    use super::*;
    use crate::Scene;

    /// The command line names components as a scene's file writes them or as they're shown.
    #[test]
    fn components_are_found_by_either_name() {
        for (name, shown) in [
            ("Scripts", "Script"),
            ("Script", "Script"),
            ("MeshRenderer", "Mesh Renderer"),
            ("mesh renderer", "Mesh Renderer"),
            ("LodGroup", "LOD Group"),
            ("AntiRollBar", "Anti-Roll Bar"),
        ] {
            assert_eq!(component_named(name).map(|c| c.name), Some(shown), "{name}");
        }
        assert!(component_named("Nothing").is_none());
        assert_eq!(
            component("Scripts").map(|c| c.name),
            None,
            "the shown name only"
        );
    }

    #[test]
    fn components_keep_the_order_they_are_given() {
        let mut scene = Scene::new("t");
        let e = scene.spawn("E", None);
        scene.insert(e, Collider::default());
        scene.insert(e, Light::default());
        scene.insert(e, MeshRenderer::default());
        let names = |scene: &Scene| -> Vec<&str> {
            ordered(scene.world(), e)
                .into_iter()
                .map(|c| c.name)
                .collect()
        };
        // At first, the registry's order.
        assert_eq!(
            names(&scene),
            ["Transform", "Light", "Mesh Renderer", "Collider"]
        );
        assert!(move_component(scene.world_mut(), e, "Collider", -1));
        assert_eq!(
            names(&scene),
            ["Transform", "Light", "Collider", "Mesh Renderer"]
        );
        assert!(
            !move_component(scene.world_mut(), e, "Light", -1),
            "Transform stays first"
        );
        assert!(
            !move_component(scene.world_mut(), e, "Mesh Renderer", 1),
            "already last"
        );
        // A component added goes last.
        scene.insert(e, Camera::default());
        put_last(scene.world_mut(), e, "Camera");
        assert_eq!(
            names(&scene),
            ["Transform", "Light", "Collider", "Mesh Renderer", "Camera"]
        );
        // Dragged: before another, or last; Transform never moves, nor anything before it.
        move_component_before(scene.world_mut(), e, "Camera", Some("Light"));
        assert_eq!(
            names(&scene),
            ["Transform", "Camera", "Light", "Collider", "Mesh Renderer"]
        );
        move_component_before(scene.world_mut(), e, "Camera", None);
        move_component_before(scene.world_mut(), e, "Light", Some("Transform"));
        assert_eq!(
            names(&scene),
            ["Transform", "Collider", "Mesh Renderer", "Camera", "Light"]
        );
        move_component_before(scene.world_mut(), e, "Camera", None);
        move_component_before(scene.world_mut(), e, "Light", Some("Collider"));
        assert_eq!(
            names(&scene),
            ["Transform", "Light", "Collider", "Mesh Renderer", "Camera"]
        );
        // The order is saved with the scene.
        let Ok(text) = scene.to_ron() else {
            unreachable!()
        };
        let Ok(back) = Scene::from_ron("t", &text) else {
            unreachable!()
        };
        let Some(e2) = back.find("E") else {
            unreachable!()
        };
        let back_names: Vec<&str> = ordered(back.world(), e2)
            .into_iter()
            .map(|c| c.name)
            .collect();
        assert_eq!(
            back_names,
            ["Transform", "Light", "Collider", "Mesh Renderer", "Camera"]
        );
    }
}
