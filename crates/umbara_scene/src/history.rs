//! Undo and redo as a history of the last actions, each holding only the entities it changed.
//!
//! The editor tells the history what is about to change ([`History::touch`] before editing an
//! entity, [`History::touch_tree`] before deleting one, [`History::created`] after making
//! one). Those entities' states are kept as they were; when the edit is over (the pointer is
//! up, no field is being typed in) [`History::commit`] compares them with what they are now and
//! turns the differences into an [`Action`]. An action costs what its entities cost, whatever
//! the size of the scene, and the history keeps the last [`History::limit`] of them.
//!
//! Undoing puts the touched entities back as they were: their name, components, parent and
//! place among their siblings, re-creating deleted ones under their old [`EntityId`] and
//! removing created ones.
//!
//! The scene's own settings (its lighting) are noted the same way, with
//! [`History::touch_settings`].
//!
//! Assets edited in the editor (a material's colour, a profile's bloom) are files saved as they
//! change: [`History::touch_file`] notes a file's text before the first write of an edit, and
//! the action holds it and what it became. Undoing writes the old text back
//! ([`History::take_written`] says which files, to read them again).

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};

use crate::components::{EntityId, Transform};
use crate::registry::ComponentData;
use crate::settings::SceneSettings;
use crate::{Entity, Scene};

/// One entity as the history keeps it.
#[derive(Clone, Debug, PartialEq)]
pub struct EntityState {
    pub name: String,
    pub active: bool,
    pub tag: String,
    pub layer: u8,
    pub statics: crate::components::StaticFlags,
    pub parent: Option<EntityId>,
    /// Its place among its parent's children (or the roots).
    pub index: usize,
    pub components: Vec<ComponentData>,
}

#[derive(Clone, Debug)]
struct Change {
    id: EntityId,
    before: Option<EntityState>,
    after: Option<EntityState>,
}

/// A file an action changed: its text before and after (`None`: it didn't exist).
#[derive(Clone, Debug)]
struct FileChange {
    path: PathBuf,
    before: Option<Vec<u8>>,
    after: Option<Vec<u8>>,
    /// Made by the action (a new terrain's data): undo deletes it, redo writes it again.
    created: bool,
}

/// Something undoable: "Move Cube", "Delete Light", "Edit Red.umat".
#[derive(Clone, Debug)]
pub struct Action {
    pub label: String,
    serial: u64,
    changes: Vec<Change>,
    /// The scene's settings, before and after, when it changed them.
    settings: Option<Box<(SceneSettings, SceneSettings)>>,
    files: Vec<FileChange>,
    selected_before: Vec<EntityId>,
    selected_after: Vec<EntityId>,
}

impl Action {
    /// How many entities, settings and files it changed.
    pub fn len(&self) -> usize {
        self.changes.len() + self.files.len() + usize::from(self.settings.is_some())
    }

    pub fn is_empty(&self) -> bool {
        self.changes.is_empty() && self.files.is_empty() && self.settings.is_none()
    }

    /// Whether it changed the scene (its entities or settings), not only asset files.
    fn changes_scene(&self) -> bool {
        !self.changes.is_empty() || self.settings.is_some()
    }
}

pub struct History {
    undo: VecDeque<Action>,
    redo: Vec<Action>,
    /// What the edit in progress touched, as it was before.
    open: Vec<(EntityId, Option<EntityState>)>,
    open_ids: HashSet<EntityId>,
    /// The scene's settings before the edit in progress, when noted.
    open_settings: Option<SceneSettings>,
    /// Files the edit in progress wrote, as they were before.
    open_files: Vec<(PathBuf, Option<Vec<u8>>)>,
    /// Files the edit in progress made (see [`History::created_file`]).
    open_created: Vec<PathBuf>,
    /// Files the last undo or redo wrote.
    written: Vec<PathBuf>,
    open_label: Option<String>,
    /// The selection when the last edit ended, which undo goes back to.
    selected: Vec<EntityId>,
    limit: usize,
    next_serial: u64,
    /// The serial of the last action dropped off the bottom (the oldest state still reachable).
    floor: u64,
}

impl Default for History {
    fn default() -> Self {
        History::new(History::DEFAULT_LIMIT)
    }
}

impl History {
    pub const DEFAULT_LIMIT: usize = 100;

