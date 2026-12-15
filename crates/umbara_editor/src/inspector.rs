//! The Inspector panel: the selected entity's name and its components, each drawn from its
//! reflection data. A new component type shows up here without any inspector code; only
//! field types need a widget (numbers, booleans, vectors, rotations, colours, enums, text and
//! asset references). Scripts get a section each, with the fields their file declares: plain
//! values, and declared ones (`Entity()`, `Prefab()`, `Color()`, `Range()`, `Enum()`, `List()`,
//! `Field(…, { header, tooltip })`).
//!
//! With several entities selected it shows the components they all have, as the active one
//! has them; a field changed there changes in all of them (just that field: moving one X
//! leaves their Y and Z alone, and an element added to or removed from a list is just that
//! element added or removed). A component's `enabled`
//! field is the checkbox in its title bar, and the entity's active state the one before its
//! name. An entity of a prefab instance shows its prefab, and what it overrides in bold.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use bevy_reflect::enums::{DynamicEnum, DynamicVariant};
use bevy_reflect::{GetPath, PartialReflect, Reflect, ReflectMut, ReflectRef, TypeInfo};
use egui::{Color32, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};
use glam::{EulerRot, Quat, Vec3};
use umbara_assets::{AssetCache, AssetDb, AssetKind};
use umbara_scene::components::{
    AudioClipRef, BUILTIN_MESHES, Color, EntityId, MaterialRef, MeshRef, PhysicsMaterialRef,
    PostProfileRef, PrefabLink, ProbeRef, RenderTextureRef, ScriptRef, ScriptSlot, ScriptValue,
    Scripts, TextAlign, TextVAlign, TextureRef,
};
use umbara_scene::registry::{self, ComponentData, ComponentInfo, changed_paths};
use umbara_scene::{Entity, Scene};
use umbara_script::{FieldInfo, FieldKind};

use crate::hierarchy::{self, EntityDrag};
use crate::icons;
use crate::project_browser::AssetDrag;
use crate::selection::Selection;
use crate::theme::{self, Tokens};
use crate::widgets::{self, field_label};

/// A script's fields, or why they couldn't be read.
type Fields = Result<Vec<FieldInfo>, String>;

/// The fields each script file declares, read again when the file changes.
#[derive(Default)]
pub struct ScriptFields {
    cache: HashMap<PathBuf, (Option<SystemTime>, Fields)>,
    functions: HashMap<PathBuf, (Option<SystemTime>, Vec<String>)>,
    /// When each file's date was last looked at: asking the file system every frame, for
    /// every script shown, costs more than the rest of the Inspector.
    looked: HashMap<PathBuf, (std::time::Instant, Option<SystemTime>)>,
    /// Scripts loaded to draw their graphs, while their files stay the same.
    previews: HashMap<
        PathBuf,
        (
            Option<SystemTime>,
            Result<umbara_script::ScriptPreview, String>,
        ),
    >,
    /// Each graph as last drawn, and from what (its script's date and the values).
    graphs: HashMap<(PathBuf, String), (u64, Result<umbara_script::Graph, String>)>,
}

impl ScriptFields {
    /// When `path` was last changed, as the file system said within the last half second.
    fn modified(&mut self, path: &Path) -> Option<SystemTime> {
        let now = std::time::Instant::now();
        if let Some((at, m)) = self.looked.get(path)
            && now.duration_since(*at) < std::time::Duration::from_millis(500)
        {
            return *m;
        }
        let m = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        self.looked.insert(path.to_owned(), (now, m));
        m
    }

    pub fn get(&mut self, path: &Path) -> &Fields {
        let modified = self.modified(path);
        let stale = self.cache.get(path).is_none_or(|(m, _)| *m != modified);
        if stale {
            self.cache.insert(
                path.to_owned(),
                (modified, umbara_script::script_fields(path)),
            );
        }
        static NONE: Fields = Ok(Vec::new());
        self.cache.get(path).map_or(&NONE, |(_, r)| r)
    }

    /// The graph field `field` of the script at `path` draws from `values`: drawn again only
    /// when the file or the values change.
    pub fn graph(
        &mut self,
        path: &Path,
        field: &str,
        values: &[(String, ScriptValue)],
    ) -> Result<umbara_script::Graph, String> {
        use std::hash::{Hash, Hasher};
        let modified = self.modified(path);
        let mut h = std::collections::hash_map::DefaultHasher::new();
        modified.hash(&mut h);
        format!("{values:?}").hash(&mut h);
        let key = h.finish();
        let at = (path.to_owned(), field.to_owned());
        if let Some((k, g)) = self.graphs.get(&at)
            && *k == key
        {
            return g.clone();
        }
        let stale = self.previews.get(path).is_none_or(|(m, _)| *m != modified);
        if stale {
            self.previews.insert(
                path.to_owned(),
                (modified, umbara_script::ScriptPreview::load(path)),
            );
        }
        let g = match self.previews.get(path) {
            Some((_, Ok(p))) => p.graph(field, values),
            Some((_, Err(e))) => Err(e.clone()),
            None => Err("not loaded".to_owned()),
        };
        self.graphs.insert(at, (key, g.clone()));
        g
    }

    /// The functions of a script an interface event can call (none if it doesn't load).
    pub fn functions(&mut self, path: &Path) -> &[String] {
        let modified = self.modified(path);
        let stale = self.functions.get(path).is_none_or(|(m, _)| *m != modified);
        if stale {
            let found = umbara_script::script_functions(path).unwrap_or_default();
            self.functions.insert(path.to_owned(), (modified, found));
        }
        self.functions.get(path).map_or(&[], |(_, f)| f.as_slice())
    }
}

/// A script on an entity, for the function an event calls: its GUID, its name and its
/// functions.
pub struct ScriptFunctions {
    pub guid: String,
    pub name: String,
    pub functions: Vec<String>,
}

/// What the event lists of the entity inspected can call: its id, and the scripts of the
/// entities they (or it) point at.
#[derive(Default)]
pub struct EventScripts {
    pub inspected: EntityId,
    pub scripts: HashMap<EntityId, Vec<ScriptFunctions>>,
}

impl EventScripts {
    /// For entity `e`: its own scripts and those of the entities its events call.
    fn of(scene: &Scene, e: Entity, db: &AssetDb, fields: &mut ScriptFields) -> EventScripts {
        use umbara_scene::components::{UiButton, UiDropdown, UiInputField, UiSlider, UiToggle};
        let me = scene.id(e);
        let mut targets = vec![me];
        let mut lists: Vec<Vec<umbara_scene::components::EventCall>> = Vec::new();
        lists.extend(scene.get::<UiButton>(e).map(|c| c.on_click));
        lists.extend(scene.get::<UiToggle>(e).map(|c| c.on_value_changed));
        lists.extend(scene.get::<UiSlider>(e).map(|c| c.on_value_changed));
        lists.extend(scene.get::<UiDropdown>(e).map(|c| c.on_value_changed));
        if let Some(c) = scene.get::<UiInputField>(e) {
            lists.push(c.on_value_changed);
            lists.push(c.on_submit);
        }
        for c in lists.iter().flatten() {
            if c.target.0 != 0 && !targets.contains(&c.target) {
                targets.push(c.target);
            }
        }
        let mut scripts = HashMap::new();
        for id in targets {
            let Some(t) = scene.entity(id) else {
                continue;
            };
            let mut found = Vec::new();
            for slot in scene.get::<Scripts>(t).map(|s| s.slots).unwrap_or_default() {
                let guid = slot.script.guid().to_owned();
                let Some(path) = db.path(&guid).map(Path::to_owned) else {
                    continue;
                };
                let name = path
                    .file_stem()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if found.iter().any(|f: &ScriptFunctions| f.guid == guid) {
                    continue;
                }
                found.push(ScriptFunctions {
                    guid,
                    name,
                    functions: fields.functions(&path).to_vec(),
                });
            }
            scripts.insert(id, found);
        }
        EventScripts {
            inspected: me,
            scripts,
        }
    }
}

/// What the inspector needs besides the scene: the project's assets, and the copied
/// component.
pub struct Context<'a> {
    pub db: &'a AssetDb,
    pub cache: &'a mut AssetCache,
    pub scripts: &'a mut ScriptFields,
    pub clipboard: &'a mut Option<ComponentData>,
    /// The project's tags and layer names, for the Tag and Layer dropdowns.
    pub tags: &'a umbara_scene::tags::TagsAndLayers,
    /// The light layers' names, with Light Layers on in the graphics settings (empty: off,
    /// renderers' and lights' Light Layers hidden).
    pub light_layers: Vec<String>,
    /// The scene's entities, for entity fields (a joint's other body).
    pub entities: std::sync::Arc<Vec<EntityOption>>,
    /// The GPU and the project's graphics, for material thumbnails (none: no thumbnails).
    pub gpu: Option<(
        &'a mut crate::viewport::Gpu,
        umbara_scene::settings::GraphicsSettings,
    )>,
    /// What a widget deep in a field asked for (a picker's Show in Project), for the editor.
    pub pending: Option<Action>,
    /// The fields (paths, `position.x`) where the entities selected differ, and where in the
    /// component the fields shown now are (`noise.`): they show "—".
    pub mixed: Vec<String>,
    pub prefix: String,
    /// Asset files about to be written, with what they held: for undo.
    pub file_edits: Vec<(std::path::PathBuf, Option<Vec<u8>>)>,
    /// What the interface events of the entity inspected can call.
    pub events: EventScripts,
    /// The Scene view's camera (an LOD group's bar marks how tall it sees the object).
    pub view_camera: Option<crate::lod_bar::ViewCamera>,
    /// Rotations edited this frame (their paths, `rotation`), and the angles typed (degrees,
    /// those of the axes changed): the rest of the selection gets those axes only.
    pub euler_edits: Vec<(String, [Option<f32>; 3])>,
}

impl Context<'_> {
    /// Writes an asset's file, noting what it held first (so the edit can be undone).
    pub fn write_asset(&mut self, path: &std::path::Path, text: &str) -> std::io::Result<()> {
        if !self.file_edits.iter().any(|(p, _)| p == path) {
            self.file_edits
                .push((path.to_owned(), std::fs::read(path).ok()));
        }
        umbara_assets::write_atomic(path, text)
    }
}

/// An entity an entity field can point at: its name, where it is, what it has.
pub struct EntityOption {
    pub id: EntityId,
    pub name: String,
    /// Its parents' names, `Car/Body`: where it is in the Hierarchy.
    pub parents: String,
    /// Its components' and scripts' names, folded ([`fold`]): for fields that require some.
    /// Only looked at while a field needs them (its chooser open, an entity dragged).
    pub kinds: Vec<String>,
}

/// A component's or script's name as fields compare them: `Mesh Renderer`, `mesh_renderer`
/// and `MeshRenderer` alike.
pub(crate) fn fold(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Whether an entity has everything a field requires.
pub(crate) fn has_all(o: &EntityOption, requires: &[String]) -> bool {
    requires.iter().all(|r| o.kinds.contains(&fold(r)))
}

/// The scene's entities, in Hierarchy order, for entity fields; with their parents and what
/// each has when `full` (a look up their hierarchy and at their components: only while a
/// chooser is open or an entity is dragged; otherwise a field only shows its target's name).
pub(crate) fn entity_options(scene: &Scene, db: &AssetDb, full: bool) -> Vec<EntityOption> {
    let kinds = full;
    scene
        .walk()
        .into_iter()
        .map(|e| {
            let mut up = Vec::new();
            let mut p = scene.parent(e).filter(|_| full);
            while let Some(x) = p {
                up.push(scene.name(x));
                p = scene.parent(x);
            }
            up.reverse();
            let mut has = Vec::new();
            if kinds {
                for info in registry::components() {
                    if !info.hidden && info.has(scene.world(), e) {
                        has.push(fold(info.name));
                    }
                }
                for slot in scene.get::<Scripts>(e).map(|s| s.slots).unwrap_or_default() {
                    if let Some(stem) = db.path(slot.script.guid()).and_then(Path::file_stem) {
                        has.push(fold(&stem.to_string_lossy()));
                    }
                }
            }
            EntityOption {
                id: scene.id(e),
                name: scene.name(e),
                parents: up.join("/"),
                kinds: has,
            }
        })
        .collect()
}

/// [`entity_options`], kept for half a second (or until the scene, or how many entities it
/// has, changes) unless what each has is wanted: made again every frame, the list of a scene
/// of thousands took most of the Inspector's time.
fn cached_entity_options(
    ui: &Ui,
    scene: &Scene,
    db: &AssetDb,
    full: bool,
) -> std::sync::Arc<Vec<EntityOption>> {
    #[derive(Clone)]
    struct Cached {
        at: f64,
        scene: String,
        count: u32,
        list: std::sync::Arc<Vec<EntityOption>>,
    }
    let id = egui::Id::new("inspector-entity-options");
    let now = ui.input(|i| i.time);
    let count = scene.world().len();
    if !full
        && let Some(c) = ui.data(|d| d.get_temp::<Cached>(id))
        && c.count == count
        && c.scene == scene.name
        && now - c.at < 0.5
    {
        return c.list;
    }
    let list = std::sync::Arc::new(entity_options(scene, db, full));
    if !full {
        ui.data_mut(|d| {
            d.insert_temp(
                id,
                Cached {
                    at: now,
                    scene: scene.name.clone(),
                    count,
                    list: list.clone(),
                },
            );
        });
    }
    list
}

/// Where an open entity chooser says, for the next frame, that it needs what entities have.
fn kinds_wanted_id() -> egui::Id {
    egui::Id::new("entity-chooser-kinds")
}

/// What the inspector asks the editor to do.
pub enum Action {
    /// Something went wrong: for the console.
    Error(String),
    /// Open a prefab in prefab mode.
    OpenPrefab(String),
    /// Project Settings, where tags and layers are named.
    EditTagsAndLayers,
    /// A script's Edit button: open it in the script editor.
    OpenScript(std::path::PathBuf),
    /// A shader graph's Edit button.
    OpenShaderGraph(std::path::PathBuf),
    /// An animator controller's Open in Animator: its tab.
    OpenAnimator(std::path::PathBuf),
    /// Show an asset in the Project panel.
    Ping(String),
    /// Show a file in the system's file manager (Explorer, Finder), selected.
    Reveal(std::path::PathBuf),
    /// Show an entity in the Hierarchy (flashing), without selecting it.
    PingEntity(EntityId),
    /// The instance whose top this is: its overrides into the prefab, or back to it.
    Apply(Entity),
    Revert(Entity),
    /// One override of an entity, by path.
    RevertOverride(Entity, String),
    /// One override of an entity into its prefab, by path.
    ApplyOverride(Entity, String),
    Unpack(Entity),
    /// A model's material (`GUID#matN`) into a material asset of its own, given to the
    /// renderers that use it.
    ExtractMaterial(String),
    /// Bake the scene's reflection probes (Lighting > Bake Reflection Probes).
    BakeReflectionProbes,
    /// A terrain without data: new data for it.
    CreateTerrainData(Entity),
    /// A terrain beside this one (which side: x, z), its ground carrying on.
    TerrainNeighbour(Entity, i32, i32),
    /// A terrain's heights from a heightmap the user picks.
    ImportHeightmap(Entity),
}

fn component_icon(name: &str) -> &'static str {
    match name {
        "Transform" => "move",
        "Camera" => "video",
        "Light" => "sun",
        "Mesh Renderer" => "box",
        "Volume" => "sliders-horizontal",
        "Reflection Probe" => "globe",
        "Occlusion Area" => "eye-off",
        "Light Probe Group" => "grid-3x3",
        "Realtime GI Volume" => "sparkles",
        "Wind Zone" => "activity",
        "Planar Reflection" => "scan",
        "Spline" | "Spline Mesh" => "move",
        "Camera Target" => "monitor",
        "Audio Source" | "Audio Listener" => "music",
        "Reverb Zone" => "waves",
        "Animation" => "clapperboard",
        "Animator" => "list-tree",
        "Two Bone IK" => "hand",
        "Look At" => "eye",
        "Particle System" => "palette",
        "Decal" => "image",
        "Line Renderer" | "Trail Renderer" | "UI Line" => "activity",
        "3D Text" => "type",
        "Terrain" => "mountain",
        "UI Effects" => "sparkles",
        "Nav Agent" | "Nav Area" | "Nav Link" | "Nav Obstacle" => "route",
        _ => "file-code",
    }
}

#[derive(Clone, Copy)]
pub(crate) enum SectionAction {
    Reset,
    Remove,
    /// Open the script's file in the system's editor.
    Edit,
    Copy,
    PasteValues,
    MoveUp,
    MoveDown,
}

/// The Static checkbox (every promise or none) and its menu (each one, and handing them to
/// the children), for all of `all` (`e` shows its values). Bold when a prefab instance
/// overrides them. Laid out right to left (the menu first, at the row's end), so what comes
/// before it takes what's left.
fn static_flags(
    ui: &mut Ui,
    scene: &mut Scene,
    e: Entity,
    all: &[Entity],
    overrides: &[String],
    row_h: f32,
) {
    use umbara_scene::components::StaticFlags;
    let flags = scene.statics(e);
    let mut set: Option<StaticFlags> = None;
    let summary = match (
        flags.batching,
        flags.occluder,
        flags.occludee,
        flags.lightmap,
    ) {
        (false, false, false, false) => "Nothing",
        (true, true, true, true) => "Everything",
        (true, false, false, false) => "Batching",
        (false, true, false, false) => "Occluder",
        (false, false, true, false) => "Occludee",
        (false, false, false, true) => "Lightmap",
        _ => "Mixed",
    };
    let mut children = false;
    // An arrow, not a full dropdown: the flags' names are in its menu (and its tooltip).
    let arrow = crate::icons::small_button(ui, "chevron-down", &format!("Static: {summary}"));
    widgets::dropdown(&arrow).show(|ui| {
        ui.set_min_width(200.0);
        /// A flag: its name, what it does, where it is.
        type Flag = (
            &'static str,
            &'static str,
            fn(&mut StaticFlags) -> &mut bool,
        );
        let items: [Flag; 4] = [
            (
                "Batching",
                "Its mesh is merged with its neighbours' that share its material when \
                     the game starts: far fewer things to draw",
                |f| &mut f.batching,
            ),
            (
                "Occluder",
                "It hides what's behind it, for baked occlusion culling",
                |f| &mut f.occluder,
            ),
            (
                "Occludee",
                "Baked occlusion culling leaves it out where it can't be seen from",
                |f| &mut f.occludee,
            ),
            (
                "Lightmap",
                "Its surfaces get a lightmap (Lighting > Bake Lightmaps): the light that \
                     bounced round the scene onto it, baked",
                |f| &mut f.lightmap,
            ),
        ];
        for (name, tip, field) in items {
            let mut f = flags;
            if widgets::dropdown_check(ui, field(&mut f), name)
                .on_hover_text(tip)
                .changed()
            {
                set = Some(f);
            }
        }
        ui.separator();
        if widgets::dropdown_item(ui, false, "Nothing").clicked() {
            set = Some(StaticFlags::default());
        }
        if widgets::dropdown_item(ui, false, "Everything").clicked() {
            set = Some(StaticFlags::ALL);
        }
        ui.separator();
        if widgets::dropdown_item(ui, false, "Apply to Children")
            .on_hover_text("Gives everything under it these flags")
            .clicked()
        {
            children = true;
        }
    });
    let text = RichText::new("Static").size(12.0);
    ui.label(if overrides.iter().any(|o| o == "static") {
        text.font(theme::semibold(12.0))
    } else {
        text
    });
    let mut on = flags.any();
    if widgets::checkbox(ui, &mut on, row_h)
        .on_hover_text(
            "Static: it doesn't move or change while the game runs, so the engine prepares it \
             once (batching its mesh with its neighbours', occlusion culling). Each in the menu",
        )
        .changed()
    {
        set = Some(if on {
            StaticFlags::ALL
        } else {
            StaticFlags::default()
        });
    }
    if let Some(f) = set {
        for &x in all {
            scene.set_statics(x, f);
        }
    }
    if children {
        for &x in all {
            let f = scene.statics(x);
            for d in scene.subtree(x) {
                scene.set_statics(d, f);
            }
        }
    }
}

/// The Tag and Layer dropdowns under the name, for all of `all` (`e` shows its values). Bold
/// when a prefab instance overrides them.
fn tag_and_layer(
    ui: &mut Ui,
    scene: &mut Scene,
    e: Entity,
    all: &[Entity],
    overrides: &[String],
    names: &umbara_scene::tags::TagsAndLayers,
) -> Option<Action> {
    let mut action = None;
    let label = |text: &str, path: &str| {
        let r = RichText::new(text).size(12.0);
        if overrides.iter().any(|o| o == path) {
            r.font(theme::semibold(12.0))
        } else {
            r
        }
    };
    ui.horizontal(|ui| {
        let half = ((ui.available_width() - 90.0) / 2.0).max(60.0);
        ui.label(label("Tag", "tag"));
        let tag = scene.tag(e);
        let mut picked: Option<String> = None;
        widgets::combo(("inspector-tag", e))
            .selected_text(&tag)
            .width(half)
            .show_ui(ui, |ui| {
                for t in names.all_tags() {
                    if ui.selectable_label(t == tag, &t).clicked() {
                        picked = Some(t);
                    }
                }
                ui.separator();
                if ui.selectable_label(false, "Add Tag…").clicked() {
                    action = Some(Action::EditTagsAndLayers);
                }
            });
        if let Some(t) = picked {
            for &x in all {
                scene.set_tag(x, &t);
            }
        }
        ui.add_space(6.0);
        ui.label(label("Layer", "layer"));
        let layer = scene.layer(e);
        let mut picked: Option<u8> = None;
        widgets::combo(("inspector-layer", e))
            .selected_text(names.layer_name(layer as usize))
            .width(half)
            .show_ui(ui, |ui| {
                for (i, n) in names.named_layers() {
                    if ui
                        .selectable_label(i == layer, format!("{i}: {n}"))
                        .clicked()
                    {
                        picked = Some(i);
                    }
                }
                ui.separator();
                if ui.selectable_label(false, "Add Layer…").clicked() {
                    action = Some(Action::EditTagsAndLayers);
                }
            });
        if let Some(l) = picked {
            for &x in all {
                scene.set_layer(x, l);
            }
        }
    });
    action
}

/// A prefab instance's colour: blue.
pub const PREFAB_BLUE: Color32 = Color32::from_rgb(110, 170, 255);

