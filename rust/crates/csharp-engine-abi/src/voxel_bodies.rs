use std::ffi::c_void;

use crate::*;

/// A destructible voxel object the product owns: a small dense grid of cells
/// with a pose. Disposing it takes away everything the Engine holds for it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelBodyHandle {
    pub value: u64,
}

/// Names a voxel body without owning it, as a hit or an edit's piece does.
/// Identities are never used again. A body whose last cell went, or that was
/// disposed, is still named by its reference and reads as not present.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelBodyReference {
    pub value: u64,
}

/// A cell of a body's grid, or a number of cells along each axis. Cell
/// `(0, 0, 0)` is at the grid's minimum corner, and a body's cells keep their
/// addresses through every edit.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelBodyCell {
    pub x: u32,
    pub y: u32,
    pub z: u32,
}

/// The cells from `min` up to and not including `max`, along each axis.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelBodyRegion {
    pub min: NativeVoxelBodyCell,
    pub max: NativeVoxelBodyCell,
}

/// What fills a cell: a material slot and a cell state (`VoxelCellState`), as
/// in a voxel scene. Slot 0 is an empty cell.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelBodyCellValue {
    pub material_slot: u32,
    pub state: u32,
}

/// A body authored cell by cell. `material_slots` has one slot for each cell
/// of `size`, x fastest, then y, then z, and 0 for an empty one; `states` has
/// one state for each, or none. `cell_size` is a cell's edge in metres.
///
/// The body's position is its grid's minimum corner, and the middle of cell
/// `(x, y, z)` is `(x + 0.5, y + 0.5, z + 0.5) * cell_size` from it before the
/// body is turned. `transform` has no scale.
///
/// The solid cells in `support_cells` hold the body in place: it is fixed while one
/// of them is left. Those in `protected_cells` survive every brush.
/// `texture_origin` is the cell of a wider grid that cell `(0, 0, 0)` lines its
/// textures up with.
///
/// With a `surface_session` the body has a surface, drawn and collided with as
/// that session does its own from the same material slots; a body of slots the
/// session draws as cubes is one of cubes. `densities` has one signed density
/// for each cell, as `Voxel.ReadDensities` gives them, or none: the surface then
/// lies on the cells' faces. Whether a cell is solid is its slot's to say.
/// `crossings` are what is known of the surface beyond that. The cells on the
/// six sides of such a body's grid are empty.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodyCreateRequest {
    pub size: NativeVoxelBodyCell,
    pub cell_size: f64,
    pub transform: NativeTransform,
    pub material_slots: *const u32,
    pub material_slots_len: usize,
    pub states: *const u32,
    pub states_len: usize,
    pub support_cells: *const NativeVoxelBodyRegion,
    pub support_cells_len: usize,
    pub protected_cells: *const NativeVoxelBodyRegion,
    pub protected_cells_len: usize,
    pub texture_origin: NativeVoxelAddress,
    pub surface_session: NativeOptionalSpatialSession,
    pub densities: *const f32,
    pub densities_len: usize,
    pub crossings: *const NativeVoxelBodyCrossing,
    pub crossings_len: usize,
}

/// Where a body's surface crosses the line from the middle of `cell` to that of
/// the next cell along `axis` (0 is x, 1 y, 2 z): `at` of the way, from 0 to 1.
/// `normal` is the surface's there, out of the solid. A surface has one where a
/// shape or a break made it, and is read from the densities elsewhere.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeVoxelBodyCrossing {
    pub cell: NativeVoxelBodyCell,
    pub axis: u32,
    pub at: f32,
    pub normal: NativeVec3,
}

/// The voxels of a scene from `min` up to and not including `max`, along each
/// axis.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelBodySceneRegion {
    pub min: NativeVoxelAddress,
    pub max: NativeVoxelAddress,
}

