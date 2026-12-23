# rapier3d-f64 patch

Source: crates.io `rapier3d-f64` 0.36.1, https://github.com/dimforge/rapier
License: Apache-2.0, as its README and manifest state; the published package
carries no licence file of its own. Its lock file and its test are left out.

Only the desktop workspace patches it in (`Cargo.toml`). The browser build steps
on one thread, where the change does nothing, and takes the published crate.

## The change (Engine #12289)

In `src/geometry/narrow_phase/contacts.rs`, threads take the pairs to find
contacts of 4 at a time, not 64. Up to 64 pairs all stayed on one thread. That
is right for boxes and balls, but a pair of large ragged voxel bodies can take
milliseconds: sixteen pieces of 3,000 to 8,000 voxels, in 39 pairs, took 41 to
48 ms for their first step and take 9 to 14 on eight threads. The answers are the
same, as Rapier sorts what the threads found.

## When the copy goes

When a `rapier3d-f64` release shares out few pairs that are slow, or lets the
caller say how many to take at once. Offering the change upstream is Patch's
call, and has not been done. Keep the version at the one `Cargo.lock` names.
