# servo-allocator patch

Source: crates.io `servo-allocator` 0.7.0, https://github.com/servo/servo/tree/v0.7.0/components/allocator
License: MPL-2.0. The desktop pack ships this modified source in
`share/third-party/servo-allocator`.

Engine #12389 changes `lib.rs` and `Cargo.toml`. On Linux and Windows the
crate's allocator, its `usable_size` and its `libc_compat` functions are
mimalloc's. 0.7.0 takes the system's malloc there, or on Linux jemalloc with
`use-jemalloc`.

This crate declares the `#[global_allocator]` of every program that links
Servo, so the host cannot declare its own beside it. The host needs one. On
Windows the system's heap has one lock for blocks over some 16 KB, and a game's
update stood behind the threads that build voxel chunks. On Linux glibc
keeps what a large scene frees in the arenas of the threads that built it, and
five visits to a scene of 2.5 million voxel faces took the process from 3.7 to
8.4 GB. With mimalloc it stays at 3.8 GB, and drops to 1.7 GB when the scene is
left. jemalloc gives as much back, but took half as long again to build many
small voxel chunks.

Remove this vendored copy once a Servo release leaves the choice of allocator to
the program that embeds it; the host then declares mimalloc in every build.