/// Takes voxels out of a scene as one body: the solid ones at `addresses`, and
/// those in `regions` whose material is one of `material_slots`, or of any
/// material when that is empty. `support_regions` and `protected_regions` say
/// which of them hold the body in place and which no brush removes, as in
/// `VoxelBodyCreateRequest`.
///
/// The voxels leave the scene's collision and meshes in the same call, as
/// `Voxel.ApplyEdits` would clear them, and the body stands where they stood. A
/// Dynamics world the scene is bound to sees that at its next
/// `BindWorldCollision`, which has to come before its next step.
///
/// The voxels come out as they were, with their materials, states and texture
/// places. Those the scene draws as a reconstructed surface (dual contouring,
/// marching cubes) keep that surface, their densities and crossing normals with
/// it. Where they were part of something larger both sides get one rough face
/// of fresh break. Such a body is always drawn with meshes, and it collides as
/// it is drawn.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodyDetachRequest {
    pub session: NativeSpatialSessionHandle,
    pub addresses: *const NativeVoxelAddress,
    pub addresses_len: usize,
    pub regions: *const NativeVoxelBodySceneRegion,
    pub regions_len: usize,
    pub material_slots: *const u32,
    pub material_slots_len: usize,
    pub support_regions: *const NativeVoxelBodySceneRegion,
    pub support_regions_len: usize,
    pub protected_regions: *const NativeVoxelBodySceneRegion,
    pub protected_regions_len: usize,
}

/// The body made of a scene's voxels; `VoxelBodies.Take` gives the product its
/// handle. Its cell `c` was the voxel at its readout's `texture_origin` plus
/// `c`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeVoxelBodyDetachReceipt {
    /// Zero when there was no solid voxel to take, and the scene is as it was.
    pub body: NativeVoxelBodyReference,
    pub state: NativeVoxelBodyState,
    /// How many of its cells have a reconstructed surface.
    pub reconstructed_count: u32,
    pub scene: NativeVoxelEditReceipt,
}

/// Puts a body's cells into a scene as voxels where it is now, and ends the
/// body. It is turned to the nearest way its cells fit the grid, and moved to
/// the nearest place by the middle of its cells. The scene's voxels are of the
/// size of the body's cells.
///
/// A body with a reconstructed surface brings it along, and it grows together
/// with the scene's where the two meet. It is not turned: the scene's voxels
/// take its surface as it lies, but for detail smaller than a voxel. Only one
/// that also has cells drawn as cubes is turned like a body of cubes, whose
/// cells go in as `Voxel.ApplyEdits` would set them.
///
/// A voxel that is in the scene already stays: the cell in its way is reported.
/// With one or more such, nothing settles, unless `drop_blocked` has the others
/// go in without them.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodySettleRequest {
    pub body: NativeVoxelBodyReference,
    pub session: NativeSpatialSessionHandle,
    pub drop_blocked: bool,
}

/// A body's cell, its place in the scene, and what it is there.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelBodySceneCell {
    pub cell: NativeVoxelBodyCell,
    pub address: NativeVoxelAddress,
    pub value: NativeVoxelBodyCellValue,
}

/// Where a body settled, or what kept it from that. A body that stands upright
/// takes its quarter turns into its cells' states. A state cannot say that a
/// voxel lies on its side, so the cells of one that fell over keep theirs, and
/// a material with a top of its own shows it upwards again.
///
/// Every cell of the body is in `placed` or in `blocked`. For one that settled
/// as it lies these are the voxels it fills there, about as many, each with the
/// cell nearest to it. Borrowed until the next VoxelBodies call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodySettleResult {
    /// The cells whose place is free: in the scene now if the body settled.
    pub placed: *const NativeVoxelBodySceneCell,
    pub placed_len: usize,
    /// The cells whose place the scene has a voxel in, with their own value.
    pub blocked: *const NativeVoxelBodySceneCell,
    pub blocked_len: usize,
    /// False when it stays a body, because of `blocked` or because it is gone
    /// already.
    pub settled: bool,
    /// The body's transform on the grid, or where it lies if it was not turned.
    pub transform: NativeTransform,
    pub scene: NativeVoxelEditReceipt,
}

/// Moves a body to `transform`, which has no scale. One in a Dynamics world
/// keeps the velocity it has.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeVoxelBodyPoseRequest {
    pub body: NativeVoxelBodyReference,
    pub transform: NativeTransform,
}

/// What the cells of a material slot weigh, in kilograms per cubic metre.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeVoxelBodyWeight {
    pub material_slot: u32,
    pub density: f32,
}

/// How a voxel body behaves in a Dynamics world. Its mass is that of its solid
/// cells, and its centre of mass is wherever they put it; both follow every cut.
/// A cell weighs `density` kilograms per cubic metre unless its material has a
/// weight of its own. Its pieces take all of this over but the velocities, which
/// each has from how its cells were moving.
///
/// `linear_velocity` is that of the centre of mass. While support holds the
/// body it has no velocity. `continuous_collision` keeps a fast piece from
/// passing through something thin and costs nothing while it is slow.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodyProperties {
    pub density: f32,
    pub linear_velocity: NativeVec3,
    pub angular_velocity: NativeVec3,
    pub axis_locks: NativeAxisLocks,
    pub linear_damping: f32,
    pub angular_damping: f32,
    pub gravity_scale: f32,
    pub friction: f32,
    pub restitution: f32,
    pub collision_groups: u32,
    pub collision_mask: u32,
    pub enabled: bool,
    pub sleeping: bool,
    pub continuous_collision: bool,
    pub sleep: NativeDynamicsSleepThresholds,
}

