//! `UI`: the interface's focus and pointer, as the host says they are, and the focus
//! scripts set.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{Lua, Table};
use umbara_scene::components::EntityId;

/// The interface as the host has it this frame, and what scripts asked of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UiView {
    /// The element the keyboard or a gamepad has selected.
    pub focused: Option<EntityId>,
    /// The element under the pointer that takes it.
    pub hovered: Option<EntityId>,
    /// The pointer is over the interface.
    pub over_ui: bool,
    /// Scripts set the focus (`UI.focus`): to an element, or to none.
    pub focus_request: Option<Option<EntityId>>,
}

pub(crate) type Shared = Rc<RefCell<UiView>>;

pub(crate) fn register(lua: &Lua, engine: &Table, view: Shared) -> mlua::Result<()> {
    let v = view.clone();
    engine.set(
        "ui_get",
        lua.create_function(move |_, key: String| {
            let v = v.borrow();
            // A focus asked for this frame shows at once.
            let focused = match v.focus_request {
                Some(f) => f,
                None => v.focused,
            };
            Ok(match key.as_str() {
                "focused" => (focused.map(|id| id.0 as f64), None),
                "hovered" => (v.hovered.map(|id| id.0 as f64), None),
                _ => (None, Some(v.over_ui)),
            })
        })?,
    )?;
    let v = view;
    engine.set(
        "ui_focus",
        lua.create_function(move |_, id: Option<f64>| {
            v.borrow_mut().focus_request = Some(id.map(|i| EntityId(i as u64)));
            Ok(())
        })?,
    )?;
    Ok(())
}
