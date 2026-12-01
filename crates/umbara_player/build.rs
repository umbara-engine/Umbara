//! Windows: the engine's icon and version info in `umbara_player.exe`, the template every game
//! is copied from. Exporting a game writes the game's own over them.
//!
//! The browser (`wasm32`): the C and C++ libraries Luau needs, from the WASI SDK (`WASI_SDK`,
//! or `tools/wasi-sdk` in the workspace), linked into the player. See `scripts/build-web.ps1`.

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../umbara_editor/assets/app-icon/umbara.ico");
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("wasm32") {
        link_wasi();
        return;
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("../umbara_editor/assets/app-icon/umbara.ico")
        .set("ProductName", "Umbara game")
        .set("FileDescription", "A game made with Umbara")
        .set("OriginalFilename", "umbara_player.exe")
        .set("InternalName", "umbara_player");
    if let Err(e) = res.compile() {
        println!("cargo:warning=umbara_player.exe built without its icon: {e}");
    }
}

/// Links what the C++ compiled for the browser calls: libc++ (with wasm exceptions, which Luau
/// throws), libc and the compiler's builtins. C++ constructors run once, when the page starts
/// the game (it calls `__wasm_call_ctors`), not around every call into the player.
fn link_wasi() {
    println!("cargo:rerun-if-env-changed=WASI_SDK");
    let sdk = std::env::var_os("WASI_SDK").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tools/wasi-sdk"),
        PathBuf::from,
    );
    let lib = sdk.join("share/wasi-sysroot/lib/wasm32-wasip1");
    println!(
        "cargo:rustc-link-search=native={}",
        lib.join("eh").display()
    );
    println!("cargo:rustc-link-search=native={}", lib.display());
    // The builtins are in a folder named after clang's version.
    let builtins = std::fs::read_dir(sdk.join("lib/clang"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|d| d.path().join("lib/wasm32-unknown-wasip1"))
        .find(|p| p.is_dir());
    match builtins {
        Some(dir) => println!("cargo:rustc-link-search=native={}", dir.display()),
        None => println!("cargo:warning=no WASI SDK at {}", sdk.display()),
    }
    for l in [
        "c++",
        "c++abi",
        "unwind",
        "c",
        "wasi-emulated-process-clocks",
        "clang_rt.builtins",
    ] {
        println!("cargo:rustc-link-lib=static={l}");
    }
    println!("cargo:rustc-link-arg=--export=__wasm_call_ctors");
}
