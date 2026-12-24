# kira patch

Source: crates.io `kira` 0.12.5, https://github.com/tesselode/kira
License: MIT OR Apache-2.0; see README.md. The integration tests and their
manifest targets are left out.

Both workspaces patch it in (`Cargo.toml`, `web/Cargo.toml`), so desktop and
browser builds play sound with the same code. Every change is under
`cfg(target_arch = "wasm32")` or marked "Rusty Engine".

## A streamed sound ends where its file does (Engine #12508)

kira asked a decoder at the end of its file for the next frames for ever: on a
thread that then never ended, and in a browser on the thread that makes all
sound. It got there whenever a file held fewer frames than it declared, and
whenever an Ogg Vorbis sound started partway, because its decoder primes on
the first packet and hears nothing of it.

- `src/sound/streaming/sound/decode_scheduler.rs`: what the decoder no longer
  has is silent, so the sound ends at its declared length.
- `src/sound/streaming/decoder/symphonia.rs`: a packet that only primes the
  decoder is passed over, so that only the end of the stream answers with
  nothing.

This is the fix proposed in https://github.com/tesselode/kira/pull/168 for
https://github.com/tesselode/kira/issues/167. `render-audio`'s tests play every
container on from partway to its end.

## Streaming sounds in a Wasm build (Engine #11824)

kira leaves streaming sounds out of a Wasm build, because each decodes on a
thread it starts.

- `src/sound.rs` no longer leaves `streaming` out on `wasm32`.
- `src/sound/streaming/` (`data.rs`, `sound.rs`, `sound/decode_scheduler.rs`):
  on `wasm32` no thread starts. The sound keeps its decode scheduler and
  decodes ahead, up to the same 16,384 frames, when its renderer starts a
  batch. The renderer must therefore not run on an audio thread.

## When the copy goes

When a kira release has the first change and streams in a Wasm build, or the
Engine mixes with something else. Keep the version at the one the root
`Cargo.lock` names.
