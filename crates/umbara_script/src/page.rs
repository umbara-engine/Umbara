//! The page a game runs in (the web player's): messages between scripts (`Page`) and the
//! page's JavaScript (`umbara.send`, `umbara.on`, `umbara.handle`). Values cross as JSON:
//! tables, strings, numbers, booleans and nil on this side; objects, arrays and the like on
//! the page's.
//!
//! Like the network, everything is asynchronous: what a script sends leaves at once, what the
//! page sends (and its answers to `Page.call`) is taken in once a frame, before `update`.
//! Outside a page (the editor, a desktop game) there's no page: messages go nowhere and calls
//! fail, so a game can use it wherever it runs.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{Lua, Table, Value};

use crate::data::{json_to_lua, lua_to_json};

/// What the page did since it was last asked.
#[derive(Clone, Debug, PartialEq)]
pub enum PageEvent {
    /// A message from the page's `umbara.send(name, data)`: its data as JSON.
    Message { name: String, json: String },
    /// The page's answer to a call (`id` as the call had it): its value as JSON, or what went
    /// wrong (no handler, the handler threw or its promise was rejected).
    Answer {
        id: u64,
        result: Result<String, String>,
    },
}

/// The page around the game.
pub trait PageHost {
    /// The page's address, or `None` where the game isn't in one.
    fn url(&self) -> Option<String>;
    /// A message for the page's `umbara.on(name, …)` handlers (its data as JSON).
    fn send(&mut self, name: &str, json: &str);
    /// Asks the page's `umbara.handle(name, …)` handler: its answer comes back as
    /// [`PageEvent::Answer`] with this `id`.
    fn call(&mut self, id: u64, name: &str, json: &str);
    /// What came from the page since it was last asked.
    fn poll(&mut self) -> Vec<PageEvent>;
}

/// No page (the editor, desktops, tests): messages go nowhere, calls fail.
#[derive(Default)]
pub struct NoPage {
    answers: Vec<PageEvent>,
}

/// Why a call fails outside a page.
pub const NOT_IN_A_PAGE: &str = "the game isn't running in a web page";

impl PageHost for NoPage {
    fn url(&self) -> Option<String> {
        None
    }

    fn send(&mut self, _: &str, _: &str) {}

    fn call(&mut self, id: u64, _: &str, _: &str) {
        self.answers.push(PageEvent::Answer {
            id,
            result: Err(NOT_IN_A_PAGE.to_owned()),
        });
    }

    fn poll(&mut self) -> Vec<PageEvent> {
        std::mem::take(&mut self.answers)
    }
}

pub(crate) struct PageState {
    host: Box<dyn PageHost>,
    next_id: u64,
}

pub(crate) type Shared = Rc<RefCell<PageState>>;

impl PageState {
    pub fn new(host: Box<dyn PageHost>) -> PageState {
        PageState { host, next_id: 1 }
    }

    pub fn set_host(&mut self, host: Box<dyn PageHost>) {
        self.host = host;
    }
}

/// An address's query (`?level=3&name=Ana%20B`) as its parameters, decoded (`+` a space).
pub fn query_of(url: &str) -> Vec<(String, String)> {
    let Some((_, rest)) = url.split_once('?') else {
        return Vec::new();
    };
    let query = rest.split('#').next().unwrap_or("");
    query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (decode(k), decode(v))
        })
        .collect()
}