    /// Files moved (`moved` gives where a path went, for those under what moved): undo and
    /// redo write them there, not at the old place.
    pub fn follow_move(&mut self, moved: &dyn Fn(&Path) -> Option<PathBuf>) {
        let follow = |p: &mut PathBuf| {
            if let Some(to) = moved(p) {
                *p = to;
            }
        };
        for a in self.undo.iter_mut().chain(self.redo.iter_mut()) {
            a.files.iter_mut().for_each(|f| follow(&mut f.path));
        }
        self.open_files.iter_mut().for_each(|(p, _)| follow(p));
        self.open_created.iter_mut().for_each(follow);
    }

    /// Files under `gone` deleted: undo and redo leave them alone (they'd come back from the
    /// trash's other side, as new assets nothing refers to).
    pub fn forget_files_under(&mut self, gone: &Path) {
        for a in self.undo.iter_mut().chain(self.redo.iter_mut()) {
            a.files.retain(|f| !f.path.starts_with(gone));
        }
        self.open_files.retain(|(p, _)| !p.starts_with(gone));
        self.open_created.retain(|p| !p.starts_with(gone));
    }

    /// A history keeping the last `limit` actions.
    pub fn new(limit: usize) -> Self {
        History {
            undo: VecDeque::new(),
            redo: Vec::new(),
            open: Vec::new(),
            open_ids: HashSet::new(),
            open_settings: None,
            open_files: Vec::new(),
            open_created: Vec::new(),
            written: Vec::new(),
            open_label: None,
            selected: Vec::new(),
            limit: limit.max(1),
            next_serial: 1,
            floor: 0,
        }
    }

    pub fn limit(&self) -> usize {
        self.limit
    }

    /// Whether the edit in progress has something to end beyond the noted entities' states:
    /// a name, entities made, files written.
    pub fn pending(&self) -> bool {
        self.open_label.is_some()
            || !self.open_files.is_empty()
            || self.open.iter().any(|(_, before)| before.is_none())
    }

    /// Whether any noted entity (or the noted settings) is no longer as it was noted.
    pub fn changed(&self, scene: &Scene) -> bool {
        self.open_settings
            .as_ref()
            .is_some_and(|s| *s != scene.settings)
            || self
                .open
                .iter()
                .any(|(id, before)| scene.entity(*id).map(|e| scene.state(e)) != *before)
    }

    /// Notes the selection now (what undo goes back to), without ending the edit.
    pub fn note_selection(&mut self, selected: &[EntityId]) {
        if self.selected != selected {
            selected.clone_into(&mut self.selected);
        }
    }

    /// A history for a while apart (the editor's Play, whose changes go with it): nothing to
    /// undo yet, in the same state as this one (its [`History::version`]), its actions
    /// numbered after this one's.
    pub fn apart(&self) -> History {
        History {
            next_serial: self.next_serial,
            floor: self.version(),
            ..History::new(self.limit)
        }
    }

    /// Back from a history apart (the editor's Stop): its next actions numbered after
    /// `apart`'s, so none takes the serial of one done apart (a save made during Play would
    /// otherwise match the first edit after it, which would look saved).
    pub fn rejoin(&mut self, apart: &History) {
        self.next_serial = self.next_serial.max(apart.next_serial);
    }

    /// Forgets the states noted for the edit in progress (not entities it made, files it
    /// wrote or its name), so the next touches note them as they are then: in the editor's
    /// Play, after each of the game's frames, what the game did isn't an edit.
    pub fn renote(&mut self) {
        self.open.retain(|(_, before)| before.is_none());
        self.open_ids = self.open.iter().map(|(id, _)| *id).collect();
        self.open_settings = None;
    }

    /// Forgets everything (a scene was opened).
    pub fn clear(&mut self) {
        // The state it starts from gets a serial of its own, which no action will have.
        *self = History {
            next_serial: self.next_serial + 1,
            floor: self.next_serial,
            ..History::new(self.limit)
        };
    }

    /// Notes `e` as it is now, before it changes. Touching it again in the same edit does
    /// nothing, so it's cheap to touch what might change (the selection) every frame.
    pub fn touch(&mut self, scene: &Scene, e: Entity) {
        if !scene.contains(e) {
            return;
        }
        let id = scene.id(e);
        if self.open_ids.insert(id) {
            self.open.push((id, Some(scene.state(e))));
        }
    }

    /// The entities the edit in progress touched (or made).
    pub fn touched(&self) -> Vec<EntityId> {
        self.open.iter().map(|(id, _)| *id).collect()
    }

