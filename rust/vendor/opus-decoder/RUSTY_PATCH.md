# opus-decoder patch

Source: crates.io `opus-decoder` 0.1.1, https://github.com/TadeuszWolfGang/Rusopus
License: MIT OR Apache-2.0, as its README and manifest state; the published
package carries no licence files of its own. Its README names libopus (BSD
3-Clause) as the reference it follows. The integration tests and their
manifest targets, and the benchmark dev-dependency, are left out: the package
does not ship the test data they read.

Both workspaces patch it in (`Cargo.toml`, `web/Cargo.toml`), so desktop and
browser builds decode Opus with the same code.

## The change (Engine #11835)

Only `src/celt/kiss_fft.rs` differs. Its transforms were direct sums:
`KissFft::ifft` and `fft` looped over every pair of points, and
`flat_fft_forward`, which the CELT inverse MDCT calls once per frame, took a
`sin_cos` for every term. One playing stereo track cost about 80 % of a core
on desktop and more than a whole core in a browser's sound worker, which
could not keep up. They now run on `rustfft` plans, made once per size,
nothing else changed. `rustfft` is pinned to the version the root
`Cargo.lock` already names.

Measured on den-agents (i7-12700K, load 10 to 14) with three minutes of
stereo at 89 kbit/s: a native release build took 31.9 % of a core before and
0.2 % after (Ogg Vorbis 0.1 %). In the browser's sound module in V8, a 10 ms
block of it took a median 7.8 ms to mix before and 0.12 ms after (Ogg Vorbis
0.08 ms). Over eight files (music, speech mode, the render-video fixture and
two of Rusty Dagger's cutscene tracks) the decoded samples are within one
16-bit step of the unpatched decoder's, but for 7 frames of one cutscene at
two steps. Against libopus the patched decoder matches more samples exactly
on every file (99.0 to 100 % against 93.3 to 99.7 %).

## When the copy goes

When an `opus-decoder` release has transforms of this cost, or the Engine
decodes Opus with something else. Offering this change upstream is Patch's
call, and has not been done. Keep the version at the one the root
`Cargo.lock` names.