pub fn ui(
    ui: &mut Ui,
    scene: &mut Scene,
    selection: &Selection,
    ctx: &mut Context,
) -> Option<Action> {
    let t = Tokens::get(ui.ctx());
    let mut action = None;
    let all: Vec<Entity> = selection
        .as_slice()
        .iter()
        .copied()
        .filter(|&e| scene.contains(e))
        .collect();
    let Some(e) = selection.primary().filter(|&e| scene.contains(e)) else {
        ctx.events = EventScripts::default();
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new("Select an entity to inspect it").color(t.text_faint));
        });
        return None;
    };
    // What each entity has: while a chooser is open (it said so last frame) or one is dragged.
    // (Only with something to inspect: in a scene of thousands, the list takes a while.)
    let kinds = ui.data_mut(|d| d.remove_temp::<bool>(kinds_wanted_id()).is_some())
        || egui::DragAndDrop::has_payload_of_type::<EntityDrag>(ui.ctx());
    ctx.entities = cached_entity_options(ui, scene, ctx.db, kinds);
    ctx.events = EventScripts::of(scene, e, ctx.db, ctx.scripts);
    let many = all.len() > 1;
    let link = scene.get::<PrefabLink>(e);
    let overrides: Vec<String> = link
        .as_ref()
        .map(|l| l.overrides.clone())
        .unwrap_or_default();

    // Active, name.
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (icon, color) = hierarchy::entity_icon(scene, e, &t);
                icons::inline(ui, icon, 18.0, color);
                let mut active = scene.is_active(e);
                // As tall as the name's field beside it, so they line up.
                let row_h = ui.text_style_height(&egui::TextStyle::Body)
                    + f32::from(theme::FIELD_MARGIN.top + theme::FIELD_MARGIN.bottom);
                if widgets::checkbox(ui, &mut active, row_h)
                    .on_hover_text("Active (Alt+Shift+A)")
                    .changed()
                {
                    for &x in &all {
                        scene.set_active(x, active);
                    }
                }
                // The rest right to left: Static at the end, the name in what's left (a width
                // worked out from the control's guessed size would overflow and widen the panel).
                let row = egui::vec2(ui.available_width(), row_h);
                let rtl = egui::Layout::right_to_left(egui::Align::Center);
                ui.allocate_ui_with_layout(row, rtl, |ui| {
                    static_flags(ui, scene, e, &all, &overrides, row_h);
                    if many {
                        // Where the name would start.
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.label(
                                RichText::new(format!("{} entities", all.len()))
                                    .font(theme::medium(13.0)),
                            );
                        });
                    } else {
                        let mut name = scene.name(e);
                        let font = if overrides.iter().any(|o| o == "name") {
                            theme::semibold(13.0)
                        } else {
                            theme::medium(13.0)
                        };
                        let edit = ui.add(
                            widgets::text_field(&mut name)
                                .font(font)
                                .desired_width(f32::INFINITY),
                        );
                        if edit.changed() {
                            scene.set_name(e, &name);
                        }
                    }
                });
            });
            ui.add_space(4.0);
            if let Some(a) = tag_and_layer(ui, scene, e, &all, &overrides, ctx.tags) {
                action = Some(a);
            }
        });
    if !many && let Some(link) = &link {
        action = action.or(prefab_bar(ui, scene, e, link, ctx));
    }

    let mut pending: Option<(&'static ComponentInfo, SectionAction)> = None;
    let mut dropped: Option<(String, Option<String>)> = None;
    let action = &mut action;
    egui::ScrollArea::vertical()
        .id_salt("inspector")
        .auto_shrink(false)
        .show(ui, |ui| {
            set_value_column(ui, Some(ui.max_rect()));
            // In the entity's order (Move Up / Move Down), those every selected entity has.
            // UI elements are placed by their UI Rect: their Transform means nothing.
            let ui_element = scene.has::<umbara_scene::components::UiRect>(e);
            let shown: Vec<&'static ComponentInfo> = registry::ordered(scene.world(), e)
                .into_iter()
                .filter(|info| all.iter().all(|&x| info.has(scene.world(), x)))
                .filter(|info| !(ui_element && info.name == "Transform"))
                .collect();
            let last = shown.len().saturating_sub(1);
            // The first that can move: Transform, when shown, stays first.
            let first = usize::from(!ui_element);
            // Those that can be dragged to another place (not Transform).
            let movable: Vec<&'static str> = shown
                .iter()
                .skip(first)
                .map(|i| i.name)
                .filter(|n| *n != "Transform")
                .collect();
            ui.data_mut(|d| d.remove::<Vec<(String, Rect)>>(header_rects_id()));
            for (n, info) in shown.into_iter().enumerate() {
                let open_id = egui::Id::new(("inspector-open", info.name));
                let mut open = ui.data_mut(|d| *d.get_persisted_mut_or(open_id, true));
                let copied = ctx.clipboard.as_ref().map(ComponentData::name);
                let menu = [
                    (SectionAction::Reset, "Reset", true),
                    (SectionAction::Remove, "Remove Component", info.removable),
                    (SectionAction::Copy, "Copy Component", true),
                    (
                        SectionAction::PasteValues,
                        "Paste Component Values",
                        copied == Some(info.name),
                    ),
                    // Transform stays first.
                    (SectionAction::MoveUp, "Move Up", n > first),
                    (SectionAction::MoveDown, "Move Down", n >= first && n < last),
                ];
                let mut enabled = enabled_of(scene, info, e);
                let was = enabled;
                let prefix = format!("{}.", info.name);
                let comp_overrides: Vec<&str> = overrides
                    .iter()
                    .filter_map(|o| o.strip_prefix(prefix.as_str()))
                    .collect();
                let added = overrides.iter().any(|o| o == &format!("+{}", info.name));
                if let Some(a) = section_header(
                    ui,
                    info.name,
                    component_icon(info.name),
                    &mut open,
                    enabled.as_mut(),
                    added,
                    menu,
                ) {
                    pending = Some((info, a));
                }
                if enabled != was
                    && let Some(on) = enabled
                {
                    for &x in &all {
                        info.edit(scene.world(), x, &mut |value| {
                            if let Ok(f) = value.reflect_path_mut("enabled") {
                                let _ = f.try_apply(&on);
                            }
                        });
                    }
                }
                ui.data_mut(|d| d.insert_persisted(open_id, open));
                if open {
                    // Each component in its own id space: their rows share names (Position…).
                    ui.push_id(info.name, |ui| {
                        body(ui, |ui| {
                            let id = egui::Id::new(("inspector", e, info.name));
                            // Where the rest of the selection differs from this one.
                            ctx.mixed = if many {
                                mixed_paths(info, scene, e, &all)
                            } else {
                                Vec::new()
                            };
                            let mut changed: Vec<String> = Vec::new();
                            // The component before and after an edit made here.
                            let mut edit: Option<(Box<dyn Reflect>, Box<dyn Reflect>)> = None;
                            let mut revert: Option<FieldRequest> = None;
                            // An LOD group: how tall the Scene view's camera sees it now.
                            let seen = (info.name == "LOD Group" && !many)
                                .then_some(ctx.view_camera)
                                .flatten()
                                .and_then(|cam| {
                                    crate::lod_bar::seen_height(scene, e, cam, ctx.cache, ctx.db)
                                });
                            info.edit(scene.world(), e, &mut |value| {
                                let before = value.reflect_clone().ok();
                                if let Some(r) = value
                                    .as_partial_reflect_mut()
                                    .try_downcast_mut::<umbara_scene::components::UiRect>(
                                ) {
                                    anchor_presets(ui, r, id.with("presets"));
                                }
                                // Its levels as a bar, their borders dragged.
                                if let Some(l) = value
                                    .as_partial_reflect_mut()
                                    .try_downcast_mut::<umbara_scene::components::LodGroup>(
                                ) {
                                    crate::lod_bar::bar(ui, l, seen, id.with("lod-bar"));
                                }
                                let defaults = info.default_value();
                                revert = reflected_struct(
                                    ui,
                                    value,
                                    id,
                                    &comp_overrides,
                                    Some(defaults.as_ref()),
                                    ctx,
                                );
                                if let Some(before) = &before {
                                    changed_paths(
                                        before.as_partial_reflect(),
                                        value.as_partial_reflect(),
                                        "",
                                        &mut changed,
                                    );
                                }
                                if !changed.is_empty() {
                                    edit = before.zip(value.reflect_clone().ok());
                                }
                            });
                            match revert {
                                Some(FieldRequest::Revert(field)) => {
                                    *action = Some(Action::RevertOverride(
                                        e,
                                        format!("{}.{field}", info.name),
                                    ));
                                }
                                Some(FieldRequest::Apply(field)) => {
                                    *action = Some(Action::ApplyOverride(
                                        e,
                                        format!("{}.{field}", info.name),
                                    ));
                                }
                                None => {}
                            }
                            // A reflection probe: whether it's baked, what it sees, baking it.
                            if info.name == "Reflection Probe"
                                && !many
                                && let Some(a) = probe_ui(ui, scene, e, ctx)
                            {
                                *action = Some(a);
                            }
                            // A terrain: its brushes, its data, its neighbours.
                            if info.name == "Terrain"
                                && !many
                                && let Some(a) =
                                    crate::terrain_tools::inspector_ui(ui, scene, e, ctx)
                            {
                                *action = Some(a);
                            }
                            // A volume: its profile's effects, edited right here.
                            if info.name == "Volume"
                                && !many
                                && let Some(a) = volume_profile_ui(ui, scene, e, ctx)
                            {
                                *action = Some(a);
                            }
                            // The same change, made in the rest of the selection.
                            let eulers = std::mem::take(&mut ctx.euler_edits);
                            if let Some((before, after)) = edit {
                                for &x in all.iter().filter(|&&x| x != e) {
                                    info.edit(scene.world(), x, &mut |value| {
                                        same_change(
                                            value,
                                            before.as_ref(),
                                            after.as_ref(),
                                            &eulers,
                                        );
                                    });
                                }
                            }
                        })
                    });
                }
            }
            if let Some(drop) = drag_components(ui, &movable) {
                dropped = Some(drop);
            }
            if many {
                if all.iter().any(|&x| scene.has::<Scripts>(x)) {
                    ui.add_space(8.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("Scripts are edited one entity at a time")
                                .size(11.5)
                                .color(t.text_faint),
                        );
                    });
                }
            } else {
                let scripts_overridden = overrides.iter().any(|o| o.starts_with("Script"));
                if let Some(a) = scripts_ui(ui, scene, e, scripts_overridden, ctx) {
                    *action = Some(a);
                }
            }
            // The materials the renderers use, each in a block of its own.
            let mut materials: Vec<String> = Vec::new();
            for &x in &all {
                if let Some(mr) = scene.get::<umbara_scene::components::MeshRenderer>(x)
                    && !mr.material.0.is_empty()
                    && !materials.contains(&mr.material.0)
                {
                    materials.push(mr.material.0);
                }
            }
            // What scripts set on this renderer's material, over the material's own values.
            if !many && let Some(a) = crate::asset_inspector::script_values_block(ui, scene, e, ctx)
            {
                *action = Some(a);
            }
            for r in &materials {
                if let Some(a) = crate::asset_inspector::material_block(ui, r, ctx) {
                    *action = Some(a);
                }
            }
            // A line between the components and the button that adds one, edge to edge.
            ui.add_space(10.0);
            let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
            ui.painter().hline(
                line.x_range(),
                line.center().y,
                Stroke::new(1.0, t.separator),
            );
            ui.add_space(12.0);
            add_component_button(ui, scene, &all, ctx);
            // Dropping a script on the inspector adds it.
            let rest = ui.available_rect_before_wrap();
            let rest = rest.with_max_y(rest.max.y.max(rest.min.y + 120.0));
            let drop = ui.allocate_rect(rest, Sense::hover());
            if let Some(p) = crate::widgets::dropped::<AssetDrag>(&drop)
                && let Some(guid) = ctx.db.guid(&p.0)
                && AssetKind::of(&p.0) == AssetKind::Script
            {
                for &x in &all {
                    add_script(scene, x, guid);
                }
            }
        });

    if let Some((name, before)) = dropped {
        for &x in &all {
            registry::move_component_before(scene.world_mut(), x, &name, before.as_deref());
        }
    }
    if let Some((info, a)) = &pending {
        match a {
            SectionAction::Copy => *ctx.clipboard = info.save(scene.world(), e),
            SectionAction::PasteValues => {
                if let Some(c) = ctx.clipboard.clone() {
                    for &x in &all {
                        c.clone().insert(scene.world_mut(), x);
                    }
                }
            }
            _ => {
                for &x in &all {
                    match a {
                        SectionAction::MoveUp => {
                            registry::move_component(scene.world_mut(), x, info.name, -1);
                        }
                        SectionAction::MoveDown => {
                            registry::move_component(scene.world_mut(), x, info.name, 1);
                        }
                        SectionAction::Remove => info.remove(scene.world_mut(), x),
                        SectionAction::Reset => {
                            info.remove(scene.world_mut(), x);
                            // Inserting replaces: Transform, which can't be removed, is reset
                            // in place.
                            info.insert_default(scene.world_mut(), x);
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    action.take()
}

/// Where the Inspector's section headers were this frame, by title.
fn header_rects_id() -> egui::Id {
    egui::Id::new("inspector-header-rects")
}

/// The section header being dragged, by title.
fn dragged_header_id() -> egui::Id {
    egui::Id::new("inspector-dragged-header")
}

/// A component header being dragged among `movable` (the components that can move, in
/// order): a line where it would go, and on release the component it goes before (`None`:
/// last). Returns `(component, before)` when it's dropped.
fn drag_components(ui: &Ui, movable: &[&str]) -> Option<(String, Option<String>)> {
    let dragged: Option<String> = ui.data(|d| d.get_temp(dragged_header_id()));
    let name = dragged?;
    if !movable.contains(&name.as_str()) {
        // Not one that moves (Transform, a script): forgotten once let go.
        if !ui.input(|i| i.pointer.any_down()) {
            ui.data_mut(|d| d.remove::<String>(dragged_header_id()));
        }
        return None;
    }
    let rects: Vec<(String, Rect)> = ui.data(|d| d.get_temp(header_rects_id()).unwrap_or_default());
    let rects: Vec<&(String, Rect)> = rects
        .iter()
        .filter(|(n, _)| movable.contains(&n.as_str()))
        .collect();
    let y = ui.input(|i| i.pointer.latest_pos())?.y;
    // Before the first header below the pointer (not itself).
    let before = rects
        .iter()
        .find(|(n, r)| *n != name && r.center().y > y)
        .map(|(n, r)| (n.clone(), r.top()));
    let line_y = before
        .as_ref()
        .map(|(_, top)| *top)
        .or_else(|| rects.iter().map(|(_, r)| r.bottom()).reduce(f32::max))?;
    let x = rects.first().map(|(_, r)| r.x_range())?;
    let t = Tokens::get(ui.ctx());
    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    ui.ctx()
        .layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new("drag-line"),
        ))
        .hline(x, line_y, Stroke::new(2.0, t.accent));
    if ui.input(|i| i.pointer.any_released()) {
        ui.data_mut(|d| d.remove::<String>(dragged_header_id()));
        return Some((name, before.map(|(n, _)| n)));
    }
    None
}

/// Under a Volume's fields: its post-processing profile's effects (the graphics settings'
/// default profile when it names none), edited in place: the profile asset changes, and with
/// it every volume that uses it.
/// Under a reflection probe's fields: what it does now (a baked one that isn't baked does
/// nothing), a Bake button, and its image unfolded (its six faces as a cross).
fn probe_ui(ui: &mut Ui, scene: &Scene, e: Entity, ctx: &mut Context) -> Option<Action> {
    use umbara_scene::components::{ProbeMode, ProbeRefresh, ReflectionProbe};
    let p = scene.get::<ReflectionProbe>(e)?;
    let t = Tokens::get(ui.ctx());
    let mut action = None;
    ui.add_space(4.0);
    match p.mode {
        ProbeMode::Realtime => {
            let when = match p.refresh {
                ProbeRefresh::OnStart => "once, when it appears",
                ProbeRefresh::EveryFrame => "every frame (six views of the scene: costly)",
                ProbeRefresh::ViaScripting => "when a script asks (probe:render())",
            };
            ui.label(
                RichText::new(format!("Captures what's around it {when}."))
                    .size(11.5)
                    .color(t.text_dim),
            );
        }
        ProbeMode::Baked => {
            let baked = !p.baked.0.is_empty() && ctx.db.get(&p.baked.0).is_some();
            ui.horizontal(|ui| {
                if baked {
                    ui.label(RichText::new("Baked").size(11.5).color(t.text_dim));
                } else {
                    ui.label(
                        RichText::new("Not baked: it reflects nothing until it is.")
                            .size(11.5)
                            .color(t.warning),
                    );
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let label = if baked { "Bake Again" } else { "Bake" };
                    if ui
                        .button(label)
                        .on_hover_text("Bakes the scene's reflection probes")
                        .clicked()
                    {
                        action = Some(Action::BakeReflectionProbes);
                    }
                });
            });
            if baked && let Some(tex) = probe_preview(ui.ctx(), ctx, &p.baked.0) {
                let w = ui.available_width().min(256.0);
                ui.add_space(4.0);
                ui.vertical_centered(|ui| {
                    ui.add(egui::Image::new((tex.id(), vec2(w, w * 0.75))));
                });
            }
        }
    }
    action
}

/// A baked probe's image unfolded as a cross (+Y on top; -X, +Z, +X, -Z across; -Y under),
/// tonemapped: an egui texture, kept while the probe's file is the same.
fn probe_preview(ctx: &egui::Context, ic: &mut Context, guid: &str) -> Option<egui::TextureHandle> {
    let bytes = ic.cache.probe(ic.db, guid)?;
    type Kept = (umbara_assets::identity::Same<Vec<u8>>, egui::TextureHandle);
    let key = egui::Id::new(("probe-preview", guid));
    if let Some((same, t)) = ctx.data(|d| d.get_temp::<Kept>(key))
        && same.is(&bytes)
    {
        return Some(t);
    }
    let img = umbara_render::probes::ProbeImage::from_bytes(&bytes).ok()?;
    let s = img.size as usize;
    let cell = 48usize;
    let (w, h) = (cell * 4, cell * 3);
    let mut rgba = vec![0u8; w * h * 4];
    let half = |v: u16| -> f32 {
        let e = (v >> 10) & 0x1f;
        let m = f32::from(v & 0x3ff);
        match e {
            0 => m * 2f32.powi(-24),
            31 => 0.0,
            _ => (1.0 + m / 1024.0) * 2f32.powi(i32::from(e) - 15),
        }
    };
    // Faces +X, -X, +Y, -Y, +Z, -Z and where each goes in the cross.
    let places = [(2, 1), (0, 1), (1, 0), (1, 2), (1, 1), (3, 1)];
    for (f, (cx, cy)) in places.into_iter().enumerate() {
        for y in 0..cell {
            for x in 0..cell {
                let (sx, sy) = (x * s / cell, y * s / cell);
                let i = (f * s * s + sy * s + sx) * 4;
                let px = ((cy * cell + y) * w + cx * cell + x) * 4;
                for c in 0..3 {
                    let v = half(*img.data.get(i + c)?);
                    let v = (v / (1.0 + v)).powf(1.0 / 2.2);
                    rgba[px + c] = (v.clamp(0.0, 1.0) * 255.0) as u8;
                }
                rgba[px + 3] = 255;
            }
        }
    }
    let image = egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba);
    let tex = ctx.load_texture(format!("probe {guid}"), image, egui::TextureOptions::LINEAR);
    let kept: Kept = (umbara_assets::identity::Same::of(&bytes), tex.clone());
    ctx.data_mut(|d| d.insert_temp(key, kept));
    Some(tex)
}

fn volume_profile_ui(ui: &mut Ui, scene: &Scene, e: Entity, ctx: &mut Context) -> Option<Action> {
    let t = Tokens::get(ui.ctx());
    let v = scene.get::<umbara_scene::components::Volume>(e)?;
    let guid = if v.profile.0.is_empty() {
        ctx.gpu
            .as_ref()
            .map(|(_, g)| g.post_profile.0.clone())
            .unwrap_or_default()
    } else {
        v.profile.0.clone()
    };
    ui.add_space(8.0);
    if guid.is_empty() {
        ui.label(
            RichText::new(
                "No profile: pick one above, or set the default in Project Settings > Graphics.",
            )
            .size(11.5)
            .color(t.text_faint),
        );
        return None;
    }
    let name = ctx.db.path(&guid).and_then(|p| p.file_stem()).map_or_else(
        || "Profile".to_owned(),
        |n| n.to_string_lossy().into_owned(),
    );
    let shared = if v.profile.0.is_empty() {
        format!("{name} (the default): shared by every volume that names none")
    } else {
        format!("{name}: shared by every volume that uses it")
    };
    ui.label(RichText::new(shared).size(11.5).color(t.text_faint));
    ui.add_space(2.0);
    // Its effects reach the component's right margin, their fields ending with the others. In
    // a child that doesn't count its width as this one's (or the panel would widen to it).
    let mut area = ui.available_rect_before_wrap();
    area.max.x += 10.0;
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(area)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    let error = crate::asset_inspector::post_profile_ui(&mut child, &guid, ctx);
    let height = child.min_rect().height();
    ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    error.map(Action::Error)
}

/// The bar of an entity that comes from a prefab: which one, and what to do with the
/// instance's overrides.
fn prefab_bar(
    ui: &mut Ui,
    scene: &Scene,
    e: Entity,
    link: &PrefabLink,
    ctx: &mut Context,
) -> Option<Action> {
    let t = Tokens::get(ui.ctx());
    let mut action = None;
    let guid = link.prefab.0.clone();
    let name = ctx
        .db
        .get(&guid)
        .map_or_else(|| "Missing prefab".to_owned(), |a| a.name());
    // A model's instance follows its file, and can't change it.
    let model = ctx
        .db
        .get(&guid)
        .is_some_and(|a| a.kind == umbara_assets::AssetKind::Model);
    let root = umbara_scene::prefab::instance_root(scene, e);
    egui::Frame::new()
        .fill(t.section)
        .inner_margin(egui::Margin::symmetric(10, 5))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                icons::inline(ui, "package", 14.0, PREFAB_BLUE);
                ui.label(RichText::new(&name).color(PREFAB_BLUE));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(root) = root {
                        let count: usize = scene
                            .subtree(root)
                            .iter()
                            .filter_map(|&x| scene.get::<PrefabLink>(x))
                            .map(|l| l.overrides.len())
                            .sum();
                        let resp = ui.button(if count == 0 {
                            "Overrides".to_owned()
                        } else {
                            format!("Overrides ({count})")
                        });
                        egui::Popup::menu(&resp)
                            .style(theme::menu_style)
                            .show(|ui| {
                                ui.set_min_width(240.0);
                                for x in scene.subtree(root) {
                                    let Some(l) = scene.get::<PrefabLink>(x) else {
                                        continue;
                                    };
                                    for o in &l.overrides {
                                        let label = format!("{} › {o}", scene.name(x));
                                        ui.add(egui::Label::new(
                                            RichText::new(label).size(11.5).color(t.text_dim),
                                        ));
                                    }
                                }
                                if count == 0 {
                                    ui.label(RichText::new("No overrides").color(t.text_faint));
                                }
                                ui.separator();
                                if !model
                                    && ui
                                        .add_enabled(count > 0, egui::Button::new("Apply All"))
                                        .clicked()
                                {
                                    action = Some(Action::Apply(root));
                                }
                                if ui
                                    .add_enabled(count > 0, egui::Button::new("Revert All"))
                                    .clicked()
                                {
                                    action = Some(Action::Revert(root));
                                }
                                ui.separator();
                                if ui.button("Unpack Completely").clicked() {
                                    action = Some(Action::Unpack(root));
                                }
                            });
                    }
                    if ui
                        .button("Select")
                        .on_hover_text("Show it in Project")
                        .clicked()
                    {
                        action = Some(Action::Ping(guid.clone()));
                    }
                    if !model && ui.button("Open").on_hover_text("Edit the prefab").clicked() {
                        action = Some(Action::OpenPrefab(guid.clone()));
                    }
                });
            });
        });
    action
}

