#!/usr/bin/env bash
set -euo pipefail

# The browser build's workspace (web/), as far as it runs without a browser
# or Emscripten: its lockfile, formatting, lints and Rust tests on this
# machine, the lints of the two modules built for wasm32-unknown-unknown,
# and the page's script tests. scripts/test-web-pack.sh opens a built page.

cd "$(dirname "${BASH_SOURCE[0]}")/../web"

cargo metadata --format-version 1 --locked > /dev/null
node --test page/*.test.mjs host/*.test.mjs
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo clippy --locked --target wasm32-unknown-unknown -p rusty-web-renderer -p rusty-web-sound -- -D warnings
cargo test --locked