/// `%XX` escapes and `+` (a space) undone; a broken escape is kept as it is.
fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' => {
                let hex = |c: Option<&u8>| c.and_then(|c| (*c as char).to_digit(16));
                match (hex(b.get(i + 1)), hex(b.get(i + 2))) {
                    (Some(h), Some(l)) => {
                        out.push((h * 16 + l) as u8);
                        i += 2;
                    }
                    _ => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn json_text(what: &str, value: &Value) -> mlua::Result<String> {
    let v = lua_to_json(value).map_err(|e| mlua::Error::runtime(format!("{what}: {e}")))?;
    serde_json::to_string(&v).map_err(|e| mlua::Error::runtime(e.to_string()))
}

fn lua_of(lua: &Lua, json: &str) -> mlua::Result<Value> {
    // The page's JSON (JSON.stringify): what doesn't parse arrives as nil.
    match serde_json::from_str::<serde_json::Value>(json) {
        Ok(v) => json_to_lua(lua, &v),
        Err(_) => Ok(Value::Nil),
    }
}

/// The engine functions behind `Page`.
pub(crate) fn register(lua: &Lua, engine: &Table, page: Shared) -> mlua::Result<()> {
    let p = page.clone();
    engine.set(
        "page_url",
        lua.create_function(move |_, ()| Ok(p.borrow().host.url()))?,
    )?;
    let p = page.clone();
    engine.set(
        "page_query",
        lua.create_function(move |lua, ()| {
            let t = lua.create_table()?;
            if let Some(url) = p.borrow().host.url() {
                for (k, v) in query_of(&url) {
                    t.set(k, v)?;
                }
            }
            Ok(t)
        })?,
    )?;
    let p = page.clone();
    engine.set(
        "page_send",
        lua.create_function(move |_, (name, data): (String, Value)| {
            let json = json_text("Page.send", &data)?;
            p.borrow_mut().host.send(&name, &json);
            Ok(())
        })?,
    )?;
    let p = page.clone();
    engine.set(
        "page_call",
        lua.create_function(move |_, (name, data): (String, Value)| {
            let json = json_text("Page.call", &data)?;
            let mut s = p.borrow_mut();
            let id = s.next_id;
            s.next_id += 1;
            s.host.call(id, &name, &json);
            Ok(id)
        })?,
    )?;
    let p = page;
    engine.set(
        "page_poll",
        lua.create_function(move |lua, ()| {
            let events = p.borrow_mut().host.poll();
            let list = lua.create_table_with_capacity(events.len(), 0)?;
            for (i, ev) in events.into_iter().enumerate() {
                let t = lua.create_table()?;
                match ev {
                    PageEvent::Message { name, json } => {
                        t.set("type", "message")?;
                        t.set("name", name)?;
                        t.set("data", lua_of(lua, &json)?)?;
                    }
                    PageEvent::Answer { id, result } => {
                        t.set("type", "answer")?;
                        t.set("id", id)?;
                        match result {
                            Ok(json) => {
                                t.set("ok", true)?;
                                t.set("value", lua_of(lua, &json)?)?;
                            }
                            Err(e) => {
                                t.set("ok", false)?;
                                t.set("error", e)?;
                            }
                        }
                    }
                }
                list.raw_set(i + 1, t)?;
            }
            Ok(list)
        })?,
    )?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A page for tests: what the game sent and asked is kept, and what the page says is
    /// queued by the test.
    #[derive(Clone, Default)]
    pub(crate) struct TestPage {
        pub(crate) url: Rc<RefCell<Option<String>>>,
        pub(crate) sent: Rc<RefCell<Vec<(String, String)>>>,
        pub(crate) calls: Rc<RefCell<Vec<(u64, String, String)>>>,
        pub(crate) inbox: Rc<RefCell<Vec<PageEvent>>>,
    }

    impl TestPage {
        pub(crate) fn at(url: &str) -> TestPage {
            let p = TestPage::default();
            *p.url.borrow_mut() = Some(url.to_owned());
            p
        }

        pub(crate) fn say(&self, name: &str, json: &str) {
            self.inbox.borrow_mut().push(PageEvent::Message {
                name: name.to_owned(),
                json: json.to_owned(),
            });
        }

        pub(crate) fn answer(&self, id: u64, result: Result<&str, &str>) {
            self.inbox.borrow_mut().push(PageEvent::Answer {
                id,
                result: result.map(str::to_owned).map_err(str::to_owned),
            });
        }
    }

    impl PageHost for TestPage {
        fn url(&self) -> Option<String> {
            self.url.borrow().clone()
        }

        fn send(&mut self, name: &str, json: &str) {
            self.sent
                .borrow_mut()
                .push((name.to_owned(), json.to_owned()));
        }

        fn call(&mut self, id: u64, name: &str, json: &str) {
            self.calls
                .borrow_mut()
                .push((id, name.to_owned(), json.to_owned()));
        }

        fn poll(&mut self) -> Vec<PageEvent> {
            std::mem::take(&mut *self.inbox.borrow_mut())
        }
    }

    #[test]
    fn engine_functions_reach_the_host() {
        let lua = Lua::new();
        let engine = lua.create_table().unwrap_or_else(|_| unreachable!());
        let page = TestPage::at("https://a.io/?x=1");
        let shared = Rc::new(RefCell::new(PageState::new(Box::new(page.clone()))));
        assert!(register(&lua, &engine, shared).is_ok());
        let f: mlua::Function = engine.get("page_url").unwrap_or_else(|_| unreachable!());
        let url: Option<String> = f.call(()).unwrap_or_else(|e| unreachable!("{e}"));
        assert_eq!(url.as_deref(), Some("https://a.io/?x=1"));
    }

    #[test]
    fn queries_are_split_and_decoded() {
        assert_eq!(
            query_of("https://x.io/game/?level=3&name=Ana%20B+C&flag&bad=%zz#top"),
            [
                ("level".to_owned(), "3".to_owned()),
                ("name".to_owned(), "Ana B C".to_owned()),
                ("flag".to_owned(), String::new()),
                ("bad".to_owned(), "%zz".to_owned()),
            ]
        );
        assert!(query_of("https://x.io/").is_empty());
        assert_eq!(
            query_of("a?q=%C3%B1%2"),
            [("q".to_owned(), "ñ%2".to_owned())]
        );
    }

    #[test]
    fn without_a_page_calls_fail_and_messages_go_nowhere() {
        let mut p = NoPage::default();
        assert_eq!(p.url(), None);
        p.send("score", "1");
        p.call(7, "share", "null");
        assert_eq!(
            p.poll(),
            [PageEvent::Answer {
                id: 7,
                result: Err(NOT_IN_A_PAGE.to_owned())
            }]
        );
        assert!(p.poll().is_empty());
    }
}
