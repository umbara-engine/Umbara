//! The documentation built into the editor (`docs.rs` in the build's folder: every file of the
//! repository's `docs`, for Help > Documentation). On Windows, also the app icon and version
//! info in `umbara.exe`, so Explorer and shortcuts show it, and the package icon (resource 2:
//! `umbara.exe,-2`, what the installer gives `.umbarapkg` files); a missing resource compiler
//! is only a warning.

use std::path::{Path, PathBuf};

/// Every file under `dir` (but tests), sorted.
fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            files(&p, out);
        } else if !p.to_string_lossy().ends_with(".test.js") {
            out.push(p);
        }
    }
}

fn docs() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs");
    println!("cargo:rerun-if-changed={}", root.display());
    let mut all = Vec::new();
    files(&root, &mut all);
    all.sort();
    let mut code = String::from("pub static DOCS: &[(&str, &[u8])] = &[\n");
    for p in &all {
        let Ok(rel) = p.strip_prefix(&root) else {
            continue;
        };
        println!("cargo:rerun-if-changed={}", p.display());
        let rel = rel.to_string_lossy().replace('\\', "/");
        let abs = p.to_string_lossy().replace('\\', "/");
        code.push_str(&format!("    ({rel:?}, include_bytes!({abs:?})),\n"));
    }
    code.push_str("];\n");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap_or_default()).join("docs.rs");
    if let Err(e) = std::fs::write(&out, code) {
        println!("cargo:warning=the docs aren't built in: {e}");
    }
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    docs();
    println!("cargo:rerun-if-changed=assets/app-icon/umbara.ico");
    println!("cargo:rerun-if-changed=assets/app-icon/umbara-package.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/app-icon/umbara.ico")
        .set_icon_with_id("assets/app-icon/umbara-package.ico", "2")
        .set("ProductName", "Umbara")
        .set("FileDescription", "Umbara editor")
        .set("LegalCopyright", "MIT")
        .set("OriginalFilename", "umbara.exe")
        .set("InternalName", "umbara");
    if let Err(e) = res.compile() {
        println!("cargo:warning=umbara.exe built without its icon: {e}");
    }
}