/// The component's `enabled` field, if it has one.
fn enabled_of(scene: &Scene, info: &ComponentInfo, e: Entity) -> Option<bool> {
    let mut out = None;
    info.edit(scene.world(), e, &mut |value| {
        out = value
            .reflect_path("enabled")
            .ok()
            .and_then(|f| f.try_downcast_ref::<bool>().copied());
    });
    out
}

/// Adds the script `guid` to `e`.
pub fn add_script(scene: &mut Scene, e: Entity, guid: &str) {
    let mut scripts = scene.get::<Scripts>(e).unwrap_or_default();
    scripts.slots.push(ScriptSlot::new(ScriptRef::new(guid)));
    scene.insert(e, scripts);
}

pub(crate) fn body(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .inner_margin(egui::Margin {
            left: 14,
            right: 10,
            top: 6,
            bottom: 10,
        })
        .show(ui, add);
}

/// A tab of the Inspector's panel (Lighting, Occlusion Culling): what it's for, then what
/// `add` puts in it (its [`tab_section`]s), scrolled, spaced as the Inspector's components.
pub(crate) fn tab_page(ui: &mut Ui, id: &str, about: &str, add: impl FnOnce(&mut Ui)) {
    let t = Tokens::get(ui.ctx());
    egui::ScrollArea::vertical()
        .id_salt(id)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            set_value_column(ui, Some(ui.max_rect()));
            egui::Frame::new()
                .inner_margin(egui::Margin {
                    left: 14,
                    right: 10,
                    top: 10,
                    bottom: 10,
                })
                .show(ui, |ui| {
                    ui.label(RichText::new(about).size(11.5).color(t.text_faint));
                });
            add(ui);
            set_value_column(ui, None);
        });
}

/// A section of a [`tab_page`]: a title bar that folds it (remembered), and its body.
pub(crate) fn tab_section(ui: &mut Ui, title: &str, icon: &str, add: impl FnOnce(&mut Ui)) {
    let id = ui.id().with(("tab-section", title));
    let mut open = ui.data_mut(|d| *d.get_persisted_mut_or(id, true));
    section_header::<0>(ui, title, icon, &mut open, None, false, []);
    ui.data_mut(|d| d.insert_persisted(id, open));
    if open {
        body(ui, add);
    }
}

/// A section's title bar: fold arrow, icon, the `enabled` checkbox if the component has one,
/// title (bold blue when a prefab instance added it) and a menu. Returns what was picked.
pub(crate) fn section_header<const N: usize>(
    ui: &mut Ui,
    title: &str,
    icon: &str,
    open: &mut bool,
    enabled: Option<&mut bool>,
    overridden: bool,
    menu: [(SectionAction, &str, bool); N],
) -> Option<SectionAction> {
    let t = Tokens::get(ui.ctx());
    let (rect, resp) =
        ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click_and_drag());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::CollapsingHeader, true, title));
    // Where each header is, and the one being dragged (to reorder components by).
    ui.data_mut(|d| {
        d.get_temp_mut_or_default::<Vec<(String, Rect)>>(header_rects_id())
            .push((title.to_owned(), rect));
        if resp.drag_started() {
            d.insert_temp(dragged_header_id(), title.to_owned());
        }
    });
    let p = ui.painter();
    p.rect_filled(rect, 0.0, if resp.hovered() { t.hover } else { t.section });
    p.hline(rect.x_range(), rect.top(), Stroke::new(1.0, t.separator));
    if overridden {
        p.rect_filled(
            Rect::from_min_size(rect.min, vec2(3.0, rect.height())),
            0.0,
            PREFAB_BLUE,
        );
    }
    let y = rect.center().y;
    icons::paint(
        ui,
        Rect::from_center_size(pos2(rect.left() + 14.0, y), vec2(12.0, 12.0)),
        if *open {
            "chevron-down"
        } else {
            "chevron-right"
        },
        12.0,
        t.text_faint,
    );
    icons::paint(
        ui,
        Rect::from_center_size(pos2(rect.left() + 32.0, y), vec2(15.0, 15.0)),
        icon,
        15.0,
        t.icon,
    );
    let mut text_x = rect.left() + 46.0;
    let mut toggled = false;
    if let Some(on) = enabled {
        let r = Rect::from_center_size(pos2(text_x + 7.0, y), vec2(16.0, 16.0));
        toggled = widgets::checkbox_at(ui, r, on)
            .on_hover_text("Enabled")
            .clicked();
        text_x += 22.0;
    }
    ui.painter()
        .with_clip_rect(rect.with_max_x(rect.right() - 30.0))
        .text(
            pos2(text_x, y),
            egui::Align2::LEFT_CENTER,
            title,
            theme::semibold(12.5),
            t.text,
        );
    let mut action = None;
    if N == 0 {
        // No menu: just the fold.
        if resp.clicked() && !toggled {
            *open = !*open;
        }
        return action;
    }
    let menu_rect = Rect::from_center_size(pos2(rect.right() - 16.0, y), vec2(20.0, 20.0));
    let menu_resp = ui.interact(menu_rect, resp.id.with("menu"), Sense::click());
    if menu_resp.hovered() {
        ui.painter().rect_filled(menu_rect, t.radius_sm, t.pressed);
    }
    icons::paint(ui, menu_rect, "ellipsis", 14.0, t.icon);
    let items = |ui: &mut Ui, action: &mut Option<SectionAction>| {
        for (a, label, enabled) in menu {
            if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                *action = Some(a);
            }
        }
    };
    egui::Popup::menu(&menu_resp)
        .style(theme::menu_style)
        .show(|ui| items(ui, &mut action));
    // A right-click on the header opens the same menu, where it was clicked.
    egui::Popup::context_menu(&resp)
        .style(theme::menu_style)
        .show(|ui| items(ui, &mut action));
    if resp.clicked() && !toggled {
        *open = !*open;
    }
    action
}

/// One section per script on the entity: the script and the fields it declares.
/// The script copied with Copy Component (a Scripts of one), if that's what's copied.
fn copied_script(clipboard: &Option<ComponentData>) -> Option<&ScriptSlot> {
    match clipboard {
        Some(ComponentData::Scripts(s)) if s.slots.len() == 1 => s.slots.first(),
        _ => None,
    }
}

/// What Paste Component As New names: a copied script by its file, a component by its type.
fn copied_label(c: &ComponentData, db: &umbara_assets::AssetDb) -> String {
    match c {
        ComponentData::Scripts(s) if s.slots.len() == 1 => {
            let name = s
                .slots
                .first()
                .and_then(|slot| db.path(slot.script.guid()))
                .and_then(|p| p.file_stem())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Script".to_owned());
            format!("{name} (Script)")
        }
        other => other.name().to_owned(),
    }
}

/// `c` pasted onto `e` as a new component: a copied script added to its scripts (with its
/// values); another component added if it hasn't one (it isn't replaced).
pub(crate) fn paste_as_new(scene: &mut Scene, e: Entity, c: ComponentData) {
    if let ComponentData::Scripts(copied) = c {
        let mut scripts = scene.get::<Scripts>(e).unwrap_or_default();
        scripts.slots.extend(copied.slots);
        scene.insert(e, scripts);
        return;
    }
    let has = registry::component(c.name()).is_some_and(|i| i.has(scene.world(), e));
    if !has {
        c.insert(scene.world_mut(), e);
    }
}

fn scripts_ui(
    ui: &mut Ui,
    scene: &mut Scene,
    e: Entity,
    overridden: bool,
    ctx: &mut Context,
) -> Option<Action> {
    let t = Tokens::get(ui.ctx());
    let mut action = None;
    let mut scripts = scene.get::<Scripts>(e)?;
    // Entities a field can point at: the scene's.
    let entities = std::mem::take(&mut ctx.entities);
    let before = scripts.clone();
    let mut remove = None;
    let mut moved: Option<(usize, usize)> = None;
    let count = scripts.slots.len();
    for (i, slot) in scripts.slots.iter_mut().enumerate() {
        let path = ctx.db.path(slot.script.guid()).map(Path::to_owned);
        let title = match &path {
            Some(p) => format!(
                "{} (Script)",
                p.file_stem()
                    .map(|s| s.to_string_lossy())
                    .unwrap_or_default()
            ),
            None if slot.script.is_none() => "Script".to_owned(),
            None => "Missing Script".to_owned(),
        };
        let open_id = egui::Id::new(("inspector-script-open", e, i));
        let mut open = ui.data_mut(|d| *d.get_persisted_mut_or(open_id, true));
        let mut enabled = slot.enabled;
        let same = copied_script(ctx.clipboard).is_some_and(|c| c.script == slot.script);
        let menu = [
            (SectionAction::Edit, "Edit Script", path.is_some()),
            (
                SectionAction::Reset,
                "Reset Fields",
                !slot.fields.is_empty(),
            ),
            (SectionAction::Remove, "Remove Script", true),
            (SectionAction::Copy, "Copy Component", true),
            (SectionAction::PasteValues, "Paste Component Values", same),
            // Scripts run in this order too.
            (SectionAction::MoveUp, "Move Up", i > 0),
            (SectionAction::MoveDown, "Move Down", i + 1 < count),
        ];
        let header = section_header(
            ui,
            &title,
            "scroll-text",
            &mut open,
            Some(&mut enabled),
            overridden,
            menu,
        );
        slot.enabled = enabled;
        match header {
            Some(SectionAction::Remove) => remove = Some(i),
            Some(SectionAction::Reset) => slot.fields.clear(),
            // The script alone (its fields' values and all), as a Scripts of one.
            Some(SectionAction::Copy) => {
                *ctx.clipboard = Some(ComponentData::Scripts(Scripts {
                    slots: vec![slot.clone()],
                }));
            }
            // The same script's values: its fields as the copied one's.
            Some(SectionAction::PasteValues) => {
                if let Some(c) = copied_script(ctx.clipboard)
                    && c.script == slot.script
                {
                    slot.fields = c.fields.clone();
                }
            }
            Some(SectionAction::MoveUp) => moved = Some((i, i - 1)),
            Some(SectionAction::MoveDown) => moved = Some((i, i + 1)),
            Some(SectionAction::Edit) => {
                if let Some(p) = &path {
                    action = Some(Action::OpenScript(p.clone()));
                }
            }
            _ => {}
        }
        ui.data_mut(|d| d.insert_persisted(open_id, open));
        if !open {
            continue;
        }
        // Each script in its own id space: their rows share names (Script, fields alike).
        ui.push_id(("script-slot", i), |ui| {
            body(ui, |ui| {
                row(ui, "Script", false, None, |ui| {
                    let mut r = slot.script.0.clone();
                    let (changed, ping) = asset_picker(
                        ui,
                        egui::Id::new(("script-pick", e, i)),
                        &mut r,
                        Kind::Script,
                        ctx,
                    );
                    if changed {
                        slot.script = ScriptRef::new(r);
                        slot.fields.clear();
                    }
                    if ping.is_some() {
                        action = ping;
                    }
                });
                let Some(path) = &path else {
                    return;
                };
                match ctx.scripts.get(path).clone() {
                    Ok(fields) => {
                        // The fold the fields are in now, and whether it's open.
                        let mut group: Option<String> = None;
                        let mut open = true;
                        for info in fields.clone() {
                            if info.group != group {
                                group.clone_from(&info.group);
                                open = match &group {
                                    Some(g) => {
                                        group_fold(ui, g, egui::Id::new(("script-group", e, i, g)))
                                    }
                                    None => true,
                                };
                            }
                            if !open {
                                continue;
                            }
                            let inside = group.is_some();
                            let mut draw = |ui: &mut Ui| {
                                field_decor(ui, &info, ctx, &t);
                                // A graph: drawn from the other fields' values, nothing kept.
                                if let FieldKind::Graph(height) = info.kind {
                                    let values: Vec<(String, ScriptValue)> = fields
                                        .iter()
                                        .filter(|f| !matches!(f.kind, FieldKind::Graph(_)))
                                        .map(|f| {
                                            let v = slot
                                                .field(&f.name)
                                                .filter(|v| fits(v, &f.kind))
                                                .cloned()
                                                .unwrap_or_else(|| f.default.clone());
                                            (f.name.clone(), v)
                                        })
                                        .collect();
                                    let graph = ctx.scripts.graph(path, &info.name, &values);
                                    crate::graph_field::show(
                                        ui,
                                        &field_label(&info.name),
                                        &graph,
                                        height,
                                    );
                                    return;
                                }
                                let mut value = slot
                                    .field(&info.name)
                                    .filter(|v| fits(v, &info.kind))
                                    .cloned()
                                    .unwrap_or_else(|| info.default.clone());
                                let id = egui::Id::new(("script-field", e, i, &info.name));
                                let (changed, ping) =
                                    script_field_ui(ui, &info, &mut value, &entities, id, ctx);
                                if changed {
                                    slot.set_field(&info.name, value);
                                }
                                if ping.is_some() {
                                    action = ping;
                                }
                            };
                            if inside {
                                ui.horizontal(|ui| {
                                    ui.add_space(12.0);
                                    ui.vertical(|ui| draw(ui));
                                });
                            } else {
                                draw(ui);
                            }
                        }
                    }
                    Err(err) => {
                        ui.label(RichText::new(err).size(11.5).color(t.danger));
                    }
                }
            })
        });
    }
    if let Some(i) = remove {
        scripts.slots.remove(i);
    } else if let Some((a, b)) = moved
        && b < scripts.slots.len()
    {
        scripts.slots.swap(a, b);
    }
    ctx.entities = entities;
    if scripts != before {
        if scripts.slots.is_empty() {
            let _ = scene.world_mut().remove_one::<Scripts>(e);
        } else {
            scene.insert(e, scripts);
        }
    }
    action
}

/// A script's group of fields: its title, which opens and closes it (open at first). Whether
/// it's open.
fn group_fold(ui: &mut Ui, title: &str, id: egui::Id) -> bool {
    let t = Tokens::get(ui.ctx());
    let mut open: bool = ui.data_mut(|d| *d.get_persisted_mut_or(id, true));
    ui.add_space(2.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::click());
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, t.radius_sm, t.hover.gamma_multiply(0.5));
    }
    crate::icons::paint(
        ui,
        Rect::from_center_size(rect.left_center() + vec2(6.0, 0.0), vec2(12.0, 12.0)),
        if open {
            "chevron-down"
        } else {
            "chevron-right"
        },
        12.0,
        t.text_faint,
    );
    ui.painter().text(
        pos2(rect.left() + 18.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        title,
        theme::semibold(12.0),
        t.text,
    );
    if resp.clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_persisted(id, open));
    }
    open
}

/// What's drawn above a script's field: room, a line, its header, a picture, a note.
fn field_decor(ui: &mut Ui, info: &FieldInfo, ctx: &mut Context, t: &Tokens) {
    let d = &info.decor;
    if d.space > 0.0 {
        ui.add_space(d.space);
    }
    if d.separator {
        ui.add_space(2.0);
        ui.separator();
    }
    if let Some(h) = &info.header {
        ui.add_space(6.0);
        ui.label(RichText::new(h).font(theme::semibold(11.5)).color(t.text));
        ui.add_space(2.0);
    }
    if let Some(image) = &d.image {
        let path = ctx.db.root().join(image);
        let guid = ctx.db.guid(&path).map(str::to_owned);
        if let Some(guid) = guid {
            // Read as the project's textures are (any format), kept while it's the same.
            let id = egui::Id::new(("field-image", &guid, ctx.cache.generation()));
            let tex = ui
                .data(|d| d.get_temp::<egui::TextureHandle>(id))
                .or_else(|| {
                    let img = ctx.cache.image(ctx.db, &guid)?;
                    let small = umbara_assets::import::fit_size((*img).clone(), 512);
                    let color = egui::ColorImage::from_rgba_unmultiplied(
                        [small.width as usize, small.height as usize],
                        &small.rgba,
                    );
                    let handle = ui.ctx().load_texture(
                        format!("field-image:{guid}"),
                        color,
                        Default::default(),
                    );
                    ui.data_mut(|d| d.insert_temp(id, handle.clone()));
                    Some(handle)
                });
            if let Some(tex) = tex {
                let size = tex.size_vec2();
                let scale =
                    (d.image_height / size.y.max(1.0)).min(ui.available_width() / size.x.max(1.0));
                ui.add(
                    egui::Image::new(&tex)
                        .fit_to_exact_size(size * scale)
                        .corner_radius(t.radius_sm),
                );
            }
        } else {
            ui.label(
                RichText::new(format!("{image}: there's no such image under Assets/"))
                    .size(11.5)
                    .color(t.danger),
            );
        }
        ui.add_space(2.0);
    }
    if let Some(note) = &d.note {
        ui.add(egui::Label::new(RichText::new(note).size(11.5).color(t.text_dim)).wrap());
        ui.add_space(2.0);
    }
}

/// Whether a stored value still fits the field (the script may have changed its type).
fn fits(v: &ScriptValue, kind: &FieldKind) -> bool {
    matches!(
        (v, kind),
        (ScriptValue::Number(_), FieldKind::Number)
            | (ScriptValue::Bool(_), FieldKind::Bool)
            | (ScriptValue::Text(_), FieldKind::Text | FieldKind::Enum(_))
            | (ScriptValue::Vector(_), FieldKind::Vector)
            | (ScriptValue::Color(_), FieldKind::Color)
            | (ScriptValue::Entity(_), FieldKind::Entity(_))
            | (ScriptValue::Asset(_), FieldKind::Asset(_))
            | (ScriptValue::List(_), FieldKind::List(_))
            | (ScriptValue::Curve(_), FieldKind::Curve)
            | (ScriptValue::Gradient(_), FieldKind::Gradient)
            | (ScriptValue::Number(_), FieldKind::LayerMask)
    )
}

/// Set while a list's element is drawn: whether its red cross was clicked.
fn remove_slot_id() -> egui::Id {
    egui::Id::new("inspector-list-remove")
}

/// Whether the row drawn now is a list's element (it gets a red cross taking it out).
fn in_list(ui: &Ui) -> bool {
    ui.data(|d| d.get_temp::<bool>(remove_slot_id()).is_some())
}

/// A list element's red cross; a click is noted for the list.
fn list_remove_button(ui: &mut Ui) {
    if icons::remove_button(ui, "Remove from the list").clicked() {
        ui.data_mut(|d| d.insert_temp(remove_slot_id(), true));
    }
}

