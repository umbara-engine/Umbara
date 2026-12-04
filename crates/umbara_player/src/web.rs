//! The player in a browser. The page (`index.html` beside the game, made by the build) loads
//! the player's WebAssembly, runs its C++ constructors once (`__wasm_call_ctors`: Luau's),
//! downloads the game's pak and hands it to [`start`]. The game draws into the page's
//! `<canvas id="umbara">` with WebGPU; what it logs goes to the browser's console, and an error
//! that stops it is shown on the page.

use umbara_assets::pak::Pak;
use umbara_runtime::Game;
use umbara_script::Level;
use umbara_script::save::SaveStore;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use winit::event_loop::EventLoop;

use crate::Player;

/// Starts the game in `pak` (the `.upak`'s bytes) in the page's canvas.
#[wasm_bindgen]
pub fn start(pak: Vec<u8>) -> Result<(), JsValue> {
    console_error_panic_hook::set_once();
    let begin = || -> Result<(), String> {
        let pak = Pak::from_bytes(pak)?;
        // With the splash, the first scene loads behind it.
        let mut game = if pak.manifest().window.splash {
            Game::new_loading(pak)?
        } else {
            Game::new(pak)?
        };
        let store = BrowserSaves::new(game.name());
        game.set_save_store(Box::new(store));
        game.set_net_host(Box::new(crate::web_net::BrowserNet::default()));
        game.set_page_host(Box::new(crate::web_page::BrowserPage));
        let event_loop = EventLoop::new().map_err(|e| e.to_string())?;
        use winit::platform::web::EventLoopExtWebSys;
        event_loop.spawn_app(Player::new(game, None));
        Ok(())
    };
    begin().map_err(|e| {
        show_error(&e);
        JsValue::from_str(&e)
    })
}

/// Saved games in the browser's storage for the page's site (`localStorage`), one entry per
/// slot: `umbara/<game>/<slot>`. Without storage (private windows may have none), slots last
/// as long as the page.
#[derive(Debug)]
struct BrowserSaves {
    prefix: String,
}

impl BrowserSaves {
    fn new(game: &str) -> BrowserSaves {
        BrowserSaves {
            prefix: format!("umbara/{game}/"),
        }
    }

    fn storage() -> Option<web_sys::Storage> {
        web_sys::window()?.local_storage().ok().flatten()
    }
}

impl SaveStore for BrowserSaves {
    fn read(&self, slot: &str) -> Option<String> {
        Self::storage()?
            .get_item(&format!("{}{slot}", self.prefix))
            .ok()
            .flatten()
    }

    fn write(&mut self, slot: &str, text: &str) -> Result<(), String> {
        let storage = Self::storage().ok_or("this browser keeps no saves")?;
        storage
            .set_item(&format!("{}{slot}", self.prefix), text)
            .map_err(|_| "the browser's storage is full".to_owned())
    }

    fn set_aside(&mut self, slot: &str) -> String {
        let aside = format!("{slot}.corrupt");
        if let Some(text) = self.read(slot) {
            let _ = self.write(&aside, &text);
            let _ = self.delete(slot);
        }
        aside
    }

    fn slots(&self) -> Vec<String> {
        let Some(storage) = Self::storage() else {
            return Vec::new();
        };
        let n = storage.length().unwrap_or(0);
        (0..n)
            .filter_map(|i| storage.key(i).ok().flatten())
            .filter_map(|k| k.strip_prefix(&self.prefix).map(str::to_owned))
            .filter(|s| !s.ends_with(".corrupt"))
            .collect()
    }

    fn delete(&mut self, slot: &str) -> Result<(), String> {
        if let Some(storage) = Self::storage() {
            let _ = storage.remove_item(&format!("{}{slot}", self.prefix));
        }
        Ok(())
    }
}

/// The page's canvas for the game (`id="umbara"`), if it has one.
pub fn canvas() -> Option<web_sys::HtmlCanvasElement> {
    web_sys::window()?
        .document()?
        .get_element_by_id("umbara")?
        .dyn_into()
        .ok()
}

/// Whether the pointer is locked to the game (the browser frees it when the player presses
/// Esc).
pub fn pointer_locked() -> bool {
    web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.pointer_lock_element())
        .is_some()
}

/// A line in the browser's console.
pub fn log(level: Level, text: &str) {
    let text = JsValue::from_str(text);
    match level {
        Level::Info => web_sys::console::log_1(&text),
        Level::Warning => web_sys::console::warn_1(&text),
        Level::Error => web_sys::console::error_1(&text),
    }
}

/// An error that stopped the game: in the console, and on the page (`id="umbara-error"`).
pub fn show_error(e: &str) {
    web_sys::console::error_1(&JsValue::from_str(e));
    let shown = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.get_element_by_id("umbara-error"));
    if let Some(el) = shown {
        el.set_text_content(Some(e));
        let _ = el.set_attribute("style", "display: block");
    }
}
