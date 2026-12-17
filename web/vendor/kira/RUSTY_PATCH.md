# kira patch

Source: crates.io `kira` 0.12.5, https://github.com/tesselode/kira
License: MIT OR Apache-2.0; see README.md. The integration tests and their
manifest targets are left out. Only the browser build's workspace uses this
copy (`web/Cargo.toml`); desktop builds use the published crate.

kira leaves streaming sounds out of a Wasm build, because each decodes on a
thread it starts. Engine #11824 builds them there too:

- `src/sound.rs` no longer leaves `streaming` out on `wasm32`.
- `src/sound/streaming/` (`data.rs`, `sound.rs`, `sound/decode_scheduler.rs`):
  on `wasm32` no thread starts. The sound keeps its decode scheduler and
  decodes ahead, up to the same 16,384 frames, when its renderer starts a
  batch. The renderer must therefore not run on an audio thread.

Every change is under `cfg(target_arch = "wasm32")` or marked "Rusty Engine".
Keep the version at the one the root `Cargo.lock` names.
