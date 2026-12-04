# Everything a change must pass, in the order that fails fastest: formatting, lints, the
# tests of every crate (the editor's included, driven headless), then a build of the editor
# and the player as they ship.
#
#   ./scripts/check.ps1            all of it
#   ./scripts/check.ps1 -Quick     without the release build
#   ./scripts/check.ps1 -NoGames   without the games' smoke tests
#
# Games: every project with a smoke.txt (`umbara-cli smoke`) in the folder UMBARA_GAMES
# names (Documents/Umbara Projects by default), up to two folders down, is played headless
# with the engine as it is now.
param([switch]$Quick, [switch]$NoGames)
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")

# How long each step took, shown at the end (to see where the time goes).
$script:times = [System.Collections.Generic.List[object]]::new()
$script:clock = [System.Diagnostics.Stopwatch]::StartNew()
function Show-Times {
    Write-Host "`nTimes:" -ForegroundColor Cyan
    foreach ($t in $script:times) { Write-Host ("  {0,7:N1} s  {1}" -f $t.Seconds, $t.Name) }
    Write-Host ("  {0,7:N1} s  in all" -f $script:clock.Elapsed.TotalSeconds)
}

function Step($name, [scriptblock]$run) {
    Write-Host "`n== $name" -ForegroundColor Cyan
    $watch = [System.Diagnostics.Stopwatch]::StartNew()
    & $run
    $script:times.Add([pscustomobject]@{ Name = $name; Seconds = $watch.Elapsed.TotalSeconds })
    if ($LASTEXITCODE -ne 0) {
        Write-Host "`n$name failed" -ForegroundColor Red
        Show-Times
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
if (-not $Quick) { Step "Release build" { cargo build --workspace --release } }

# What's left runs side by side, each its own program: the browser's player and the games.
$together = @()
# The browser's player (target/templates/web), so web builds get this engine (an older one
# reads newer games only in part). It builds in a folder of its own (target/wasm).
if (-not $Quick -and (Test-Path "tools/wasi-sdk/bin/clang.exe") -and (Test-Path "tools/wasm-bindgen")) {
    $together += [pscustomobject]@{
        Name = "Web player"; File = "powershell.exe"
        Args = "-NoProfile -ExecutionPolicy Bypass -File scripts/build-web.ps1"
    }
}
if (-not $NoGames) {
    $games = if ($env:UMBARA_GAMES) { $env:UMBARA_GAMES } else { Join-Path ([Environment]::GetFolderPath("MyDocuments")) "Umbara Projects" }
    $smokes = @()
    if (Test-Path $games) {
        $smokes = Get-ChildItem -Path $games -Filter smoke.txt -Recurse -Depth 2 -File -ErrorAction SilentlyContinue
    }
    if ($smokes.Count -gt 0) {
        # The command line as it ships (debug runs the games far slower). The release build
        # above made it; -Quick builds only it, with the whole workspace's features so the
        # next full check doesn't build its libraries again.
        if ($Quick) { Step "Command line (release)" { cargo build --workspace --release --bin umbara-cli } }
        $dir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "target" }
        $cli = Join-Path $dir "release/umbara-cli.exe"
        if (-not (Test-Path $cli)) { $cli = Join-Path $dir "release/umbara-cli" }
        $cli = (Resolve-Path $cli).Path
        foreach ($s in $smokes) {
            $together += [pscustomobject]@{
                Name = "Game: " + $s.Directory.Name; File = $cli
                Args = 'smoke "' + $s.Directory.FullName + '"'
            }
        }
    }
}
if ($together.Count -gt 0) {
    Write-Host ("`n== Together: " + (($together | ForEach-Object { $_.Name }) -join ", ")) -ForegroundColor Cyan
    $logs = Join-Path ([IO.Path]::GetTempPath()) ("umbara-check-" + $PID)
    New-Item -ItemType Directory -Force $logs | Out-Null
    $i = 0
    foreach ($t in $together) {
        $i++
        $out = Join-Path $logs "$i.out"
        $err = Join-Path $logs "$i.err"
        $t | Add-Member Out $out
        $t | Add-Member Err $err
        $t | Add-Member Process (Start-Process -FilePath $t.File -ArgumentList $t.Args -NoNewWindow -PassThru -RedirectStandardOutput $out -RedirectStandardError $err)
        # Windows PowerShell forgets the exit code of a process whose handle was never read.
        $null = $t.Process.Handle
    }
    $failed = @()
    foreach ($t in $together) {
        $t.Process.WaitForExit()
        $seconds = ($t.Process.ExitTime - $t.Process.StartTime).TotalSeconds
        $script:times.Add([pscustomobject]@{ Name = $t.Name + " (together)"; Seconds = $seconds })
        $code = $t.Process.ExitCode
        $color = if ($code -eq 0) { "Cyan" } else { "Red" }
        Write-Host ("`n== {0} ({1:N1} s)" -f $t.Name, $seconds) -ForegroundColor $color
        # All of what failed; the end of what passed.
        $lines = @(Get-Content $t.Out, $t.Err -ErrorAction SilentlyContinue)
        if ($code -eq 0) { $lines = $lines | Select-Object -Last 12 }
        $lines | ForEach-Object { Write-Host $_ }
        if ($code -ne 0) { $failed += $t.Name }
    }
    Remove-Item -Recurse -Force $logs -ErrorAction SilentlyContinue
    if ($failed.Count -gt 0) {
        Write-Host ("`n" + ($failed -join ", ") + " failed") -ForegroundColor Red
        Show-Times
        exit 1
    }
}
Show-Times
Write-Host "`nAll checks passed" -ForegroundColor Green
