# Builds the player for the browser (WebAssembly and WebGPU): the template the editor copies
# when a game is built for Web. It goes to target/templates/web, where the editor (in
# target/debug or target/release) finds it.
#
#   ./scripts/build-web.ps1              release build
#   ./scripts/build-web.ps1 -Out DIR     somewhere else
#   ./scripts/build-web.ps1 -Check       only lint it (clippy, as check.ps1 does)
#
# It needs, in tools/ (or where WASI_SDK and WASM_BINDGEN say):
#   tools/wasi-sdk        the WASI SDK (clang and a C library): Luau and the other C and C++
#                         parts are compiled with it
#   tools/wasm-bindgen    wasm-bindgen's command-line tool, the version Cargo.lock has
# and the Rust target: rustup target add wasm32-unknown-unknown
param([string]$Out = "", [switch]$Check)
$ErrorActionPreference = "Stop"
$root = Resolve-Path (Join-Path $PSScriptRoot "..")
Set-Location $root

$sdk = if ($env:WASI_SDK) { $env:WASI_SDK } else { Join-Path $root "tools/wasi-sdk" }
$bindgen = if ($env:WASM_BINDGEN) { $env:WASM_BINDGEN } else { Join-Path $root "tools/wasm-bindgen/wasm-bindgen.exe" }
if (-not (Test-Path (Join-Path $sdk "bin/clang.exe"))) { throw "No WASI SDK at $sdk" }
if (-not (Test-Path $bindgen)) { throw "No wasm-bindgen at $bindgen" }
if (-not $Out) { $Out = Join-Path $root "target/templates/web" }

$sdk = (Resolve-Path $sdk).Path -replace '\\', '/'
$bin = "$sdk/bin"
$sysroot = "$sdk/share/wasi-sysroot"
# The C and C++ are compiled against the WASI C library (its headers and libc++), with
# WebAssembly's own exceptions (Luau throws them), in the encoding libc++ was built with.
# meshoptimizer's own stand-in headers lack most of math.h: the real one goes first.
$math = "-include $sysroot/include/wasm32-wasip1/math.h"
$cxx = "--target=wasm32-wasip1 $math -fexceptions -fwasm-exceptions -mllvm -wasm-use-legacy-eh=false"
$env:WASI_SDK = $sdk
$env:CC_wasm32_unknown_unknown = "$bin/clang.exe"
$env:CXX_wasm32_unknown_unknown = "$bin/clang++.exe"
$env:AR_wasm32_unknown_unknown = "$bin/llvm-ar.exe"
$env:CFLAGS_wasm32_unknown_unknown = "--target=wasm32-wasip1 $math"
$env:CXXFLAGS_wasm32_unknown_unknown = $cxx
$env:LUAU_CXXFLAGS = $cxx
$env:CXXSTDLIB_wasm32_unknown_unknown = "c++"
# meshoptimizer asks for llvm-ar by name.
$env:PATH = "$bin;$env:PATH"
$env:CARGO_TARGET_DIR = Join-Path $root "target/wasm"

if ($Check) {
    cargo clippy -p umbara_player --target wasm32-unknown-unknown -- -D warnings
    exit $LASTEXITCODE
}
cargo build -p umbara_player --target wasm32-unknown-unknown --release
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

New-Item -ItemType Directory -Force $Out | Out-Null
$wasm = Join-Path $root "target/wasm/wasm32-unknown-unknown/release/umbara_player.wasm"
# Without the names of its functions (6 MB): a panic's message still says where it was.
& $bindgen --target web --no-typescript --remove-name-section --remove-producers-section --out-dir $Out $wasm
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
Copy-Item (Join-Path $root "crates/umbara_player/web/*") $Out -Force
$size = (Get-Item (Join-Path $Out "umbara_player_bg.wasm")).Length / 1MB
Write-Host ("The web player is in {0} ({1:N1} MB)" -f $Out, $size) -ForegroundColor Green