    /// Notes `e` and everything under it, before they change (before deleting them, say).
    pub fn touch_tree(&mut self, scene: &Scene, e: Entity) {
        for d in scene.subtree(e) {
            self.touch(scene, d);
        }
    }

    /// Notes that `e` and everything under it were just made: undoing removes them.
    pub fn created(&mut self, scene: &Scene, e: Entity) {
        for d in scene.subtree(e) {
            let id = scene.id(d);
            if self.open_ids.insert(id) {
                self.open.push((id, None));
            }
        }
    }

    /// Notes the scene's settings (its lighting) as they are now, before they change. Only the
    /// first time in an edit counts, so it's cheap to call every frame they're shown.
    pub fn touch_settings(&mut self, scene: &Scene) {
        if self.open_settings.is_none() {
            self.open_settings = Some(scene.settings.clone());
        }
    }

    /// Notes a file's text (`before`: what it held, `None` if it didn't exist) before the
    /// edit in progress writes it. Only the first time in an edit counts.
    pub fn touch_file(&mut self, path: &Path, before: Option<String>) {
        self.touch_file_bytes(path, before.map(String::into_bytes));
    }

    /// As [`History::touch_file`], for a file of bytes (a terrain's data).
    pub fn touch_file_bytes(&mut self, path: &Path, before: Option<Vec<u8>>) {
        if !self.open_files.iter().any(|(p, _)| p == path) {
            self.open_files.push((path.to_owned(), before));
        }
    }

    /// The edit in progress made the file at `path` (it didn't exist): undoing the edit
    /// deletes it, redoing it writes it again. For files only the edit uses (a new terrain's
    /// data and its `.meta`).
    pub fn created_file(&mut self, path: &Path) {
        self.touch_file_bytes(path, None);
        if !self.open_created.iter().any(|p| p == path) {
            self.open_created.push(path.to_owned());
        }
    }

    /// The files the last undo or redo wrote back (to be read again).
    pub fn take_written(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.written)
    }

    /// Names the edit in progress ("Duplicate Cube"); without a name, one is made up from what
    /// changed.
    pub fn label(&mut self, label: impl Into<String>) {
        self.open_label = Some(label.into());
    }

    /// Ends the edit in progress: what it touched and changed becomes an action. `selected` is
    /// the selection now. Returns whether there was an action.
    pub fn commit(&mut self, scene: &Scene, selected: &[EntityId]) -> bool {
        let open = std::mem::take(&mut self.open);
        self.open_ids.clear();
        let label = self.open_label.take();
        let selected_before = std::mem::replace(&mut self.selected, selected.to_vec());
        // The selection stays noted as it is now (its state is the next edit's "before"), so
        // touching it again next frame takes no new snapshot.
        let keep: HashSet<EntityId> = selected.iter().copied().collect();
        let mut still_open = Vec::new();
        let changes: Vec<Change> = open
            .into_iter()
            .filter_map(|(id, before)| {
                let after = scene.entity(id).map(|e| scene.state(e));
                if keep.contains(&id) && after.is_some() {
                    still_open.push((id, after.clone()));
                }
                (before != after).then_some(Change { id, before, after })
            })
            .collect();
        self.open_ids = still_open.iter().map(|(id, _)| *id).collect();
        self.open = still_open;
        let created = std::mem::take(&mut self.open_created);
        let files: Vec<FileChange> = std::mem::take(&mut self.open_files)
            .into_iter()
            .filter_map(|(path, before)| {
                let after = std::fs::read(&path).ok();
                let made = before.is_none() && created.contains(&path);
                (before != after).then_some(FileChange {
                    path,
                    before,
                    after,
                    created: made,
                })
            })
            .collect();
        let settings = self
            .open_settings
            .take()
            .filter(|before| *before != scene.settings)
            .map(|before| Box::new((before, scene.settings.clone())));
        if changes.is_empty() && files.is_empty() && settings.is_none() {
            return false;
        }
        let label = label.unwrap_or_else(|| {
            if !changes.is_empty() {
                describe(&changes)
            } else if settings.is_some() {
                "Edit Lighting".to_owned()
            } else {
                describe_files(&files)
            }
        });
        let serial = self.next_serial;
        self.next_serial += 1;
        self.undo.push_back(Action {
            label,
            serial,
            changes,
            settings,
            files,
            selected_before,
            selected_after: selected.to_vec(),
        });
        while self.undo.len() > self.limit {
            if let Some(dropped) = self.undo.pop_front() {
                self.floor = dropped.serial;
            }
        }
        self.redo.clear();
        true
    }

    /// Takes back the last action. Returns the selection to go back to.
    pub fn undo(&mut self, scene: &mut Scene) -> Option<Vec<EntityId>> {
        self.discard_open();
        let action = self.undo.pop_back()?;
        scene.apply(action.changes.iter().map(|c| (c.id, c.before.as_ref())));
        if let Some(s) = &action.settings {
            scene.settings = s.0.clone();
        }
        self.written = write_files(action.files.iter().map(|f| (&f.path, &f.before, f.created)));
        let selected = action.selected_before.clone();
        self.selected.clone_from(&selected);
        self.redo.push(action);
        Some(selected)
    }

    /// Does again the last action undone. Returns the selection to go to.
    pub fn redo(&mut self, scene: &mut Scene) -> Option<Vec<EntityId>> {
        self.discard_open();
        let action = self.redo.pop()?;
        scene.apply(action.changes.iter().map(|c| (c.id, c.after.as_ref())));
        if let Some(s) = &action.settings {
            scene.settings = s.1.clone();
        }
        self.written = write_files(action.files.iter().map(|f| (&f.path, &f.after, f.created)));
        let selected = action.selected_after.clone();
        self.selected.clone_from(&selected);
        self.undo.push_back(action);
        Some(selected)
    }

    /// Forgets the edit in progress (what it noted, made, wrote and its name) without making
    /// it an action: the scene was put back as it was before it.
    pub fn discard(&mut self) {
        self.discard_open();
    }

    fn discard_open(&mut self) {
        self.open.clear();
        self.open_ids.clear();
        self.open_settings = None;
        self.open_files.clear();
        self.open_created.clear();
        self.open_label = None;
    }

    /// The actions that can be undone, oldest first.
    pub fn undo_actions(&self) -> impl DoubleEndedIterator<Item = &Action> {
        self.undo.iter()
    }

    /// The actions that can be redone, the next one first.
    pub fn redo_actions(&self) -> impl DoubleEndedIterator<Item = &Action> {
        self.redo.iter().rev()
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Which state the scene is in: changes with every action done or undone and comes back
    /// when the scene does, so comparing it with the one at the last save tells whether there
    /// are unsaved changes.
    pub fn version(&self) -> u64 {
        // Assets are saved as they change: only the scene's changes count.
        self.undo
            .iter()
            .rev()
            .find(|a| a.changes_scene())
            .map_or(self.floor, |a| a.serial)
    }
}

