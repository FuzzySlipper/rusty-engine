# rayon-core patch

Source: crates.io `rayon-core` 1.13.0, https://github.com/rayon-rs/rayon
License: MIT OR Apache-2.0; see `LICENSE-MIT` and `LICENSE-APACHE`. The
integration tests, their manifest targets and the dev-dependencies are left out.

Both workspaces patch it in (`Cargo.toml` and `web/Cargo.toml`).

## Threads that look out for work (Engine #12784)

A thread that finds no work, or waits for the end of a `join`, a `scope` or a
`broadcast`, calls `std::thread::yield_now` 33 times and then sleeps. On Windows
that is `SwitchToThread`. It gives the processor to any thread that is ready,
also one of a lower priority, for its whole turn. Beside programs that keep every
processor busy a crowded physics step lost its processors three to five times so,
for some 5 ms each.

`ThreadPoolBuilder::looks_out(time)` has the threads of one pool look for work for
that long without yielding, and then sleep as before. Pools that do not ask for it
are as upstream. The change is in `src/sleep/mod.rs` (`look_out`), with the setting
in `src/lib.rs`; each place is marked "Rusty Engine".

## When the copy goes

When a `rayon-core` release lets a pool say how its threads wait, or no longer
yields. Offering the change upstream is Patch's call, and has not been done. Keep
the version at the one `Cargo.lock` names.
