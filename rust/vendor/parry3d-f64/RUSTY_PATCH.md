# parry3d-f64 patch

Source: crates.io `parry3d-f64` 0.31.1, https://github.com/dimforge/parry
License: Apache-2.0, as its README and manifest state; the published package
carries no licence file of its own.

Both workspaces patch it in (`Cargo.toml`, `web/Cargo.toml`), so desktop and
browser builds collide with the same code.

## The changes (Engine #12179)

In `src/query/contact_manifolds`, contacts between a `Voxels` shape and a
composite one (`contact_manifolds_voxels_composite_shape.rs`: a triangle mesh, a
heightfield, or the compound of merged boxes a scene chunk is):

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

Both there and against a single shape (`contact_manifolds_voxels_shape.rs`):

- **Chunks near nothing.** The voxels of an 8 by 8 by 8 chunk are visited only
  when the other shape, or some part of it, is within four voxels of the chunk.
  The scan was of every voxel in the other shape's bounds, which for a floor or
  a scene chunk is most of a tumbling body. The four voxels keep the contacts at
  the far end of a face that slaps down
  (`a_wall_that_slaps_down_stays_out_of_the_ground`).

In `src/shape/voxels/voxels_neighborhood.rs`:

- **Neighbours in the same chunk** are found by their place in it, not by a
  hash lookup each, as upstream's own `TODO PERF` asks. Building a shape takes a
  third of the time, and clearing a voxel half
  (`a_shape_knows_the_free_faces_of_its_cells_through_edits` checks the result).

## When the copy goes

When a `parry3d-f64` release finds predicted contacts here, slides over the
seams of a compound and does not scan the whole shape. Upstream's `master` did
none of it on 2026-12-23. Offering
the changes upstream is Patch's call, and has not been done. Keep the version
at the one `Cargo.lock` names.