/// Writes `text` to `path` whole or not at all (beside it first, then in its place: an undo
/// cut short doesn't leave half a scene). In place when it can't be put over the old one.
fn write_whole(path: &std::path::Path, text: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(format!(".{}.undo.tmp", std::process::id()));
    let tmp = path.with_file_name(name);
    let written = std::fs::File::create(&tmp).and_then(|mut f| {
        f.write_all(text)?;
        f.sync_all()
    });
    if written.is_ok() && std::fs::rename(&tmp, path).is_ok() {
        return Ok(());
    }
    let _ = std::fs::remove_file(&tmp);
    std::fs::write(path, text)
}

/// Writes files back to `text`; those that didn't exist are left as they are, unless the
/// action made them (`created`): those are deleted. Returns the ones written or deleted.
fn write_files<'a>(
    files: impl Iterator<Item = (&'a PathBuf, &'a Option<Vec<u8>>, bool)>,
) -> Vec<PathBuf> {
    files
        .filter_map(|(path, text, created)| match text {
            Some(text) => write_whole(path, text).ok().map(|()| path.clone()),
            None if created => std::fs::remove_file(path).ok().map(|()| path.clone()),
            None => None,
        })
        .collect()
}

/// "Edit Red.umat", "Edit 2 Assets".
fn describe_files(files: &[FileChange]) -> String {
    match files {
        [one] => format!(
            "Edit {}",
            one.path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        ),
        many => format!("Edit {} Assets", many.len()),
    }
}

