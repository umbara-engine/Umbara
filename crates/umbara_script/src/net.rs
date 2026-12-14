//! Networking for scripts: HTTP requests (`Http`) and a minimal transport (`Net`): TCP and
//! UDP on desktops, WebSocket everywhere, WebRTC data channels in browsers. Everything is
//! asynchronous: started now, its results taken in once a frame (and handed to the scripts'
//! callbacks), so a slow server never stops the game.
//!
//! Where the traffic goes is a [`NetHost`]: the operating system's sockets on desktops
//! ([`NativeNet`]), the browser's on the web (the web player has its own).

/// An HTTP request to make.
#[derive(Clone, Debug, PartialEq)]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Seconds before giving up.
    pub timeout: f32,
}

/// What a server answered.
#[derive(Clone, Debug, PartialEq)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// The kinds of connection a script opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    Tcp,
    Udp,
    WebSocket,
    WebRtc,
}

/// What happened to a request or a connection since the last frame.
#[derive(Clone, Debug, PartialEq)]
pub enum NetEvent {
    /// An HTTP request's answer, or why there's none.
    Response(Result<HttpResponse, String>),
    /// Connected (TCP, WebSocket), bound (UDP, with its local address), a data channel open
    /// (WebRTC).
    Open(Option<String>),
    /// Data arrived (`from`: a UDP datagram's sender, "host:port"; `text`: a WebSocket's or
    /// data channel's text message).
    Data {
        data: Vec<u8>,
        from: Option<String>,
        text: bool,
    },
    /// A listener's new connection (already open): its id, and where it comes from.
    Accepted { id: u64, from: String },
    /// A WebRTC peer's offer, answer or ICE candidate, to hand the other peer.
    Signal { kind: String, text: String },
    /// Closed: why, if it wasn't asked for.
    Closed(Option<String>),
}

/// Where a game's network traffic goes. Ids come from the runtime (connections a listener
/// accepts get the host's own, from [`HOST_IDS`] up).
pub trait NetHost {
    fn http(&mut self, id: u64, request: HttpRequest);
    /// Opens a connection: TCP to "host:port", a WebSocket to its "ws://…" or "wss://…" URL,
    /// UDP bound to a local "port" ("0": any), a WebRTC peer (`address`: its configuration,
    /// JSON, or empty).
    fn open(&mut self, id: u64, transport: Transport, address: &str) -> Result<(), String>;
    /// Listens for TCP connections on `port` (0: any; its port comes with `Open`).
    fn listen(&mut self, id: u64, port: u16) -> Result<(), String>;
    /// Sends `data` (UDP: to "host:port").
    fn send(&mut self, id: u64, data: &[u8], text: bool, to: Option<&str>) -> Result<(), String>;
    /// A WebRTC peer's step: "offer" (make one), "answer" (`text`: the other's offer),
    /// "accept" (`text`: the other's answer), "candidate" (`text`: one of the other's).
    fn signal(&mut self, id: u64, kind: &str, text: &str) -> Result<(), String>;
    fn close(&mut self, id: u64);
    /// What happened since it was last asked.
    fn poll(&mut self) -> Vec<(u64, NetEvent)>;
}

/// The first id a host gives the connections it makes itself (accepted ones).
pub const HOST_IDS: u64 = 1 << 52;

/// No network (tests, previews): every request and connection fails.
#[derive(Default)]
pub struct NoNet {
    events: Vec<(u64, NetEvent)>,
}

impl NetHost for NoNet {
    fn http(&mut self, id: u64, _: HttpRequest) {
        self.events.push((
            id,
            NetEvent::Response(Err("there's no network here".to_owned())),
        ));
    }
    fn open(&mut self, _: u64, _: Transport, _: &str) -> Result<(), String> {
        Err("there's no network here".to_owned())
    }
    fn listen(&mut self, _: u64, _: u16) -> Result<(), String> {
        Err("there's no network here".to_owned())
    }
    fn send(&mut self, _: u64, _: &[u8], _: bool, _: Option<&str>) -> Result<(), String> {
        Err("not connected".to_owned())
    }
    fn signal(&mut self, _: u64, _: &str, _: &str) -> Result<(), String> {
        Err("there's no network here".to_owned())
    }
    fn close(&mut self, _: u64) {}
    fn poll(&mut self) -> Vec<(u64, NetEvent)> {
        std::mem::take(&mut self.events)
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use native::NativeNet;

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::collections::HashMap;
    use std::io::{ErrorKind, Read, Write};
    use std::net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs, UdpSocket};
    use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
    use std::time::{Duration, Instant};

    use super::*;

    enum Conn {
        /// Connecting on its own thread.
        Connecting(Receiver<Result<TcpStream, String>>),
        Tcp {
            stream: TcpStream,
            /// What's waiting to be written (the socket was full).
            out: Vec<u8>,
        },
        Udp(UdpSocket),
        Listener(TcpListener),
        /// A WebSocket's thread, and how to tell it what to send.
        WebSocket(Sender<super::websocket::Command>),
    }

    /// A host name UDP datagrams go to, looked up on a thread of its own (a lookup can take
    /// seconds).
    enum Lookup {
        /// Being looked up: the datagrams for it wait, with the socket each goes from.
        Pending(Receiver<Result<SocketAddr, String>>, Vec<(u64, Vec<u8>)>),
        /// Found, or not, and when: looked up again once `LOOKUP_KEPT` has passed.
        Done(Result<SocketAddr, String>, Instant),
    }

    /// How long a host name's lookup holds.
    const LOOKUP_KEPT: Duration = Duration::from_secs(60);

    /// How many datagrams may wait for their host name's lookup (more are dropped).
    const LOOKUP_WAITING: usize = 256;

    /// The operating system's sockets: TCP and UDP polled each frame, HTTP requests and
    /// WebSockets on threads of their own.
    pub struct NativeNet {
        conns: HashMap<u64, Conn>,
        /// UDP's host names, by "host:port".
        lookups: HashMap<String, Lookup>,
        events: Vec<(u64, NetEvent)>,
        tx: Sender<(u64, NetEvent)>,
        rx: Receiver<(u64, NetEvent)>,
        next_host_id: u64,
    }