/// Puts a body into a Dynamics world where it stands, colliding as the cells it
/// has, or as the reconstructed surface it is drawn with. The pieces that come off
/// it later are in that world from the start.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodyBindRequest {
    pub body: NativeVoxelBodyReference,
    pub world: NativeDynamicsWorldHandle,
    pub properties: NativeVoxelBodyProperties,
    /// What the body's materials weigh, for as long as it or a piece of it is in
    /// the world: a cell painted with another material weighs what that does.
    pub weights: *const NativeVoxelBodyWeight,
    pub weights_len: usize,
}

/// Changes how a body in a Dynamics world behaves, and its velocities. Its
/// materials keep the weights it was bound with.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodyPropertiesRequest {
    pub body: NativeVoxelBodyReference,
    pub properties: NativeVoxelBodyProperties,
}

/// What a brush's position and rotation are given in.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeVoxelBodySpace {
    #[default]
    World = 0,
    /// The body's own frame, in metres from its grid's minimum corner.
    Body = 1,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeVoxelBodyBrushShape {
    /// The cells whose middle is within `radius` of `center`.
    #[default]
    Sphere = 0,
    /// The cells whose middle is in a box about `center`, `half_extents` from
    /// it to each face, turned by `rotation`.
    Box = 1,
}

/// One hit. It removes the cells it covers whose resistance is at most
/// `power`; a negative power removes none. It scorches the cells left within
/// `scorch` metres of its shape; at zero those it covers and could not remove,
/// and a negative one scorches none. A zero `rotation` is no rotation.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeVoxelBodyBrush {
    pub space: NativeVoxelBodySpace,
    pub shape: NativeVoxelBodyBrushShape,
    pub center: NativeVec3,
    pub radius: f32,
    pub half_extents: NativeVec3,
    pub rotation: NativeQuat,
    pub power: f32,
    pub scorch: f32,
}

/// How hard a material slot is to remove. A slot without one gives way to any
/// brush that cuts.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeVoxelBodyResistance {
    pub material_slot: u32,
    pub resistance: f32,
}

/// What scorching a material looks like; a material without a rule does not
/// scorch. A rule for variant 0 also covers the slot's variants that have no
/// rule of their own and that no rule gives. A cell keeps its quarter turns.
/// With the slot it had, a scorched cell only looks different and resists as
/// before; naming another slot changes its material.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelBodyScorch {
    pub material_slot: u32,
    pub variant: u32,
    pub to_material_slot: u32,
    pub to_variant: u32,
}

/// A push in newton seconds at a point of the world.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeVoxelBodyImpulse {
    pub point: NativeVec3,
    pub impulse: NativeVec3,
}

/// A cell and the material slot and state it is to have; none at slot 0.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelBodyCellEdit {
    pub cell: NativeVoxelBodyCell,
    pub material_slot: u32,
    pub state: u32,
}

/// A brittle material slot. What is left of it within `reach` metres of a brush
/// comes apart in shards some `shard` metres wide, whether or not the brush
/// cuts: no cell is lost by it, and each shard is a piece like others. A body
/// cracks where it does: its shards do not crack anew.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeVoxelBodyShatter {
    pub material_slot: u32,
    pub shard: f32,
    pub reach: f32,
}

/// A blow at a point of the world that the glue of a body placed from a
/// `VoxelBodyModel` has to stand. A part whose glue is weaker than what comes to
/// its joint comes off whole. `strength` is what there is of it at its point; it
/// weakens evenly to nothing `reach` metres away.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeVoxelBodyJolt {
    pub point: NativeVec3,
    pub strength: f32,
    pub reach: f32,
}

/// How fast a blow the cells of a material slot stand, in metres per second.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeVoxelBodyStand {
    pub material_slot: u32,
    pub speed: f32,
}

