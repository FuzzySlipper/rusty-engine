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

Both there and against a single shape (`contact_manifolds_voxels_shape.rs`):

- **Chunks near nothing.** The voxels of an 8 by 8 by 8 chunk are visited only
  when the other shape, or some part of it, is within four voxels of the chunk.
  The scan was of every voxel in the other shape's bounds, which for a floor or
  a scene chunk is most of a tumbling body. The four voxels keep the contacts at
  the far end of a face that slaps down
  (`a_wall_that_slaps_down_stays_out_of_the_ground`).

Only against a composite shape again (Engine #12289):

- **Parts near the voxel.** A voxel is tested as a box that reaches on wherever it
  has a neighbor, and upstream tested that box with every part it reached: for a
  column on the ragged stub it was cut from, every scene box around the cut for
  every voxel of it, 12,000 manifolds with 1,600 points. Only the parts within
  `prediction`, or half a voxel if that is more, of the voxel itself are now. What
  that can miss is an overlap deeper than half a voxel with a part that is beside
  all the voxels its point could be in. Of 150,000 overlaps of a ragged body
  pushed into ragged boxes it missed 14 to 21, all over two voxels deep, and none
  with triangles.
- **Each part once.** Voxels tested as the same box share the answer, and which of
  them has a point is looked up in the grid. Each asked again before.

Only against the boxes of one (Engine #12819):

- **Cheap questions first.** A piece blown out of what it was broken from at 40 m/s
  looks 0.7 m far, and 40 voxels were tested with 3,000 boxes, nine in ten of them
  for nothing: 2 to 5 ms on one processor. Before that test a voxel is now asked
  whether the box lies past a side that has a neighbor, and so has its points with
  that one, and whether the motion can close the gap. A box that touches the voxel may be
  2 cm past such a side: without that, more of the pieces of a cracked column settle by
  centimeters. With the piece's motion known (`VoxelMotions::follow` in `svc-collision`)
  its first step takes a quarter
  (`a_piece_blown_out_of_ragged_boxes_meets_those_in_its_way`).

There too:

- **Slack in proportion.** A contact point belonged to a voxel up to a
  centimetre outside it. The shape a voxel is tested as reaches one voxel past
  the grid, so with voxels under 5 mm those points counted too, and a body stood
  a voxel above the floor. The slack is now at most a quarter of a voxel
  (`small_cells_hold_a_body_up`).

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

## Voxels on triangles (Engine #12298)

Voxel bodies sank half a voxel into smooth ground and fell through it where it is
thin. `voxel_bodies_on_smooth_ground.rs` in `engine-spatial` holds them to what
they do on boxes. In 3D:

- **The pair is dispatched.** `default_query_dispatcher.rs` tried a mesh against
  the voxels as if those were convex, before it came to what compares voxels with
  the parts of a shape.
- **A triangle's front.** In `contact_manifolds_voxels_composite_shape.rs` a voxel
  drops a contact that is shorter the other way, which tells the sides of a box
  apart. A surface has no thickness, so a voxel past it by half its size went on
  through. A contact out of a triangle's front is kept.
- **Edges between triangles.** The same file did not hand on the normals a mesh
  limits its contacts to, and bodies caught on the edges in flat ground: thrown at
  6 m/s they slid 0.03 to 2.8 m, not 4.3, and jumped.
- **`TriMeshFlags::FIX_INTERNAL_EDGES_ONCE_TOUCHED`,** in `shape/trimesh.rs`, makes
  those normals when the first contact asks. A chunk's surface is built again with
  every edit and mostly not touched before the next. `FIX_INTERNAL_EDGES` makes
  building it three times as slow; this costs nothing until then, and under a third
  of the difference after. They are the same normals
  (`edge_normals_once_touched_are_those_made_at_once` in `svc-collision`).

## Fast voxels on smooth ground (Engine #12312)

300 bodies that came down on flat smooth ground at once cost 6 to 9 ms in their worst
step, and 2 on cubes. A body looks as far as it moves in the step, on all sides, and each
of its boxes of voxels was clipped against every triangle there: 35,000 to 67,000 times in
that step, against 1,000 for the cubes' large faces. Most did meet, and told the same plane
again. In `contact_manifolds_voxels_composite_shape.rs`:

- **Which way it moves.** The search takes the `VoxelsMotion` that two `Voxels` are
  given, and looks for a gap only where this step can close it. `None` looks on every side.
- **What lies on a plane lies on its corners.** `NormalConstraints::is_level` tells that a
  triangle's plane goes on past all its edges. Over such triangles only the corners of the
  voxels are met, those where three free faces come together on the side that faces the
  ground. `TriMesh` knows it of the edges two of its triangles share
  (`TrianglePseudoNormals::level`); past the end of a mesh the caller has to say
  (`ground.rs` in `svc-collision`). A chunk of voxels that has anything else near it is
  met box by box as before.
- **Corners from further off.** They are looked for four voxels past the prediction. One
  that hits turns the body and brings the far ones down faster than they moved, and a cube
  of 1.5 m sank up to 9 cm into the ground
  (`a_large_body_that_slaps_down_stays_on_the_surface` in `engine-spatial`).

## Fast voxels on rough smooth ground (Engine #12386)

On ground that is nowhere level every triangle has a plane of its own, and half of those
tested do touch. Each voxel of the surface looked for the triangles near it, though the same
few triangles are near all of them. In `contact_manifolds_voxels_composite_shape.rs`:

- **The voxels near a triangle,** not the triangles near a voxel. A chunk of voxels finds the
  triangles near it once, and each looks up the few voxels beside it in the grid. Bounds and
  planes are worked out once for a triangle (`NearTriangle`), in the frame of the voxels. It
  finds the same contacts in about two thirds of the time.
- **`CompositeShape::triangle_at` and `is_level`** give a triangle without the normals round
  it. The caller's ground has both at hand (`ground.rs` in `svc-collision`).
- Parts that are no triangles can be large, and each voxel still looks for those.

The rest of the cost stays: the solver gets three to four times the contacts with the scene that
rough cubes give it. To leave out triangles beside a deeper contact brought nothing: the
fewer tests were spent on finding which to leave out.

## Voxels on a leaning mesh, and empty corners (Engine #12306)

In `contact_manifolds_voxels_composite_shape.rs`, for voxels against a scene, a
compound or a mesh, except deformable surfaces:

- **Near a triangle, not near its bounds.** A long triangle that leans has bounds
  as large as the whole mesh, so nearly every voxel was tested with nearly every
  triangle: up to 21,000 manifolds for one ragged piece on another, and 8 to 11 ms a
  step where it now takes 3 to 6
  (`a_plate_on_a_leaning_mesh_of_boxes_touches_it_in_few_manifolds`). Behind a
  triangle it looks a voxel deep: at half of one, fast cubes of two voxels without
  look-ahead went through thin smooth ground more often than through cubes.
- **Manifolds made anew each step,** each box of voxels tested with a part once,
  and the triangles that face the same way sharing one. Rapier carries impulses
  over by where they are. As between two `Voxels`, there are never fewer than two.

There and in `contact_manifolds_voxels_voxels.rs`, `goes_on` and `voxels_under`:

- **An overlap is as deep as a voxel is in it.** The box a voxel is tested as reaches
  on past its covered sides, also where those neighbors end: into the empty corner
  of a step. What stood in the corner was found deep inside. The pieces of a cracked
  column pushed each other apart, some through the floor
  (`a_cracked_column_nobody_pushes_stays_as_it_stands`, which also holds a body on
  a box of its own size: that fell through). Where the overlap does not go on over
  voxels by a quarter of its depth, or by all of it for a point just past a voxel's
  edge, it is measured with the voxels at the point alone. With none of them it is
  not a contact, and else it is no deeper than that
  (`a_block_over_an_inside_corner_is_held_by_what_it_is_over`). Of 795,590 overlaps
  with a box less than half a voxel deep 260 are not found, and of 291,328 with a
  triangle 13: none of them is with a voxel at all. At their full depth narrow ones
  keep a cracked column awake.

## Faces with many corners (Engine #12294)

- **All the corners.** A convex polyhedron's face with more than four corners met
  other shapes as its first four, as upstream's own `TODO` says. Elsewhere on the
  face a box or barrel stood on the one point the distance query gives, and crept:
  7 cm in half a minute on a ship's floor with 26 corners, half a degree out of
  level. `contact_manifolds_pfm_pfm.rs` now asks the polyhedron for the whole face
  (`PolygonalFeatureMap::wide_face`), and `contacts_face_face` in
  `src/shape/polygonal_feature3d.rs` clips with as many corners as there are. Faces
  with four or fewer are clipped as before
  (`a_face_with_many_corners_holds_things_where_they_stand` in `svc-collision`).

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
- **Moving voxels, cast at late.** With a start time after zero, what the voxels
  had moved by then was counted twice.
- **The very end.** A first hit exactly at the end of the cast was dropped, which
  other shapes keep.

A voxel is also cast at only up to the earliest hit so far, which halves the
cost of most casts of a shape many voxels wide.

## Between two `Voxels` (Engine #12248)

`contact_manifolds_voxels_voxels.rs` is written anew, in 3D only. Upstream's tests
every voxel of one shape near the other with every near voxel of the other, and
keeps a manifold for each pair with a contact. Four hundred touching pieces of 4
by 4 by 4 voxels blown apart took 0.2 to 1.8 seconds for the first step, nearly
all of it here. What differs:

- **Boxes once.** A voxel is tested as a box that reaches on wherever it has a
  neighbor, so most of a shape's voxels are tested as the same few. Two boxes are
  tested once a step, and the voxels then share out the points between them.
- **A manifold for each normal,** not for each pair of voxels, with a point where
  several voxels share one there once. What is kept grows with the voxels that
  meet: two plates of 128 by 128 voxels, studded like a checkerboard, touch at
  16,639 points in 65 ms (`two_studded_plates_touch_once_at_each_corner_of_a_stud`).
  Rapier merges what is alike, which this saves it. There are never fewer
  than two, the second one empty: with one, Rapier does not carry its impulses
  over by where they are.
- **`VoxelsMotion`.** With it, contacts that the motion does not bring or leave
  near are left out, and voxels are looked for only where there can be others. A
  prediction grows with speed whichever way that is. What moves may be turned aside by
  something else it meets on the way, so a gap counts that is up to half the motion beside it
  (`VoxelsMotion::aside`, Engine #12819). With only the straight way asked about, new pieces
  that burst apart at 10 m/s were in each other after a step
  (`a_cell_that_flies_past_a_wall_is_told_of_it`).
- **The whole prediction.** Upstream looks for voxels up to half of it away. A
  block of 2 m that fell 10 m or more ended inside the one it landed on in 8 drops
  of 168 (`a_fast_body_never_ends_inside_another`).
- **Cheap questions first (Engine #12289).** Ragged pieces have a box for nearly
  every voxel, so "boxes once" saves them little. Whether a voxel is past a side
  of the other that has a neighbor, and so has its points with that one, is asked
  before anything else and settles nineteen pairs of voxels in twenty. Boxes are
  made only for what is left, and voxels past the other shape's own bounds are not
  listed. Looking takes half as long for ragged pieces thrown every way. A gap
  measured through a solid neighbor is no longer a contact.

In `src/shape/voxels`, the bounds of a chunk in the tree, and so of the shape, are
those of the voxels it holds. Upstream's are of the whole 8 by 8 by 8, eight times
the volume of such a piece, and pieces far apart came to be tested. Edits keep
them (`a_shape_knows_the_free_faces_of_its_cells_through_edits`).

The empty part of a chunk had hidden a fault: Rapier drops the contacts of a pair
with a body with soft CCD once their bounds are apart at all. What was swept up to
a wall went through it in the next step
(`ordinary_bodies_thrown_at_voxels_stop_at_them`). `Voxels::compute_aabb` in
`src/shape/shape.rs` has 20 mm of room for it, as far as Rapier solves contacts.

## One body on many boxes (Engine #12668)

In `src/query/contact_manifolds/contact_manifolds_composite_shape_shape.rs`. A shape
that reaches 256 parts of another had their contacts found on many threads, and those
were all of Rayon's own when the caller was in no pool. Now they are the caller's
pool's, or the caller's thread. Four boards on 280 boxes each take as long on one
thread as on 32, and beside other busy programs 0.8 ms instead of 10.

## A leaf that need not be asked about (Engine #12864)

In `src/partitioning/bvh/bvh_tree.rs`, `Bvh::forget_change` takes the mark off a
leaf. Rapier's broad phase uses it; the reason is in its `RUSTY_PATCH.md`.

## When the copy goes

When a `parry3d-f64` release finds predicted contacts here, slides over the
seams of a compound, does not scan the whole shape, gets balls right, passes
`voxel_casts.rs`, is as fast between two voxel shapes and shares its work only in
the caller's pool.
Upstream's `master` did none of the first three on 2026-12-23; the ball was
only read in 0.31.1. Offering
the changes upstream is Patch's call, and has not been done. Keep the version
at the one `Cargo.lock` names.
