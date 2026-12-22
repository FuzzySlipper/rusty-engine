#!/usr/bin/env bash
set -euo pipefail

# Lint and test the desktop window's UI code (render-wgpu's web/,
# desktop-shell's overlay and gamepads, csharp-product-runtime's desktop.rs),
# which scripts/verify.sh builds without. It needs what
# scripts/build-runtime-pack.sh --desktop needs (CEF_PATH, cmake, ninja and
# Python 3) and uses the release profile, so after that build Servo and CEF
# are already compiled.

cd "$(dirname "${BASH_SOURCE[0]}")/.."
export CEF_PATH="${CEF_PATH:-$PWD/target/cef}"

# One package selection throughout: another resolves other features and
# compiles Servo again.
desktop=(--locked --release -p render-wgpu -p desktop-shell -p csharp-product-runtime --features csharp-product-runtime/servo)
cargo clippy "${desktop[@]}" --all-targets -- -D warnings
# The engines change nothing in the crates' other tests, which verify.sh runs;
# with one, those that draw need a GPU that shares buffers with it.
cargo test "${desktop[@]}" --bin rusty-product-host
cargo test "${desktop[@]}" --lib web::
