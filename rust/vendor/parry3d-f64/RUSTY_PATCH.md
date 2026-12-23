# parry3d-f64 patch

Source: crates.io `parry3d-f64` 0.31.1, https://github.com/dimforge/parry
License: Apache-2.0, as its README and manifest state; the published package
carries no licence file of its own.

Both workspaces patch it in (`Cargo.toml`, `web/Cargo.toml`), so desktop and
browser builds collide with the same code.

## The changes (Engine #12179)

Only `src/query/contact_manifolds/contact_manifolds_voxels_composite_shape.rs`
differs: contacts between a `Voxels` shape and a composite one (a triangle mesh,
a heightfield, or the compound of merged boxes a scene chunk is).

- **Predicted contacts.** They were looked for only where the two shapes
  already overlapped: both box tests left out `prediction`, which every other
  contact generator loosens them by. Rapier never sweeps a voxel shape, so a
  prediction that grows with speed is all that stops a fast one, and against
  the scene it did nothing. A piece thrown at a floor of scene voxels at 40 m/s,
  a sixtieth of a second a step, went through it from two or three of eight
  starting distances, and at 100 m/s from six or seven. None does now
  (`fast_pieces_stop_at_thin_walls_and_the_scene` in `svc-collision`).
- **Seams.** A contact with a box is dropped when it would push a voxel along
  one axis while the two hardly overlap along another (`grazes_side`). Boxes
  side by side make one flat surface, and a piece that slid over it tripped on
  the side of each next box
  (`a_piece_slides_over_the_seams_of_the_scene`). `Voxels` avoids this among its
  own voxels by knowing their neighbours; a compound knows nothing of them.
- **Chunks near nothing.** The voxels of an 8 by 8 by 8 chunk are visited only
  when some part of the other shape is near the chunk. The scan was of every
  voxel in the other shape's bounds, which for a scene chunk is most of the
  body.

## When the copy goes

When a `parry3d-f64` release finds predicted contacts here and slides over the
seams of a compound. Upstream's `master` did neither on 2026-12-23. Offering
the changes upstream is Patch's call, and has not been done. Keep the version
at the one `Cargo.lock` names.