/// Says which blows of a Dynamics world `ReadBlows` tells, in place of what was
/// said before; none tells no more. A body is struck by another or by the scene
/// as fast as they met. What only lies on it, however heavy, is no blow, nor is
/// what a body meets as it is put there or just after it broke off.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodyBlowsRequest {
    pub world: NativeDynamicsWorldHandle,
    pub stands: *const NativeVoxelBodyStand,
    pub stands_len: usize,
}

/// A blow to a voxel body harder than its material stands where it landed, or
/// than its weakest glue does, which is a part of that. What has no stand of its
/// own is told from the least of those there are, since it passes a blow on. Two
/// bodies that meet are each told of.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeVoxelBodyBlow {
    pub body: NativeVoxelBodyReference,
    /// The cell it landed on, and its material.
    pub cell: NativeVoxelBodyCell,
    pub material_slot: u32,
    pub point: NativeVec3,
    /// The way the body was pushed.
    pub direction: NativeVec3,
    /// How fast they met, in metres per second, 12 at most.
    pub speed: f32,
    /// The speed its material stands; 0 if it has none of its own.
    pub stands: f32,
    /// Joules.
    pub energy: f32,
}

/// The blows since they were last read. Borrowed until the next VoxelBodies
/// call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodyBlowsResult {
    pub blows: *const NativeVoxelBodyBlow,
    pub blows_len: usize,
}

/// A body that came to rest, or was stirred.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeVoxelBodyRest {
    pub body: NativeVoxelBodyReference,
    /// Whether it lies still now, asleep or held.
    pub rests: bool,
}

/// Borrowed until the next VoxelBodies call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodyRestsResult {
    pub rests: *const NativeVoxelBodyRest,
    pub rests_len: usize,
}

/// Bodies that hang on a session's voxels by their support cells, and boxes in
/// which those voxels changed.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodyLetGoRequest {
    pub session: NativeSpatialSessionHandle,
    pub bodies: *const NativeVoxelBodyReference,
    pub bodies_len: usize,
    pub regions: *const NativeVoxelBodySceneRegion,
    pub regions_len: usize,
}

/// The bodies that nothing holds any more. Borrowed until the next VoxelBodies
/// call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodyLetGoResult {
    pub bodies: *const NativeVoxelBodyReference,
    pub bodies_len: usize,
}

/// Every hit that lands on a body at once, with the product's rules for them.
///
/// The solid cells among `cells` become what the product says, whatever they
/// resist and whether or not they are protected, and no brush changes them.
///
/// All the brushes cut against the body as it was, so their order does not
/// matter. What is left is scorched next. With `split`, the pieces are found
/// last, once for the whole batch: cells hold together by their faces. Every
/// piece with a support cell stays in the body. When the body has no support
/// left its largest piece stays, and the others become bodies of their own, or
/// rubble when they have fewer than `rubble_below` cells. Without `split` loose
/// cells stay in the body until a batch that splits.
///
/// With `split`, brittle materials come apart in shards near the brushes
/// (`shatters`), and parts at glue that does not stand the `jolts`. What comes
/// off so leaves the brush or the jolt it is nearest to at `burst` metres per
/// second, beside the velocity it had.
///
/// The impulses push what is left, once the cut is made, of a body that is in a
/// Dynamics world. Each goes to whichever of the body and its new pieces has a
/// cell nearest its point, a free one before one that support holds when both
/// are about as near.
///
/// With `debris`, the cells that were destroyed or came off as rubble fly off
/// as cubes. A piece that became a body has all of its own.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodyEditRequest {
    pub body: NativeVoxelBodyReference,
    pub brushes: *const NativeVoxelBodyBrush,
    pub brushes_len: usize,
    pub resistances: *const NativeVoxelBodyResistance,
    pub resistances_len: usize,
    pub scorches: *const NativeVoxelBodyScorch,
    pub scorches_len: usize,
    pub impulses: *const NativeVoxelBodyImpulse,
    pub impulses_len: usize,
    pub cells: *const NativeVoxelBodyCellEdit,
    pub cells_len: usize,
    pub shatters: *const NativeVoxelBodyShatter,
    pub shatters_len: usize,
    pub jolts: *const NativeVoxelBodyJolt,
    pub jolts_len: usize,
    pub burst: f32,
    pub split: bool,
    pub rubble_below: u32,
    pub debris: NativeVoxelDebris,
    pub debris_matters: *const NativeVoxelDebrisMatter,
    pub debris_matters_len: usize,
    /// How debris of each of `cells`, and then of each of `brushes`, flies, or
    /// of the first so many of them. Rubble is of the nearest, and goes off
    /// slower than what was hit.
    pub debris_hits: *const NativeVoxelDebrisHit,
    pub debris_hits_len: usize,
}