/// A script field's row (or rows, for a list). Returns whether it changed, and an action
/// (pinging an asset).
fn script_field_ui(
    ui: &mut Ui,
    info: &FieldInfo,
    value: &mut ScriptValue,
    entities: &[EntityOption],
    id: egui::Id,
    ctx: &mut Context,
) -> (bool, Option<Action>) {
    let label = field_label(&info.name);
    let tip = info.tooltip.as_deref();
    if let (ScriptValue::List(items), FieldKind::List(item_kind)) = (&mut *value, &info.kind) {
        let mut changed = false;
        let mut action = None;
        // Folded or not (open at first), kept with the layout.
        let open_id = id.with("list-open");
        let mut open: bool = ui.data_mut(|d| *d.get_persisted_mut_or(open_id, true));
        row(ui, &label, false, tip, |ui| {
            let t = Tokens::get(ui.ctx());
            let count = format!(
                "{} {}",
                items.len(),
                if items.len() == 1 { "item" } else { "items" }
            );
            let fold = ui
                .add(
                    egui::Button::image_and_text(
                        icons::image(
                            if open {
                                "chevron-down"
                            } else {
                                "chevron-right"
                            },
                            12.0,
                            t.text_faint,
                        ),
                        RichText::new(count).size(11.5).color(t.text_dim),
                    )
                    .frame(false),
                )
                .on_hover_text(if open {
                    "Fold the list"
                } else {
                    "Unfold the list"
                });
            if fold.clicked() {
                open = !open;
                ui.data_mut(|d| d.insert_persisted(open_id, open));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icons::small_button(ui, "plus", "Add an element").clicked() {
                    items.push(item_kind.empty());
                    changed = true;
                    ui.data_mut(|d| d.insert_persisted(open_id, true));
                }
            });
        });
        if !open {
            return (changed, action);
        }
        let mut remove = None;
        for (k, item) in items.iter_mut().enumerate() {
            let sub = FieldInfo {
                name: format!("element_{k}"),
                kind: (**item_kind).clone(),
                default: item_kind.empty(),
                range: info.range,
                integer: info.integer,
                header: None,
                tooltip: None,
                decor: Default::default(),
                group: None,
            };
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                ui.vertical(|ui| {
                    // Its row has a red cross taking it out (before a picker's magnifier).
                    ui.data_mut(|d| d.insert_temp(remove_slot_id(), false));
                    let (c, a) = script_field_ui(ui, &sub, item, entities, id.with(k), ctx);
                    if ui.data_mut(|d| d.remove_temp::<bool>(remove_slot_id())) == Some(true) {
                        remove = Some(k);
                    }
                    changed |= c;
                    if a.is_some() {
                        action = a;
                    }
                });
            });
        }
        if let Some(k) = remove {
            items.remove(k);
            changed = true;
        }
        return (changed, action);
    }
    let mut changed = false;
    let mut action = None;
    let menu = RowMenu {
        copy: true,
        paste: crate::clipboard::can_paste_script(value),
        reset: false,
    };
    let cross = in_list(ui) && !matches!(info.kind, FieldKind::Entity(_) | FieldKind::Asset(_));
    let mut body = |ui: &mut Ui| {
        match (&mut *value, &info.kind) {
            (ScriptValue::Number(n), FieldKind::LayerMask) => {
                let mut mask = n.clamp(0.0, f64::from(u32::MAX)) as u32;
                let before = mask;
                layer_mask_ui(ui, &mut mask, id, ctx);
                if mask != before {
                    *n = f64::from(mask);
                    changed = true;
                }
            }
            (ScriptValue::Curve(c), _) => changed = crate::curve_field::curve(ui, c),
            (ScriptValue::Gradient(g), _) => changed = crate::curve_field::gradient(ui, g),
            (ScriptValue::Number(n), _) => {
                // Whole numbers: shown and stepped as such (a value kept from before, rounded).
                let decimals = if info.integer { 0 } else { 2 };
                if info.integer && n.fract() != 0.0 {
                    *n = n.round();
                }
                changed = match info.range {
                    Some((lo, hi)) => {
                        let mut x = *n as f32;
                        let c =
                            widgets::slider(ui, &mut x, lo as f32..=hi as f32, decimals).changed();
                        if c {
                            *n = f64::from(x);
                        }
                        c
                    }
                    None => crate::number::number(
                        ui,
                        n,
                        crate::number::NumberOpts {
                            speed: if info.integer { 0.1 } else { 0.05 },
                            decimals: if info.integer { 0 } else { 3 },
                            ..Default::default()
                        },
                    )
                    .changed(),
                };
                if info.integer && changed {
                    *n = n.round();
                }
            }
            (ScriptValue::Bool(b), _) => changed = widgets::checkbox(ui, b, 20.0).changed(),
            (ScriptValue::Text(s), FieldKind::Enum(options)) => {
                widgets::combo(id)
                    .selected_text(s.as_str())
                    .width(ui.available_width().max(40.0))
                    .show_ui(ui, |ui| {
                        for o in options {
                            if ui.selectable_label(s == o, o).clicked() && s != o {
                                o.clone_into(s);
                                changed = true;
                            }
                        }
                    });
            }
            (ScriptValue::Text(s), _) => {
                changed = ui
                    .add(widgets::text_field(s).desired_width(f32::INFINITY))
                    .changed();
            }
            (ScriptValue::Vector(v), _) => {
                let mut a = v.to_array();
                changed = vector(ui, &mut a, 0.02, &[]);
                if changed {
                    *v = Vec3::from_array(a);
                }
            }
            (ScriptValue::Color(c), _) => {
                let mut rgb = c.to_array();
                if crate::color_field::rgb(ui, &mut rgb) {
                    *c = Color::rgb(rgb[0], rgb[1], rgb[2]);
                    changed = true;
                }
            }
            (ScriptValue::Entity(target), FieldKind::Entity(requires)) => {
                let (c, a) = entity_picker(ui, id, target, entities, requires);
                changed = c;
                action = a;
            }
            (ScriptValue::Asset(guid), FieldKind::Asset(kind)) => {
                let kind = match kind.as_str() {
                    "texture" => Kind::Texture,
                    "script" => Kind::Script,
                    "audio" => Kind::AudioClip,
                    "animation" => Kind::AnimationClip,
                    "data" => Kind::Data,
                    "material" => Kind::Material,
                    "mesh" => Kind::Mesh,
                    "font" => Kind::Font,
                    "animator" => Kind::Animator,
                    _ => Kind::Prefab,
                };
                let (c, a) = asset_picker(ui, id, guid, kind, ctx);
                changed = c;
                action = a;
            }
            _ => {}
        }
    };
    let picked = row_with_menu(ui, &label, false, tip, menu, |ui| {
        if cross {
            // A list's element: a red cross at the row's end (pickers draw theirs before
            // their magnifier).
            let w = (ui.available_width() - 22.0).max(20.0);
            ui.allocate_ui_with_layout(
                vec2(w, 20.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| body(ui),
            );
            list_remove_button(ui);
        } else {
            body(ui);
        }
    });
    match picked {
        Some(RowAction::Copy) => crate::clipboard::copy_script(ui, value),
        Some(RowAction::Paste) => changed |= crate::clipboard::paste_script(value),
        _ => {}
    }
    (changed, action)
}

/// What a component's entity field requires of the entity it points at: a joint's other
/// body is a rigid body.
fn entity_requires(name: &str) -> Vec<String> {
    match name {
        "connected" => vec!["Rigidbody".to_owned()],
        _ => Vec::new(),
    }
}

/// An entity field: what it points at; a click opens the chooser (searched, only the entities
/// with what it `requires`), a dragged Hierarchy row sets it (when it fits), and its button
/// shows the entity in the Hierarchy. Returns whether it changed, and that ping.
fn entity_picker(
    ui: &mut Ui,
    id: egui::Id,
    target: &mut Option<EntityId>,
    entities: &[EntityOption],
    requires: &[String],
) -> (bool, Option<Action>) {
    let t = Tokens::get(ui.ctx());
    let before = *target;
    let found = target.and_then(|x| entities.iter().find(|o| o.id == x));
    let (label, missing) = match (*target, found) {
        (None, _) => ("None".to_owned(), false),
        (Some(_), Some(o)) => (o.name.clone(), false),
        (Some(_), None) => ("Missing".to_owned(), true),
    };
    let wants = if requires.is_empty() {
        String::new()
    } else {
        format!(" ({})", requires.join(", "))
    };
    let removable = in_list(ui);
    let ping_w = if found.is_some() { 22.0 } else { 0.0 } + if removable { 22.0 } else { 0.0 };
    let width = (ui.available_width() - ping_w).max(40.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 20.0), Sense::click());
    let read_as = format!("Entity: {label}");
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &read_as));
    let resp = resp.on_hover_text(format!("Choose an entity{wants}…"));
    ui.painter().rect_filled(rect, t.radius_sm, t.field);
    ui.painter().rect_stroke(
        rect,
        t.radius_sm,
        Stroke::new(
            1.0,
            if resp.hovered() {
                t.text_dim
            } else {
                t.field_border
            },
        ),
        egui::StrokeKind::Inside,
    );
    ui.painter()
        .with_clip_rect(rect.shrink2(vec2(4.0, 0.0)))
        .text(
            pos2(rect.left() + 24.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            &label,
            egui::FontId::proportional(12.5),
            if missing { t.danger } else { t.text },
        );
    icons::paint(
        ui,
        Rect::from_center_size(rect.left_center() + vec2(12.0, 0.0), vec2(12.0, 12.0)),
        "box",
        12.0,
        t.icon,
    );
    let open_id = id.with("chooser-open");
    let mut open = ui.data(|d| d.get_temp::<bool>(open_id).unwrap_or(false));
    if resp.clicked() {
        open = true;
    }
    if open {
        // What entities have, from the next frame on (and for as long as it stays open).
        ui.data_mut(|d| d.insert_temp(kinds_wanted_id(), true));
        let mut choices = vec![crate::asset_chooser::Choice {
            value: String::new(),
            name: "None".to_owned(),
            path: None,
            icon: None,
        }];
        choices.extend(entities.iter().filter(|o| has_all(o, requires)).map(|o| {
            crate::asset_chooser::Choice {
                value: o.id.0.to_string(),
                name: o.name.clone(),
                path: Some(PathBuf::from(if o.parents.is_empty() {
                    o.name.clone()
                } else {
                    format!("{}/{}", o.parents, o.name)
                })),
                icon: Some("box"),
            }
        }));
        let current = target.map(|x| x.0.to_string()).unwrap_or_default();
        let title = format!("Select Entity{wants}");
        if let Some(v) =
            crate::asset_chooser::show_list(ui, id, &title, "box", &current, &choices, &mut open)
        {
            *target = v.parse().ok().map(EntityId);
        }
        ui.data_mut(|d| d.insert_temp(open_id, open));
    } else {
        ui.data_mut(|d| d.remove::<bool>(open_id));
    }
    let mut action = None;
    if removable {
        list_remove_button(ui);
    }
    if let Some(o) = found
        && icons::small_button(ui, "search", "Show in Hierarchy").clicked()
    {
        action = Some(Action::PingEntity(o.id));
    }
    // Dragged from the Hierarchy: outlined while it fits, set when dropped.
    if let Some(p) = resp.dnd_hover_payload::<EntityDrag>()
        && let Some(&first) = p.0.first()
    {
        let fits = requires.is_empty()
            || entities
                .iter()
                .any(|o| o.id == first && has_all(o, requires));
        ui.painter().rect_stroke(
            resp.rect.expand(1.0),
            4.0,
            Stroke::new(1.5, if fits { t.accent } else { t.danger }),
            egui::StrokeKind::Outside,
        );
        if fits && crate::widgets::dropped::<EntityDrag>(&resp).is_some() {
            *target = Some(first);
        }
    }
    (*target != before, action)
}

/// A UI Rect's anchor presets, on one axis: where along its parent it's anchored (0, ½, 1),
/// or stretched (`None`).
const PRESETS: [Option<f32>; 4] = [Some(0.0), Some(0.5), Some(1.0), None];

/// The preset of one axis of anchors, if they are one.
fn axis_preset(min: f32, max: f32) -> Option<usize> {
    PRESETS.iter().position(|p| match p {
        Some(v) => (min - v).abs() < 1e-4 && (max - v).abs() < 1e-4,
        None => min.abs() < 1e-4 && (max - 1.0).abs() < 1e-4,
    })
}

/// Draws a preset's symbol in `r`: the parent's box, and the element anchored in it (a dot
/// at its anchor, a bar along a stretched axis).
fn paint_preset(p: &egui::Painter, r: Rect, h: Option<f32>, v: Option<f32>, color: Color32) {
    // Drawn to the button's size.
    let k = r.width().min(r.height());
    let outer = r.shrink((k * 0.14).max(3.0));
    p.rect_stroke(
        outer,
        1.0,
        Stroke::new((k * 0.03).max(1.0), color.gamma_multiply(0.5)),
        egui::StrokeKind::Inside,
    );
    let at = |f: Option<f32>, lo: f32, hi: f32| lo + (hi - lo) * f.unwrap_or(0.5);
    let c = egui::pos2(
        at(h, outer.left(), outer.right()),
        at(v, outer.top(), outer.bottom()),
    );
    let s = Stroke::new((k * 0.06).max(2.0), color);
    let gap = (k * 0.06).max(2.0);
    if h.is_none() {
        p.line_segment(
            [
                egui::pos2(outer.left() + gap, c.y),
                egui::pos2(outer.right() - gap, c.y),
            ],
            s,
        );
    }
    if v.is_none() {
        p.line_segment(
            [
                egui::pos2(c.x, outer.top() + gap),
                egui::pos2(c.x, outer.bottom() - gap),
            ],
            s,
        );
    }
    if h.is_some() && v.is_some() {
        p.circle_filled(c, (k * 0.08).max(2.5), color);
    }
}

/// Buttons side by side, each an icon (and what it does, on hover): the one picked as
/// selected. Which was clicked.
pub(crate) fn icon_segments(
    ui: &mut Ui,
    options: &[(&str, &str)],
    selected: usize,
) -> Option<usize> {
    let t = Tokens::get(ui.ctx());
    let size = vec2(26.0, 20.0);
    let (rect, _) =
        ui.allocate_exact_size(vec2(size.x * options.len() as f32, size.y), Sense::hover());
    ui.painter().rect_filled(rect, t.radius_sm, t.field);
    ui.painter().rect_stroke(
        rect,
        t.radius_sm,
        Stroke::new(1.0, t.field_border),
        egui::StrokeKind::Inside,
    );
    let mut clicked = None;
    for (k, (icon, tip)) in options.iter().enumerate() {
        let r = Rect::from_min_size(rect.min + vec2(size.x * k as f32, 0.0), size);
        let resp = ui
            .interact(r, ui.id().with(("segment", *icon)), Sense::click())
            .on_hover_text(*tip);
        resp.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Button, true, k == selected, *tip)
        });
        let on = k == selected;
        if on {
            ui.painter()
                .rect_filled(r.shrink(2.0), t.radius_sm, t.accent.gamma_multiply(0.35));
        } else if resp.hovered() {
            ui.painter()
                .rect_filled(r.shrink(2.0), t.radius_sm, t.hover);
        }
        crate::icons::paint(
            ui,
            Rect::from_center_size(r.center(), vec2(14.0, 14.0)),
            icon,
            14.0,
            if on { t.text } else { t.text_dim },
        );
        if resp.clicked() {
            clicked = Some(k);
        }
    }
    clicked
}

/// A text's horizontal and vertical alignment (its `align` and `vertical_align`) on one row:
/// two groups of buttons.
fn alignment_row(ui: &mut Ui, s: &mut dyn bevy_reflect::structs::Struct, overridden: bool) {
    const H: [(TextAlign, &str, &str); 4] = [
        (TextAlign::Left, "text-align-start", "Left"),
        (TextAlign::Center, "text-align-center", "Centre"),
        (TextAlign::Right, "text-align-end", "Right"),
        (TextAlign::Justify, "text-align-justify", "Justified"),
    ];
    const V: [(TextVAlign, &str, &str); 3] = [
        (TextVAlign::Top, "text-valign-top", "Top"),
        (TextVAlign::Middle, "text-valign-middle", "Middle"),
        (TextVAlign::Bottom, "text-valign-bottom", "Bottom"),
    ];
    let h = s
        .field("align")
        .and_then(|f| f.try_downcast_ref::<TextAlign>())
        .copied()
        .unwrap_or_default();
    let v = s
        .field("vertical_align")
        .and_then(|f| f.try_downcast_ref::<TextVAlign>())
        .copied()
        .unwrap_or_default();
    let (mut new_h, mut new_v) = (h, v);
    row(ui, "Alignment", overridden, None, |ui| {
        let hs: Vec<(&str, &str)> = H.iter().map(|(_, i, t)| (*i, *t)).collect();
        if let Some(k) = icon_segments(ui, &hs, H.iter().position(|x| x.0 == h).unwrap_or(1)) {
            new_h = H[k].0;
        }
        ui.add_space(10.0);
        let vs: Vec<(&str, &str)> = V.iter().map(|(_, i, t)| (*i, *t)).collect();
        if let Some(k) = icon_segments(ui, &vs, V.iter().position(|x| x.0 == v).unwrap_or(1)) {
            new_v = V[k].0;
        }
    });
    if new_h != h
        && let Some(f) = s.field_mut("align")
    {
        let _ = f.try_apply(&new_h);
    }
    if new_v != v
        && let Some(f) = s.field_mut("vertical_align")
    {
        let _ = f.try_apply(&new_v);
    }
}

/// The anchor presets of a UI Rect: a button showing the current one, opening a grid of the
/// sixteen (top, middle, bottom or stretched × left, centre, right or stretched). Shift also
/// sets the pivot there, Alt also the position (and, when stretched, the size: filling it).
fn anchor_presets(ui: &mut Ui, r: &mut umbara_scene::components::UiRect, id: egui::Id) {
    let t = Tokens::get(ui.ctx());
    let current = (
        axis_preset(r.anchor_min.x, r.anchor_max.x),
        axis_preset(r.anchor_min.y, r.anchor_max.y),
    );
    // A row of its own: the label where the others' are, the button (with room round it) in
    // the middle of where their values go.
    ui.add_space(4.0);
    let (row_rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), Sense::hover());
    let column = ui.data(|d| d.get_temp::<Rect>(value_column_id()));
    let (value_left, value_right) = value_span(column, row_rect);
    ui.painter().text(
        row_rect.left_center(),
        egui::Align2::LEFT_CENTER,
        "Anchors",
        egui::FontId::proportional(12.5),
        t.text_dim,
    );
    {
        {
            let rect = Rect::from_center_size(
                pos2((value_left + value_right) * 0.5, row_rect.center().y),
                vec2(46.0, 46.0),
            );
            let resp = ui
                .interact(rect, id.with("button"), Sense::click())
                .on_hover_text("Shift: the pivot too · Alt: the position too");
            let fill = if resp.hovered() { t.hover } else { t.field };
            ui.painter().rect_filled(rect, 5.0, fill);
            ui.painter().rect_stroke(
                rect,
                5.0,
                Stroke::new(1.0, t.field_border),
                egui::StrokeKind::Inside,
            );
            match current {
                (Some(h), Some(v)) => {
                    paint_preset(ui.painter(), rect, PRESETS[h], PRESETS[v], t.accent)
                }
                _ => {
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "Custom",
                        egui::FontId::proportional(10.5),
                        t.text_dim,
                    );
                }
            }
            egui::Popup::menu(&resp)
                .id(id)
                .style(theme::menu_style)
                .show(|ui| {
                    let (shift, alt) = ui.input(|i| (i.modifiers.shift, i.modifiers.alt));
                    ui.label(
                        RichText::new(
                            "Shift: pivot too
Alt: position too",
                        )
                        .size(11.0)
                        .color(t.text_faint),
                    );
                    egui::Grid::new(id.with("grid"))
                        .spacing([4.0, 4.0])
                        .show(ui, |ui| {
                            for (vi, v) in PRESETS.iter().enumerate() {
                                for (hi, h) in PRESETS.iter().enumerate() {
                                    let (cell, resp) =
                                        ui.allocate_exact_size(vec2(34.0, 34.0), Sense::click());
                                    let on = current == (Some(hi), Some(vi));
                                    let fill = if on {
                                        t.row_selected
                                    } else if resp.hovered() {
                                        t.hover
                                    } else {
                                        t.field
                                    };
                                    ui.painter().rect_filled(cell, 3.0, fill);
                                    paint_preset(ui.painter(), cell, *h, *v, t.text);
                                    if resp.clicked() {
                                        let span =
                                            |p: &Option<f32>| p.map_or((0.0, 1.0), |x| (x, x));
                                        let ((hx0, hx1), (vy0, vy1)) = (span(h), span(v));
                                        r.anchor_min = glam::Vec2::new(hx0, vy0);
                                        r.anchor_max = glam::Vec2::new(hx1, vy1);
                                        if shift {
                                            r.pivot =
                                                glam::Vec2::new(h.unwrap_or(0.5), v.unwrap_or(0.5));
                                        }
                                        if alt {
                                            r.position = glam::Vec2::ZERO;
                                            if h.is_none() {
                                                r.size.x = 0.0;
                                            }
                                            if v.is_none() {
                                                r.size.y = 0.0;
                                            }
                                        }
                                        ui.close();
                                    }
                                }
                                ui.end_row();
                            }
                        });
                });
        }
    }
    ui.add_space(4.0);
}

/// The Add Component menu's sections, in order.
const CATEGORIES: &[&str] = &[
    "Rendering",
    "Physics",
    "Navigation",
    "Audio",
    "UI",
    "Animation",
    "Effects",
    "Miscellaneous",
];

/// The Add Component section a component is listed in.
fn component_category(name: &str) -> &'static str {
    match name {
        "Camera" | "Light" | "Mesh Renderer" | "Camera Target" | "Volume" | "Reflection Probe"
        | "LOD Group" | "Occlusion Area" | "Light Probe Group" | "Realtime GI Volume"
        | "Planar Reflection" | "Spline" | "Spline Mesh" | "3D Text" | "Terrain" | "Wind Zone" => {
            "Rendering"
        }
        "Rigid Body"
        | "Collider"
        | "Character Controller"
        | "Joint"
        | "Wheel Collider"
        | "Anti-Roll Bar"
        | "Cloth" => "Physics",
        "Nav Agent" | "Nav Area" | "Nav Link" | "Nav Obstacle" => "Navigation",
        "Audio Source" | "Audio Listener" | "Reverb Zone" => "Audio",
        "Canvas" | "UI Rect" | "UI Image" | "UI Text" | "UI Button" | "UI Toggle" | "UI Slider"
        | "UI Input Field" | "UI Layout" | "UI Scroll" | "UI Mask" | "UI Group" | "UI Dropdown"
        | "UI Effects" | "UI Line" => "UI",
        "Animation" | "Animator" | "Skin" | "Blend Shapes" | "Two Bone IK" | "Look At"
        | "Vertex Cache" | "Surface Attachment" => "Animation",
        "Particle System" | "Decal" | "Line Renderer" | "Trail Renderer" => "Effects",
        _ => "Miscellaneous",
    }
}