/// "Move Cube", "Delete Light", "Edit 3 Entities", from what changed.
fn describe(changes: &[Change]) -> String {
    let name = |c: &Change| {
        c.after
            .as_ref()
            .or(c.before.as_ref())
            .map(|s| s.name.clone())
            .unwrap_or_default()
    };
    let Some(first) = changes.first() else {
        return "Edit".to_owned();
    };
    if changes.iter().all(|c| c.before.is_none()) {
        return format!("Create {}", name(first));
    }
    if changes.iter().all(|c| c.after.is_none()) {
        return format!("Delete {}", name(first));
    }
    if changes.len() > 1 {
        return format!("Edit {} Entities", changes.len());
    }
    let (Some(before), Some(after)) = (&first.before, &first.after) else {
        return format!("Edit {}", name(first));
    };
    let without_transform = |s: &EntityState| -> Vec<ComponentData> {
        s.components
            .iter()
            .filter(|c| !matches!(c, ComponentData::Transform(_)))
            .cloned()
            .collect()
    };
    let same_rest = without_transform(before) == without_transform(after);
    let transform = |s: &EntityState| {
        s.components.iter().find_map(|c| match c {
            ComponentData::Transform(t) => Some(*t),
            _ => None,
        })
    };
    let moved = before.parent != after.parent || before.index != after.index;
    if before.active != after.active && same_rest && !moved && before.name == after.name {
        let verb = if after.active {
            "Activate"
        } else {
            "Deactivate"
        };
        return format!("{verb} {}", after.name);
    }
    if before.name != after.name && same_rest && !moved {
        return format!("Rename {}", after.name);
    }
    if moved && same_rest {
        return format!("Reparent {}", after.name);
    }
    if same_rest && before.tag != after.tag {
        return format!("Set Tag of {}", after.name);
    }
    if same_rest && before.layer != after.layer {
        return format!("Set Layer of {}", after.name);
    }
    if same_rest && before.statics != after.statics {
        return format!("Set Static of {}", after.name);
    }
    if same_rest && before.name == after.name {
        let (b, a) = (
            transform(before).unwrap_or_default(),
            transform(after).unwrap_or_default(),
        );
        let verb = transform_verb(b, a);
        return format!("{verb} {}", after.name);
    }
    format!("Edit {}", after.name)
}

fn transform_verb(b: Transform, a: Transform) -> &'static str {
    let moved = b.position != a.position;
    let rotated = b.rotation != a.rotation;
    let scaled = b.scale != a.scale;
    match (moved, rotated, scaled) {
        (true, false, false) => "Move",
        (false, true, false) => "Rotate",
        (false, false, true) => "Scale",
        _ => "Transform",
    }
}

#[cfg(test)]
mod tests {
    use glam::Vec3;

    use super::*;
    use crate::components::MeshRenderer;

