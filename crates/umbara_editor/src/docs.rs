//! The documentation (the repository's `docs` folder, built into the editor), served to the
//! browser from the editor itself (Help > Documentation): a page opened as a file can't read
//! the others, so they're served over HTTP, on this computer only (127.0.0.1), from the copies
//! inside the editor and nothing else.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::OnceLock;

// `DOCS`: each file's path inside `docs` (with `/`) and its bytes (see build.rs).
include!(concat!(env!("OUT_DIR"), "/docs.rs"));

/// The port the docs are served on, once they are.
static PORT: OnceLock<Result<u16, String>> = OnceLock::new();

/// A file of the docs by its path inside them (`concepts/lighting.md`).
pub fn file(path: &str) -> Option<&'static [u8]> {
    DOCS.iter().find(|(p, _)| *p == path).map(|(_, b)| *b)
}

/// Opens the docs in the browser (serving them first, the first time).
pub fn open() -> Result<(), String> {
    let port = serve()?;
    open::that(format!("http://127.0.0.1:{port}/")).map_err(|e| e.to_string())
}

/// Serves the docs (once): the port they're on.
pub fn serve() -> Result<u16, String> {
    PORT.get_or_init(|| {
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        std::thread::Builder::new()
            .name("docs".into())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    std::thread::spawn(move || answer(stream));
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(port)
    })
    .clone()
}

/// One request: the file it asks for (the site's page for `/`), or "not found".
fn answer(mut stream: TcpStream) {
    let mut buf = [0u8; 4096];
    let n = stream.read(&mut buf).unwrap_or(0);
    let head = String::from_utf8_lossy(&buf[..n]);
    let target = head
        .lines()
        .next()
        .and_then(|l| l.strip_prefix("GET "))
        .and_then(|l| l.split(' ').next())
        .unwrap_or("/");
    let path = decode(target.split(['?', '#']).next().unwrap_or("/"));
    let path = path.trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    let reply = match file(path) {
        Some(body) => {
            let kind = match path.rsplit('.').next() {
                Some("html") => "text/html; charset=utf-8",
                Some("js") => "text/javascript; charset=utf-8",
                Some("css") => "text/css; charset=utf-8",
                Some("md") => "text/markdown; charset=utf-8",
                Some("svg") => "image/svg+xml",
                Some("png") => "image/png",
                _ => "application/octet-stream",
            };
            let mut r = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: \
                 no-cache\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .into_bytes();
            r.extend_from_slice(body);
            r
        }
        None => {
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
        }
    };
    let _ = stream.write_all(&reply);
}

/// `%20` and the like, as the characters they stand for.
fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && let Some(v) = s
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The docs are in the editor, their header shows its version, and they're served:
    /// the site's page for `/`, a page by its path, nothing else.
    #[test]
    fn the_docs_are_served_from_the_editor() {
        let Some(index) = file("index.html") else {
            unreachable!("built in")
        };
        let index = String::from_utf8_lossy(index);
        let version = format!(">{}<", env!("CARGO_PKG_VERSION"));
        assert!(index.contains(&version), "the header shows {version}");
        assert!(file("concepts/lighting.md").is_some());
        assert!(file("viewer/app.js").is_some());
        // The editor's icon, as the pages' icon.
        assert!(
            index.contains(r#"<link rel="icon" type="image/svg+xml" href="viewer/favicon.svg">"#)
        );
        assert_eq!(
            file("viewer/favicon.svg"),
            Some(&include_bytes!("../assets/app-icon/umbara.svg")[..]),
            "the same as the editor's"
        );
        let Ok(port) = serve() else {
            unreachable!("served")
        };
        let get = |path: &str| {
            let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)) else {
                unreachable!("connects")
            };
            let _ = write!(s, "GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n");
            let mut out = String::new();
            let _ = s.read_to_string(&mut out);
            out
        };
        let root = get("/");
        assert!(root.starts_with("HTTP/1.1 200") && root.contains("text/html"));
        let page = get("/concepts/lighting.md?x=1");
        assert!(page.starts_with("HTTP/1.1 200") && page.contains("# Lighting"));
        assert!(get("/../Cargo.toml").starts_with("HTTP/1.1 404"));
        assert_eq!(decode("a%20b%2Fc"), "a b/c");
    }
}