impl Default for NativeVoxelBodyEditRequest {
    fn default() -> Self {
        Self {
            body: NativeVoxelBodyReference::default(),
            brushes: std::ptr::null(),
            brushes_len: 0,
            resistances: std::ptr::null(),
            resistances_len: 0,
            scorches: std::ptr::null(),
            scorches_len: 0,
            impulses: std::ptr::null(),
            impulses_len: 0,
            cells: std::ptr::null(),
            cells_len: 0,
            shatters: std::ptr::null(),
            shatters_len: 0,
            jolts: std::ptr::null(),
            jolts_len: 0,
            burst: 0.0,
            split: false,
            rubble_below: 0,
            debris: NativeVoxelDebris::default(),
            debris_matters: std::ptr::null(),
            debris_matters_len: 0,
            debris_hits: std::ptr::null(),
            debris_hits_len: 0,
        }
    }
}

/// A body at one moment. The three revisions go up when it moves, when a cell
/// changes its look or material, and when a cell leaves.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelBodyState {
    /// False once its last cell went or it was disposed; the rest is zero.
    pub present: bool,
    /// Whether nothing holds it: it has no support cell left.
    pub moving: bool,
    pub solid_count: u32,
    pub support_count: u32,
    /// The smallest region with every solid cell.
    pub occupied: NativeVoxelBodyRegion,
    pub pose_revision: u64,
    pub material_revision: u64,
    pub occupancy_revision: u64,
}

/// A piece that came loose as a body of its own. Its grid is cropped to its
/// cells: its cell `c` was its parent's `c + offset`, and it stands where those
/// cells were. `VoxelBodies.Take` gives the product its handle; until then the
/// Engine keeps it like any other body.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeVoxelBodyPiece {
    pub body: NativeVoxelBodyReference,
    pub offset: NativeVoxelBodyCell,
    pub size: NativeVoxelBodyCell,
    pub transform: NativeTransform,
    pub state: NativeVoxelBodyState,
    /// Its body in its parent's Dynamics world; zero when the parent is in
    /// none.
    pub dynamics_body: NativeDynamicsBodyReference,
}

/// How many cells of one value left.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelBodyMaterialCount {
    pub value: NativeVoxelBodyCellValue,
    pub count: u32,
}

/// A fragment too small to be a body. It is gone from the Engine; the product
/// decides what becomes of it. `center` is the middle of its cells in the
/// world, `velocity` how fast that point was moving with the body before the
/// cut, `occupied` the region they had in the body, and its materials are the
/// `material_count` rows of the result's `rubble_materials` from
/// `first_material`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeVoxelBodyRubble {
    pub center: NativeVec3,
    pub velocity: NativeVec3,
    pub occupied: NativeVoxelBodyRegion,
    pub solid_count: u32,
    pub first_material: u32,
    pub material_count: u32,
}

/// What a batch did. Every cell the body had is still in it, in a piece, in
/// rubble or counted in `destroyed`. `regions` are the parts of the body's grid
/// with a changed cell, at most one in each 16-cell block, so hits far apart
/// stay apart. Borrowed until the next VoxelBodies call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodyEditResult {
    pub pieces: *const NativeVoxelBodyPiece,
    pub pieces_len: usize,
    pub rubble: *const NativeVoxelBodyRubble,
    pub rubble_len: usize,
    pub rubble_materials: *const NativeVoxelBodyMaterialCount,
    pub rubble_materials_len: usize,
    pub destroyed: *const NativeVoxelBodyMaterialCount,
    pub destroyed_len: usize,
    pub regions: *const NativeVoxelBodyRegion,
    pub regions_len: usize,
    pub body: NativeVoxelBodyReference,
    /// False when no cell left or changed.
    pub changed: bool,
    pub before: NativeVoxelBodyState,
    /// Not present when no cell was left in the body, which is then gone.
    pub after: NativeVoxelBodyState,
    pub destroyed_count: u32,
    /// How many cells were scorched, those that left with a piece or as rubble
    /// too.
    pub scorched_count: u32,
    /// Time spent deciding the edit and changing the bodies' cells.
    pub edit_microseconds: f32,
    /// Time spent on their shapes, mass and motion in the Dynamics world. Zero
    /// for a body in none.
    pub physics_microseconds: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeVoxelBodyReadout {
    pub state: NativeVoxelBodyState,
    pub size: NativeVoxelBodyCell,
    pub cell_size: f64,
    /// Where it stands now, in a Dynamics world where that has moved it.
    pub transform: NativeTransform,
    pub texture_origin: NativeVoxelAddress,
    /// Its body in a Dynamics world; zero when it is in none.
    pub dynamics_body: NativeDynamicsBodyReference,
}

