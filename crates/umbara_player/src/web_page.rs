//! The page around the game, for scripts' `Page`: its JavaScript side is `umbara.js`'s
//! `umbara` object (`window.umbara`). What a script sends goes to `umbara._fromGame`, what it
//! asks to `umbara._call`; what the page sends, and its answers, come back through
//! [`page_message`] and [`page_answer`] and wait for the next frame.

use std::cell::RefCell;

use umbara_script::page::{PageEvent, PageHost};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

thread_local! {
    static INBOX: RefCell<Vec<PageEvent>> = const { RefCell::new(Vec::new()) };
}

/// A message from the page (`umbara.send(name, data)`, its data as JSON) for the scripts.
#[wasm_bindgen]
pub fn page_message(name: String, json: String) {
    INBOX.with(|i| i.borrow_mut().push(PageEvent::Message { name, json }));
}

/// The page's answer to a script's `Page.call` (`id` as `umbara._call` had it): its value as
/// JSON, or (`ok` false) what went wrong.
#[wasm_bindgen]
pub fn page_answer(id: f64, ok: bool, text: String) {
    let result = if ok { Ok(text) } else { Err(text) };
    INBOX.with(|i| {
        i.borrow_mut().push(PageEvent::Answer {
            id: id as u64,
            result,
        });
    });
}

/// The page's `umbara` object's function `name`, if it has one.
fn bridge(name: &str) -> Option<(JsValue, js_sys::Function)> {
    let umbara = js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("umbara")).ok()?;
    let f = js_sys::Reflect::get(&umbara, &JsValue::from_str(name)).ok()?;
    let f = f.dyn_into::<js_sys::Function>().ok()?;
    Some((umbara, f))
}

/// The browser's page.
pub struct BrowserPage;

impl PageHost for BrowserPage {
    fn url(&self) -> Option<String> {
        web_sys::window()?.location().href().ok()
    }

    fn send(&mut self, name: &str, json: &str) {
        if let Some((this, f)) = bridge("_fromGame")
            && let Err(e) = f.call2(&this, &JsValue::from_str(name), &JsValue::from_str(json))
        {
            web_sys::console::error_2(&JsValue::from_str("umbara: a page handler failed:"), &e);
        }
    }

    fn call(&mut self, id: u64, name: &str, json: &str) {
        let asked = bridge("_call").map(|(this, f)| {
            f.call3(
                &this,
                &JsValue::from_f64(id as f64),
                &JsValue::from_str(name),
                &JsValue::from_str(json),
            )
        });
        if !matches!(asked, Some(Ok(_))) {
            page_answer(
                id as f64,
                false,
                "the page has no umbara.js to answer it".to_owned(),
            );
        }
    }

    fn poll(&mut self) -> Vec<PageEvent> {
        INBOX.with(|i| std::mem::take(&mut *i.borrow_mut()))
    }
}
