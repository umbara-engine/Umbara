# Everything a change must pass, in the order that fails fastest: formatting, lints, the
# tests of every crate (the editor's included, driven headless), then a build of the editor
# and the player as they ship.
#
#   ./scripts/check.ps1            all of it
#   ./scripts/check.ps1 -Quick     without the release build
param([switch]$Quick)
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")

function Step($name, [scriptblock]$run) {
    Write-Host "`n== $name" -ForegroundColor Cyan
    & $run
    if ($LASTEXITCODE -ne 0) {
        Write-Host "`n$name failed" -ForegroundColor Red
        exit $LASTEXITCODE
    }
}

# Cargo never deletes what it built before: every change of dependencies leaves another copy
# of every test program. A build folder over the limit loses its incremental cache first,
# then everything (it's all rebuilt), so target/ can't grow without end.
function Limit-Build($dir, $limitGB) {
    if (-not (Test-Path $dir)) { return }
    $size = {
        param($d)
        $out = robocopy $d NUL /L /S /NJH /BYTES /NFL /NDL /NC /XJ /R:0 /W:0
        $line = $out | Where-Object { $_ -match '^\s*Bytes' } | Select-Object -First 1
        if ($line -match '(\d+)') { [double]$Matches[1] / 1GB } else { 0 }
    }
    $gb = & $size $dir
    if ($gb -le $limitGB) { return }
    Write-Host ("{0} takes {1:N1} GB: clearing its incremental cache" -f $dir, $gb) -ForegroundColor Yellow
    Remove-Item -Recurse -Force (Join-Path $dir "incremental") -ErrorAction SilentlyContinue
    $gb = & $size $dir
    if ($gb -le $limitGB) { return }
    Write-Host ("{0} still takes {1:N1} GB: removing it (it will be rebuilt)" -f $dir, $gb) -ForegroundColor Yellow
    Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue
}
# The folder this check builds in, and the usual one (the editor you run) if it's another.
$targets = @("target")
if ($env:CARGO_TARGET_DIR) { $targets += $env:CARGO_TARGET_DIR }
foreach ($t in $targets | Select-Object -Unique) {
    foreach ($profile in "debug", "release") {
        Limit-Build (Join-Path $t $profile) 30
    }
}
$LASTEXITCODE = 0

Step "Formatting" { cargo fmt --all -- --check }
Step "Lints" { cargo clippy --workspace --all-targets -- -D warnings }
Step "Tests" { cargo test --workspace }
# The docs site (docs/index.html): its Markdown, links and search, when Node is here.
if (Get-Command node -ErrorAction SilentlyContinue) {
    Step "Docs site" { node --test docs/viewer/viewer.test.js }
}
# The player as the browser runs it, when the tools for it are here (see build-web.ps1).
if ((Test-Path "tools/wasi-sdk/bin/clang.exe") -and (Test-Path "tools/wasm-bindgen")) {
    Step "Web lints" { & powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/build-web.ps1 -Check }
}
# The editor finds the player beside itself: build both, so Build And Run works after this.
Step "Debug build" { cargo build --workspace }
if (-not $Quick) {
    Step "Release build" { cargo build --workspace --release }
}
Write-Host "`nAll checks passed" -ForegroundColor Green