/// Every cell of a body's grid, x fastest, then y, then z; none for a body that
/// is gone. Borrowed until the next VoxelBodies call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodyCellsResult {
    pub cells: *const NativeVoxelBodyCellValue,
    pub cells_len: usize,
}

/// The cells that still hold a body in place, as boxes that `VoxelBodyCreateRequest`
/// takes as its `support_cells`; none for a free body and one that is gone.
/// Borrowed until the next VoxelBodies call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodySupportResult {
    pub regions: *const NativeVoxelBodyRegion,
    pub regions_len: usize,
}

/// A body's reconstructed surface, as `VoxelBodyCreateRequest` takes it: a
/// density for every cell of its grid, x fastest, then y, then z, and the
/// crossings it has. Both are empty for a body of cubes and for one that is
/// gone. Borrowed until the next VoxelBodies call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodySurfaceResult {
    pub densities: *const f32,
    pub densities_len: usize,
    pub crossings: *const NativeVoxelBodyCrossing,
    pub crossings_len: usize,
}

pub type NativeCreateVoxelBody = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeVoxelBodyCreateRequest,
    result: *mut NativeVoxelBodyHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

/// Voxel bodies as the product shows them: one look and one way of drawing, for
/// any number of bodies and the pieces that come off them.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelBodyPresentationHandle {
    pub value: u64,
}

/// How the bodies of a presentation are drawn. Every way shows the same cells
/// with the same materials; they differ in what an edit and a frame cost. Where
/// the renderer's `voxel_volumes` setting is not in effect every body is
/// `Meshes`: the player's Low preset, or a software adapter.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeVoxelBodyDrawing {
    /// The cells themselves are on the GPU and rays walk through them. An edit
    /// uploads the cells it changed and builds no mesh. A body of more than 1024
    /// cells along an edge is drawn as `Meshes`.
    #[default]
    Volume = 0,
    /// The cells' faces, merged into a static mesh for each block of the body.
    /// An edit meshes the blocks it reached.
    Meshes = 1,
    /// Each body as what it is doing makes cheaper. What stands on its support
    /// is meshes. A piece that breaks off, and a body that moves, is a volume.
    /// One that has come to rest near the camera is given meshes again, a few a
    /// frame, and stays the volume it was until they are made. A body that only
    /// meshes show as it is, with a material that is water, sways, or has a
    /// product's shader that casts, displaces or discards, is always meshes. Its
    /// physics are not touched.
    Automatic = 2,
}

/// What the cells of a presentation's bodies are drawn with. The bindings are a
/// voxel scene's, so a section taken out of one keeps its look. The materials
/// are held until the presentation is disposed or updated, and a change to one
/// shows on every body. A cell without a binding draws in the fallback colour.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodyPresentationCreateRequest {
    pub materials: *const NativeVoxelSceneMaterialBinding,
    pub materials_len: usize,
    pub face_materials: *const NativeVoxelSceneFaceMaterialBinding,
    pub face_materials_len: usize,
    /// The slots that do not hide the face of a cell beside them, such as
    /// glass: those `Voxel.ConfigureMaterialOcclusion` says do not occlude in a
    /// scene.
    pub see_through_slots: *const u32,
    pub see_through_slots_len: usize,
    pub drawing: NativeVoxelBodyDrawing,
    /// Scene or Backdrop.
    pub layer: NativeRenderLayer,
    pub shadow_casting: NativeShadowCasting,
    /// How dark the corners between the cells are, from 0, not at all, to 1:
    /// the strength of `Voxel.ConfigureVertexOcclusion`. With the scene's, a
    /// section taken out of it keeps its shade.
    pub corner_occlusion: f32,
}