fn add_component_button(ui: &mut Ui, scene: &mut Scene, all: &[Entity], ctx: &mut Context) {
    let t = Tokens::get(ui.ctx());
    let mut picked = None;
    let mut script = None;
    let mut paste = false;
    ui.vertical_centered(|ui| {
        let resp = widgets::add_button(ui, true, "square-plus", "Add Component");
        widgets::centered_menu(&resp)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                // As wide as the button, not as the window (the search box would stretch it).
                ui.set_width(240.0);
                // A search box on top: typing lists every match, components and scripts.
                let qid = egui::Id::new("add-component-search");
                let mut query: String = ui.data_mut(|d| d.get_temp(qid)).unwrap_or_default();
                // The match highlighted: ↑ and ↓ move it, Enter adds it (taken before the
                // search box sees them).
                let sel_id = qid.with("highlight");
                let mut highlight: usize = ui.data(|d| d.get_temp(sel_id)).unwrap_or(0);
                let (up, down, enter) = ui.input_mut(|i| {
                    (
                        i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                        i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                        i.key_pressed(egui::Key::Enter),
                    )
                });
                let before = query.clone();
                let edit = widgets::search_field(ui, &mut query, "Search", ui.available_width());
                if query != before {
                    highlight = 0;
                }
                if !edit.has_focus() && query.is_empty() {
                    edit.request_focus();
                }
                ui.data_mut(|d| d.insert_temp(qid, query.clone()));
                ui.add_space(4.0);
                let available: Vec<&'static ComponentInfo> = registry::components()
                    .iter()
                    .filter(|info| {
                        !info.hidden
                            && info.name != "Script"
                            && !all.iter().all(|&e| info.has(scene.world(), e))
                    })
                    .collect();
                let scripts: Vec<(String, String)> = ctx
                    .db
                    .of_kind(AssetKind::Script)
                    .chain(ctx.db.of_kind(AssetKind::WasmModule))
                    .map(|a| (a.guid.clone(), a.name()))
                    .collect();
                let q = query.trim().to_lowercase();
                if q.is_empty() {
                    for category in CATEGORIES {
                        let inside: Vec<_> = available
                            .iter()
                            .filter(|i| component_category(i.name) == *category)
                            .collect();
                        if inside.is_empty() {
                            continue;
                        }
                        ui.menu_button(*category, |ui| {
                            for info in inside {
                                if ui.button(info.name).clicked() {
                                    picked = Some(*info);
                                }
                            }
                        });
                    }
                    ui.menu_button("Scripts", |ui| {
                        for (guid, name) in &scripts {
                            if ui.button(name).clicked() {
                                script = Some(guid.clone());
                            }
                        }
                        if scripts.is_empty() {
                            ui.label(
                                RichText::new("No scripts yet: create one in the Project panel")
                                    .color(t.text_faint),
                            );
                        }
                    });
                } else {
                    // Components first, then scripts; names that start with what's typed
                    // before those that only hold it.
                    let mut hits: Vec<(bool, String, Result<&'static ComponentInfo, String>)> =
                        Vec::new();
                    for info in &available {
                        let n = info.name.to_lowercase();
                        if n.contains(&q) {
                            let label =
                                format!("{}  ·  {}", info.name, component_category(info.name));
                            hits.push((!n.starts_with(&q), label, Ok(*info)));
                        }
                    }
                    for (guid, name) in &scripts {
                        let n = name.to_lowercase();
                        if n.contains(&q) {
                            hits.push((
                                !n.starts_with(&q),
                                format!("{name}  ·  Script"),
                                Err(guid.clone()),
                            ));
                        }
                    }
                    hits.sort_by_key(|h| h.0);
                    let any = !hits.is_empty();
                    if any {
                        let last = hits.len() - 1;
                        highlight = highlight.min(last);
                        if down {
                            highlight = (highlight + 1).min(last);
                        }
                        if up {
                            highlight = highlight.saturating_sub(1);
                        }
                    }
                    for (k, (_, label, hit)) in hits.iter().enumerate() {
                        let resp = ui.add(
                            egui::Button::selectable(k == highlight, label.as_str())
                                .min_size(vec2(ui.available_width(), 0.0)),
                        );
                        if k == highlight && (up || down) {
                            resp.scroll_to_me(None);
                        }
                        if resp.clicked() || (enter && k == highlight) {
                            match hit {
                                Ok(info) => picked = Some(*info),
                                Err(guid) => script = Some(guid.clone()),
                            }
                        }
                    }
                    if !any {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.add_space(8.0);
                            ui.label(RichText::new("Nothing matches").color(t.text_faint));
                        });
                        ui.add_space(6.0);
                    }
                }
                ui.data_mut(|d| d.insert_temp(sel_id, highlight));
                if picked.is_some() || script.is_some() {
                    ui.data_mut(|d| {
                        d.remove::<String>(qid);
                        d.remove::<usize>(sel_id);
                    });
                    ui.close();
                }
                if let Some(c) = ctx.clipboard.as_ref() {
                    ui.separator();
                    if ui
                        .button(format!(
                            "Paste Component As New ({})",
                            copied_label(c, ctx.db)
                        ))
                        .clicked()
                    {
                        paste = true;
                    }
                }
            });
    });
    for &e in all {
        if let Some(info) = picked
            && !info.has(scene.world(), e)
        {
            info.insert_default(scene.world_mut(), e);
            // At the bottom, where it was asked for.
            registry::put_last(scene.world_mut(), e, info.name);
        }
        if let Some(guid) = &script {
            add_script(scene, e, guid);
        }
        if paste && let Some(c) = ctx.clipboard.clone() {
            paste_as_new(scene, e, c);
        }
    }
}

/// What a field's context menu asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RowAction {
    Copy,
    Paste,
    Reset,
    /// A prefab instance's override: back to the prefab's value.
    Revert,
    /// A prefab instance's override: into the prefab.
    Apply,
}

/// What a field's context menu offers besides the prefab's Revert and Apply.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RowMenu {
    pub copy: bool,
    /// A copied value fits.
    pub paste: bool,
    /// It has a default to go back to.
    pub reset: bool,
}

/// Copies `field` for Paste (and its text to the system clipboard): see [`crate::clipboard`].
pub(crate) fn copy_field(ui: &Ui, field: &dyn PartialReflect) {
    crate::clipboard::copy_reflect(ui, field);
}

/// Whether the copied value fits `field` (a colour into a colour, a number into a number…).
pub(crate) fn can_paste(field: &dyn PartialReflect) -> bool {
    crate::clipboard::can_paste_reflect(field)
}

/// Puts the copied value into `field`; whether it fit.
pub(crate) fn paste_field(field: &mut dyn PartialReflect) -> bool {
    crate::clipboard::paste_reflect(field)
}

/// A label on the left, the value's widgets filling the rest of the row. The value lives in a
/// clipped box of its own, so a wide number can't push the panel wider. An overridden field
/// (of a prefab instance) has a bold label and a blue mark; right-clicking it offers Revert.
/// Returns true when Revert was picked.
pub(crate) fn row(
    ui: &mut Ui,
    label: &str,
    overridden: bool,
    tooltip: Option<&str>,
    add: impl FnOnce(&mut Ui),
) -> bool {
    row_with_menu(ui, label, overridden, tooltip, RowMenu::default(), add)
        == Some(RowAction::Revert)
}

/// [`row`], whose label's context menu also offers `menu`'s Copy, Paste and Reset (and, on
/// an override, Apply to Prefab).
pub(crate) fn row_with_menu(
    ui: &mut Ui,
    label: &str,
    overridden: bool,
    tooltip: Option<&str>,
    menu: RowMenu,
    add: impl FnOnce(&mut Ui),
) -> Option<RowAction> {
    let t = Tokens::get(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
    let column = ui.data(|d| d.get_temp::<Rect>(value_column_id()));
    let (value_left, value_right) = value_span(column, rect);
    let label_rect = Rect::from_min_max(rect.min, pos2(value_left - 8.0, rect.bottom()));
    if overridden {
        ui.painter().rect_filled(
            Rect::from_min_size(label_rect.min - vec2(8.0, 0.0), vec2(2.0, rect.height())),
            0.0,
            PREFAB_BLUE,
        );
    }
    ui.painter().with_clip_rect(label_rect).text(
        label_rect.left_center(),
        egui::Align2::LEFT_CENTER,
        label,
        if overridden {
            theme::semibold(12.5)
        } else {
            egui::FontId::proportional(12.5)
        },
        if overridden { t.text } else { t.text_dim },
    );
    // By its place, not its label alone: two rows may read the same (a shader's `tiling`
    // property and the material's own Tiling).
    let resp = ui.interact(
        label_rect,
        ui.auto_id_with(("row-label", label)),
        Sense::click(),
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, label));
    let resp = match tooltip {
        Some(tip) => resp.on_hover_text(tip),
        None => resp,
    };
    let value_rect = Rect::from_min_max(
        pos2(value_left, rect.top()),
        pos2(value_right, rect.bottom()),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(value_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    // A little room around the value, so fields' and dropdowns' outlines (drawn on their
    // border) aren't cut.
    child.set_clip_rect(value_rect.expand2(vec2(2.0, 3.0)).intersect(ui.clip_rect()));
    add(&mut child);
    let mut picked = None;
    let any = menu.copy || menu.reset || overridden;
    if any {
        // A right-click on the label, or on the value (a colour, a gradient, a number…).
        let on_value =
            ui.rect_contains_pointer(value_rect) && ui.input(|i| i.pointer.secondary_clicked());
        let open = if resp.secondary_clicked() || on_value {
            Some(egui::SetOpenCommand::Bool(true))
        } else if resp.clicked() {
            Some(egui::SetOpenCommand::Bool(false))
        } else {
            None
        };
        egui::Popup::context_menu(&resp)
            .open_memory(open)
            .style(theme::menu_style)
            .show(|ui| {
                if menu.copy && ui.button("Copy").clicked() {
                    picked = Some(RowAction::Copy);
                }
                if menu.copy
                    && ui
                        .add_enabled(menu.paste, egui::Button::new("Paste"))
                        .clicked()
                {
                    picked = Some(RowAction::Paste);
                }
                if menu.reset && ui.button("Reset to Default").clicked() {
                    picked = Some(RowAction::Reset);
                }
                if overridden {
                    if menu.copy || menu.reset {
                        ui.separator();
                    }
                    if menu.copy && ui.button("Apply to Prefab").clicked() {
                        picked = Some(RowAction::Apply);
                    }
                    if ui.button("Revert").clicked() {
                        picked = Some(RowAction::Revert);
                    }
                }
            });
    }
    picked
}

pub(crate) fn value_column_id() -> egui::Id {
    egui::Id::new("inspector-value-column")
}

/// While the Inspector is drawn: its content, edge to edge (`None` after). Rows inside it put
/// their values on one column, from the same place to the same edge, however deep in
/// sections they are.
pub(crate) fn set_value_column(ui: &Ui, content: Option<Rect>) {
    ui.data_mut(|d| match content {
        Some(r) => {
            d.insert_temp(value_column_id(), r);
        }
        None => d.remove::<Rect>(value_column_id()),
    });
}

/// Where a row's value starts and ends: after a label 40% as wide as the row, to its end. In
/// the Inspector (`column`), it starts where a row at its sections' first level starts it,
/// however deep the row is.
pub(crate) fn value_span(column: Option<Rect>, row: Rect) -> (f32, f32) {
    let label = |w: f32| (w * 0.4).clamp(80.0, 175.0);
    match column.filter(|c| row.left() >= c.left() - 0.5 && row.right() <= c.right() + 0.5) {
        Some(c) => {
            // A section body's margins (see `body`).
            let (left, right) = (c.left() + 14.0, c.right() - 10.0);
            let start = left + label(right - left) + 8.0;
            (start.max(row.left() + 60.0), row.right())
        }
        None => (row.left() + label(row.width()) + 8.0, row.right()),
    }
}

/// What a component's field menu asked the editor for (a prefab's override).
pub(crate) enum FieldRequest {
    Revert(String),
    Apply(String),
}

/// A component's fields. `overrides` are the paths a prefab instance overrides; `defaults`, a
/// new component of the kind (for Reset). Copy, Paste and Reset happen here; returns a
/// prefab override's Revert or Apply.
fn reflected_struct(
    ui: &mut Ui,
    value: &mut dyn Reflect,
    id: egui::Id,
    overrides: &[&str],
    defaults: Option<&dyn Reflect>,
    ctx: &mut Context,
) -> Option<FieldRequest> {
    if value
        .as_partial_reflect()
        .try_downcast_ref::<umbara_scene::particles::ParticleSystem>()
        .is_some()
    {
        return particle_modules(ui, value, id, overrides, defaults, ctx);
    }
    reflected_fields(ui, value, id, overrides, defaults, None, ctx)
}

/// A particle system's fields by module, each folding (its title; `None`: the groups that
/// fold by themselves, noise, collision…).
const PARTICLE_MODULES: &[(Option<&str>, &[&str])] = &[
    (
        Some("Main"),
        &[
            "play_on_start",
            "looping",
            "duration",
            "max_particles",
            "world_space",
        ],
    ),
    (Some("Emission"), &["rate", "bursts"]),
    (Some("Shape"), &["shape", "radius", "angle", "box_size"]),
    (
        Some("Lifetime & Speed"),
        &["lifetime_min", "lifetime_max", "speed_min", "speed_max"],
    ),
    (
        Some("Size"),
        &["size_min", "size_max", "end_size", "size_over_life"],
    ),
    (
        Some("Colour"),
        &[
            "color",
            "end_color",
            "opacity",
            "end_opacity",
            "color_over_life",
            "intensity",
        ],
    ),
    (Some("Motion"), &["gravity", "drag", "spin_min", "spin_max"]),
    (None, &["noise", "collision", "trails", "sub_emitter"]),
    (
        Some("Render"),
        &[
            "blend",
            "render",
            "stretch",
            "mesh",
            "texture",
            "texture_sheet",
        ],
    ),
];

/// A particle system's inspector: its modules, each a fold of its fields (those the shape and
/// the render mode use alone), then any field no module lists.
fn particle_modules(
    ui: &mut Ui,
    value: &mut dyn Reflect,
    id: egui::Id,
    overrides: &[&str],
    defaults: Option<&dyn Reflect>,
    ctx: &mut Context,
) -> Option<FieldRequest> {
    let t = Tokens::get(ui.ctx());
    let mut out = None;
    for (title, fields) in PARTICLE_MODULES {
        let open = match title {
            Some(title) => {
                let open_id = id.with(("module", *title));
                let mut open: bool = ui.data_mut(|d| *d.get_persisted_mut_or(open_id, true));
                ui.add_space(2.0);
                let (rect, resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::click());
                if resp.hovered() {
                    ui.painter().rect_filled(rect, t.radius_sm, t.hover);
                }
                icons::paint(
                    ui,
                    Rect::from_center_size(rect.left_center() + vec2(6.0, 0.0), vec2(12.0, 12.0)),
                    if open {
                        "chevron-down"
                    } else {
                        "chevron-right"
                    },
                    12.0,
                    t.text_faint,
                );
                ui.painter().text(
                    pos2(rect.left() + 18.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    *title,
                    theme::semibold(12.5),
                    t.text,
                );
                resp.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::CollapsingHeader, true, *title)
                });
                if resp.clicked() {
                    open = !open;
                    ui.data_mut(|d| d.insert_persisted(open_id, open));
                }
                open
            }
            None => true,
        };
        if open {
            let r = egui::Frame::new()
                .inner_margin(egui::Margin {
                    left: if title.is_some() { 10 } else { 0 },
                    right: 0,
                    top: 0,
                    bottom: 4,
                })
                .show(ui, |ui| {
                    reflected_fields(ui, value, id, overrides, defaults, Some(fields), ctx)
                })
                .inner;
            out = out.or(r);
        }
    }
    // Anything added later and not yet in a module.
    let listed: Vec<&str> = PARTICLE_MODULES
        .iter()
        .flat_map(|(_, f)| f.iter().copied())
        .collect();
    let rest: Vec<String> = match value.reflect_ref() {
        ReflectRef::Struct(s) => (0..s.field_len())
            .filter_map(|i| s.name_at(i))
            .filter(|n| *n != "enabled" && !listed.contains(n))
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    };
    if !rest.is_empty() {
        let rest: Vec<&str> = rest.iter().map(String::as_str).collect();
        out = out.or(reflected_fields(
            ui,
            value,
            id,
            overrides,
            defaults,
            Some(&rest),
            ctx,
        ));
    }
    out
}

/// A particle system's fields its shape, render mode or curves leave unused.
fn particle_field_unused(value: &dyn PartialReflect, field: &str) -> bool {
    use umbara_scene::particles::{EmitShape, ParticleRender, ParticleSystem};
    let Some(p) = value.try_downcast_ref::<ParticleSystem>() else {
        return false;
    };
    match field {
        "radius" => !matches!(
            p.shape,
            EmitShape::Sphere | EmitShape::Hemisphere | EmitShape::Cone
        ),
        "angle" => p.shape != EmitShape::Cone,
        "box_size" => p.shape != EmitShape::Box,
        "stretch" => p.render != ParticleRender::Stretched,
        "mesh" => p.render != ParticleRender::Mesh,
        "end_size" => !p.size_over_life.is_empty(),
        "color" | "end_color" | "opacity" | "end_opacity" => !p.color_over_life.is_empty(),
        _ => false,
    }
}

/// A random range's row: its least and its most, side by side (the most kept at least the
/// least).
fn range_row(
    ui: &mut Ui,
    label: &str,
    overridden: bool,
    lo: &mut f32,
    hi: &mut f32,
    range: Option<(f64, f64)>,
) {
    let t = Tokens::get(ui.ctx());
    let before = (*lo, *hi);
    row(
        ui,
        label,
        overridden,
        Some("Each particle gets a random value between these two"),
        |ui| {
            let gap = 16.0;
            let w =
                ((ui.available_width() - gap - 2.0 * ui.spacing().item_spacing.x) / 2.0).max(24.0);
            let opts = crate::number::NumberOpts {
                range,
                width: Some(w),
                ..Default::default()
            };
            crate::number::number(ui, lo, opts).on_hover_text("Least");
            let (r, _) = ui.allocate_exact_size(vec2(gap, 20.0), Sense::hover());
            ui.painter().text(
                r.center(),
                egui::Align2::CENTER_CENTER,
                "–",
                egui::FontId::proportional(12.5),
                t.text_faint,
            );
            crate::number::number(ui, hi, opts).on_hover_text("Most");
        },
    );
    if *lo != before.0 && *lo > *hi {
        *hi = *lo;
    } else if *hi != before.1 && *hi < *lo {
        *lo = *hi;
    }
}

/// [`reflected_struct`], its fields among `only` alone (all: `None`).
fn reflected_fields(
    ui: &mut Ui,
    value: &mut dyn Reflect,
    id: egui::Id,
    overrides: &[&str],
    defaults: Option<&dyn Reflect>,
    only: Option<&[&str]>,
    ctx: &mut Context,
) -> Option<FieldRequest> {
    // Fields the other fields make meaningless (an orthographic camera's field of view…), and
    // an LOD group's levels (its bar edits them).
    let lod = value
        .as_partial_reflect()
        .try_downcast_ref::<umbara_scene::components::LodGroup>()
        .is_some();
    let hidden: Vec<String> = match value.reflect_ref() {
        ReflectRef::Struct(s) => (0..s.field_len())
            .filter_map(|i| s.name_at(i))
            .filter(|n| {
                !umbara_scene::components::field_applies(value.as_partial_reflect(), n)
                    || (lod && matches!(*n, "lod1" | "lod2" | "lod3" | "cull"))
                    // A renderer's or light's light layers, while they're off.
                    || (*n == "light_layers"
                        && ctx.light_layers.is_empty()
                        && s.field(n).is_some_and(|f| f.try_downcast_ref::<u8>().is_some()))
                    || particle_field_unused(value.as_partial_reflect(), n)
            })
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    };
    let ReflectMut::Struct(s) = value.reflect_mut() else {
        ui.label("(not a struct)");
        return None;
    };
    let mut revert = None;
    // A renderer's tint and base map: what changes its material for it alone, folded away
    // while unused (open by itself when either is set).
    let renderer = s.field("material").is_some_and(|f| {
        f.try_downcast_ref::<umbara_scene::components::MaterialRef>()
            .is_some()
    }) && s
        .field("color")
        .is_some_and(|f| f.try_downcast_ref::<Color>().is_some())
        && s.field("texture")
            .is_some_and(|f| f.try_downcast_ref::<TextureRef>().is_some());
    let mut overrides_open = true;
    if renderer {
        let used = s
            .field("color")
            .and_then(|f| f.try_downcast_ref::<Color>())
            .is_some_and(|c| {
                *c != Color::WHITE && *c != umbara_scene::components::MeshRenderer::SHAPE_GREY
            })
            || s.field("texture")
                .and_then(|f| f.try_downcast_ref::<TextureRef>())
                .is_some_and(|t| !t.0.is_empty());
        let open_id = id.with("material-overrides");
        overrides_open = used || ui.data_mut(|d| *d.get_persisted_mut_or(open_id, false));
        let t = Tokens::get(ui.ctx());
        let resp = ui
            .add_enabled(
                !used,
                egui::Button::image_and_text(
                    icons::image(
                        if overrides_open {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        },
                        12.0,
                        t.text_faint,
                    ),
                    RichText::new("Material Overrides")
                        .size(12.0)
                        .color(t.text_dim),
                )
                .frame(false),
            )
            .on_hover_text(
                "A tint and a base map for this renderer alone, over its material's \
                             (the material itself is unchanged)",
            )
            .on_disabled_hover_text("Open while a tint or a base map is set");
        if resp.clicked() {
            ui.data_mut(|d| d.insert_persisted(open_id, !overrides_open));
        }
    }
    // A text's alignments: on one row, as two groups of buttons.
    let aligned = s
        .field("align")
        .is_some_and(|f| f.try_downcast_ref::<TextAlign>().is_some())
        && s.field("vertical_align")
            .is_some_and(|f| f.try_downcast_ref::<TextVAlign>().is_some());
    for i in 0..s.field_len() {
        let name = s.name_at(i).unwrap_or_default().to_owned();
        // In the title bar instead.
        if name == "enabled"
            || hidden.contains(&name)
            || only.is_some_and(|o| !o.contains(&name.as_str()))
        {
            continue;
        }
        if aligned && name == "vertical_align" {
            continue;
        }
        if renderer && !overrides_open && matches!(name.as_str(), "color" | "texture") {
            continue;
        }
        // A random range (`lifetime_min` and `lifetime_max`): one row, both ends.
        let f32_field = |s: &dyn bevy_reflect::structs::Struct, n: &str| {
            s.field(n)
                .and_then(|f| f.try_downcast_ref::<f32>())
                .copied()
        };
        if let Some(base) = name.strip_suffix("_max")
            && f32_field(&*s, &name).is_some()
            && f32_field(&*s, &format!("{base}_min")).is_some()
            && !hidden.iter().any(|h| *h == format!("{base}_min"))
        {
            continue;
        }
        if let Some(base) = name.strip_suffix("_min")
            && let Some(mut lo) = f32_field(&*s, &name)
            && let max_name = format!("{base}_max")
            && let Some(mut hi) = f32_field(&*s, &max_name)
            && !hidden.contains(&max_name)
        {
            let overridden = overrides.iter().any(|o| *o == name || *o == max_name);
            let range = range_for(&name).map(|r| (f64::from(*r.start()), f64::from(*r.end())));
            range_row(ui, &field_label(base), overridden, &mut lo, &mut hi, range);
            if let Some(f) = s.field_mut(&name) {
                let _ = f.try_apply(&lo);
            }
            if let Some(f) = s.field_mut(&max_name) {
                let _ = f.try_apply(&hi);
            }
            continue;
        }
        if aligned && name == "align" {
            let overridden = overrides
                .iter()
                .any(|o| *o == "align" || *o == "vertical_align");
            alignment_row(ui, s, overridden);
            continue;
        }
        let Some(field) = s.field_at_mut(i) else {
            continue;
        };
        // The functions an interface event calls: a list of its own, across the row.
        if let Some(calls) = field.try_downcast_mut::<Vec<umbara_scene::components::EventCall>>() {
            ui.push_id(&name, |ui| {
                event_calls_ui(ui, &name, calls, id.with(&name), ctx);
            });
            continue;
        }
        // A group of fields (a particle system's noise, collision…), or a list (bursts,
        // curve points): a fold of their own, across the row.
        if is_group(field) || is_list(field) {
            ui.push_id(&name, |ui| {
                group_or_list_ui(ui, &name, field, id.with(&name), ctx)
            });
            continue;
        }
        let under = format!("{name}.");
        let overridden = overrides
            .iter()
            .any(|o| *o == name || o.starts_with(&under));
        // Where the entities selected differ and the widget can't say so itself: after its
        // label.
        let (shown, tip) = match (renderer, name.as_str()) {
            (true, "color") => (
                "Tint".to_owned(),
                Some("Multiplies the material's base colour, for this renderer alone"),
            ),
            (true, "texture") => (
                "Base Map".to_owned(),
                Some(
                    "Replaces the material's base map, for this renderer alone (none: the material's)",
                ),
            ),
            _ => (field_label(&name), None),
        };
        let label = if is_mixed(&ctx.mixed, &format!("{}{name}", ctx.prefix))
            && !shows_mixed(field, &name)
        {
            format!("{shown}  —")
        } else {
            shown
        };
        let default = defaults.and_then(|d| {
            use bevy_reflect::GetPath;
            d.reflect_path(name.as_str()).ok()
        });
        let menu = RowMenu {
            copy: true,
            paste: can_paste(field),
            reset: default.is_some(),
        };
        match row_with_menu(ui, &label, overridden, tip, menu, |ui| {
            field_ui(ui, &name, &mut *field, id.with(&name), ctx);
        }) {
            Some(RowAction::Copy) => copy_field(ui, field),
            Some(RowAction::Paste) => {
                paste_field(field);
            }
            Some(RowAction::Reset) => {
                if let Some(d) = default {
                    let _ = field.try_apply(d);
                }
            }
            Some(RowAction::Revert) => revert = Some(FieldRequest::Revert(name)),
            Some(RowAction::Apply) => revert = Some(FieldRequest::Apply(name)),
            None => {}
        }
    }
    revert
}

