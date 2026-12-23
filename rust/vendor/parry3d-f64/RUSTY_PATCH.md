# parry3d-f64 patch

Source: crates.io `parry3d-f64` 0.31.1, https://github.com/dimforge/parry
License: Apache-2.0, as its README and manifest state; the published package
carries no licence file of its own.

Both workspaces patch it in (`Cargo.toml`, `web/Cargo.toml`), so desktop and
browser builds collide with the same code.

## The change (Engine #12179)

Only `src/query/contact_manifolds/contact_manifolds_voxels_composite_shape.rs`
differs. Contacts between a `Voxels` shape and a composite one (a triangle
mesh, a heightfield, a compound) were looked for only where the two already
overlapped: both box tests left out `prediction`, which every other contact
generator loosens them by. Rapier never sweeps a voxel shape, so a prediction
that grows with speed is all that stops a fast one, and against the scene it
did nothing. Both boxes are now loosened by `prediction`.

A loose piece of a voxel body thrown at a floor of scene voxels at 40 m/s, a
sixtieth of a second a step, went through it from two or three of eight
starting distances, and at 100 m/s from six or seven. None does with the
change (`svc-collision`, `fast_pieces_stop_at_thin_walls_and_the_scene`).

## When the copy goes

When a `parry3d-f64` release loosens those boxes. Upstream's `master` did not
on 2026-12-23. Offering the change upstream is Patch's call, and has not been
done. Keep the version at the one `Cargo.lock` names.