/// Gives a presentation another look, or another way of drawing, from the next
/// frame on. Its bodies stay in it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodyPresentationUpdateRequest {
    pub presentation: NativeVoxelBodyPresentationHandle,
    pub materials: *const NativeVoxelSceneMaterialBinding,
    pub materials_len: usize,
    pub face_materials: *const NativeVoxelSceneFaceMaterialBinding,
    pub face_materials_len: usize,
    /// The slots that do not hide the face of a cell beside them, such as
    /// glass: those `Voxel.ConfigureMaterialOcclusion` says do not occlude in a
    /// scene.
    pub see_through_slots: *const u32,
    pub see_through_slots_len: usize,
    pub drawing: NativeVoxelBodyDrawing,
    /// Scene or Backdrop.
    pub layer: NativeRenderLayer,
    pub shadow_casting: NativeShadowCasting,
    /// How dark the corners between the cells are, from 0, not at all, to 1:
    /// the strength of `Voxel.ConfigureVertexOcclusion`. With the scene's, a
    /// section taken out of it keeps its shade.
    pub corner_occlusion: f32,
}

/// Shows a body in a presentation, and out of any other. From then on its
/// drawing follows its cells and its pose by itself, a pose from Dynamics too.
/// Pieces that come off it are shown as it is. Not `visible`, it is hidden and
/// keeps its place in the presentation.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodyShowRequest {
    pub presentation: NativeVoxelBodyPresentationHandle,
    pub body: NativeVoxelBodyReference,
    pub visible: bool,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeVoxelBodyPresentationReadout {
    pub drawing: NativeVoxelBodyDrawing,
    /// How many living bodies it shows, hidden ones and pieces included.
    pub body_count: u32,
    /// How many of them are drawn as meshes; the others are volumes.
    pub meshed_count: u32,
    /// How many of them, drawn `Automatic`, wait for their other drawing.
    pub waiting_count: u32,
    /// What turning the last call's edits and moves into drawing work took, for
    /// every presentation together.
    pub projection_microseconds: f32,
}