    impl Default for NativeNet {
        fn default() -> Self {
            let (tx, rx) = channel();
            NativeNet {
                conns: HashMap::new(),
                lookups: HashMap::new(),
                events: Vec::new(),
                tx,
                rx,
                next_host_id: HOST_IDS,
            }
        }
    }

    /// The address "host:port" stands for (an IPv4 one, if `v4` and it has one). This waits
    /// for the system's lookup: never on the game's thread.
    fn resolve(address: &str, v4: bool) -> Result<SocketAddr, String> {
        let all: Vec<SocketAddr> = address
            .to_socket_addrs()
            .map_err(|e| format!("{address}: {e}"))?
            .collect();
        all.iter()
            .find(|a| !v4 || a.is_ipv4())
            .or(all.first())
            .copied()
            .ok_or_else(|| format!("{address}: no such address"))
    }

    /// Looks up a UDP datagram's "host:port" on a thread of its own (UDP sockets are IPv4).
    fn look_up(address: &str) -> Result<Receiver<Result<SocketAddr, String>>, String> {
        let (tx, rx) = channel();
        let address = address.to_owned();
        std::thread::Builder::new()
            .name("udp lookup".to_owned())
            .spawn(move || {
                let _ = tx.send(resolve(&address, true));
            })
            .map_err(|e| e.to_string())?;
        Ok(rx)
    }

    /// Reads what a stream has now: the bytes, and whether it ended (`Err`: how it broke).
    fn read_now(stream: &mut TcpStream) -> (Vec<u8>, Result<bool, String>) {
        let mut out = Vec::new();
        let mut buf = [0u8; 16 * 1024];
        loop {
            match stream.read(&mut buf) {
                Ok(0) => return (out, Ok(true)),
                Ok(n) => out.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => return (out, Ok(false)),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return (out, Err(e.to_string())),
            }
        }
    }

