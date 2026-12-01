//! Build And Run for the web: the built game's folder served on this computer only
//! (`http://127.0.0.1:<port>/`), for the browser to open. Browsers won't run a WebAssembly
//! game from files on disk, so even a local test needs a server. One server stays up while
//! the editor runs; each run points it at the latest build.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

pub struct WebServer {
    dir: Arc<Mutex<PathBuf>>,
    port: u16,
}

impl WebServer {
    /// A server for `dir`, on a free port of this computer.
    pub fn start(dir: PathBuf) -> Result<WebServer, String> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let shared = Arc::new(Mutex::new(dir));
        let serving = shared.clone();
        std::thread::Builder::new()
            .name("web server".into())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    let dir = serving.lock().map(|d| d.clone()).unwrap_or_default();
                    let _ = std::thread::Builder::new()
                        .name("web request".into())
                        .spawn(move || answer(stream, &dir));
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(WebServer { dir: shared, port })
    }

    /// From now on it serves `dir`.
    pub fn serve(&self, dir: PathBuf) {
        if let Ok(mut d) = self.dir.lock() {
            *d = dir;
        }
    }

    /// Where the game's page is.
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/", self.port)
    }
}

/// Answers one request: the file it names under `dir` (the folder's `index.html` for `/`), or
/// 404. Nothing outside `dir` is ever read.
fn answer(stream: TcpStream, dir: &Path) {
    let mut reader = BufReader::new(&stream);
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }
    // The headers aren't needed: they're read to the blank line and dropped.
    let mut header = String::new();
    while reader.read_line(&mut header).is_ok_and(|n| n > 2) {
        header.clear();
    }
    let mut parts = line.split_whitespace();
    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or("/"));
    let file = (method == "GET" || method == "HEAD")
        .then(|| file_for(dir, target))
        .flatten();
    let mut out = &stream;
    let Some((path, bytes)) = file.and_then(|p| std::fs::read(&p).ok().map(|b| (p, b))) else {
        let _ = out.write_all(
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\nConnection: close\r\n\r\nNot found",
        );
        return;
    };
    // Never cached: a build replaces the files under the same names.
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
         Connection: close\r\n\r\n",
        content_type(&path),
        bytes.len()
    );
    let _ = out.write_all(head.as_bytes());
    if method == "GET" {
        let _ = out.write_all(&bytes);
    }
}

/// The file under `dir` a request's target names, if it's a plain path inside it.
pub fn file_for(dir: &Path, target: &str) -> Option<PathBuf> {
    let path = target.split(['?', '#']).next().unwrap_or("");
    let path = percent_decoded(path)?;
    let rel = Path::new(path.trim_start_matches('/'));
    if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
        return None;
    }
    let mut file = dir.join(rel);
    if file.is_dir() {
        file = file.join("index.html");
    }
    file.is_file().then_some(file)
}

/// `%20` and the like decoded; `None` when that isn't UTF-8.
fn percent_decoded(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match (bytes[i], hex) {
            (b'%', Some(b)) => {
                out.push(b);
                i += 3;
            }
            (b, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// What a file is, for the browser: WebAssembly must say so to be compiled as it downloads.
pub fn content_type(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "wasm" => "application/wasm",
        "png" => "image/png",
        "json" => "application/json",
        "css" => "text/css; charset=utf-8",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn get(url: &str, path: &str) -> String {
        let addr = url.trim_start_matches("http://").trim_end_matches('/');
        let Ok(mut s) = TcpStream::connect(addr) else {
            unreachable!("the server answers");
        };
        let _ = write!(s, "GET {path} HTTP/1.1\r\nHost: {addr}\r\n\r\n");
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    }

    #[test]
    fn a_built_web_game_is_served_and_nothing_else() {
        let dir = std::env::temp_dir().join(format!("umbara-web-server-{}", std::process::id()));
        let _ = std::fs::create_dir_all(dir.join("sub"));
        let _ = std::fs::write(dir.join("index.html"), "<p>game</p>");
        let _ = std::fs::write(dir.join("umbara_player_bg.wasm"), b"\0asm");
        let _ = std::fs::write(dir.join("sub/My Pic.png"), b"png");
        let Ok(server) = WebServer::start(dir.clone()) else {
            unreachable!("the server starts");
        };
        let url = server.url();
        let page = get(&url, "/");
        assert!(page.starts_with("HTTP/1.1 200"), "{page}");
        assert!(page.contains("text/html") && page.ends_with("<p>game</p>"));
        let wasm = get(&url, "/umbara_player_bg.wasm?v=2");
        assert!(wasm.contains("Content-Type: application/wasm"), "{wasm}");
        assert!(get(&url, "/sub/My%20Pic.png").contains("image/png"));
        assert!(get(&url, "/missing.js").starts_with("HTTP/1.1 404"));
        assert!(get(&url, "/../Cargo.toml").starts_with("HTTP/1.1 404"));
        assert!(get(&url, "/%2e%2e/Cargo.toml").starts_with("HTTP/1.1 404"));
        // Pointed at another build, it serves that one.
        let other = dir.join("sub");
        let _ = std::fs::write(other.join("index.html"), "<p>other</p>");
        server.serve(other);
        assert!(get(&url, "/").ends_with("<p>other</p>"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn requests_map_to_files_inside_the_folder() {
        let dir = Path::new("C:/games/x");
        assert!(file_for(dir, "/../secret").is_none());
        assert!(file_for(dir, "/a/../../b").is_none());
        assert_eq!(content_type(Path::new("a.WASM")), "application/wasm");
        assert_eq!(
            content_type(Path::new("game.upak")),
            "application/octet-stream"
        );
        assert_eq!(percent_decoded("a%20b%"), Some("a b%".to_owned()));
    }
}