/// The fields of `info`'s component (paths, `position.x`) where the entities of `all` differ
/// from `e`'s.
pub(crate) fn mixed_paths(
    info: &ComponentInfo,
    scene: &Scene,
    e: Entity,
    all: &[Entity],
) -> Vec<String> {
    let world = scene.world();
    let mut first: Option<Box<dyn Reflect>> = None;
    info.edit(world, e, &mut |v| first = v.reflect_clone().ok());
    let Some(first) = first else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    for &x in all.iter().filter(|&&x| x != e) {
        let mut differ = Vec::new();
        info.edit(world, x, &mut |v| {
            changed_paths(
                first.as_partial_reflect(),
                v.as_partial_reflect(),
                "",
                &mut differ,
            );
        });
        for p in differ {
            if !out.contains(&p) {
                out.push(p);
            }
        }
    }
    out
}

/// Whether `path`, or a field within it, is among the `mixed` ones.
pub(crate) fn is_mixed(mixed: &[String], path: &str) -> bool {
    mixed
        .iter()
        .any(|m| m == path || (m.starts_with(path) && m[path.len()..].starts_with('.')))
}

/// Whether a field's widget shows "—" itself when the selection differs there (numbers,
/// vectors, rotations, ticks, dropdowns); the rest get it after their label.
fn shows_mixed(field: &dyn PartialReflect, name: &str) -> bool {
    let number = field.try_downcast_ref::<f32>().is_some()
        && range_for(name).is_none_or(|r| *r.end() >= 1.0e5);
    number
        || field.try_downcast_ref::<bool>().is_some()
        || field.try_downcast_ref::<Vec3>().is_some()
        || field.try_downcast_ref::<glam::Vec2>().is_some()
        || field.try_downcast_ref::<Quat>().is_some()
        || matches!(field.reflect_ref(), ReflectRef::Enum(_))
}

/// Whether a field is a group of fields of its own (a struct the rows don't show in one:
/// not a vector, a rotation, a colour or an entity).
fn is_group(field: &dyn PartialReflect) -> bool {
    matches!(field.reflect_ref(), ReflectRef::Struct(_))
        && !field.reflect_type_path().starts_with("glam::")
        && field
            .try_downcast_ref::<umbara_scene::components::Color>()
            .is_none()
        && field
            .try_downcast_ref::<umbara_scene::components::Rgba>()
            .is_none()
        && field
            .try_downcast_ref::<umbara_scene::components::EntityId>()
            .is_none()
        && field
            .try_downcast_ref::<umbara_scene::curves::Curve>()
            .is_none()
        && field
            .try_downcast_ref::<umbara_scene::curves::Gradient>()
            .is_none()
}

/// Whether a field is a list its row can't show (all but blend shapes' weights).
fn is_list(field: &dyn PartialReflect) -> bool {
    matches!(field.reflect_ref(), ReflectRef::List(_))
        && field.try_downcast_ref::<Vec<f32>>().is_none()
}

/// A new element for a list field (its type's default), if its type is known here.
fn new_element(field: &dyn PartialReflect) -> Option<Box<dyn PartialReflect>> {
    use umbara_scene::particles::{Burst, CurveKey, GradientKey};
    if field.try_downcast_ref::<Vec<Burst>>().is_some() {
        return Some(Box::new(Burst::default()));
    }
    if field.try_downcast_ref::<Vec<CurveKey>>().is_some() {
        return Some(Box::new(CurveKey::default()));
    }
    if field.try_downcast_ref::<Vec<GradientKey>>().is_some() {
        return Some(Box::new(GradientKey::default()));
    }
    if field.try_downcast_ref::<Vec<glam::Vec3>>().is_some() {
        return Some(Box::new(glam::Vec3::ZERO));
    }
    if field.try_downcast_ref::<Vec<glam::Vec2>>().is_some() {
        return Some(Box::new(glam::Vec2::ZERO));
    }
    None
}

/// A group's or a list's fold: its title (with the group's *Enabled* as a checkbox, and the
/// list's length), then its fields (each of a list's elements with a button taking it out,
/// and one adding another).
fn group_or_list_ui(
    ui: &mut Ui,
    name: &str,
    field: &mut dyn PartialReflect,
    id: egui::Id,
    ctx: &mut Context,
) {
    let t = Tokens::get(ui.ctx());
    let list_len = match field.reflect_ref() {
        ReflectRef::List(l) => Some(l.len()),
        _ => None,
    };
    let title = match list_len {
        Some(n) => format!("{} ({n})", field_label(name)),
        None => field_label(name),
    };
    let open_id = id.with("open");
    let mut open: bool = ui.data_mut(|d| *d.get_persisted_mut_or(open_id, false));
    // The title row: the fold's arrow, the enabled checkbox (a group's), the name.
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::click());
    let mut enabled: Option<bool> = match field.reflect_ref() {
        ReflectRef::Struct(s) => s
            .field("enabled")
            .and_then(|f| f.try_downcast_ref::<bool>())
            .copied(),
        _ => None,
    };
    crate::icons::paint(
        ui,
        Rect::from_center_size(rect.left_center() + vec2(6.0, 0.0), vec2(12.0, 12.0)),
        if open {
            "chevron-down"
        } else {
            "chevron-right"
        },
        12.0,
        t.text_faint,
    );
    let mut x = rect.left() + 16.0;
    if let Some(on) = &mut enabled {
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(Rect::from_min_size(pos2(x, rect.top()), vec2(22.0, 22.0)))
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        if widgets::checkbox(&mut child, on, 20.0).changed()
            && let ReflectMut::Struct(s) = field.reflect_mut()
            && let Some(f) = s.field_mut("enabled")
        {
            let _ = f.try_apply(&*on);
        }
        x += 22.0;
    }
    ui.painter().text(
        pos2(x + 4.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        title,
        theme::medium(12.5),
        if enabled == Some(false) {
            t.text_faint
        } else {
            t.text
        },
    );
    if resp.clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_persisted(open_id, open));
    }
    if !open {
        return;
    }
    let indent = |ui: &mut Ui, add: &mut dyn FnMut(&mut Ui)| {
        egui::Frame::new()
            .inner_margin(egui::Margin {
                left: 14,
                right: 0,
                top: 2,
                bottom: 6,
            })
            .show(ui, |ui| add(ui));
    };
    let element = new_element(field);
    match field.reflect_mut() {
        ReflectMut::Struct(_) => {
            if let Some(r) = field.try_as_reflect_mut() {
                let outer = std::mem::take(&mut ctx.prefix);
                ctx.prefix = format!("{outer}{name}.");
                indent(ui, &mut |ui| {
                    let _ = reflected_struct(ui, r, id.with("fields"), &[], None, ctx);
                });
                ctx.prefix = outer;
            }
        }
        ReflectMut::List(list) => {
            let mut remove = None;
            indent(ui, &mut |ui| {
                for i in 0..list.len() {
                    let Some(item) = list.get_mut(i) else {
                        continue;
                    };
                    ui.push_id(i, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("{}", i + 1)).color(t.text_faint));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if crate::icons::remove_button(ui, "Remove from the list")
                                        .clicked()
                                    {
                                        remove = Some(i);
                                    }
                                },
                            );
                        });
                        if matches!(item.reflect_ref(), ReflectRef::Struct(_))
                            && let Some(r) = item.try_as_reflect_mut()
                        {
                            let _ = reflected_struct(ui, r, id.with(("item", i)), &[], None, ctx);
                        } else {
                            row(ui, "Value", false, None, |ui| {
                                field_ui(ui, name, item, id.with(("item", i)), ctx);
                            });
                        }
                    });
                }
            });
            if let Some(i) = remove {
                let _ = list.remove(i);
            }
            ui.horizontal(|ui| {
                ui.add_space(14.0);
                if ui
                    .add_enabled(element.is_some(), egui::Button::new("Add"))
                    .clicked()
                    && let Some(e) = element
                {
                    list.push(e);
                }
            });
        }
        _ => {}
    }
}

/// The functions an interface event (`name`: `on_click`…) calls, each in a box: the entity
/// whose scripts it calls (none: this one), the function (from those scripts), and what it's
/// given; **+** adds one, **x** takes it away.
fn event_calls_ui(
    ui: &mut Ui,
    name: &str,
    calls: &mut Vec<umbara_scene::components::EventCall>,
    id: egui::Id,
    ctx: &mut Context,
) {
    use umbara_scene::components::{EventArgument, EventCall};
    let t = Tokens::get(ui.ctx());
    // Whether the event has a value of its own to pass on.
    let has_value = name != "on_click";
    ui.add_space(2.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(field_label(name)).font(theme::medium(12.5)));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if icons::small_button(ui, "plus", "Add a function to call").clicked() {
                calls.push(EventCall::default());
            }
        });
    });
    if calls.is_empty() {
        ui.label(
            RichText::new("Calls nothing: + adds a function of a script to call")
                .italics()
                .color(t.text_faint),
        );
    }
    let mut remove = None;
    for (i, call) in calls.iter_mut().enumerate() {
        ui.push_id(i, |ui| {
            egui::Frame::new()
                .stroke(Stroke::new(1.0, t.field_border))
                .corner_radius(t.radius_sm)
                .inner_margin(egui::Margin::same(6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{}", i + 1)).color(t.text_faint));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if icons::remove_button(ui, "Remove this call").clicked() {
                                remove = Some(i);
                            }
                        });
                    });
                    row(
                        ui,
                        "Target",
                        false,
                        Some("The entity whose scripts it calls (none: this one)"),
                        |ui| {
                            let mut target = (call.target.0 != 0).then_some(call.target);
                            let (changed, action) = entity_picker(
                                ui,
                                id.with((i, "target")),
                                &mut target,
                                &ctx.entities,
                                &[],
                            );
                            if changed {
                                call.target = target.unwrap_or(EntityId(0));
                            }
                            if action.is_some() {
                                ctx.pending = action;
                            }
                        },
                    );
                    row(
                        ui,
                        "Function",
                        false,
                        Some("Called as function(self, argument) on the target's scripts"),
                        |ui| {
                            let target = if call.target.0 == 0 {
                                ctx.events.inspected
                            } else {
                                call.target
                            };
                            let scripts = ctx.events.scripts.get(&target);
                            let named = scripts
                                .and_then(|s| s.iter().find(|s| s.guid == call.script.guid()))
                                .map(|s| s.name.as_str());
                            let shown = match (call.function.trim(), named) {
                                ("", _) => "No Function".to_owned(),
                                (f, Some(s)) => format!("{s} › {f}"),
                                (f, None) => f.to_owned(),
                            };
                            let any =
                                scripts.is_some_and(|s| s.iter().any(|s| !s.functions.is_empty()));
                            if !any {
                                // No script there to list: typed.
                                ui.add(
                                    widgets::text_field(&mut call.function)
                                        .hint_text("function")
                                        .desired_width(f32::INFINITY),
                                );
                                return;
                            }
                            widgets::combo(id.with((i, "function")))
                                .selected_text(shown)
                                .width(ui.available_width())
                                .height(320.0)
                                .show_ui(ui, |ui| {
                                    if ui
                                        .selectable_label(call.function.is_empty(), "No Function")
                                        .clicked()
                                    {
                                        call.function.clear();
                                        call.script = Default::default();
                                    }
                                    for s in scripts.into_iter().flatten() {
                                        for f in &s.functions {
                                            let on = call.function == *f
                                                && (call.script.guid().is_empty()
                                                    || call.script.guid() == s.guid);
                                            if ui
                                                .selectable_label(on, format!("{} › {f}", s.name))
                                                .clicked()
                                            {
                                                call.function = f.clone();
                                                call.script =
                                                    umbara_scene::components::ScriptRef::new(
                                                        &s.guid,
                                                    );
                                            }
                                        }
                                    }
                                });
                        },
                    );
                    row(
                        ui,
                        "Argument",
                        false,
                        Some("What the function is given"),
                        |ui| {
                            let label = |a: EventArgument| match a {
                                EventArgument::None => "None",
                                EventArgument::EventValue => "Event Value",
                                EventArgument::Bool => "Bool",
                                EventArgument::Number => "Number",
                                EventArgument::Text => "Text",
                            };
                            ui.horizontal(|ui| {
                                widgets::combo(id.with((i, "argument")))
                                    .selected_text(label(call.argument))
                                    .width(110.0)
                                    .show_ui(ui, |ui| {
                                        for a in [
                                            EventArgument::None,
                                            EventArgument::EventValue,
                                            EventArgument::Bool,
                                            EventArgument::Number,
                                            EventArgument::Text,
                                        ] {
                                            if a == EventArgument::EventValue && !has_value {
                                                continue;
                                            }
                                            ui.selectable_value(&mut call.argument, a, label(a));
                                        }
                                    });
                                match call.argument {
                                    EventArgument::Bool => {
                                        widgets::checkbox(ui, &mut call.bool_value, 20.0);
                                    }
                                    EventArgument::Number => {
                                        crate::number::number(
                                            ui,
                                            &mut call.number_value,
                                            Default::default(),
                                        );
                                    }
                                    EventArgument::Text => {
                                        ui.add(
                                            widgets::text_field(&mut call.text_value)
                                                .desired_width(f32::INFINITY),
                                        );
                                    }
                                    _ => {}
                                }
                            });
                        },
                    );
                });
        });
        ui.add_space(4.0);
    }
    if let Some(i) = remove {
        calls.remove(i);
    }
}

/// A whole number's field (dragged a unit a step).
fn int_field<N: egui::emath::Numeric>(ui: &mut Ui, v: &mut N) {
    crate::number::number(
        ui,
        v,
        crate::number::NumberOpts {
            speed: 1.0,
            ..Default::default()
        },
    );
}

/// Bounds for some fields, by name, so a drag can't make them meaningless.
fn range_for(name: &str) -> Option<std::ops::RangeInclusive<f32>> {
    match name {
        "anisotropy" => Some(-0.95..=0.95),
        "field_of_view" | "spot_angle" => Some(1.0..=179.0),
        "inner_spot_angle" => Some(0.0..=179.0),
        "render_scale" => Some(0.25..=1.0),
        "paper_white" => Some(10.0..=10000.0),
        "peak_brightness" => Some(0.0..=10000.0),
        "dittosr_sharpness"
        | "shadow_strength"
        | "bloom_scatter"
        | "vignette_intensity"
        | "vignette_smoothness"
        | "viewport_x"
        | "viewport_y"
        | "viewport_width"
        | "viewport_height"
        | "sun_size"
        | "occlusion"
        | "occlusion_strength"
        | "reverb_send"
        | "room_size"
        | "wet"
        | "metallic"
        | "smoothness"
        | "cutoff"
        | "match_width_or_height"
        | "max_roughness"
        | "blur"
        | "ray_length"
        | "decay"
        | "weight" => Some(0.0..=1.0),
        "near_blur" | "far_blur" | "max_blur" => Some(0.0..=64.0),
        "hit_rejection"
        | "diffuse_reflectance"
        | "ambient_removal"
        | "ambient_reflectance"
        | "keep_shadows" => Some(0.0..=1.0),
        "temporal_weight" => Some(0.0..=0.95),
        "taa_history" => Some(0.5..=0.97),
        "taa_clip" => Some(0.5..=2.0),
        "dispersion" | "highlight" | "cascade_split" => Some(0.0..=1.0),
        "rim_width" | "blur_radius" | "glow_size" | "inner_shadow_size" | "shadow_softness"
        | "softness" => Some(0.0..=f32::MAX),
        "backdrop_saturation" => Some(0.0..=4.0),
        "spatial_radius" => Some(1.0..=2.0),
        "radiance_clamp" => Some(0.1..=f32::MAX),
        "max_distance" => Some(1.0..=60000.0),
        "hue_shift" => Some(-180.0..=180.0),
        "aperture" => Some(0.5..=32.0),
        "focal_length" => Some(0.0..=f32::MAX),
        "thickness" | "near_transition" | "far_transition" | "focus_range" | "scale_factor" => {
            Some(0.0..=f32::MAX)
        }
        "temperature" | "tint" | "contrast" | "saturation" => Some(-1.0..=1.0),
        "scatter" | "stretch" | "bend" | "turbulence" | "pin_band" => Some(0.0..=1.0),
        "threshold" | "radius" | "distance" => Some(0.0..=f32::MAX),
        "intensity"
        | "range"
        | "orthographic_size"
        | "near"
        | "far"
        | "light_size"
        | "shadow_bias"
        | "shadow_normal_bias"
        | "shadow_distance"
        | "bloom_intensity"
        | "bloom_threshold"
        | "adaptation_speed"
        | "atmosphere"
        | "ambient_intensity"
        | "reflection_intensity"
        | "fog_density"
        | "ambient_occlusion_intensity"
        | "ambient_occlusion_radius"
        | "reflections_intensity"
        | "reflections_distance"
        | "importance"
        | "lod1"
        | "lod2"
        | "lod3"
        | "cull" => Some(0.0..=f32::MAX),
        _ => None,
    }
}

/// A settings struct's fields (graphics, lighting), edited as a component's are. True when
/// something changed.
pub fn settings_ui<T: Reflect + Clone + PartialEq>(
    ui: &mut Ui,
    value: &mut T,
    id: egui::Id,
    ctx: &mut Context,
) -> bool {
    let before = value.clone();
    reflected_struct(ui, value, id, &[], None, ctx);
    *value != before
}

/// Settings' fields in titled sections, each folding: its title, icon and fields. True when
/// any changed.
pub fn sectioned_settings_ui<T: Reflect + Clone + PartialEq>(
    ui: &mut Ui,
    value: &mut T,
    id: egui::Id,
    sections: &[Section],
    ctx: &mut Context,
) -> bool {
    let before = value.clone();
    for (title, icon, fields) in sections {
        tab_section(ui, title, icon, |ui| {
            reflected_fields(ui, value, id, &[], None, Some(fields), ctx);
        });
    }
    *value != before
}

/// A section of settings: its title, icon and fields.
pub type Section = (&'static str, &'static str, &'static [&'static str]);

/// A light layers mask: which of the 8 light layers are in, picked from their names.
fn light_layers_ui(ui: &mut Ui, mask: &mut u8, id: egui::Id, names: &[String]) {
    let name = |i: usize| match names.get(i) {
        Some(n) if !n.trim().is_empty() => n.clone(),
        _ => format!("Light Layer {i}"),
    };
    let shown = match *mask {
        0 => "Nothing".to_owned(),
        u8::MAX => "Everything".to_owned(),
        m if m.count_ones() == 1 => name(m.trailing_zeros() as usize),
        _ => "Mixed…".to_owned(),
    };
    widgets::combo(id)
        .selected_text(shown)
        .width(ui.available_width().max(40.0))
        .show_ui(ui, |ui| {
            if ui.selectable_label(*mask == 0, "Nothing").clicked() {
                *mask = 0;
            }
            if ui
                .selectable_label(*mask == u8::MAX, "Everything")
                .clicked()
            {
                *mask = u8::MAX;
            }
            ui.separator();
            for i in 0..8 {
                let mut on = *mask & (1 << i) != 0;
                if ui.checkbox(&mut on, name(i)).changed() {
                    *mask ^= 1 << i;
                }
            }
        });
}

/// A layer mask: which of the 32 layers are in, picked from their names.
fn layer_mask_ui(ui: &mut Ui, mask: &mut u32, id: egui::Id, ctx: &Context) {
    layer_mask_combo(ui, mask, id, ctx.tags);
}

/// A layer mask picked from the project's layers' names.
pub(crate) fn layer_mask_combo(
    ui: &mut Ui,
    mask: &mut u32,
    id: egui::Id,
    tags: &umbara_scene::tags::TagsAndLayers,
) {
    let named: Vec<(usize, String)> = tags
        .named_layers()
        .into_iter()
        .map(|(i, n)| (usize::from(i), n))
        .collect();
    let shown = match *mask {
        0 => "Nothing".to_owned(),
        u32::MAX => "Everything".to_owned(),
        m => {
            let on: Vec<&str> = named
                .iter()
                .filter(|(i, _)| m & (1 << i) != 0)
                .map(|(_, n)| n.as_str())
                .collect();
            if on.len() == 1 {
                on[0].to_owned()
            } else {
                "Mixed…".to_owned()
            }
        }
    };
    widgets::combo(id)
        .selected_text(shown)
        .width(ui.available_width().max(40.0))
        .show_ui(ui, |ui| {
            if ui.selectable_label(*mask == 0, "Nothing").clicked() {
                *mask = 0;
            }
            if ui
                .selectable_label(*mask == u32::MAX, "Everything")
                .clicked()
            {
                *mask = u32::MAX;
            }
            ui.separator();
            for (i, name) in &named {
                let mut on = *mask & (1 << i) != 0;
                if ui.checkbox(&mut on, name).changed() {
                    *mask ^= 1 << i;
                }
            }
        });
}