    /// Writes as much of `out` as the socket takes now.
    fn write_now(stream: &mut TcpStream, out: &mut Vec<u8>) -> Result<(), String> {
        while !out.is_empty() {
            match stream.write(out) {
                Ok(0) => return Err("the connection closed".to_owned()),
                Ok(n) => {
                    out.drain(..n);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(()),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(())
    }

    impl NetHost for NativeNet {
        fn http(&mut self, id: u64, request: HttpRequest) {
            let tx = self.tx.clone();
            let spawned = std::thread::Builder::new()
                .name("http".to_owned())
                .spawn(move || {
                    let _ = tx.send((id, NetEvent::Response(super::http::fetch(&request))));
                });
            if let Err(e) = spawned {
                self.events
                    .push((id, NetEvent::Response(Err(e.to_string()))));
            }
        }

        fn open(&mut self, id: u64, transport: Transport, address: &str) -> Result<(), String> {
            match transport {
                Transport::Tcp => {
                    let (tx, rx) = channel();
                    let address = address.to_owned();
                    // Looked up there too: a host name's lookup can take seconds.
                    std::thread::Builder::new()
                        .name("tcp connect".to_owned())
                        .spawn(move || {
                            let s = resolve(&address, false).and_then(|at| {
                                TcpStream::connect_timeout(&at, Duration::from_secs(10))
                                    .map_err(|e| format!("{at}: {e}"))
                            });
                            let _ = tx.send(s);
                        })
                        .map_err(|e| e.to_string())?;
                    self.conns.insert(id, Conn::Connecting(rx));
                }
                Transport::Udp => {
                    let port: u16 = address.trim().parse().unwrap_or(0);
                    let socket = UdpSocket::bind(("0.0.0.0", port)).map_err(|e| e.to_string())?;
                    socket.set_nonblocking(true).map_err(|e| e.to_string())?;
                    let local = socket.local_addr().ok().map(|a| a.to_string());
                    self.conns.insert(id, Conn::Udp(socket));
                    self.events.push((id, NetEvent::Open(local)));
                }
                Transport::WebSocket => {
                    let cmd = super::websocket::start(id, address, self.tx.clone())?;
                    self.conns.insert(id, Conn::WebSocket(cmd));
                }
                Transport::WebRtc => {
                    return Err(
                        "WebRTC data channels run in browsers (use WebSocket, TCP or \
                                UDP elsewhere)"
                            .to_owned(),
                    );
                }
            }
            Ok(())
        }

        fn listen(&mut self, id: u64, port: u16) -> Result<(), String> {
            let l = TcpListener::bind(("0.0.0.0", port)).map_err(|e| e.to_string())?;
            l.set_nonblocking(true).map_err(|e| e.to_string())?;
            let local = l.local_addr().ok().map(|a| a.to_string());
            self.conns.insert(id, Conn::Listener(l));
            self.events.push((id, NetEvent::Open(local)));
            Ok(())
        }

        fn send(
            &mut self,
            id: u64,
            data: &[u8],
            text: bool,
            to: Option<&str>,
        ) -> Result<(), String> {
            match self.conns.get_mut(&id) {
                Some(Conn::Tcp { stream, out }) => {
                    out.extend_from_slice(data);
                    write_now(stream, out)
                }
                Some(Conn::Udp(socket)) => {
                    let to = to.ok_or("a UDP send needs where to: (data, host, port)")?;
                    let send = |at: SocketAddr| {
                        socket
                            .send_to(data, at)
                            .map(|_| ())
                            .map_err(|e| e.to_string())
                    };
                    // An address goes at once; a host name's datagrams wait for its lookup
                    // (on a thread), then go from `poll`.
                    if let Ok(at) = to.parse::<SocketAddr>() {
                        return send(at);
                    }
                    match self.lookups.get_mut(to) {
                        Some(Lookup::Done(found, when)) if when.elapsed() < LOOKUP_KEPT => {
                            found.clone().and_then(send)
                        }
                        Some(Lookup::Pending(_, waiting)) => {
                            if waiting.len() < LOOKUP_WAITING {
                                waiting.push((id, data.to_vec()));
                            }
                            Ok(())
                        }
                        _ => {
                            let rx = look_up(to)?;
                            self.lookups.insert(
                                to.to_owned(),
                                Lookup::Pending(rx, vec![(id, data.to_vec())]),
                            );
                            Ok(())
                        }
                    }
                }
                Some(Conn::WebSocket(cmd)) => cmd
                    .send(super::websocket::Command::Send(data.to_vec(), text))
                    .map_err(|_| "the connection closed".to_owned()),
                Some(Conn::Connecting(_)) => Err("still connecting".to_owned()),
                Some(Conn::Listener(_)) => Err("a listener can't send".to_owned()),
                None => Err("not connected".to_owned()),
            }
        }

        fn signal(&mut self, _: u64, _: &str, _: &str) -> Result<(), String> {
            Err("WebRTC data channels run in browsers".to_owned())
        }

        fn close(&mut self, id: u64) {
            if let Some(Conn::WebSocket(cmd)) = self.conns.remove(&id) {
                let _ = cmd.send(super::websocket::Command::Close);
            }
        }

        fn poll(&mut self) -> Vec<(u64, NetEvent)> {
            let mut events = std::mem::take(&mut self.events);
            events.extend(self.rx.try_iter());
            // Host names found: the datagrams that waited for them go (those of one that
            // wasn't are dropped: its next send says why).
            for lookup in self.lookups.values_mut() {
                let Lookup::Pending(rx, waiting) = lookup else {
                    continue;
                };
                let found = match rx.try_recv() {
                    Ok(found) => found,
                    Err(TryRecvError::Empty) => continue,
                    Err(TryRecvError::Disconnected) => Err("the lookup failed".to_owned()),
                };
                if let Ok(at) = found {
                    for (id, data) in waiting.drain(..) {
                        if let Some(Conn::Udp(socket)) = self.conns.get(&id) {
                            let _ = socket.send_to(&data, at);
                        }
                    }
                }
                *lookup = Lookup::Done(found, Instant::now());
            }
            let mut gone = Vec::new();
            let mut accepted = Vec::new();
            for (&id, conn) in &mut self.conns {
                match conn {
                    Conn::Connecting(rx) => match rx.try_recv() {
                        Ok(Ok(stream)) => {
                            let _ = stream.set_nonblocking(true);
                            let _ = stream.set_nodelay(true);
                            events.push((id, NetEvent::Open(None)));
                            *conn = Conn::Tcp {
                                stream,
                                out: Vec::new(),
                            };
                        }
                        Ok(Err(e)) => {
                            events.push((id, NetEvent::Closed(Some(e))));
                            gone.push(id);
                        }
                        Err(_) => {}
                    },
                    Conn::Tcp { stream, out } => {
                        let wrote = write_now(stream, out);
                        let (data, ended) = read_now(stream);
                        if !data.is_empty() {
                            events.push((
                                id,
                                NetEvent::Data {
                                    data,
                                    from: None,
                                    text: false,
                                },
                            ));
                        }
                        match (ended, wrote) {
                            (Err(e), _) | (_, Err(e)) => {
                                events.push((id, NetEvent::Closed(Some(e))));
                                gone.push(id);
                            }
                            (Ok(true), _) => {
                                events.push((id, NetEvent::Closed(None)));
                                gone.push(id);
                            }
                            _ => {}
                        }
                    }
                    Conn::Udp(socket) => {
                        let mut buf = [0u8; 65536];
                        loop {
                            match socket.recv_from(&mut buf) {
                                Ok((n, from)) => events.push((
                                    id,
                                    NetEvent::Data {
                                        data: buf[..n].to_vec(),
                                        from: Some(from.to_string()),
                                        text: false,
                                    },
                                )),
                                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                                // A datagram to a closed port bounces back as an error on
                                // some systems: not this socket's end.
                                Err(e) if e.kind() == ErrorKind::ConnectionReset => {}
                                Err(e) => {
                                    events.push((id, NetEvent::Closed(Some(e.to_string()))));
                                    gone.push(id);
                                    break;
                                }
                            }
                        }
                    }
                    Conn::Listener(l) => loop {
                        match l.accept() {
                            Ok((stream, from)) => {
                                let _ = stream.set_nonblocking(true);
                                let _ = stream.set_nodelay(true);
                                accepted.push((id, stream, from.to_string()));
                            }
                            Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                            Err(e) => {
                                events.push((id, NetEvent::Closed(Some(e.to_string()))));
                                gone.push(id);
                                break;
                            }
                        }
                    },
                    Conn::WebSocket(_) => {}
                }
            }
            for (listener, stream, from) in accepted {
                let new = self.next_host_id;
                self.next_host_id += 1;
                self.conns.insert(
                    new,
                    Conn::Tcp {
                        stream,
                        out: Vec::new(),
                    },
                );
                events.push((listener, NetEvent::Accepted { id: new, from }));
            }
            // A WebSocket's end comes from its thread.
            for (id, e) in &events {
                if matches!(e, NetEvent::Closed(_)) {
                    gone.push(*id);
                }
            }
            for id in gone {
                self.conns.remove(&id);
            }
            events
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod http {
    use super::{HttpRequest, HttpResponse};
    use std::io::Read;
    use std::time::Duration;

    /// Makes `request` (on the calling thread): the answer, whatever its status.
    pub fn fetch(request: &HttpRequest) -> Result<HttpResponse, String> {
        let timeout = Duration::from_secs_f32(request.timeout.clamp(0.1, 600.0));
        let agent = ureq::AgentBuilder::new().timeout(timeout).build();
        let mut req = agent.request(&request.method.to_ascii_uppercase(), &request.url);
        for (k, v) in &request.headers {
            req = req.set(k, v);
        }
        let result = if request.body.is_empty() && request.method.eq_ignore_ascii_case("GET") {
            req.call()
        } else {
            req.send_bytes(&request.body)
        };
        let response = match result {
            Ok(r) | Err(ureq::Error::Status(_, r)) => r,
            Err(e) => return Err(e.to_string()),
        };
        let status = response.status();
        let headers = response
            .headers_names()
            .into_iter()
            .filter_map(|n| response.header(&n).map(|v| (n.clone(), v.to_owned())))
            .collect();
        let mut body = Vec::new();
        response
            .into_reader()
            .take(256 * 1024 * 1024)
            .read_to_end(&mut body)
            .map_err(|e| e.to_string())?;
        Ok(HttpResponse {
            status,
            headers,
            body,
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod websocket {
    //! A WebSocket client (RFC 6455) on its own thread: the opening handshake, then frames
    //! read and written as they come.

    use std::io::{ErrorKind, Read, Write};
    use std::net::TcpStream;
    use std::sync::Arc;
    use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
    use std::time::{Duration, Instant};

    use super::NetEvent;

    pub enum Command {
        /// Data, and whether it's text.
        Send(Vec<u8>, bool),
        Close,
    }

    /// The URL's parts: secure, host, port, path.
    pub(super) fn parse(url: &str) -> Result<(bool, String, u16, String), String> {
        let (secure, rest) = if let Some(r) = url.strip_prefix("wss://") {
            (true, r)
        } else if let Some(r) = url.strip_prefix("ws://") {
            (false, r)
        } else {
            return Err(format!(
                "{url}: a WebSocket's address starts with ws:// or wss://"
            ));
        };
        let (authority, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        let (host, port) = match authority.rsplit_once(':') {
            Some((h, p)) if !h.ends_with(']') || authority.starts_with('[') => (
                h.trim_start_matches('[').trim_end_matches(']').to_owned(),
                p.parse().map_err(|_| format!("{url}: bad port"))?,
            ),
            _ => (authority.to_owned(), if secure { 443 } else { 80 }),
        };
        if host.is_empty() {
            return Err(format!("{url}: no host"));
        }
        Ok((secure, host, port, path.to_owned()))
    }

    trait Stream: Read + Write + Send {}
    impl<T: Read + Write + Send> Stream for T {}

    /// How long a server has to answer each step of opening: the connection, the TLS
    /// handshake, the WebSocket's own.
    const ANSWER: Duration = Duration::from_secs(10);

    /// The TLS handshake, waiting for the server as long as `ANSWER` in all.
    fn tls_handshake(
        conn: &mut rustls::ClientConnection,
        tcp: &mut TcpStream,
    ) -> Result<(), String> {
        let deadline = Instant::now() + ANSWER;
        while conn.is_handshaking() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err("the server didn't answer".to_owned());
            }
            tcp.set_read_timeout(Some(left))
                .map_err(|e| e.to_string())?;
            match conn.complete_io(tcp) {
                Ok(_) => {}
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    return Err("the server didn't answer".to_owned());
                }
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(())
    }

    /// Connects to `url` on a thread of its own: events go to `tx` (as `id`'s), and what to
    /// send comes from what's returned.
    pub fn start(
        id: u64,
        url: &str,
        tx: Sender<(u64, NetEvent)>,
    ) -> Result<Sender<Command>, String> {
        let (secure, host, port, path) = parse(url)?;
        let (cmd_tx, cmd_rx) = channel();
        std::thread::Builder::new()
            .name("websocket".to_owned())
            .spawn(move || {
                let end = run(id, secure, &host, port, &path, &tx, &cmd_rx).err();
                let _ = tx.send((id, NetEvent::Closed(end)));
            })
            .map_err(|e| e.to_string())?;
        Ok(cmd_tx)
    }

    fn run(
        id: u64,
        secure: bool,
        host: &str,
        port: u16,
        path: &str,
        tx: &Sender<(u64, NetEvent)>,
        commands: &Receiver<Command>,
    ) -> Result<(), String> {
        use std::net::ToSocketAddrs;
        let at = (host, port)
            .to_socket_addrs()
            .map_err(|e| format!("{host}: {e}"))?
            .next()
            .ok_or_else(|| format!("{host}: no such address"))?;
        let mut tcp = TcpStream::connect_timeout(&at, ANSWER).map_err(|e| e.to_string())?;
        let _ = tcp.set_nodelay(true);
        // Reads wait a little at a time, so what's to be sent isn't held up by them (once
        // the TLS handshake is done: that waits for the server).
        let briefly = Some(Duration::from_millis(15));
        let mut stream: Box<dyn Stream> = if secure {
            let roots =
                rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let config = rustls::ClientConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .map_err(|e| e.to_string())?
            .with_root_certificates(roots)
            .with_no_client_auth();
            let name = rustls::pki_types::ServerName::try_from(host.to_owned())
                .map_err(|e| e.to_string())?;
            let mut conn =
                rustls::ClientConnection::new(Arc::new(config), name).map_err(|e| e.to_string())?;
            tls_handshake(&mut conn, &mut tcp)?;
            tcp.set_read_timeout(briefly).map_err(|e| e.to_string())?;
            Box::new(rustls::StreamOwned::new(conn, tcp))
        } else {
            tcp.set_read_timeout(briefly).map_err(|e| e.to_string())?;
            Box::new(tcp)
        };
        // The opening handshake.
        let key = super::base64(&nonce());
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nUpgrade: websocket\r\n\
             Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        stream
            .write_all(request.as_bytes())
            .map_err(|e| e.to_string())?;
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        let deadline = Instant::now() + ANSWER;
        while !head.ends_with(b"\r\n\r\n") {
            match stream.read(&mut byte) {
                Ok(0) => return Err("the server closed the connection".to_owned()),
                Ok(_) => head.push(byte[0]),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    if Instant::now() > deadline {
                        return Err("the server didn't answer".to_owned());
                    }
                }
                Err(e) => return Err(e.to_string()),
            }
            if head.len() > 16 * 1024 {
                return Err("the server's answer is too long".to_owned());
            }
        }
        let status = String::from_utf8_lossy(&head);
        if !status
            .lines()
            .next()
            .is_some_and(|l| l.split_whitespace().nth(1) == Some("101"))
        {
            return Err(format!(
                "the server didn't switch to WebSocket: {}",
                status.lines().next().unwrap_or_default()
            ));
        }
        let _ = tx.send((id, NetEvent::Open(None)));
        // Frames: read what comes (waiting a little at a time), write what's asked.
        let mut buf = Vec::new();
        let mut chunk = [0u8; 16 * 1024];
        let mut message: Option<(bool, Vec<u8>)> = None;
        loop {
            loop {
                match commands.try_recv() {
                    Ok(Command::Send(data, text)) => {
                        write_frame(&mut stream, if text { 1 } else { 2 }, &data)?;
                    }
                    Ok(Command::Close) | Err(TryRecvError::Disconnected) => {
                        let _ = write_frame(&mut stream, 8, &[]);
                        return Ok(());
                    }
                    Err(TryRecvError::Empty) => break,
                }
            }
            match stream.read(&mut chunk) {
                Ok(0) => return Err("the server closed the connection".to_owned()),
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(e) => return Err(e.to_string()),
            }
            while let Some((fin, opcode, payload, used)) = parse_frame(&buf) {
                buf.drain(..used);
                match opcode {
                    // Text, binary, and their continuations.
                    0..=2 => {
                        let m = message.get_or_insert((opcode == 1, Vec::new()));
                        m.1.extend_from_slice(&payload);
                        if fin && let Some((text, data)) = message.take() {
                            let _ = tx.send((
                                id,
                                NetEvent::Data {
                                    data,
                                    from: None,
                                    text,
                                },
                            ));
                        }
                    }
                    8 => {
                        let _ = write_frame(&mut stream, 8, &payload);
                        return Ok(());
                    }
                    9 => write_frame(&mut stream, 10, &payload)?,
                    _ => {}
                }
            }
        }
    }

    /// Sixteen bytes that differ from connection to connection (the handshake's key; it
    /// needn't be secret).
    fn nonce() -> [u8; 16] {
        use std::hash::{BuildHasher, Hasher};
        let mut out = [0u8; 16];
        for half in out.chunks_mut(8) {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u128(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_nanos()),
            );
            half.copy_from_slice(&h.finish().to_le_bytes());
        }
        out
    }

    /// A frame from the client: final, masked.
    fn write_frame(stream: &mut Box<dyn Stream>, opcode: u8, payload: &[u8]) -> Result<(), String> {
        let mut frame = vec![0x80 | opcode];
        let n = payload.len();
        if n < 126 {
            frame.push(0x80 | n as u8);
        } else if n <= 0xffff {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(n as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(n as u64).to_be_bytes());
        }
        let nonce = nonce();
        let mask = [nonce[0], nonce[5], nonce[9], nonce[13]];
        frame.extend_from_slice(&mask);
        frame.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        stream.write_all(&frame).map_err(|e| e.to_string())?;
        stream.flush().map_err(|e| e.to_string())
    }

    /// A whole frame at the start of `buf`: final, opcode, payload (unmasked) and how many
    /// bytes it took. `None` until it's all there.
    pub(super) fn parse_frame(buf: &[u8]) -> Option<(bool, u8, Vec<u8>, usize)> {
        if buf.len() < 2 {
            return None;
        }
        let fin = buf[0] & 0x80 != 0;
        let opcode = buf[0] & 0x0f;
        let masked = buf[1] & 0x80 != 0;
        let (len, mut at) = match buf[1] & 0x7f {
            126 => (
                u64::from(u16::from_be_bytes([*buf.get(2)?, *buf.get(3)?])),
                4,
            ),
            127 => {
                let b: [u8; 8] = buf.get(2..10)?.try_into().ok()?;
                (u64::from_be_bytes(b), 10)
            }
            n => (u64::from(n), 2),
        };
        let mask = if masked {
            let m: [u8; 4] = buf.get(at..at + 4)?.try_into().ok()?;
            at += 4;
            Some(m)
        } else {
            None
        };
        let len = usize::try_from(len).ok()?;
        let payload = buf.get(at..at.checked_add(len)?)?;
        let payload = match mask {
            Some(m) => payload
                .iter()
                .enumerate()
                .map(|(i, b)| b ^ m[i % 4])
                .collect(),
            None => payload.to_vec(),
        };
        Some((fin, opcode, payload, at + len))
    }
}

/// Standard base64 (with padding).
pub fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                out.push(char::from(T[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

// ---- For scripts ----

/// What scripts' requests and connections go through: the host, and the next id to give.
pub(crate) struct NetState {
    host: Box<dyn NetHost>,
    next_id: u64,
}

pub(crate) type Shared = std::rc::Rc<std::cell::RefCell<NetState>>;

impl NetState {
    pub fn new(host: Box<dyn NetHost>) -> NetState {
        NetState { host, next_id: 1 }
    }

    pub fn set_host(&mut self, host: Box<dyn NetHost>) {
        self.host = host;
    }

    fn id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }
}

/// The host a game gets unless it's given another: the system's sockets (none in browsers,
/// whose player brings its own).
pub fn default_host() -> Box<dyn NetHost> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        Box::new(NativeNet::default())
    }
    #[cfg(target_arch = "wasm32")]
    {
        Box::new(NoNet::default())
    }
}

/// The engine functions behind `Http` and `Net`.
pub(crate) fn register(lua: &mlua::Lua, engine: &mlua::Table, net: Shared) -> mlua::Result<()> {
    use mlua::{Table, Value};
    let n = net.clone();
    engine.set(
        "net_http",
        lua.create_function(move |_, t: Table| {
            let mut headers = Vec::new();
            if let Ok(h) = t.get::<Table>("headers") {
                for pair in h.pairs::<String, Value>() {
                    let (k, v) = pair?;
                    let v = match v {
                        Value::String(s) => s.to_string_lossy(),
                        Value::Number(x) => x.to_string(),
                        Value::Integer(x) => x.to_string(),
                        Value::Boolean(b) => b.to_string(),
                        _ => continue,
                    };
                    headers.push((k, v));
                }
            }
            let body = match t.get::<Value>("body")? {
                Value::String(s) => s.as_bytes().to_vec(),
                _ => Vec::new(),
            };
            let request = HttpRequest {
                method: t
                    .get::<Option<String>>("method")?
                    .unwrap_or_else(|| "GET".into()),
                url: t.get("url")?,
                headers,
                body,
                timeout: t.get::<Option<f32>>("timeout")?.unwrap_or(30.0),
            };
            let mut s = n.borrow_mut();
            let id = s.id();
            s.host.http(id, request);
            Ok(id)
        })?,
    )?;
    let n = net.clone();
    engine.set(
        "net_open",
        lua.create_function(move |_, (kind, address): (String, String)| {
            let transport = match kind.as_str() {
                "tcp" => Transport::Tcp,
                "udp" => Transport::Udp,
                "websocket" => Transport::WebSocket,
                "webrtc" => Transport::WebRtc,
                _ => return Ok((None, Some(format!("no such connection: {kind}")))),
            };
            let mut s = n.borrow_mut();
            let id = s.id();
            Ok(match s.host.open(id, transport, &address) {
                Ok(()) => (Some(id), None),
                Err(e) => (None, Some(e)),
            })
        })?,
    )?;
    let n = net.clone();
    engine.set(
        "net_listen",
        lua.create_function(move |_, port: u16| {
            let mut s = n.borrow_mut();
            let id = s.id();
            Ok(match s.host.listen(id, port) {
                Ok(()) => (Some(id), None),
                Err(e) => (None, Some(e)),
            })
        })?,
    )?;
    let n = net.clone();
    engine.set(
        "net_send",
        lua.create_function(
            move |_, (id, data, text, to): (u64, mlua::LuaString, bool, Option<String>)| {
                Ok(
                    match n
                        .borrow_mut()
                        .host
                        .send(id, &data.as_bytes(), text, to.as_deref())
                    {
                        Ok(()) => (true, None),
                        Err(e) => (false, Some(e)),
                    },
                )
            },
        )?,
    )?;
    let n = net.clone();
    engine.set(
        "net_signal",
        lua.create_function(move |_, (id, kind, text): (u64, String, String)| {
            Ok(match n.borrow_mut().host.signal(id, &kind, &text) {
                Ok(()) => (true, None),
                Err(e) => (false, Some(e)),
            })
        })?,
    )?;
    let n = net.clone();
    engine.set(
        "net_close",
        lua.create_function(move |_, id: u64| {
            n.borrow_mut().host.close(id);
            Ok(())
        })?,
    )?;
    let n = net;
    engine.set(
        "net_poll",
        lua.create_function(move |lua, ()| {
            let events = n.borrow_mut().host.poll();
            let list = lua.create_table()?;
            for (i, (id, ev)) in events.into_iter().enumerate() {
                let t = lua.create_table()?;
                t.set("id", id)?;
                match ev {
                    NetEvent::Response(Ok(r)) => {
                        t.set("type", "response")?;
                        t.set("ok", (200..300).contains(&r.status))?;
                        t.set("status", r.status)?;
                        t.set("body", lua.create_string(&r.body)?)?;
                        let h = lua.create_table()?;
                        for (k, v) in r.headers {
                            h.set(k, v)?;
                        }
                        t.set("headers", h)?;
                    }
                    NetEvent::Response(Err(e)) => {
                        t.set("type", "response")?;
                        t.set("ok", false)?;
                        t.set("error", e)?;
                    }
                    NetEvent::Open(address) => {
                        t.set("type", "open")?;
                        t.set("address", address)?;
                    }
                    NetEvent::Data { data, from, text } => {
                        t.set("type", "data")?;
                        t.set("data", lua.create_string(&data)?)?;
                        t.set("from", from)?;
                        t.set("text", text)?;
                    }
                    NetEvent::Accepted { id: conn, from } => {
                        t.set("type", "accepted")?;
                        t.set("conn", conn)?;
                        t.set("from", from)?;
                    }
                    NetEvent::Signal { kind, text } => {
                        t.set("type", "signal")?;
                        t.set("kind", kind)?;
                        t.set("text", text)?;
                    }
                    NetEvent::Closed(why) => {
                        t.set("type", "closed")?;
                        t.set("error", why)?;
                    }
                }
                list.set(i + 1, t)?;
            }
            Ok(list)
        })?,
    )?;
    Ok(())
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::{Duration, Instant};

    /// Polls `host` until `want` finds what it waits for (or two seconds pass).
    fn until<T>(
        host: &mut NativeNet,
        seen: &mut Vec<(u64, NetEvent)>,
        mut want: impl FnMut(&[(u64, NetEvent)]) -> Option<T>,
    ) -> T {
        let start = Instant::now();
        loop {
            seen.extend(host.poll());
            if let Some(t) = want(seen) {
                return t;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "waited: {seen:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A request as a server reads it: its head, and its body (as long as it says).
    pub(crate) fn read_request(s: &mut std::net::TcpStream) -> Vec<u8> {
        let mut got = Vec::new();
        let mut buf = [0u8; 1024];
        let mut want = None;
        loop {
            if want.is_none()
                && let Some(end) = got.windows(4).position(|w| w == b"\r\n\r\n")
            {
                let head = String::from_utf8_lossy(&got[..end]).to_ascii_lowercase();
                let len = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .and_then(|v| v.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                want = Some(end + 4 + len);
            }
            if want.is_some_and(|w| got.len() >= w) {
                return got;
            }
            match s.read(&mut buf) {
                Ok(0) | Err(_) => return got,
                Ok(n) => got.extend_from_slice(&buf[..n]),
            }
        }
    }

    /// A server answering one request with `answer`; what it was asked comes back.
    fn serve_once(answer: &'static [u8]) -> (u16, std::thread::JoinHandle<String>) {
        let Ok(l) = TcpListener::bind("127.0.0.1:0") else {
            unreachable!("a local port");
        };
        let port = l.local_addr().map_or(0, |a| a.port());
        let t = std::thread::spawn(move || {
            let Ok((mut s, _)) = l.accept() else {
                return String::new();
            };
            let got = read_request(&mut s);
            let _ = s.write_all(answer);
            String::from_utf8_lossy(&got).into_owned()
        });
        (port, t)
    }

    /// An HTTP request goes out on a thread and comes back in a later poll: its status,
    /// headers and body (any status: a 404 is an answer too).
    #[test]
    fn http_requests_are_answered() {
        let (port, server) =
            serve_once(b"HTTP/1.1 201 Created\r\nContent-Length: 5\r\nX-Test: yes\r\n\r\nhello");
        let mut host = NativeNet::default();
        host.http(
            7,
            HttpRequest {
                method: "post".into(),
                url: format!("http://127.0.0.1:{port}/scores?x=1"),
                headers: vec![("X-Game".into(), "umbara".into())],
                body: b"{}".to_vec(),
                timeout: 5.0,
            },
        );
        let mut seen = Vec::new();
        let r = until(&mut host, &mut seen, |s| {
            s.iter().find_map(|(id, e)| match e {
                NetEvent::Response(r) if *id == 7 => Some(r.clone()),
                _ => None,
            })
        });
        let Ok(r) = r else {
            unreachable!("{r:?}");
        };
        assert_eq!((r.status, r.body.as_slice()), (201, &b"hello"[..]));
        assert!(
            r.headers
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("x-test") && v == "yes")
        );
        let asked = server.join().unwrap_or_default();
        assert!(asked.starts_with("POST /scores?x=1 HTTP/1.1"), "{asked}");
        assert!(
            asked.to_ascii_lowercase().contains("x-game: umbara"),
            "{asked}"
        );
        // Nowhere to go: an error, not a hang.
        host.http(
            8,
            HttpRequest {
                method: "GET".into(),
                url: "http://127.0.0.1:1/".into(),
                headers: Vec::new(),
                body: Vec::new(),
                timeout: 2.0,
            },
        );
        let failed = until(&mut host, &mut seen, |s| {
            s.iter().find_map(|(id, e)| match e {
                NetEvent::Response(r) if *id == 8 => Some(r.is_err()),
                _ => None,
            })
        });
        assert!(failed);
    }

    /// A listener accepts a connection; bytes go both ways; closing one end closes the other.
    #[test]
    fn tcp_connections_carry_bytes_both_ways() {
        let mut host = NativeNet::default();
        let mut seen = Vec::new();
        assert!(host.listen(1, 0).is_ok());
        let port: u16 = until(&mut host, &mut seen, |s| {
            s.iter().find_map(|(id, e)| match e {
                NetEvent::Open(Some(a)) if *id == 1 => a.rsplit(':').next()?.parse().ok(),
                _ => None,
            })
        });
        assert!(
            host.open(2, Transport::Tcp, &format!("127.0.0.1:{port}"))
                .is_ok()
        );
        let server = until(&mut host, &mut seen, |s| {
            let open = s
                .iter()
                .any(|(id, e)| *id == 2 && matches!(e, NetEvent::Open(_)));
            let acc = s.iter().find_map(|(id, e)| match e {
                NetEvent::Accepted { id: c, .. } if *id == 1 => Some(*c),
                _ => None,
            });
            acc.filter(|_| open)
        });
        assert!(server >= HOST_IDS);
        assert!(host.send(2, b"ping", false, None).is_ok());
        let got = until(&mut host, &mut seen, |s| {
            let all: Vec<u8> = s
                .iter()
                .filter(|(id, _)| *id == server)
                .flat_map(|(_, e)| match e {
                    NetEvent::Data { data, .. } => data.clone(),
                    _ => Vec::new(),
                })
                .collect();
            (all.len() >= 4).then_some(all)
        });
        assert_eq!(got, b"ping");
        assert!(host.send(server, b"pong", false, None).is_ok());
        let back = until(&mut host, &mut seen, |s| {
            s.iter().find_map(|(id, e)| match e {
                NetEvent::Data { data, .. } if *id == 2 => Some(data.clone()),
                _ => None,
            })
        });
        assert_eq!(back, b"pong");
        host.close(server);
        until(&mut host, &mut seen, |s| {
            s.iter()
                .any(|(id, e)| *id == 2 && matches!(e, NetEvent::Closed(_)))
                .then_some(())
        });
        assert!(host.send(2, b"late", false, None).is_err());
    }

    /// Datagrams reach the socket bound to their port, saying who sent them.
    #[test]
    fn udp_datagrams_say_who_sent_them() {
        let mut host = NativeNet::default();
        let mut seen = Vec::new();
        assert!(host.open(1, Transport::Udp, "0").is_ok());
        assert!(host.open(2, Transport::Udp, "0").is_ok());
        let ports = until(&mut host, &mut seen, |s| {
            let port = |want: u64| {
                s.iter().find_map(|(id, e)| match e {
                    NetEvent::Open(Some(a)) if *id == want => {
                        a.rsplit(':').next()?.parse::<u16>().ok()
                    }
                    _ => None,
                })
            };
            Some((port(1)?, port(2)?))
        });
        assert!(
            host.send(1, b"hello", false, Some(&format!("127.0.0.1:{}", ports.1)))
                .is_ok()
        );
        assert!(host.send(1, b"x", false, None).is_err(), "says where to");
        let (data, from) = until(&mut host, &mut seen, |s| {
            s.iter().find_map(|(id, e)| match e {
                NetEvent::Data { data, from, .. } if *id == 2 => Some((data.clone(), from.clone())),
                _ => None,
            })
        });
        assert_eq!(data, b"hello");
        assert!(from.is_some_and(|f| f.ends_with(&format!(":{}", ports.0))));
    }

    /// A WebSocket: the handshake, a text message there and back (the client's masked, the
    /// server's not), and the server's close.
    #[test]
    fn websockets_talk_both_ways() {
        let Ok(l) = TcpListener::bind("127.0.0.1:0") else {
            unreachable!("a local port");
        };
        let port = l.local_addr().map_or(0, |a| a.port());
        let server = std::thread::spawn(move || {
            let Ok((mut s, _)) = l.accept() else {
                return String::new();
            };
            let mut got = Vec::new();
            let mut buf = [0u8; 1024];
            while !got.windows(4).any(|w| w == b"\r\n\r\n") {
                match s.read(&mut buf) {
                    Ok(0) | Err(_) => return String::new(),
                    Ok(n) => got.extend_from_slice(&buf[..n]),
                }
            }
            let head = String::from_utf8_lossy(&got).into_owned();
            let _ = s.write_all(
                b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n",
            );
            let mut frame = Vec::new();
            let (text, payload) = loop {
                if let Some((_, op, p, _)) = websocket::parse_frame(&frame) {
                    break (op == 1, p);
                }
                match s.read(&mut buf) {
                    Ok(0) | Err(_) => return head,
                    Ok(n) => frame.extend_from_slice(&buf[..n]),
                }
            };
            assert!(text);
            let mut echo = vec![0x81, payload.len() as u8];
            echo.extend_from_slice(&payload);
            let _ = s.write_all(&echo);
            let _ = s.write_all(&[0x88, 0]);
            std::thread::sleep(Duration::from_millis(100));
            head
        });
        let mut host = NativeNet::default();
        let mut seen = Vec::new();
        assert!(
            host.open(
                3,
                Transport::WebSocket,
                &format!("ws://127.0.0.1:{port}/chat")
            )
            .is_ok()
        );
        until(&mut host, &mut seen, |s| {
            s.iter()
                .any(|(id, e)| *id == 3 && matches!(e, NetEvent::Open(_)))
                .then_some(())
        });
        assert!(host.send(3, b"hi there", true, None).is_ok());
        let (data, text) = until(&mut host, &mut seen, |s| {
            s.iter().find_map(|(id, e)| match e {
                NetEvent::Data { data, text, .. } if *id == 3 => Some((data.clone(), *text)),
                _ => None,
            })
        });
        assert_eq!((data.as_slice(), text), (&b"hi there"[..], true));
        until(&mut host, &mut seen, |s| {
            s.iter()
                .any(|(id, e)| *id == 3 && matches!(e, NetEvent::Closed(None)))
                .then_some(())
        });
        let head = server.join().unwrap_or_default();
        assert!(head.starts_with("GET /chat HTTP/1.1"), "{head}");
        assert!(head.contains("Upgrade: websocket") && head.contains("Sec-WebSocket-Key: "));
    }

    /// Host names are looked up off the game's thread: a TCP connection to one that doesn't
    /// exist opens, then closes saying why; UDP datagrams to a host name wait for its lookup
    /// and go, and one that doesn't exist is told at a later send.
    #[test]
    fn host_names_are_looked_up_on_threads() {
        let mut host = NativeNet::default();
        let mut seen = Vec::new();
        let nowhere = "no-such-host.invalid:7777";
        assert!(host.open(5, Transport::Tcp, nowhere).is_ok());
        let why = until(&mut host, &mut seen, |s| {
            s.iter().find_map(|(id, e)| match e {
                NetEvent::Closed(why) if *id == 5 => Some(why.clone()),
                _ => None,
            })
        });
        assert!(
            why.as_ref()
                .is_some_and(|w| w.contains("no-such-host.invalid")),
            "{why:?}"
        );

        assert!(host.open(1, Transport::Udp, "0").is_ok());
        assert!(host.open(2, Transport::Udp, "0").is_ok());
        let to = until(&mut host, &mut seen, |s| {
            s.iter().find_map(|(id, e)| match e {
                NetEvent::Open(Some(a)) if *id == 2 => a.rsplit(':').next()?.parse::<u16>().ok(),
                _ => None,
            })
        });
        let named = format!("localhost:{to}");
        assert!(host.send(1, b"by name", false, Some(&named)).is_ok());
        let data = until(&mut host, &mut seen, |s| {
            s.iter().find_map(|(id, e)| match e {
                NetEvent::Data { data, .. } if *id == 2 => Some(data.clone()),
                _ => None,
            })
        });
        assert_eq!(data, b"by name");

        // Taken at once, while it's looked up.
        assert!(host.send(1, b"lost", false, Some(nowhere)).is_ok());
        let start = Instant::now();
        let told = loop {
            seen.extend(host.poll());
            if let Err(e) = host.send(1, b"lost", false, Some(nowhere)) {
                break e;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "never told");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(told.contains("no-such-host.invalid"), "{told}");
    }

    /// A `wss://` handshake waits for a server slow to answer (more than the 15 ms reads
    /// wait once it's open): here what it says at last isn't TLS, and that's why it closes.
    #[test]
    fn secure_websockets_wait_for_a_slow_server() {
        let Ok(l) = TcpListener::bind("127.0.0.1:0") else {
            unreachable!("a local port");
        };
        let port = l.local_addr().map_or(0, |a| a.port());
        let slow = Duration::from_millis(300);
        let server = std::thread::spawn(move || {
            let Ok((mut s, _)) = l.accept() else {
                return;
            };
            // The client's hello, then a long think.
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            std::thread::sleep(slow);
            let _ = s.write_all(b"HTTP/1.1 400 Not TLS\r\n\r\n");
            std::thread::sleep(Duration::from_millis(200));
        });
        let mut host = NativeNet::default();
        let mut seen = Vec::new();
        let start = Instant::now();
        assert!(
            host.open(4, Transport::WebSocket, &format!("wss://127.0.0.1:{port}/"))
                .is_ok()
        );
        let why = until(&mut host, &mut seen, |s| {
            s.iter().find_map(|(id, e)| match e {
                NetEvent::Closed(why) if *id == 4 => Some(why.clone()),
                _ => None,
            })
        });
        let waited = start.elapsed();
        assert!(waited >= slow, "gave up after {waited:?}: {why:?}");
        assert!(
            why.as_ref().is_some_and(|w| w.contains("corrupt")),
            "{why:?}"
        );
        assert!(
            !seen
                .iter()
                .any(|(id, e)| *id == 4 && matches!(e, NetEvent::Open(_)))
        );
        let _ = server.join();
    }

    #[test]
    fn websocket_addresses_and_frames_are_read() {
        assert_eq!(
            websocket::parse("wss://example.com/live"),
            Ok((true, "example.com".to_owned(), 443, "/live".to_owned()))
        );
        assert_eq!(
            websocket::parse("ws://127.0.0.1:9000"),
            Ok((false, "127.0.0.1".to_owned(), 9000, "/".to_owned()))
        );
        assert!(websocket::parse("http://x").is_err());
        // Masked, 126-length form, and a frame not all there yet.
        let payload = vec![7u8; 300];
        let mut f = vec![0x82, 0x80 | 126, 1, 44, 1, 2, 3, 4];
        f.extend(
            payload
                .iter()
                .enumerate()
                .map(|(i, b)| b ^ [1, 2, 3, 4][i % 4]),
        );
        assert_eq!(
            websocket::parse_frame(&f),
            Some((true, 2, payload, f.len()))
        );
        assert_eq!(websocket::parse_frame(&f[..10]), None);
        assert_eq!(base64(b"hello world"), "aGVsbG8gd29ybGQ=");
        assert_eq!(base64(b"ab"), "YWI=");
    }
}
