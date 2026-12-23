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
  "Hardly" is a centimetre, or a quarter of the voxel or the box where that is
  less, so a voxel of a few millimetres still stands on a floor
  (`small_cells_hold_a_body_up`, `small_cells_slide_over_the_seams_of_the_scene`).
  In a scene whose own voxels are 12 mm or less, seams still trip a body.

Both there and against a single shape (`contact_manifolds_voxels_shape.rs`):

- **Chunks near nothing.** The voxels of an 8 by 8 by 8 chunk are visited only
  when the other shape, or some part of it, is within four voxels of the chunk.
  The scan was of every voxel in the other shape's bounds, which for a floor or
  a scene chunk is most of a tumbling body. The four voxels keep the contacts at
  the far end of a face that slaps down
  (`a_wall_that_slaps_down_stays_out_of_the_ground`).

There and between two `Voxels` (`contact_manifolds_voxels_voxels.rs`):

- **Slack in proportion.** A contact point belonged to a voxel up to a
  centimetre outside it. The shape a voxel is tested as reaches one voxel past
  the grid, so with voxels under 5 mm those points counted too, and a body stood
  a voxel above the floor. The slack is now at most a quarter of a voxel
  (`small_cells_hold_a_body_up`).

Between two `Voxels`:

- **Half the prediction.** Each shape's bounds grew by half of `prediction`, and
  voxels were looked for only where they overlapped, which between two shapes
  further apart than that holds none. A block of 2 m that fell 10 m or more ended
  inside the one it landed on in 8 drops of 168
  (`a_fast_body_never_ends_inside_another`).

Against a ball (`contact_manifolds_voxels_ball.rs`, and its call in
`src/query/default_query_dispatcher.rs`), both held by
`ordinary_bodies_thrown_at_voxels_stop_at_them`:

- **Half the prediction.** Contacts were found up to half of `prediction` away.
  Rapier reuses the answer "no contact" until the pair has moved `prediction`, so
  a ball swept up to a wall from 10 to 20 mm away went through it in the next
  step: one throw in seventeen at 10 m/s.
- **Manifolds made anew.** The pair keeps a workspace it does not use. Rapier
  takes one as the sign that a pair's manifolds are rebuilt each time. Without it
  the solver went on using a manifold that was gone.

In `src/shape/voxels/voxels_neighborhood.rs`:

- **Neighbours in the same chunk** are found by their place in it, not by a
  hash lookup each, as upstream's own `TODO PERF` asks. Building a shape takes a
  third of the time, and clearing a voxel half
  (`a_shape_knows_the_free_faces_of_its_cells_through_edits` checks the result).

## Casts at voxels (Engine #12187)

`shape_cast_voxels_shape.rs` and `nonlinear_shape_cast_voxels_shape.rs` in
`src/query` look for voxels in one place now, `cast_along_voxels`. Rapier sweeps
fast bodies at a voxel body with the second. Each used to miss
(`voxel_casts.rs` and `a_turned_wall_of_voxels_stops_what_is_thrown_at_it` in
`svc-collision`):

- **Turned voxels.** The turning cast took the motion in the world's frame for
  one in the voxels', so it looked along the wrong path. Half of the fast bodies
  thrown at a turned wall went through it.
- **Slanting moves.** When the window of voxels moved on along one axis it left
  behind a layer the shape was still in.
- **The skin.** The window was not widened by `target_distance`.
- **Turning shapes.** The window followed the shape's origin, not the center it
  turns about, and left out how far a turn swings between its ends.

A voxel is also cast at only up to the earliest hit so far, which halves the
cost of most casts of a shape many voxels wide.

## When the copy goes

When a `parry3d-f64` release finds predicted contacts here, slides over the
seams of a compound, does not scan the whole shape, gets balls right and passes
`voxel_casts.rs`.
Upstream's `master` did none of the first three on 2026-12-23; the ball was
only read in 0.31.1. Offering
the changes upstream is Patch's call, and has not been done. Keep the version
at the one `Cargo.lock` names.