fn field_ui(
    ui: &mut Ui,
    name: &str,
    field: &mut dyn PartialReflect,
    id: egui::Id,
    ctx: &mut Context,
) {
    let path = format!("{}{name}", ctx.prefix);
    let mixed = is_mixed(&ctx.mixed, &path);
    let axes = |n: usize| -> Vec<bool> {
        ["x", "y", "z"]
            .iter()
            .take(n)
            .map(|a| is_mixed(&ctx.mixed, &format!("{path}.{a}")))
            .collect()
    };
    if let Some(v) = field.try_downcast_mut::<f32>() {
        match range_for(name) {
            // A range with both ends: a slider.
            Some(r) if *r.end() < 1.0e5 => {
                let decimals = if *r.end() - *r.start() > 20.0 { 1 } else { 2 };
                widgets::slider(ui, v, r, decimals);
            }
            range => {
                let range = range.map(|r| (f64::from(*r.start()), f64::from(*r.end())));
                crate::number::number(
                    ui,
                    v,
                    crate::number::NumberOpts {
                        range,
                        mixed,
                        ..Default::default()
                    },
                );
            }
        }
    } else if let Some(v) = field.try_downcast_mut::<bool>() {
        let r = widgets::checkbox(ui, v, 20.0);
        // Some on, some off: a dash instead of a tick.
        if mixed && !r.changed() {
            let t = Tokens::get(ui.ctx());
            let b = Rect::from_center_size(
                pos2(r.rect.left() + 8.0, r.rect.center().y),
                vec2(14.0, 14.0),
            );
            ui.painter().rect_filled(b.shrink(1.0), 2.0, t.field);
            ui.painter().hline(
                b.shrink(4.0).x_range(),
                b.center().y,
                Stroke::new(1.5, t.text),
            );
        }
    } else if let Some(v) = field.try_downcast_mut::<i32>() {
        int_field(ui, v);
    } else if let Some(v) = field.try_downcast_mut::<i64>() {
        int_field(ui, v);
    } else if let Some(v) = field.try_downcast_mut::<u64>() {
        int_field(ui, v);
    } else if let Some(v) = field.try_downcast_mut::<usize>() {
        int_field(ui, v);
    } else if let Some(v) = field.try_downcast_mut::<u16>() {
        int_field(ui, v);
    } else if let Some(v) = field.try_downcast_mut::<u8>() {
        if name == "light_layers" {
            light_layers_ui(ui, v, id, &ctx.light_layers);
        } else {
            int_field(ui, v);
        }
    } else if let Some(v) = field.try_downcast_mut::<u32>() {
        if matches!(
            name,
            "culling_mask" | "volume_mask" | "mesh_layers" | "collision_layers" | "occlusion_mask"
        ) {
            layer_mask_ui(ui, v, id, ctx);
        } else {
            crate::number::number(
                ui,
                v,
                crate::number::NumberOpts {
                    speed: 1.0,
                    ..Default::default()
                },
            );
        }
    } else if let Some(v) = field.try_downcast_mut::<Vec3>() {
        let mut a = v.to_array();
        // Colours' channels (colour grading's lift, gamma, gain, mixer): R, G and B.
        let channels = matches!(
            name,
            "lift" | "gamma" | "gain" | "red_out" | "green_out" | "blue_out"
        );
        if vector_with(
            ui,
            &mut a,
            if channels { 0.005 } else { 0.02 },
            &axes(3),
            channels,
        ) {
            *v = Vec3::from_array(a);
        }
    } else if let Some(v) = field.try_downcast_mut::<glam::Vec2>() {
        // Anchors and pivots are fractions; sizes and positions pixels.
        let speed = if name.contains("anchor") || name.contains("pivot") {
            0.005
        } else {
            1.0
        };
        let mut a = v.to_array();
        if vector(ui, &mut a, speed, &axes(2)) {
            *v = glam::Vec2::from_array(a);
        }
    } else if let Some(q) = field.try_downcast_mut::<Quat>() {
        if let Some(axes) = rotation(ui, q, id, mixed) {
            ctx.euler_edits.push((path, axes));
        }
    } else if let Some(c) = field.try_downcast_mut::<Color>() {
        let mut rgb = c.to_array();
        if crate::color_field::rgb(ui, &mut rgb) {
            *c = Color::rgb(rgb[0], rgb[1], rgb[2]);
        }
    } else if let Some(c) = field.try_downcast_mut::<umbara_scene::components::Rgba>() {
        let mut v = c.to_array();
        if crate::color_field::rgba(ui, &mut v) {
            *c = umbara_scene::components::Rgba::new(v[0], v[1], v[2], v[3]);
        }
    } else if let Some(c) = field.try_downcast_mut::<umbara_scene::curves::Curve>() {
        crate::curve_field::curve(ui, c);
    } else if let Some(g) = field.try_downcast_mut::<umbara_scene::curves::Gradient>() {
        crate::curve_field::gradient(ui, g);
    } else if let Some(m) = field.try_downcast_mut::<MeshRef>() {
        pick(ui, id, &mut m.0, Kind::Mesh, ctx);
    } else if let Some(tx) = field.try_downcast_mut::<TextureRef>() {
        pick(ui, id, &mut tx.0, Kind::Texture, ctx);
    } else if let Some(s) = field.try_downcast_mut::<ScriptRef>() {
        pick(ui, id, &mut s.0, Kind::Script, ctx);
    } else if let Some(target) = field.try_downcast_mut::<EntityId>() {
        let mut t = (target.0 != 0).then_some(*target);
        let requires = entity_requires(name);
        let (changed, action) = entity_picker(ui, id, &mut t, &ctx.entities, &requires);
        if changed {
            *target = t.unwrap_or(EntityId(0));
        }
        if action.is_some() {
            ctx.pending = action;
        }
    } else if let Some(m) = field.try_downcast_mut::<MaterialRef>() {
        pick(ui, id, &mut m.0, Kind::Material, ctx);
    } else if let Some(m) = field.try_downcast_mut::<RenderTextureRef>() {
        pick(ui, id, &mut m.0, Kind::RenderTexture, ctx);
    } else if let Some(m) = field.try_downcast_mut::<PostProfileRef>() {
        pick(ui, id, &mut m.0, Kind::PostProfile, ctx);
    } else if let Some(m) = field.try_downcast_mut::<PhysicsMaterialRef>() {
        pick(ui, id, &mut m.0, Kind::PhysicsMaterial, ctx);
    } else if let Some(m) = field.try_downcast_mut::<AudioClipRef>() {
        pick(ui, id, &mut m.0, Kind::AudioClip, ctx);
    } else if let Some(m) = field.try_downcast_mut::<umbara_scene::components::AnimationClipRef>() {
        pick(ui, id, &mut m.0, Kind::AnimationClip, ctx);
    } else if let Some(m) = field.try_downcast_mut::<umbara_scene::components::AnimatorRef>() {
        pick(ui, id, &mut m.0, Kind::Animator, ctx);
    } else if let Some(m) = field.try_downcast_mut::<ProbeRef>() {
        pick(ui, id, &mut m.0, Kind::Probe, ctx);
    } else if let Some(m) = field.try_downcast_mut::<umbara_scene::components::TerrainDataRef>() {
        pick(ui, id, &mut m.0, Kind::TerrainData, ctx);
    } else if let Some(m) = field.try_downcast_mut::<umbara_scene::components::VertexCacheRef>() {
        pick(ui, id, &mut m.0, Kind::VertexCache, ctx);
    } else if let Some(m) = field.try_downcast_ref::<umbara_scene::components::SkinRef>() {
        // Set by placing the model: shown, not picked.
        let label = asset_label(&m.0, Kind::Mesh, ctx);
        ui.label(label);
    } else if let Some(m) = field.try_downcast_mut::<umbara_scene::components::FontRef>() {
        pick(ui, id, &mut m.0, Kind::Font, ctx);
    } else if let Some(m) = field.try_downcast_mut::<umbara_scene::components::TextStyleRef>() {
        pick(ui, id, &mut m.0, Kind::TextStyle, ctx);
    } else if let Some(s) = field.try_downcast_mut::<String>() {
        ui.add(widgets::text_field(s).desired_width(f32::INFINITY));
    } else if matches!(field.reflect_ref(), ReflectRef::Enum(_)) {
        enum_ui(ui, field, id, mixed);
    } else if let Some(list) = field.try_downcast_mut::<Vec<f32>>() {
        // A list of numbers (blend shapes' weights): each its own, 0 to 1 when they're
        // weights.
        ui.vertical(|ui| {
            for (i, v) in list.iter_mut().enumerate() {
                ui.push_id(i, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(format!("{i}"));
                        if name == "weights" {
                            widgets::slider(ui, v, 0.0..=1.0, 2);
                        } else {
                            crate::number::number(ui, v, Default::default());
                        }
                    });
                });
            }
            if list.is_empty() {
                ui.label(RichText::new("None").italics());
            }
        });
    } else if let Some(guid) = baked_guid(field) {
        // A scene's bake (lightmaps, occlusion, navmesh): its file, made by its Bake button.
        let t = Tokens::get(ui.ctx());
        let (shown, color) = if guid.is_empty() {
            ("Not baked".to_owned(), t.text_faint)
        } else {
            match ctx.db.path(&guid) {
                Some(p) => (
                    p.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    t.text,
                ),
                None => ("Missing: bake again".to_owned(), t.danger),
            }
        };
        ui.add(egui::Label::new(RichText::new(shown).color(color)).truncate())
            .on_hover_text("Made by the Bake button below; cleared by Clear");
    } else {
        let t = Tokens::get(ui.ctx());
        ui.label(
            RichText::new(field.reflect_short_type_path())
                .italics()
                .color(t.text_faint),
        );
    }
}

/// The GUID of a scene's bake a field points at (lightmaps, occlusion, navmesh), if it's one.
fn baked_guid(field: &dyn PartialReflect) -> Option<String> {
    use umbara_scene::components::{LightmapRef, NavMeshRef, OcclusionRef};
    if let Some(r) = field.try_downcast_ref::<LightmapRef>() {
        return Some(r.guid().to_owned());
    }
    if let Some(r) = field.try_downcast_ref::<OcclusionRef>() {
        return Some(r.guid().to_owned());
    }
    field
        .try_downcast_ref::<NavMeshRef>()
        .map(|r| r.guid().to_owned())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Mesh,
    Texture,
    Script,
    Prefab,
    Material,
    RenderTexture,
    Probe,
    GraphicsSettings,
    PhysicsSettings,
    PostProfile,
    PhysicsMaterial,
    AudioClip,
    AnimationClip,
    Animator,
    Font,
    TextStyle,
    Data,
    TerrainData,
    VertexCache,
}

/// The choices for an asset field: its reference and what to call it.
fn asset_options(kind: Kind, ctx: &mut Context) -> Vec<(String, String)> {
    let mut out = Vec::new();
    match kind {
        Kind::Mesh => {
            for (r, name) in BUILTIN_MESHES {
                out.push((r.to_owned(), name.to_owned()));
            }
            for a in ctx.db.of_kind(AssetKind::Model) {
                if let Ok(model) = ctx.cache.model(ctx.db, &a.guid) {
                    for (i, m) in model.meshes.iter().enumerate() {
                        out.push((
                            format!("{}#m{i}", a.guid),
                            format!("{} › {}", a.name(), m.name),
                        ));
                    }
                }
            }
        }
        Kind::Texture => {
            out.push((String::new(), "None".to_owned()));
            for a in ctx.db.of_kind(AssetKind::Texture) {
                out.push((a.guid.clone(), a.name()));
                // A sprite sheet's frames, each a texture of its own.
                for f in 0..a.texture.frames().min(1024) {
                    if a.texture.frames() > 1 {
                        out.push((format!("{}#f{f}", a.guid), format!("{} › {f}", a.name())));
                    }
                }
            }
            for a in ctx.db.of_kind(AssetKind::RenderTexture) {
                out.push((a.guid.clone(), a.name()));
            }
            for a in ctx.db.of_kind(AssetKind::Model) {
                if let Ok(model) = ctx.cache.model(ctx.db, &a.guid) {
                    for i in 0..model.images.len() {
                        out.push((
                            format!("{}#t{i}", a.guid),
                            format!("{} › Image {i}", a.name()),
                        ));
                    }
                }
            }
        }
        Kind::Material => {
            out.push((String::new(), "Default".to_owned()));
            for a in ctx.db.of_kind(AssetKind::Material) {
                out.push((a.guid.clone(), a.name()));
            }
            for a in ctx.db.of_kind(AssetKind::Model) {
                if let Ok(model) = ctx.cache.model(ctx.db, &a.guid) {
                    for (i, m) in model.meshes.iter().enumerate() {
                        out.push((
                            format!("{}#mat{i}", a.guid),
                            format!("{} › {}", a.name(), m.name),
                        ));
                    }
                }
            }
        }
        Kind::Script
        | Kind::Prefab
        | Kind::RenderTexture
        | Kind::Probe
        | Kind::GraphicsSettings
        | Kind::PhysicsSettings
        | Kind::PostProfile
        | Kind::PhysicsMaterial
        | Kind::AudioClip
        | Kind::AnimationClip
        | Kind::Animator
        | Kind::Font
        | Kind::TextStyle
        | Kind::Data
        | Kind::TerrainData
        | Kind::VertexCache => {
            out.push((String::new(), "None".to_owned()));
            let k = match kind {
                Kind::Script => AssetKind::Script,
                Kind::RenderTexture => AssetKind::RenderTexture,
                Kind::Probe => AssetKind::Probe,
                Kind::GraphicsSettings => AssetKind::GraphicsSettings,
                Kind::PhysicsSettings => AssetKind::PhysicsSettings,
                Kind::PostProfile => AssetKind::PostProfile,
                Kind::PhysicsMaterial => AssetKind::PhysicsMaterial,
                Kind::AudioClip => AssetKind::Audio,
                Kind::AnimationClip => AssetKind::AnimationClip,
                Kind::Animator => AssetKind::Animator,
                Kind::Font => AssetKind::Font,
                Kind::TextStyle => AssetKind::TextStyle,
                Kind::Data => AssetKind::Data,
                Kind::TerrainData => AssetKind::TerrainData,
                Kind::VertexCache => AssetKind::VertexCache,
                _ => AssetKind::Prefab,
            };
            for a in ctx.db.of_kind(k) {
                out.push((a.guid.clone(), a.name()));
            }
            // WebAssembly modules run as scripts too.
            if kind == Kind::Script {
                for a in ctx.db.of_kind(AssetKind::WasmModule) {
                    out.push((a.guid.clone(), a.name()));
                }
            }
            // Models' own animations.
            if kind == Kind::AnimationClip {
                let models: Vec<(String, String)> = ctx
                    .db
                    .of_kind(AssetKind::Model)
                    .map(|a| (a.guid.clone(), a.name()))
                    .collect();
                for (guid, name) in models {
                    if let Ok(model) = ctx.cache.model(ctx.db, &guid) {
                        for (i, anim) in model.animations.iter().enumerate() {
                            out.push((format!("{guid}#a{i}"), format!("{name} › {}", anim.name)));
                        }
                    }
                }
            }
        }
    }
    out
}

/// What an asset reference is called in a field.
fn asset_label(r: &str, kind: Kind, ctx: &mut Context) -> String {
    // A level of detail of a mesh: `ref@L`.
    if let Some((base, level)) = r.rsplit_once('@') {
        return format!("{} (LOD {level})", asset_label(base, kind, ctx));
    }
    if r.is_empty() {
        return if kind == Kind::Material {
            "Default"
        } else {
            "None"
        }
        .to_owned();
    }
    if let Some((_, name)) = BUILTIN_MESHES.iter().find(|(b, _)| *b == r) {
        return (*name).to_owned();
    }
    let (guid, part) = r.split_once('#').unwrap_or((r, ""));
    let Some(asset) = ctx.db.get(guid) else {
        return "Missing".to_owned();
    };
    let name = asset.name();
    if part.is_empty() {
        return name;
    }
    let model = ctx.cache.model(ctx.db, guid);
    // A skeleton: `sN`.
    if let Ok(m) = &model
        && let Some(skin) = part
            .strip_prefix('s')
            .and_then(|i| i.parse::<usize>().ok())
            .and_then(|i| m.skins.get(i))
    {
        return format!("{name} › {}", skin.name);
    }
    match (kind, model) {
        (Kind::Mesh, Ok(model)) => part
            .strip_prefix('m')
            .and_then(|i| i.parse::<usize>().ok())
            .and_then(|i| model.meshes.get(i))
            .map_or(format!("{name} › ?"), |m| format!("{name} › {}", m.name)),
        (Kind::AnimationClip, Ok(model)) => part
            .strip_prefix('a')
            .and_then(|i| i.parse::<usize>().ok())
            .and_then(|i| model.animations.get(i))
            .map_or(format!("{name} › ?"), |a| format!("{name} › {}", a.name)),
        _ => format!("{name} › {part}"),
    }
}

/// A drop-down of the assets that fit the field; dropping one from the Project panel works
/// too, and the small button beside it shows the asset in Project. Returns whether the
/// reference changed, and the ping.
/// [`asset_picker`] for a field: what it asks for (Show in Project) waits in `ctx`.
fn pick(ui: &mut Ui, id: egui::Id, r: &mut String, kind: Kind, ctx: &mut Context) {
    let (_, action) = asset_picker(ui, id, r, kind, ctx);
    if action.is_some() {
        ctx.pending = action;
    }
}

pub(crate) fn asset_picker(
    ui: &mut Ui,
    id: egui::Id,
    r: &mut String,
    kind: Kind,
    ctx: &mut Context,
) -> (bool, Option<Action>) {
    let t = Tokens::get(ui.ctx());
    let before = r.clone();
    let label = asset_label(r, kind, ctx);
    let icon = match kind {
        Kind::Mesh => "box",
        Kind::Texture => "image",
        Kind::Script => "scroll-text",
        Kind::Prefab => "package",
        Kind::Material => "palette",
        Kind::RenderTexture => "monitor",
        Kind::Probe => "globe",
        Kind::GraphicsSettings | Kind::PhysicsSettings => "settings",
        Kind::PostProfile => "sliders-horizontal",
        Kind::PhysicsMaterial => "magnet",
        Kind::AudioClip => "music",
        Kind::AnimationClip => "clapperboard",
        Kind::Animator => "list-tree",
        Kind::Font => "type",
        Kind::TextStyle => "type",
        Kind::Data => "file-text",
        Kind::TerrainData => "mountain",
        Kind::VertexCache => "waves",
    };
    let pingable = !r.is_empty() && !r.starts_with("builtin:");
    let removable = in_list(ui);
    let ping_w = if pingable { 22.0 } else { 0.0 } + if removable { 22.0 } else { 0.0 };
    // The field: what it holds; a click opens the chooser (search, thumbnails).
    let width = (ui.available_width() - ping_w).max(40.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 20.0), Sense::click());
    let read_as = format!("{}: {label}", kind_title(kind));
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &read_as));
    let resp = resp.on_hover_text("Choose…");
    ui.painter().rect_filled(rect, t.radius_sm, t.field);
    ui.painter().rect_stroke(
        rect,
        t.radius_sm,
        Stroke::new(
            1.0,
            if resp.hovered() {
                t.text_dim
            } else {
                t.field_border
            },
        ),
        egui::StrokeKind::Inside,
    );
    ui.painter()
        .with_clip_rect(rect.shrink2(vec2(4.0, 0.0)))
        .text(
            pos2(rect.left() + 24.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            &label,
            egui::FontId::proportional(12.5),
            if label == "Missing" { t.danger } else { t.text },
        );
    let open_id = id.with("chooser-open");
    let mut open = ui.data(|d| d.get_temp::<bool>(open_id).unwrap_or(false));
    if resp.clicked() {
        open = true;
    }
    if open {
        let choices: Vec<crate::asset_chooser::Choice> = asset_options(kind, ctx)
            .into_iter()
            .map(|(value, name)| {
                let guid = value.split(['#', '@']).next().unwrap_or_default();
                let path = ctx.db.path(guid).map(Path::to_owned);
                crate::asset_chooser::Choice {
                    value,
                    name,
                    path,
                    icon: None,
                }
            })
            .collect();
        let title = format!("Select {}", kind_title(kind));
        if let Some(v) = crate::asset_chooser::show(ui, id, &title, icon, r, &choices, &mut open) {
            *r = v;
        }
        ui.data_mut(|d| d.insert_temp(open_id, open));
    } else {
        ui.data_mut(|d| d.remove::<bool>(open_id));
    }
    icons::paint(
        ui,
        Rect::from_center_size(resp.rect.left_center() + vec2(12.0, 0.0), vec2(12.0, 12.0)),
        icon,
        12.0,
        t.icon,
    );
    let mut action = None;
    if removable {
        list_remove_button(ui);
    }
    if pingable && icons::small_button(ui, "search", "Show in Project").clicked() {
        let guid = r.split('#').next().unwrap_or_default().to_owned();
        action = Some(Action::Ping(guid));
    }
    // Dragged from the Project panel: outlined while it fits, set when dropped.
    if let Some(p) = resp.dnd_hover_payload::<AssetDrag>()
        && let Some(guid) = ctx.db.guid(&p.0)
        && let Some(value) = dropped_value(kind, AssetKind::of(&p.0), guid)
    {
        ui.painter().rect_stroke(
            resp.rect.expand(1.0),
            4.0,
            Stroke::new(1.5, t.accent),
            egui::StrokeKind::Outside,
        );
        if crate::widgets::dropped::<AssetDrag>(&resp).is_some() {
            *r = value;
        }
    }
    (*r != before, action)
}

/// What a field of `kind` holds, for the chooser's title.
fn kind_title(kind: Kind) -> &'static str {
    match kind {
        Kind::Mesh => "Mesh",
        Kind::Texture => "Texture",
        Kind::Script => "Script",
        Kind::Prefab => "Prefab",
        Kind::Material => "Material",
        Kind::RenderTexture => "Render Texture",
        Kind::Probe => "Reflection Probe",
        Kind::GraphicsSettings => "Graphics Settings",
        Kind::PhysicsSettings => "Physics Settings",
        Kind::PostProfile => "Post-processing Profile",
        Kind::PhysicsMaterial => "Physics Material",
        Kind::AudioClip => "Audio Clip",
        Kind::AnimationClip => "Animation Clip",
        Kind::Animator => "Animator Controller",
        Kind::Font => "Font",
        Kind::TextStyle => "Text Style Sheet",
        Kind::Data => "Data File",
        Kind::TerrainData => "Terrain Data",
        Kind::VertexCache => "Vertex Cache",
    }
}