    /// Files an undo writes back are put whole in the old one's place: nothing else is left
    /// in the folder.
    #[test]
    fn files_undone_are_written_whole() {
        let dir = std::env::temp_dir().join(format!("umbara_undo_write_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("a.scene");
        let _ = std::fs::write(&file, "old, and longer than the new");
        assert!(write_whole(&file, b"new").is_ok());
        assert_eq!(std::fs::read(&file).ok().as_deref(), Some(&b"new"[..]));
        let names = std::fs::read_dir(&dir).map(|d| d.count()).unwrap_or(0);
        assert_eq!(names, 1, "no temporary file left");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The selection stays noted between frames (no new snapshot each frame), and what
    /// changes it later is still caught; `pending` and `changed` tell when there's
    /// something to end.
    #[test]
    fn the_selection_stays_noted_between_edits() {
        let (mut s, a, _, _) = scene();
        let mut h = History::default();
        let ids = [s.id(a)];
        h.touch(&s, a);
        assert!(!h.commit(&s, &ids), "nothing changed");
        assert!(!h.changed(&s) && !h.pending());
        // Changed without touching it again: still an action.
        s.set_name(a, "renamed");
        assert!(h.changed(&s));
        assert!(h.commit(&s, &ids));
        assert_eq!(h.undo_actions().count(), 1);
        // Its state after the edit is what the next one starts from.
        s.set_name(a, "again");
        assert!(h.commit(&s, &ids));
        assert!(h.undo(&mut s).is_some());
        assert_eq!(s.name(a), "renamed");
        // Off the selection, it's no longer noted.
        let _ = h.commit(&s, &[]);
        s.set_name(a, "unseen");
        assert!(!h.changed(&s));
        h.label("Named");
        assert!(h.pending());
    }

    /// Play's history: apart from the editor's, in the same state (nothing unsaved), and the
    /// game's own changes, noted afresh after each of its frames, aren't edits; what's edited
    /// after is, and is undone alone.
    #[test]
    fn a_history_apart_undoes_edits_not_the_games_moves() {
        let (mut s, a, _, _) = scene();
        let mut edit = History::default();
        let ids = [s.id(a)];
        edit.touch(&s, a);
        s.set_name(a, "edited");
        assert!(edit.commit(&s, &ids));
        let mut play = edit.apart();
        assert_eq!(play.version(), edit.version(), "nothing unsaved");
        assert!(!play.can_undo());
        play.touch(&s, a);
        // The game moves it: noted afresh, not an edit.
        s.set_transform(a, Transform::from_position(Vec3::new(5.0, 0.0, 0.0)));
        play.renote();
        play.touch(&s, a);
        assert!(!play.changed(&s), "the game's move isn't an edit");
        // An edit after it is, and undoing it keeps the game's move.
        s.set_name(a, "in play");
        assert!(play.commit(&s, &ids));
        assert_ne!(play.version(), edit.version());
        assert!(play.undo(&mut s).is_some());
        assert_eq!(s.name(a), "edited");
        assert_eq!(s.transform(a).position, Vec3::new(5.0, 0.0, 0.0));
        // Entities an edit made stay noted.
        let b = s.spawn("Made", None);
        play.created(&s, b);
        play.renote();
        assert!(play.pending(), "a made entity isn't forgotten");
    }

    /// Back from Play, the editor's next edit is numbered after Play's: a version noted
    /// during Play (a save) never matches it.
    #[test]
    fn a_history_rejoined_numbers_after_the_one_apart() {
        let (mut s, a, _, _) = scene();
        let ids = [s.id(a)];
        let mut edit = History::default();
        let mut play = edit.apart();
        play.touch(&s, a);
        s.set_name(a, "in play");
        assert!(play.commit(&s, &ids));
        let during = play.version();
        edit.rejoin(&play);
        edit.touch(&s, a);
        s.set_name(a, "after");
        assert!(edit.commit(&s, &ids));
        assert_ne!(edit.version(), during, "an edit after Stop is unsaved");
    }

    /// The scene's lighting is undone and redone like its entities, and counts as a change of
    /// the scene (unsaved).
    #[test]
    fn lighting_edits_are_undone_and_redone() {
        let (mut s, a, _, _) = scene();
        let mut h = History::default();
        let start = h.version();
        h.touch_settings(&s);
        assert!(!h.commit(&s, &[]), "nothing changed");
        h.touch_settings(&s);
        s.settings.lighting.fog = true;
        s.settings.lighting.fog_density = 0.2;
        assert!(h.changed(&s));
        assert!(h.commit(&s, &[]));
        assert_eq!(
            h.undo_actions().last().map(|a| a.label.as_str()),
            Some("Edit Lighting")
        );
        assert_ne!(h.version(), start, "the scene has unsaved changes");
        // An entity's edit after it is an action of its own.
        h.touch(&s, a);
        s.set_name(a, "renamed");
        assert!(h.commit(&s, &[]));
        assert!(h.undo(&mut s).is_some());
        assert!(s.settings.lighting.fog, "only the name went back");
        assert!(h.undo(&mut s).is_some());
        assert!(!s.settings.lighting.fog);
        assert_eq!(h.version(), start);
        assert!(h.redo(&mut s).is_some());
        assert!(s.settings.lighting.fog && s.settings.lighting.fog_density == 0.2);
    }

    fn scene() -> (Scene, Entity, Entity, Entity) {
        let mut s = Scene::new("t");
        let a = s.spawn("a", None);
        let b = s.spawn("b", Some(a));
        let c = s.spawn("c", None);
        (s, a, b, c)
    }

    fn names(s: &Scene) -> Vec<String> {
        s.walk().into_iter().map(|e| s.name(e)).collect()
    }

    #[test]
    fn an_edit_is_undone_and_redone() {
        let (mut s, a, _, _) = scene();
        let mut h = History::default();
        h.touch(&s, a);
        s.set_transform(a, Transform::from_position(Vec3::X));
        assert!(h.commit(&s, &[]));
        assert_eq!(
            h.undo_actions().next().map(|a| a.label.as_str()),
            Some("Move a")
        );

        assert!(h.undo(&mut s).is_some());
        let a = s.find("a");
        assert!(a.is_some_and(|a| s.transform(a).position == Vec3::ZERO));
        assert!(h.redo(&mut s).is_some());
        let a = s.find("a");
        assert!(a.is_some_and(|a| s.transform(a).position == Vec3::X));
    }

    /// An asset file edited (several writes in one edit) is one action: undo writes its old
    /// text back, redo the new one; the scene's version doesn't move for it.
    #[test]
    fn asset_edits_are_undone_and_redone() {
        let dir = std::env::temp_dir().join(format!("umbara-history-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("Red.umat");
        let _ = std::fs::write(&file, "old");
        let scene = Scene::new("t");
        let mut h = History::default();
        let version = h.version();
        h.touch_file(&file, std::fs::read_to_string(&file).ok());
        let _ = std::fs::write(&file, "middle");
        h.touch_file(&file, Some("middle".into()));
        let _ = std::fs::write(&file, "new");
        assert!(h.commit(&scene, &[]));
        assert_eq!(
            h.undo_actions().last().map(|a| a.label.as_str()),
            Some("Edit Red.umat")
        );
        assert_eq!(h.version(), version, "assets are saved as they change");
        let mut scene = scene;
        assert!(h.undo(&mut scene).is_some());
        assert_eq!(std::fs::read_to_string(&file).ok().as_deref(), Some("old"));
        assert_eq!(h.take_written(), std::slice::from_ref(&file));
        assert!(h.redo(&mut scene).is_some());
        assert_eq!(std::fs::read_to_string(&file).ok().as_deref(), Some("new"));
        // Written but the same: nothing to undo.
        h.touch_file(&file, Some("new".into()));
        assert!(!h.commit(&scene, &[]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file the edit made (a new terrain's data): undo deletes it, redo writes it again;
    /// one it didn't say it made stays.
    #[test]
    fn files_an_edit_made_go_with_it() {
        let dir = std::env::temp_dir().join(format!("umbara-history-made-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let made = dir.join("Terrain.uterrain");
        let other = dir.join("Other.umat");
        let _ = std::fs::remove_file(&made);
        let _ = std::fs::remove_file(&other);
        let (mut scene, a, _, _) = scene();
        let mut h = History::default();
        h.touch(&scene, a);
        let _ = std::fs::write(&made, "heights");
        h.created_file(&made);
        h.touch_file(&other, None);
        let _ = std::fs::write(&other, "red");
        scene.set_transform(a, Transform::from_position(Vec3::X));
        assert!(h.commit(&scene, &[]));
        assert!(h.undo(&mut scene).is_some());
        assert!(!made.exists(), "made by the edit: gone with it");
        assert!(other.exists(), "not said to be made by it: left");
        assert!(h.take_written().contains(&made));
        assert!(h.redo(&mut scene).is_some());
        assert_eq!(
            std::fs::read_to_string(&made).ok().as_deref(),
            Some("heights")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file renamed after its edit: undo writes it at its new place, not a copy at the old
    /// one. Deleted: undo leaves it gone.
    #[test]
    fn files_moved_or_deleted_are_followed() {
        let dir = std::env::temp_dir().join(format!("umbara-history-moved-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let (old, new) = (dir.join("Red.umat"), dir.join("Crimson.umat"));
        let _ = std::fs::write(&old, "red");
        let (mut scene, _, _, _) = scene();
        let mut h = History::default();
        h.touch_file(&old, Some("red".into()));
        let _ = std::fs::write(&old, "darker");
        assert!(h.commit(&scene, &[]));
        let _ = std::fs::rename(&old, &new);
        h.follow_move(&|p: &Path| (p == old).then(|| new.clone()));
        assert!(h.undo(&mut scene).is_some());
        assert!(!old.exists(), "no copy at the old place");
        assert_eq!(std::fs::read_to_string(&new).ok().as_deref(), Some("red"));
        let _ = std::fs::remove_file(&new);
        h.forget_files_under(&dir);
        assert!(h.redo(&mut scene).is_some());
        assert!(!new.exists(), "deleted: not brought back");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn touching_without_changing_is_no_action() {
        let (s, a, b, _) = scene();
        let mut h = History::default();
        h.touch(&s, a);
        h.touch_tree(&s, b);
        assert!(!h.commit(&s, &[]));
        assert!(!h.can_undo());
    }

    #[test]
    fn a_deleted_subtree_comes_back_in_its_place() {
        let (mut s, a, _, _) = scene();
        s.insert(a, MeshRenderer::default());
        let before = s.to_data();
        let mut h = History::default();
        h.touch_tree(&s, a);
        s.despawn(a);
        assert!(h.commit(&s, &[]));
        assert_eq!(names(&s), ["c"]);
        assert_eq!(
            h.undo_actions().next().map(|a| a.label.as_str()),
            Some("Delete a")
        );

        h.undo(&mut s);
        assert_eq!(
            s.to_data(),
            before,
            "same ids, order, parents and components"
        );
        h.redo(&mut s);
        assert_eq!(names(&s), ["c"]);
    }

    #[test]
    fn creating_is_undone_by_removing() {
        let (mut s, a, _, _) = scene();
        let before = s.to_data();
        let mut h = History::default();
        let copy = s.duplicate(a);
        let Some(copy) = copy else {
            unreachable!("a exists");
        };
        h.created(&s, copy);
        h.label("Duplicate a");
        h.commit(&s, &[s.id(copy)]);
        let after = s.to_data();

        assert_eq!(h.undo(&mut s), Some(Vec::new()));
        assert_eq!(s.to_data(), before);
        let redone = h.redo(&mut s);
        assert_eq!(s.to_data(), after);
        assert!(redone.is_some_and(|sel| sel.len() == 1));
    }

    #[test]
    fn reparenting_and_reordering_go_back() {
        let (mut s, a, b, c) = scene();
        let before = s.to_data();
        let mut h = History::default();
        h.touch(&s, b);
        h.touch(&s, c);
        s.set_parent(b, None, Some(0));
        s.set_parent(c, Some(a), None);
        h.commit(&s, &[]);
        assert_eq!(names(&s), ["b", "a", "c"]);
        h.undo(&mut s);
        assert_eq!(s.to_data(), before);
    }

    #[test]
    fn renames_and_components_are_named() {
        let (mut s, a, _, c) = scene();
        let mut h = History::default();
        h.touch(&s, a);
        s.set_name(a, "Player");
        h.commit(&s, &[]);
        h.touch(&s, c);
        s.insert(c, MeshRenderer::default());
        h.commit(&s, &[]);
        let labels: Vec<&str> = h.undo_actions().map(|a| a.label.as_str()).collect();
        assert_eq!(labels, ["Rename Player", "Edit c"]);
        h.undo(&mut s);
        assert!(!s.has::<MeshRenderer>(c));
    }

    #[test]
    fn only_the_last_actions_are_kept() {
        let (mut s, a, _, _) = scene();
        let mut h = History::new(3);
        for i in 1..=5 {
            h.touch(&s, a);
            s.set_transform(a, Transform::from_position(Vec3::splat(i as f32)));
            h.commit(&s, &[]);
        }
        assert_eq!(h.undo_actions().count(), 3);
        while h.undo(&mut s).is_some() {}
        let a = s.find("a");
        assert!(a.is_some_and(|a| s.transform(a).position == Vec3::splat(2.0)));
    }

    #[test]
    fn the_version_tells_unsaved_changes() {
        let (mut s, a, _, _) = scene();
        let mut h = History::default();
        let saved = h.version();
        h.touch(&s, a);
        s.set_name(a, "x");
        h.commit(&s, &[]);
        assert_ne!(h.version(), saved);
        h.undo(&mut s);
        assert_eq!(h.version(), saved);
        h.redo(&mut s);
        assert_ne!(h.version(), saved);
        // A new action after an undo is a new state, even where the old one was.
        h.undo(&mut s);
        h.touch(&s, a);
        s.set_name(a, "y");
        h.commit(&s, &[]);
        assert_ne!(h.version(), saved);
        assert!(!h.can_redo());
    }

    #[test]
    fn after_clearing_the_first_action_is_a_change() {
        let (mut s, a, _, _) = scene();
        let mut h = History::default();
        h.touch(&s, a);
        s.set_name(a, "x");
        h.commit(&s, &[]);
        h.clear();
        let saved = h.version();
        assert!(!h.can_undo());
        h.touch(&s, a);
        s.set_name(a, "y");
        h.commit(&s, &[]);
        assert_ne!(h.version(), saved);
        h.undo(&mut s);
        assert_eq!(h.version(), saved);
    }

    #[test]
    fn an_action_costs_its_entities_only() {
        let mut s = Scene::new("big");
        for i in 0..1000 {
            s.spawn(&format!("e{i}"), None);
        }
        let Some(e) = s.find("e500") else {
            unreachable!("spawned");
        };
        let mut h = History::default();
        h.touch(&s, e);
        s.set_name(e, "renamed");
        h.commit(&s, &[]);
        assert_eq!(h.undo_actions().map(Action::len).sum::<usize>(), 1);
    }
}
