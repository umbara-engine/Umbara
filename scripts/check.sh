#!/usr/bin/env sh
# Everything a change must pass, in the order that fails fastest: formatting, lints, the
# tests of every crate (the editor's included, driven headless), then a build of the editor
# and the player as they ship.
#
#   ./scripts/check.sh           all of it
#   ./scripts/check.sh --quick   without the release build
set -e
cd "$(dirname "$0")/.."

step() {
    printf '\n== %s\n' "$1"
}

step "Formatting"; cargo fmt --all -- --check
step "Lints"; cargo clippy --workspace --all-targets -- -D warnings
step "Tests"; cargo test --workspace
# The editor finds the player beside itself: build both, so Build And Run works after this.
step "Debug build"; cargo build --workspace
if [ "$1" != "--quick" ]; then
    step "Release build"; cargo build --workspace --release
fi
printf '\nAll checks passed\n'
