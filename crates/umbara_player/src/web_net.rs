//! The browser's network for scripts' `Http` and `Net`: `fetch` for HTTP requests, the
//! browser's WebSocket, and WebRTC data channels (`RTCPeerConnection`). TCP and UDP aren't
//! there: pages can't open them.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use umbara_script::net::{HttpRequest, HttpResponse, NetEvent, NetHost, Transport};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

type Events = Rc<RefCell<Vec<(u64, NetEvent)>>>;
type Handler = Closure<dyn FnMut(JsValue)>;

enum Conn {
    Socket {
        ws: web_sys::WebSocket,
        _handlers: Vec<Handler>,
    },
    Peer {
        pc: web_sys::RtcPeerConnection,
        channel: Rc<RefCell<Option<web_sys::RtcDataChannel>>>,
        handlers: Rc<RefCell<Vec<Handler>>>,
    },
}

/// The page's network.
#[derive(Default)]
pub struct BrowserNet {
    conns: HashMap<u64, Conn>,
    events: Events,
}

/// What a JavaScript error says.
fn js_err(v: JsValue) -> String {
    if let Some(s) = v.as_string() {
        return s;
    }
    if let Some(e) = v.dyn_ref::<js_sys::Error>() {
        return String::from(e.message());
    }
    js_sys::JSON::stringify(&v)
        .ok()
        .and_then(|s| s.as_string())
        .unwrap_or_else(|| "the browser refused".to_owned())
}

fn handler(f: impl FnMut(JsValue) + 'static) -> Handler {
    Closure::<dyn FnMut(JsValue)>::new(f)
}

/// A message's data: text, or bytes.
fn message_data(e: &JsValue) -> (Vec<u8>, bool) {
    let data = e
        .dyn_ref::<web_sys::MessageEvent>()
        .map_or(JsValue::UNDEFINED, web_sys::MessageEvent::data);
    if let Some(s) = data.as_string() {
        return (s.into_bytes(), true);
    }
    if data.is_instance_of::<js_sys::ArrayBuffer>() {
        return (js_sys::Uint8Array::new(&data).to_vec(), false);
    }
    (Vec::new(), false)
}

async fn fetch(request: HttpRequest) -> Result<HttpResponse, String> {
    let init = web_sys::RequestInit::new();
    init.set_method(&request.method.to_ascii_uppercase());
    let headers = web_sys::Headers::new().map_err(js_err)?;
    for (k, v) in &request.headers {
        headers.set(k, v).map_err(js_err)?;
    }
    init.set_headers(&headers);
    if !request.body.is_empty() {
        init.set_body(&js_sys::Uint8Array::from(request.body.as_slice()));
    }
    let ms = (request.timeout.clamp(0.1, 600.0) * 1000.0) as u32;
    init.set_signal(Some(&web_sys::AbortSignal::timeout_with_u32(ms)));
    let req = web_sys::Request::new_with_str_and_init(&request.url, &init).map_err(js_err)?;
    let window = web_sys::window().ok_or("there's no window")?;
    let resp: web_sys::Response = JsFuture::from(window.fetch_with_request(&req))
        .await
        .map_err(js_err)?
        .dyn_into()
        .map_err(js_err)?;
    let mut out_headers = Vec::new();
    if let Ok(Some(it)) = js_sys::try_iter(resp.headers().as_ref()) {
        for pair in it.flatten() {
            let pair = js_sys::Array::from(&pair);
            if let (Some(k), Some(v)) = (pair.get(0).as_string(), pair.get(1).as_string()) {
                out_headers.push((k, v));
            }
        }
    }
    let buffer = JsFuture::from(resp.array_buffer().map_err(js_err)?)
        .await
        .map_err(js_err)?;
    Ok(HttpResponse {
        status: resp.status(),
        headers: out_headers,
        body: js_sys::Uint8Array::new(&buffer).to_vec(),
    })
}

/// A data channel's events, as `id`'s.
fn wire_channel(id: u64, ch: &web_sys::RtcDataChannel, events: &Events) -> Vec<Handler> {
    ch.set_binary_type(web_sys::RtcDataChannelType::Arraybuffer);
    let ev = events.clone();
    let open = handler(move |_| ev.borrow_mut().push((id, NetEvent::Open(None))));
    ch.set_onopen(Some(open.as_ref().unchecked_ref()));
    let ev = events.clone();
    let message = handler(move |e| {
        let (data, text) = message_data(&e);
        ev.borrow_mut().push((
            id,
            NetEvent::Data {
                data,
                from: None,
                text,
            },
        ));
    });
    ch.set_onmessage(Some(message.as_ref().unchecked_ref()));
    let ev = events.clone();
    let close = handler(move |_| ev.borrow_mut().push((id, NetEvent::Closed(None))));
    ch.set_onclose(Some(close.as_ref().unchecked_ref()));
    vec![open, message, close]
}

/// A session description of `kind` ("offer", "answer") and its text.
fn description(kind: web_sys::RtcSdpType, sdp: &str) -> web_sys::RtcSessionDescriptionInit {
    let d = web_sys::RtcSessionDescriptionInit::new(kind);
    d.set_sdp(sdp);
    d
}

