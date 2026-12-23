# rapier3d-f64 patch

Source: crates.io `rapier3d-f64` 0.36.1, https://github.com/dimforge/rapier
License: Apache-2.0, as its README and manifest state; the published package
carries no licence file of its own. Its lock file and its test are left out.

Both workspaces patch it in (`Cargo.toml` and `web/Cargo.toml`).

## Four contacts for a fast body (Engine #12298)

In `src/geometry/manifold_reduction.rs` and `narrow_phase/pair_update.rs`. Rapier
solves at most four of the contacts that share a normal. It took the deepest and
then only others that touch already, within 2 mm. A body with soft CCD has its
contacts while it is still falling, so if there were more than four, one was
left. The body stopped at that point and swung round it into the ground: a cube
of 2 by 2 by 2 voxels at 24 m/s by a quarter of a metre, and through ground one
voxel deep. Triangles always make more than four, and so do ragged voxel bodies.
The four are now picked from all that touch before the step ends, the question
Rapier asked of each of them right after. `a_fast_body_stops_at_the_surface_of_ground_one_voxel_deep`
in `engine-spatial` fails without it.

## Pairs shared out four at a time (Engine #12289)

In `src/geometry/narrow_phase/contacts.rs`, threads take the pairs to find
contacts of 4 at a time, not 64. Up to 64 pairs all stayed on one thread. That
is right for boxes and balls, but a pair of large ragged voxel bodies can take
milliseconds: sixteen pieces of 3,000 to 8,000 voxels, in 39 pairs, took 41 to
48 ms for their first step and take 9 to 14 on eight threads. The answers are the
same, as Rapier sorts what the threads found. A browser steps on one thread, where
this does nothing.

## When the copy goes

When a `rapier3d-f64` release does both: picks from the contacts a step brings,
and shares out few pairs that are slow or lets the caller say how many to take. Offering the change upstream is Patch's
call, and has not been done. Keep the version at the one `Cargo.lock` names.