pub type NativeCreateVoxelBodyPresentation = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeVoxelBodyPresentationCreateRequest,
    result: *mut NativeVoxelBodyPresentationHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeDestroyVoxelBodyPresentation = unsafe extern "C" fn(
    context: *mut c_void,
    presentation: NativeVoxelBodyPresentationHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeUpdateVoxelBodyPresentation = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeVoxelBodyPresentationUpdateRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeShowVoxelBody = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeVoxelBodyShowRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadVoxelBodyPresentation = unsafe extern "C" fn(
    context: *mut c_void,
    presentation: NativeVoxelBodyPresentationHandle,
    result: *mut NativeVoxelBodyPresentationReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeDetachVoxelBody = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeVoxelBodyDetachRequest,
    result: *mut NativeVoxelBodyDetachReceipt,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSettleVoxelBody = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeVoxelBodySettleRequest,
    result: *mut NativeVoxelBodySettleResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeTakeVoxelBody = unsafe extern "C" fn(
    context: *mut c_void,
    body: NativeVoxelBodyReference,
    result: *mut NativeVoxelBodyHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeDestroyVoxelBody = unsafe extern "C" fn(
    context: *mut c_void,
    body: NativeVoxelBodyHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetVoxelBodyPose = unsafe extern "C" fn(
    context: *mut c_void,
    request: NativeVoxelBodyPoseRequest,
    readout: *mut NativeVoxelBodyReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeBindVoxelBody = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeVoxelBodyBindRequest,
    result: *mut NativeDynamicsBodyHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeTakeVoxelDynamicsBody = unsafe extern "C" fn(
    context: *mut c_void,
    body: NativeVoxelBodyReference,
    result: *mut NativeDynamicsBodyHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeSetVoxelBodyProperties = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeVoxelBodyPropertiesRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeEditVoxelBody = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeVoxelBodyEditRequest,
    result: *mut NativeVoxelBodyEditResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeListenForVoxelBodyBlows = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeVoxelBodyBlowsRequest,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadVoxelBodyRests = unsafe extern "C" fn(
    context: *mut c_void,
    world: NativeDynamicsWorldHandle,
    result: *mut NativeVoxelBodyRestsResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadVoxelBodyBlows = unsafe extern "C" fn(
    context: *mut c_void,
    world: NativeDynamicsWorldHandle,
    result: *mut NativeVoxelBodyBlowsResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeLetGoOfVoxelBodies = unsafe extern "C" fn(
    context: *mut c_void,
    request: *const NativeVoxelBodyLetGoRequest,
    result: *mut NativeVoxelBodyLetGoResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadVoxelBody = unsafe extern "C" fn(
    context: *mut c_void,
    body: NativeVoxelBodyReference,
    readout: *mut NativeVoxelBodyReadout,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

/// Reads one cell of a voxel body without copying its full grid.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelBodyCellReadRequest {
    pub body: NativeVoxelBodyReference,
    pub cell: NativeVoxelBodyCell,
}

pub type NativeReadVoxelBodyCell = unsafe extern "C" fn(
    context: *mut c_void,
    request: NativeVoxelBodyCellReadRequest,
    result: *mut NativeVoxelBodyCellValue,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadVoxelBodyCells = unsafe extern "C" fn(
    context: *mut c_void,
    body: NativeVoxelBodyReference,
    result: *mut NativeVoxelBodyCellsResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadVoxelBodySupport = unsafe extern "C" fn(
    context: *mut c_void,
    body: NativeVoxelBodyReference,
    result: *mut NativeVoxelBodySupportResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadVoxelBodySurface = unsafe extern "C" fn(
    context: *mut c_void,
    body: NativeVoxelBodyReference,
    result: *mut NativeVoxelBodySurfaceResult,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32;

/// Voxel bodies: destructible objects made of cells. The product creates them,
/// lands batches of hits on them and says what its materials resist; the Engine
/// keeps their cells, finds the pieces that come loose and gives each its own
/// identity.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelBodiesApi {
    pub context: *mut c_void,
    pub create: NativeCreateVoxelBody,
    /// Takes voxels out of a scene as one body, which looks as they did: drawn
    /// as cubes, or on the surface the scene reconstructs from them (dual
    /// contouring, marching cubes).
    pub detach: NativeDetachVoxelBody,
    /// Puts a body back into a scene as voxels, where it lies. A body that came
    /// out of a scene and did not move goes back as it was, a reconstructed
    /// surface healed where it broke.
    pub settle: NativeSettleVoxelBody,
    /// Gives the product the handle of a piece an edit made.
    pub take: NativeTakeVoxelBody,
    pub destroy: NativeDestroyVoxelBody,
    pub set_pose: NativeSetVoxelBodyPose,
    /// The body's handle in the world: an ordinary Dynamics body for contacts,
    /// readouts, joints, ropes, water, kinematic moves and impulses. Disposing
    /// it takes the voxel body out of the world and leaves it where it last
    /// stood. Disposing the voxel body disposes both.
    pub bind: NativeBindVoxelBody,
    /// Gives the product the Dynamics handle of a piece an edit made.
    pub take_dynamics_body: NativeTakeVoxelDynamicsBody,
    pub set_properties: NativeSetVoxelBodyProperties,
    pub edit: NativeEditVoxelBody,
    /// Takes the hold from each support cell that touches no solid voxel of the
    /// session now. A body that has none left falls.
    pub let_go: NativeLetGoOfVoxelBodies,
    /// Has the blows that may break bodies told, for a product that breaks what
    /// falls or is run into.
    pub listen_for_blows: NativeListenForVoxelBodyBlows,
    pub read_blows: NativeReadVoxelBodyBlows,
    /// The bodies bound in a Dynamics world that came to rest, and those that
    /// were stirred, since this was last read; the first time all that rest. It
    /// costs by what is awake.
    pub read_rests: NativeReadVoxelBodyRests,
    pub read: NativeReadVoxelBody,
    /// One cell of a body, or slot 0 when absent or outside the grid.
    pub read_cell: NativeReadVoxelBodyCell,
    pub read_cells: NativeReadVoxelBodyCells,
    /// What cuts and `let_go` have left of the cells that hold a body.
    pub read_support: NativeReadVoxelBodySupport,
    /// What `read` and `read_cells` leave out of a piece of a smooth scene. With
    /// all three the product can save it and make it again as it was.
    pub read_surface: NativeReadVoxelBodySurface,
    pub create_presentation: NativeCreateVoxelBodyPresentation,
    /// Takes the drawing of every body in the presentation away. The bodies stay.
    pub destroy_presentation: NativeDestroyVoxelBodyPresentation,
    pub update_presentation: NativeUpdateVoxelBodyPresentation,
    pub show: NativeShowVoxelBody,
    pub read_presentation: NativeReadVoxelBodyPresentation,
    pub open_model: NativeOpenVoxelBodyModel,
    pub destroy_model: NativeDestroyVoxelBodyModel,
    pub set_model_slots: NativeSetVoxelBodyModelSlots,
    pub read_model: NativeReadVoxelBodyModel,
    pub place: NativePlaceVoxelBody,
    pub restore: NativeRestoreVoxelBody,
}