/// The text of a description a promise gave (`{ type, sdp }`).
fn sdp_of(v: &JsValue) -> String {
    js_sys::Reflect::get(v, &JsValue::from_str("sdp"))
        .ok()
        .and_then(|s| s.as_string())
        .unwrap_or_default()
}

impl NetHost for BrowserNet {
    fn http(&mut self, id: u64, request: HttpRequest) {
        let events = self.events.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let r = fetch(request).await;
            events.borrow_mut().push((id, NetEvent::Response(r)));
        });
    }

    fn open(&mut self, id: u64, transport: Transport, address: &str) -> Result<(), String> {
        match transport {
            Transport::WebSocket => {
                let ws = web_sys::WebSocket::new(address).map_err(js_err)?;
                ws.set_binary_type(web_sys::BinaryType::Arraybuffer);
                let ev = self.events.clone();
                let open = handler(move |_| ev.borrow_mut().push((id, NetEvent::Open(None))));
                ws.set_onopen(Some(open.as_ref().unchecked_ref()));
                let ev = self.events.clone();
                let message = handler(move |e| {
                    let (data, text) = message_data(&e);
                    ev.borrow_mut().push((
                        id,
                        NetEvent::Data {
                            data,
                            from: None,
                            text,
                        },
                    ));
                });
                ws.set_onmessage(Some(message.as_ref().unchecked_ref()));
                let ev = self.events.clone();
                let close = handler(move |e| {
                    let why = e
                        .dyn_ref::<web_sys::CloseEvent>()
                        .and_then(|c| (!c.was_clean()).then(|| format!("closed ({})", c.code())));
                    ev.borrow_mut().push((id, NetEvent::Closed(why)));
                });
                ws.set_onclose(Some(close.as_ref().unchecked_ref()));
                self.conns.insert(
                    id,
                    Conn::Socket {
                        ws,
                        _handlers: vec![open, message, close],
                    },
                );
                Ok(())
            }
            Transport::WebRtc => {
                let config = web_sys::RtcConfiguration::new();
                if !address.trim().is_empty() {
                    let parsed = js_sys::JSON::parse(address).map_err(js_err)?;
                    let urls = js_sys::Reflect::get(&parsed, &JsValue::from_str("ice_servers"))
                        .map_err(js_err)?;
                    let servers = js_sys::Array::new();
                    for url in js_sys::Array::from(&urls).iter() {
                        let s = web_sys::RtcIceServer::new();
                        s.set_urls(&url);
                        servers.push(&s);
                    }
                    config.set_ice_servers(&servers);
                }
                let pc =
                    web_sys::RtcPeerConnection::new_with_configuration(&config).map_err(js_err)?;
                let channel = Rc::new(RefCell::new(None));
                let handlers = Rc::new(RefCell::new(Vec::new()));
                let ev = self.events.clone();
                let candidate = handler(move |e| {
                    let Some(c) = e
                        .dyn_ref::<web_sys::RtcPeerConnectionIceEvent>()
                        .and_then(web_sys::RtcPeerConnectionIceEvent::candidate)
                    else {
                        return;
                    };
                    let text = js_sys::JSON::stringify(&c.to_json())
                        .ok()
                        .and_then(|s| s.as_string())
                        .unwrap_or_default();
                    ev.borrow_mut().push((
                        id,
                        NetEvent::Signal {
                            kind: "candidate".to_owned(),
                            text,
                        },
                    ));
                });
                pc.set_onicecandidate(Some(candidate.as_ref().unchecked_ref()));
                // The other peer made the channel: this end's comes with it.
                let (ev, ch, hs) = (self.events.clone(), channel.clone(), handlers.clone());
                let incoming = handler(move |e| {
                    let Some(c) = e
                        .dyn_ref::<web_sys::RtcDataChannelEvent>()
                        .map(|e| e.channel())
                    else {
                        return;
                    };
                    hs.borrow_mut().extend(wire_channel(id, &c, &ev));
                    *ch.borrow_mut() = Some(c);
                });
                pc.set_ondatachannel(Some(incoming.as_ref().unchecked_ref()));
                handlers.borrow_mut().extend([candidate, incoming]);
                self.conns.insert(
                    id,
                    Conn::Peer {
                        pc,
                        channel,
                        handlers,
                    },
                );
                Ok(())
            }
            Transport::Tcp | Transport::Udp => Err(
                "pages can't open TCP or UDP connections: use a WebSocket, or WebRTC between \
                 players"
                    .to_owned(),
            ),
        }
    }

    fn listen(&mut self, _: u64, _: u16) -> Result<(), String> {
        Err("pages can't listen for connections: use a WebSocket server".to_owned())
    }

    fn send(&mut self, id: u64, data: &[u8], text: bool, _: Option<&str>) -> Result<(), String> {
        let text_of = || String::from_utf8_lossy(data).into_owned();
        match self.conns.get(&id) {
            Some(Conn::Socket { ws, .. }) => if text {
                ws.send_with_str(&text_of())
            } else {
                ws.send_with_u8_array(data)
            }
            .map_err(js_err),
            Some(Conn::Peer { channel, .. }) => {
                let ch = channel.borrow();
                let ch = ch.as_ref().ok_or("the data channel isn't open yet")?;
                if text {
                    ch.send_with_str(&text_of())
                } else {
                    ch.send_with_u8_array(data)
                }
                .map_err(js_err)
            }
            None => Err("not connected".to_owned()),
        }
    }

    fn signal(&mut self, id: u64, kind: &str, text: &str) -> Result<(), String> {
        let Some(Conn::Peer {
            pc,
            channel,
            handlers,
        }) = self.conns.get(&id)
        else {
            return Err("only a WebRTC peer takes signals".to_owned());
        };
        let (pc, events) = (pc.clone(), self.events.clone());
        let fail = move |events: &Events, e: String| {
            events.borrow_mut().push((id, NetEvent::Closed(Some(e))));
        };
        match kind {
            "offer" => {
                // The one making the offer makes the channel.
                let ch = pc.create_data_channel("umbara");
                handlers
                    .borrow_mut()
                    .extend(wire_channel(id, &ch, &self.events));
                *channel.borrow_mut() = Some(ch);
                wasm_bindgen_futures::spawn_local(async move {
                    let made = async {
                        let offer = JsFuture::from(pc.create_offer()).await?;
                        let sdp = sdp_of(&offer);
                        let d = description(web_sys::RtcSdpType::Offer, &sdp);
                        JsFuture::from(pc.set_local_description(&d)).await?;
                        Ok::<String, JsValue>(sdp)
                    };
                    match made.await {
                        Ok(text) => events.borrow_mut().push((
                            id,
                            NetEvent::Signal {
                                kind: "offer".to_owned(),
                                text,
                            },
                        )),
                        Err(e) => fail(&events, js_err(e)),
                    }
                });
            }
            "answer" => {
                let offer = description(web_sys::RtcSdpType::Offer, text);
                wasm_bindgen_futures::spawn_local(async move {
                    let made = async {
                        JsFuture::from(pc.set_remote_description(&offer)).await?;
                        let answer = JsFuture::from(pc.create_answer()).await?;
                        let sdp = sdp_of(&answer);
                        let d = description(web_sys::RtcSdpType::Answer, &sdp);
                        JsFuture::from(pc.set_local_description(&d)).await?;
                        Ok::<String, JsValue>(sdp)
                    };
                    match made.await {
                        Ok(text) => events.borrow_mut().push((
                            id,
                            NetEvent::Signal {
                                kind: "answer".to_owned(),
                                text,
                            },
                        )),
                        Err(e) => fail(&events, js_err(e)),
                    }
                });
            }
            "accept" => {
                let answer = description(web_sys::RtcSdpType::Answer, text);
                wasm_bindgen_futures::spawn_local(async move {
                    if let Err(e) = JsFuture::from(pc.set_remote_description(&answer)).await {
                        fail(&events, js_err(e));
                    }
                });
            }
            "candidate" => {
                let parsed = js_sys::JSON::parse(text).map_err(js_err)?;
                let candidate = js_sys::Reflect::get(&parsed, &JsValue::from_str("candidate"))
                    .ok()
                    .and_then(|c| c.as_string())
                    .unwrap_or_default();
                let init = web_sys::RtcIceCandidateInit::new(&candidate);
                if let Some(mid) = js_sys::Reflect::get(&parsed, &JsValue::from_str("sdpMid"))
                    .ok()
                    .and_then(|m| m.as_string())
                {
                    init.set_sdp_mid(Some(&mid));
                }
                if let Some(i) = js_sys::Reflect::get(&parsed, &JsValue::from_str("sdpMLineIndex"))
                    .ok()
                    .and_then(|m| m.as_f64())
                {
                    init.set_sdp_m_line_index(Some(i as u16));
                }
                wasm_bindgen_futures::spawn_local(async move {
                    let added = pc.add_ice_candidate_with_opt_rtc_ice_candidate_init(Some(&init));
                    if let Err(e) = JsFuture::from(added).await {
                        fail(&events, js_err(e));
                    }
                });
            }
            other => return Err(format!("no such signal: {other}")),
        }
        Ok(())
    }

    fn close(&mut self, id: u64) {
        match self.conns.remove(&id) {
            Some(Conn::Socket { ws, .. }) => {
                let _ = ws.close();
            }
            Some(Conn::Peer { pc, channel, .. }) => {
                if let Some(ch) = channel.borrow().as_ref() {
                    ch.close();
                }
                pc.close();
            }
            None => {}
        }
    }

    fn poll(&mut self) -> Vec<(u64, NetEvent)> {
        let events = std::mem::take(&mut *self.events.borrow_mut());
        for (id, e) in &events {
            if matches!(e, NetEvent::Closed(_)) {
                self.conns.remove(id);
            }
        }
        events
    }
}