/// What a field of `kind` holds when a file of kind `dropped` (`guid`) is dropped on it:
/// `None` if it doesn't fit there.
pub(crate) fn dropped_value(kind: Kind, dropped: AssetKind, guid: &str) -> Option<String> {
    match (kind, dropped) {
        (Kind::Texture, AssetKind::Texture | AssetKind::RenderTexture)
        | (Kind::Script, AssetKind::Script | AssetKind::WasmModule)
        | (Kind::Prefab, AssetKind::Prefab)
        | (Kind::Material, AssetKind::Material)
        | (Kind::RenderTexture, AssetKind::RenderTexture)
        | (Kind::Probe, AssetKind::Probe)
        | (Kind::GraphicsSettings, AssetKind::GraphicsSettings)
        | (Kind::PhysicsSettings, AssetKind::PhysicsSettings)
        | (Kind::PostProfile, AssetKind::PostProfile)
        | (Kind::PhysicsMaterial, AssetKind::PhysicsMaterial)
        | (Kind::AudioClip, AssetKind::Audio)
        | (Kind::AnimationClip, AssetKind::AnimationClip)
        | (Kind::Animator, AssetKind::Animator)
        | (Kind::Font, AssetKind::Font)
        | (Kind::TextStyle, AssetKind::TextStyle)
        | (Kind::Data, AssetKind::Data)
        | (Kind::TerrainData, AssetKind::TerrainData)
        | (Kind::VertexCache, AssetKind::VertexCache) => Some(guid.to_owned()),
        (Kind::Mesh, AssetKind::Model) => Some(format!("{guid}#m0")),
        _ => None,
    }
}

/// X, Y and Z fields, each led by its axis letter in the axis colour. True when changed.
fn vector(ui: &mut Ui, v: &mut [f32], speed: f64, mixed: &[bool]) -> bool {
    vector_with(ui, v, speed, mixed, false)
}

/// [`vector`], led by R, G and B instead when `channels` (a colour's).
fn vector_with(ui: &mut Ui, v: &mut [f32], speed: f64, mixed: &[bool], channels: bool) -> bool {
    let mut changed = false;
    let gap = 6.0;
    let n = v.len().max(1) as f32;
    // Whole pixels, the same for each axis: rows of vectors line up.
    let w = ((ui.available_width() - gap * (n - 1.0)) / n)
        .floor()
        .max(30.0);
    ui.spacing_mut().item_spacing.x = 0.0;
    ui.spacing_mut().button_padding.x = 4.0;
    let letters = if channels {
        ["R", "G", "B"]
    } else {
        ["X", "Y", "Z"]
    };
    for (i, (letter, color)) in [
        (letters[0], Color32::from_rgb(226, 86, 86)),
        (letters[1], Color32::from_rgb(110, 190, 80)),
        (letters[2], Color32::from_rgb(80, 140, 235)),
    ]
    .into_iter()
    .take(v.len())
    .enumerate()
    {
        let (rect, resp) = ui.allocate_exact_size(vec2(14.0, 20.0), Sense::click_and_drag());
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            letter,
            theme::semibold(11.5),
            color,
        );
        // Dragging the letter scrubs the value.
        if resp.dragged() {
            v[i] += resp.drag_delta().x * speed as f32;
            changed = true;
        }
        resp.on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
        changed |= crate::number::number(
            ui,
            &mut v[i],
            crate::number::NumberOpts {
                speed,
                width: Some(w - 14.0),
                mixed: mixed.get(i).copied().unwrap_or(false),
                ..Default::default()
            },
        )
        .changed();
        if i + 1 < v.len() {
            ui.add_space(gap);
        }
    }
    changed
}

/// `q`'s Euler angles in degrees, as the Inspector shows them (applied Z, then X, then Y).
fn euler_degrees(q: Quat) -> Vec3 {
    let (y, x, z) = q.to_euler(EulerRot::YXZ);
    // `+ 0.0` turns -0 into 0, which reads better.
    Vec3::new(x, y, z) * (180.0 / std::f32::consts::PI) + Vec3::ZERO
}

/// The rotation from Euler angles in degrees (see [`euler_degrees`]).
fn from_euler_degrees(e: Vec3) -> Quat {
    let r = e * (std::f32::consts::PI / 180.0);
    Quat::from_euler(EulerRot::YXZ, r.y, r.x, r.z)
}

/// `q` with some of its Euler angles (degrees) set, the others as they were.
fn with_euler_axes(q: Quat, axes: [Option<f32>; 3]) -> Quat {
    let mut e = euler_degrees(q).to_array();
    for (v, set) in e.iter_mut().zip(axes) {
        if let Some(s) = set {
            *v = s;
        }
    }
    from_euler_degrees(Vec3::from_array(e))
}

/// A change made to one entity's component, at a field's path (`bursts[1].count`), as the
/// rest of the selection takes it.
#[derive(Clone, Debug, PartialEq)]
enum Change {
    /// The field takes the edited value.
    Field(String),
    /// The list gained an element at its end (at this index of the edited one).
    Added(String, usize),
    /// The list gained an element at this index.
    Inserted(String, usize),
    /// The list lost the element at this index.
    Removed(String, usize),
    /// The list changed length by more than one: it's taken whole.
    List(String),
}

/// What changed from `a` to `b` (values of one type), each at its path after `path`: the
/// leaf fields that differ, and in a list, the elements that differ when its length stayed,
/// or the one element added or removed.
fn changes(a: &dyn PartialReflect, b: &dyn PartialReflect, path: &str, out: &mut Vec<Change>) {
    match (a.reflect_ref(), b.reflect_ref()) {
        (ReflectRef::Struct(sa), ReflectRef::Struct(sb)) => {
            for i in 0..sb.field_len() {
                let (Some(name), Some(fb)) = (sb.name_at(i), sb.field_at(i)) else {
                    continue;
                };
                let Some(fa) = sa.field(name) else {
                    continue;
                };
                let sub = if path.is_empty() {
                    name.to_owned()
                } else {
                    format!("{path}.{name}")
                };
                changes(fa, fb, &sub, out);
            }
        }
        (ReflectRef::List(la), ReflectRef::List(lb)) if !path.is_empty() => {
            let same = |i: usize| match (la.get(i), lb.get(i)) {
                (Some(x), Some(y)) => x.reflect_partial_eq(y) == Some(true),
                _ => false,
            };
            // Where an element was added or removed: the first that differs.
            let shorter = la.len().min(lb.len());
            let first = (0..shorter).find(|&i| !same(i)).unwrap_or(shorter);
            if la.len() == lb.len() {
                for i in 0..la.len() {
                    if let (Some(x), Some(y)) = (la.get(i), lb.get(i)) {
                        changes(x, y, &format!("{path}[{i}]"), out);
                    }
                }
            } else if lb.len() == la.len() + 1 && first == la.len() {
                out.push(Change::Added(path.to_owned(), first));
            } else if lb.len() == la.len() + 1 {
                out.push(Change::Inserted(path.to_owned(), first));
            } else if la.len() == lb.len() + 1 {
                out.push(Change::Removed(path.to_owned(), first));
            } else {
                out.push(Change::List(path.to_owned()));
            }
        }
        _ => {
            if a.reflect_partial_eq(b) != Some(true) && !path.is_empty() {
                out.push(Change::Field(path.to_owned()));
            }
        }
    }
}

/// Makes in `value` (another selected entity's component) the change from `before` to
/// `after` made in the active entity's: just the fields that changed. A list whose length
/// stayed changes element by element; one that gained or lost an element gains or loses
/// that one. A rotation edited by some of its angles (`eulers`) turns by those angles only.
fn same_change(
    value: &mut dyn Reflect,
    before: &dyn Reflect,
    after: &dyn Reflect,
    eulers: &[(String, [Option<f32>; 3])],
) {
    let mut found = Vec::new();
    changes(
        before.as_partial_reflect(),
        after.as_partial_reflect(),
        "",
        &mut found,
    );
    let list = |value: &mut dyn Reflect,
                path: &str,
                edit: &mut dyn FnMut(&mut dyn bevy_reflect::list::List)| {
        if let Ok(f) = value.reflect_path_mut(path)
            && let ReflectMut::List(l) = f.reflect_mut()
        {
            edit(l);
        }
    };
    let element = |path: &str| {
        after
            .reflect_path(path)
            .ok()
            .and_then(|e| e.reflect_clone().ok())
            .map(|e| e.into_partial_reflect())
    };
    for c in found {
        match c {
            Change::Field(path) => {
                let rotation = eulers.iter().any(|(q, _)| {
                    path == *q
                        || path
                            .strip_prefix(q.as_str())
                            .is_some_and(|r| r.starts_with('.'))
                });
                if !rotation {
                    registry::apply_paths(value, after, &[path.as_str()]);
                }
            }
            Change::Added(path, i) => {
                let mut e = element(&format!("{path}[{i}]"));
                list(value, &path, &mut |l| {
                    if let Some(e) = e.take() {
                        l.push(e);
                    }
                });
            }
            Change::Inserted(path, i) => {
                let mut e = element(&format!("{path}[{i}]"));
                list(value, &path, &mut |l| {
                    if let Some(e) = e.take() {
                        l.insert(i.min(l.len()), e);
                    }
                });
            }
            Change::Removed(path, i) => list(value, &path, &mut |l| {
                if i < l.len() {
                    let _ = l.remove(i);
                }
            }),
            Change::List(path) => {
                if let (Ok(s), Ok(d)) = (
                    after.reflect_path(path.as_str()),
                    value.reflect_path_mut(path.as_str()),
                ) && let Ok(whole) = s.reflect_clone()
                    && let Some(d) = d.try_as_reflect_mut()
                {
                    let _ = d.set(whole);
                }
            }
        }
    }
    for (path, axes) in eulers {
        if let Ok(f) = value.reflect_path_mut(path.as_str())
            && let Some(q) = f.try_downcast_mut::<Quat>()
        {
            *q = with_euler_axes(*q, *axes);
        }
    }
}

/// A rotation shown as Euler angles in degrees (applied Z, then X, then Y). The angles
/// typed are remembered, so editing doesn't make them jump between equivalent forms. When
/// edited: the angles of the axes changed (the others `None`).
fn rotation(ui: &mut Ui, q: &mut Quat, id: egui::Id, mixed: bool) -> Option<[Option<f32>; 3]> {
    let cached: Option<(Quat, Vec3)> = ui.data(|d| d.get_temp(id));
    let euler = match cached {
        Some((last, e)) if last.abs_diff_eq(*q, 1e-6) => e,
        _ => euler_degrees(*q),
    };
    let mut a = euler.to_array();
    if vector(ui, &mut a, 0.2, &[mixed; 3]) {
        let e = Vec3::from_array(a);
        *q = from_euler_degrees(e);
        ui.data_mut(|d| d.insert_temp(id, (*q, e)));
        let was = euler.to_array();
        let mut axes = [None; 3];
        for i in 0..3 {
            if a[i] != was[i] {
                axes[i] = Some(a[i]);
            }
        }
        Some(axes)
    } else {
        if cached.is_none_or(|(last, _)| !last.abs_diff_eq(*q, 1e-6)) {
            ui.data_mut(|d| d.insert_temp(id, (*q, euler)));
        }
        None
    }
}

/// A drop-down of the enum's variants (unit variants: the only kind components use so far).
fn enum_ui(ui: &mut Ui, field: &mut dyn PartialReflect, id: egui::Id, mixed: bool) {
    let Some(TypeInfo::Enum(info)) = field.get_represented_type_info() else {
        return;
    };
    let current = match field.reflect_ref() {
        ReflectRef::Enum(e) => e.variant_name().to_owned(),
        _ => return,
    };
    let mut picked = None;
    widgets::combo(id)
        .selected_text(if mixed {
            "—".to_owned()
        } else {
            widgets::variant_label(&current)
        })
        .width(ui.available_width().max(40.0))
        .show_ui(ui, |ui| {
            for name in info.variant_names() {
                if ui
                    .selectable_label(*name == current, widgets::variant_label(name))
                    .clicked()
                {
                    picked = Some(*name);
                }
            }
        });
    if let Some(name) = picked.filter(|n| *n != current) {
        let value = DynamicEnum::new(name, DynamicVariant::Unit);
        let _ = field.try_apply(&value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use umbara_scene::components::Transform;

    /// An element's event calls offer the functions of its own scripts and of the entities
    /// they point at (not their lifecycle's).
    #[test]
    fn event_calls_offer_their_targets_functions() {
        use umbara_scene::components::{EventCall, UiButton};
        let dir = std::env::temp_dir().join(format!("umbara-event-fns-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(dir.join("Scripts"));
        let _ = std::fs::write(
            dir.join("Scripts/Door.luau"),
            "local D = {}
function D:start() end
function D:open() end
function D:shut() end
return D
",
        );
        let _ = std::fs::write(
            dir.join("Scripts/Menu.luau"),
            "local M = {}
function M:back() end
return M
",
        );
        let (db, _) = AssetDb::open(&dir);
        let guid = |p: &str| db.guid(&dir.join(p)).map(str::to_owned).unwrap_or_default();
        let mut scene = Scene::new("t");
        let gate = scene.spawn("Gate", None);
        scene.insert(
            gate,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new(guid("Scripts/Door.luau")))],
            },
        );
        let button = scene.spawn("Button", None);
        scene.insert(
            button,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new(guid("Scripts/Menu.luau")))],
            },
        );
        scene.insert(
            button,
            UiButton {
                on_click: vec![EventCall {
                    target: scene.id(gate),
                    function: "open".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
        );
        let found = EventScripts::of(&scene, button, &db, &mut ScriptFields::default());
        assert_eq!(found.inspected, scene.id(button));
        let listed = |e: Entity| -> Vec<String> {
            found.scripts[&scene.id(e)]
                .iter()
                .flat_map(|s| s.functions.iter().map(move |f| format!("{} › {f}", s.name)))
                .collect()
        };
        assert_eq!(listed(gate), ["Door › open", "Door › shut"]);
        assert_eq!(listed(button), ["Menu › back"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Entity fields offer what has their components and scripts (however the names are
    /// written), each entity with its parents.
    #[test]
    fn entity_fields_offer_only_what_has_what_they_require() {
        let dir =
            std::env::temp_dir().join(format!("umbara-entity-options-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(dir.join("Scripts"));
        let _ = std::fs::write(dir.join("Scripts/Car.luau"), "return {}");
        let (db, _) = AssetDb::open(&dir);
        let Some(guid) = db.guid(&dir.join("Scripts/Car.luau")).map(str::to_owned) else {
            unreachable!("the script has a GUID");
        };
        let mut scene = Scene::new("t");
        let body = scene.spawn("Body", None);
        scene.insert(body, umbara_scene::components::RigidBody::default());
        let wheel = scene.spawn("Wheel", Some(body));
        scene.insert(
            wheel,
            Scripts {
                slots: vec![ScriptSlot::new(ScriptRef::new(guid))],
            },
        );
        let all = entity_options(&scene, &db, true);
        let names = |req: &[&str]| -> Vec<String> {
            let req: Vec<String> = req.iter().map(|s| (*s).to_owned()).collect();
            all.iter()
                .filter(|o| has_all(o, &req))
                .map(|o| format!("{}/{}", o.parents, o.name))
                .collect()
        };
        assert_eq!(names(&[]), ["/Body", "Body/Wheel"]);
        assert_eq!(names(&["Rigidbody"]), ["/Body"]);
        assert_eq!(names(&["rigid_body"]), ["/Body"]);
        assert_eq!(names(&["Car"]), ["Body/Wheel"]);
        assert_eq!(names(&["Transform", "car"]), ["Body/Wheel"]);
        assert!(names(&["Car", "Rigid Body"]).is_empty());
        // Unless a chooser needs them, nobody looks at what entities have, nor up their
        // hierarchy (every frame, in a scene of thousands, that took milliseconds).
        assert!(
            entity_options(&scene, &db, false)
                .iter()
                .all(|o| o.kinds.is_empty() && o.parents.is_empty())
        );
        assert_eq!(entity_requires("connected"), ["Rigidbody"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_the_touched_field_counts_as_changed() {
        let before = Transform::default();
        let mut after = before;
        after.position.x = 3.0;
        let mut paths = Vec::new();
        changed_paths(&before, &after, "", &mut paths);
        assert_eq!(paths, ["position.x"]);
        // Applied to another transform, Y and Z stay its own.
        let mut other = Transform::from_position(glam::Vec3::new(0.0, 7.0, 9.0));
        let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        registry::apply_paths(&mut other, &after, &refs);
        assert_eq!(other.position, glam::Vec3::new(3.0, 7.0, 9.0));
    }

    /// With several particle systems selected, a burst's count changed in the active one
    /// changes just that count in the others; a burst removed or added there is removed or
    /// added in them, their other bursts left as they were.
    #[test]
    fn list_edits_reach_the_rest_of_the_selection_as_made() {
        use umbara_scene::particles::{Burst, ParticleSystem};
        let burst = |time, count| Burst { time, count };
        let active = ParticleSystem {
            bursts: vec![burst(0.0, 1), burst(1.0, 2)],
            ..Default::default()
        };
        let other = ParticleSystem {
            bursts: vec![burst(0.5, 10), burst(1.5, 20), burst(2.5, 30)],
            rate: 99.0,
            ..Default::default()
        };
        let edited = |edit: &dyn Fn(&mut Vec<Burst>)| {
            let mut after = active.clone();
            edit(&mut after.bursts);
            let mut o = other.clone();
            same_change(&mut o, &active, &after, &[]);
            assert_eq!(o.rate, 99.0, "untouched");
            o.bursts
        };
        assert_eq!(
            edited(&|b| b[1].count = 5),
            [burst(0.5, 10), burst(1.5, 5), burst(2.5, 30)],
            "just that count"
        );
        assert_eq!(
            edited(&|b| {
                b.remove(0);
            }),
            [burst(1.5, 20), burst(2.5, 30)],
            "the first removed"
        );
        assert_eq!(
            edited(&|b| b.push(burst(3.0, 7))),
            [
                burst(0.5, 10),
                burst(1.5, 20),
                burst(2.5, 30),
                burst(3.0, 7)
            ],
            "one added at the end"
        );
        assert_eq!(edited(&|b| b.clear()), [], "emptied");
    }

    #[test]
    fn values_line_up_however_deep_their_row_is() {
        let column = Rect::from_min_max(pos2(0.0, 0.0), pos2(480.0, 900.0));
        let top = Rect::from_min_max(pos2(14.0, 0.0), pos2(470.0, 20.0));
        let nested = Rect::from_min_max(pos2(28.0, 40.0), pos2(460.0, 60.0));
        let (a, b) = (
            value_span(Some(column), top),
            value_span(Some(column), nested),
        );
        assert_eq!(a.0, b.0, "the same column at any depth");
        assert_eq!((a.1, b.1), (470.0, 460.0), "each to its own end");
        // Outside the Inspector: within the row.
        let (l, r) = value_span(None, nested);
        assert!(l > nested.left() + 80.0 && r == nested.right());
    }

    #[test]
    fn several_entities_show_where_they_differ() {
        let mut scene = umbara_scene::Scene::default_3d("t");
        let (Some(cube), Some(ground)) = (scene.find("Cube"), scene.find("Ground")) else {
            unreachable!()
        };
        let mut t = scene.transform(ground);
        t.position = Vec3::new(0.0, 0.0, 0.0);
        scene.set_transform(ground, t);
        let mut c = scene.transform(cube);
        c.position = Vec3::new(0.0, 0.5, 0.0);
        scene.set_transform(cube, c);
        let Some(info) = registry::component("Transform") else {
            unreachable!()
        };
        let mixed = mixed_paths(info, &scene, cube, &[cube, ground]);
        assert!(mixed.contains(&"position.y".to_owned()), "{mixed:?}");
        assert!(!mixed.contains(&"position.x".to_owned()));
        assert!(is_mixed(&mixed, "position") && is_mixed(&mixed, "position.y"));
        assert!(!is_mixed(&mixed, "position.x") && !is_mixed(&mixed, "pos"));
        // One entity: nothing differs.
        assert!(mixed_paths(info, &scene, cube, &[cube]).is_empty());
    }

    #[test]
    fn only_fitting_files_drop_on_a_field() {
        assert_eq!(
            dropped_value(Kind::Texture, AssetKind::Texture, "g").as_deref(),
            Some("g")
        );
        assert_eq!(
            dropped_value(Kind::Mesh, AssetKind::Model, "g").as_deref(),
            Some("g#m0"),
            "a model's first mesh"
        );
        assert_eq!(dropped_value(Kind::Texture, AssetKind::Material, "g"), None);
        assert_eq!(dropped_value(Kind::AudioClip, AssetKind::Script, "g"), None);
    }

    #[test]
    fn bounded_numbers_are_sliders() {
        // Both ends: a slider. An open end: a number field (clamped).
        assert!(range_for("metallic").is_some_and(|r| *r.end() < 1.0e5));
        assert!(range_for("weight").is_some_and(|r| *r.end() < 1.0e5));
        assert!(range_for("intensity").is_some_and(|r| *r.end() >= 1.0e5));
    }

    #[test]
    fn fields_copy_paste_and_reset() {
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let mut light = umbara_scene::components::Light {
                intensity: 7.0,
                ..Default::default()
            };
            copy_field(ui, &light.intensity);
            let mut other = 1.0f32;
            assert!(can_paste(&other));
            assert!(paste_field(&mut other));
            assert_eq!(other, 7.0);
            // Not into another kind of field.
            let mut colour = light.color;
            assert!(!can_paste(&colour) && !paste_field(&mut colour));
            // Reset: the component's default for the field.
            let Some(info) = registry::component("Light") else {
                unreachable!()
            };
            let defaults = info.default_value();
            use bevy_reflect::GetPath;
            if let Ok(d) = defaults.reflect_path("intensity") {
                let _ = light.intensity.try_apply(d);
            }
            assert_eq!(light.intensity, 1.0);
        });
        out.textures_delta.clear();
    }

    #[test]
    fn stored_values_must_fit_the_field() {
        assert!(fits(&ScriptValue::Number(1.0), &FieldKind::Number));
        assert!(fits(
            &ScriptValue::Text("Run".into()),
            &FieldKind::Enum(vec![])
        ));
        assert!(!fits(&ScriptValue::Number(1.0), &FieldKind::Entity(vec![])));
    }
}

#[cfg(test)]
mod menu_tests {
    use super::*;

    /// Every component the menu offers has a section of its own (new ones need one).
    #[test]
    fn every_component_has_a_section() {
        for info in registry::components() {
            if info.hidden || !info.removable || info.name == "Script" {
                continue;
            }
            assert_ne!(
                component_category(info.name),
                "Miscellaneous",
                "{}",
                info.name
            );
        }
        assert_eq!(axis_preset(0.0, 1.0), Some(3), "stretched");
        assert_eq!(axis_preset(0.5, 0.5), Some(1));
        assert_eq!(axis_preset(0.2, 0.7), None);
    }
}
