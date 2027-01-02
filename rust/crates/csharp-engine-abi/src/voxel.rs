use crate::{NativeImplicitFieldHandle, NativeImplicitNode, NativeLightDescriptor, NativeVec3};
use crate::{NativeOperationErrorReceipt, NativeSpatialSessionHandle, NativeVoxelBodySceneRegion};
use std::ffi::c_void;

/// One signed voxel address in the session's canonical world grid.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelAddress {
    pub x: i64,
    pub y: i64,
    pub z: i64,
}

/// One signed resident chunk identity in the session's canonical world grid.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelChunkIdentity {
    pub x: i64,
    pub y: i64,
    pub z: i64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelSceneReadRequest {
    pub session: NativeSpatialSessionHandle,
}

/// Fixed facts about the one canonical scene and all of its derived spatial
/// projections. No mesh payload or renderer object crosses this boundary.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeVoxelSceneReadout {
    pub present: bool,
    pub voxel_size: f64,
    pub chunk_size: u32,
    pub source_revision: u64,
    pub collision_revision: u64,
    pub mesh_revision: u64,
    pub projection_version: u64,
    pub resident_chunk_count: u64,
    pub collider_chunk_count: u64,
    pub solid_voxel_count: u64,
    pub dirty_chunk_count: u32,
    pub rebuilt_mesh_chunks: u32,
    pub reused_mesh_chunks: u32,
    pub removed_mesh_chunks: u32,
    /// Time meshing the chunks the last change rebuilt, summed over chunks.
    pub mesh_microseconds: u64,
    /// Dual-contouring cells of the resident meshes the surface passes
    /// through more than once, each pinched to one vertex (#9507).
    pub multi_loop_cells: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelReadRequest {
    pub session: NativeSpatialSessionHandle,
    pub address: NativeVoxelAddress,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelReadout {
    pub state: u32,
    pub present: bool,
    pub address: NativeVoxelAddress,
    pub material_slot: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelChunkReadRequest {
    pub session: NativeSpatialSessionHandle,
    pub chunk: NativeVoxelChunkIdentity,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelChunkReadout {
    pub present: bool,
    pub chunk: NativeVoxelChunkIdentity,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeVoxelEditKind {
    #[default]
    Set = 0,
    Clear = 1,
}

/// The outcome of one voxel edit transaction. `NoChanges` is an expected
/// product-control result; other failures stay on the ABI diagnostic lane.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeVoxelEditStatus {
    #[default]
    Accepted = 0,
    NoChanges = 1,
}

/// Flat edit records are borrowed for one call and copied into the Engine
/// owner before any retained state is changed.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelEdit {
    pub state: u32,
    pub kind: NativeVoxelEditKind,
    pub address: NativeVoxelAddress,
    pub material_slot: u32,
}

/// Has the voxels an edit takes away fly off as the cubes they were: born
/// where they stood, looking as they did, they bounce off the voxels around
/// them, come to rest, and go as they get smaller. They are drawn and nothing
/// more: no body, no save and no receipt has them. All zero is none.
///
/// They leave by the way that is open to them, by as much as `speed` says,
/// and as fast as what they broke out of was moving, with `push` and the
/// push of their [`NativeVoxelDebrisHit`] on top.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeVoxelDebris {
    /// How many cubes one edit throws at most. Where `share` would have more,
    /// it is less for all of its voxels alike.
    pub most: u32,
    /// How many cubes fly for each voxel that goes: 1 has each of them fly,
    /// 0.5 every other one, and with more than 1 they come apart into half
    /// cubes, 8 of each at most. The share of its material, of its hit and of
    /// the game ([`NativeVoxelDebrisSettings`]) go on top, times this.
    pub share: f32,
    /// How fast the fastest go off on their own, metres per second.
    pub speed: f32,
    /// How far they part from the open way: 0 is not at all, 1 is any way.
    pub spread: f32,
    /// Metres per second that all of them get, in the world.
    pub push: NativeVec3,
    /// What pulls them, metres per second squared, in the world.
    pub gravity: NativeVec3,
    /// How long the last of them are there. Each goes in its own time, after
    /// half of that at the least.
    pub seconds: f32,
    /// How fast they turn over at most, radians per second.
    pub tumble: f32,
}

/// How debris of one material differs. A material without a row flies as one
/// with all of its numbers 1, bounces by 0.25 and rubs by 0.6.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeVoxelDebrisMatter {
    pub material_slot: u32,
    /// Times `NativeVoxelDebris.share`.
    pub share: f32,
    /// Times `NativeVoxelDebris.speed`.
    pub speed: f32,
    /// Times `NativeVoxelDebris.seconds`.
    pub seconds: f32,
    /// How much of its speed a bounce leaves, 0 to 1.
    pub bounce: f32,
    /// How much it is held back by what it slides on.
    pub friction: f32,
    /// How many of its cubes are half cubes where no more than one flies for
    /// each voxel: 0 to 1.
    pub halves: f32,
}

/// How much debris there is in a game as a whole, whatever its edits ask for.
/// A game that says nothing has a share of 1 and 4,096 at the most.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeVoxelDebrisSettings {
    /// Times `NativeVoxelDebris.share`: 0 for no debris at all.
    pub share: f32,
    /// How many cubes are in the air or lie there at once, at most. One edit
    /// adds half of what is free of it. Once more than half are there the
    /// oldest go early, so that there is room for the next.
    pub most: u32,
}

/// How the debris of one hit of an edit differs from the rest of it. Without
/// one it gets no push, and all of its share and speed.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeVoxelDebrisHit {
    /// Metres per second that it gets on top, in the world.
    pub push: NativeVec3,
    /// Times `NativeVoxelDebris.share`: 0 for none, little for what burnt
    /// away.
    pub share: f32,
    /// Times `NativeVoxelDebris.speed`. What goes off slower than half of it
    /// turns over less as well, as what crumbles away does.
    pub speed: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelEditTransaction {
    pub session: NativeSpatialSessionHandle,
    pub edits: *const NativeVoxelEdit,
    pub edits_len: usize,
    /// What flies off of the voxels that the edits clear.
    pub debris: NativeVoxelDebris,
    pub debris_matters: *const NativeVoxelDebrisMatter,
    pub debris_matters_len: usize,
    /// How the voxel of each edit flies, in the order of `edits`; those past
    /// the last as the rest.
    pub debris_hits: *const NativeVoxelDebrisHit,
    pub debris_hits_len: usize,
}

impl Default for NativeVoxelEditTransaction {
    fn default() -> Self {
        Self {
            session: NativeSpatialSessionHandle::default(),
            edits: std::ptr::null(),
            edits_len: 0,
            debris: NativeVoxelDebris::default(),
            debris_matters: std::ptr::null(),
            debris_matters_len: 0,
            debris_hits: std::ptr::null(),
            debris_hits_len: 0,
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelEditReceipt {
    pub revision_before: u64,
    pub accepted_revision: u64,
    pub solid_voxel_count: u64,
    pub collision_revision: u64,
    pub mesh_revision: u64,
    pub changed_voxels: u32,
    pub changed_min: NativeVoxelAddress,
    pub changed_max_inclusive: NativeVoxelAddress,
    pub dirty_chunk_count: u32,
    pub rebuilt_mesh_chunks: u32,
    pub reused_mesh_chunks: u32,
    pub removed_mesh_chunks: u32,
    pub status: NativeVoxelEditStatus,
    /// Time spent meshing the rebuilt chunks, summed over chunks (they mesh
    /// in parallel, so wall time can be shorter).
    pub mesh_microseconds: u64,
    /// Time spent building the colliders of the changed chunks, summed over
    /// chunks like `mesh_microseconds`.
    pub collider_microseconds: u64,
    /// Time spent waiting for and installing the session's earlier deferred
    /// residency and static collision changes before applying the edits:
    /// their work, which every synchronous change finishes first.
    pub settle_microseconds: u64,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeVoxelResidencyOperationKind {
    #[default]
    Admit = 0,
    Replace = 1,
    Evict = 2,
}

/// One flat chunk operation. For Admit/Replace, material_offset/count select
/// the dense u32 material-slot range carried by the enclosing transaction,
/// density_offset/count the chunk's densities (count zero: none), and
/// crossing_offset/count its crossings.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelResidencyOperation {
    pub kind: NativeVoxelResidencyOperationKind,
    pub chunk: NativeVoxelChunkIdentity,
    pub material_offset: u32,
    pub material_count: u32,
    pub density_offset: u32,
    pub density_count: u32,
    pub crossing_offset: u32,
    pub crossing_count: u32,
}

/// The voxels of one operation's chunk in arrays of their own: its material
/// slots, x fastest, then y, then z, and its states and densities, each empty
/// or as many.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelResidencyCells {
    pub material_slots: *const u32,
    pub material_slots_len: usize,
    pub states: *const u32,
    pub states_len: usize,
    pub densities: *const f32,
    pub densities_len: usize,
}

/// Densities are in voxel units, one per slot. Their magnitude places the
/// surface; the sign follows whether the slot is solid. A crossing's cell is
/// counted from its chunk's first voxel, as `read_crossings` of the chunk's box
/// gives it; a cut without its crossings is read from the densities, and its
/// edges come out rounder.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelResidencyTransaction {
    pub states: *const u32,
    pub states_len: usize,
    pub session: NativeSpatialSessionHandle,
    pub operations: *const NativeVoxelResidencyOperation,
    pub operations_len: usize,
    pub material_slots: *const u32,
    pub material_slots_len: usize,
    pub densities: *const f32,
    pub densities_len: usize,
    /// Write the voxels now and rebuild the changed chunks' meshes and
    /// colliders on a worker thread. They install, in the order they were
    /// made, at the start of the first Engine call into the product after
    /// they are built, or before a change to the session that is not
    /// deferred, which waits for them. Until then the receipt's and the
    /// scene's collision and mesh revisions name the revision before.
    pub deferred: bool,
    pub crossings: *const crate::NativeVoxelBodyCrossing,
    pub crossings_len: usize,
    /// Empty, or one for each operation, in their order: the chunk's voxels are
    /// read there, and not from the transaction's material slots, states and
    /// densities. Nothing of it is kept after the call.
    pub cells: *const NativeVoxelResidencyCells,
    pub cells_len: usize,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelResidencyReceipt {
    pub revision_before: u64,
    pub accepted_revision: u64,
    pub admitted_count: u32,
    pub replaced_count: u32,
    pub evicted_count: u32,
    pub retained_count: u32,
    pub resident_chunk_count: u64,
    pub resident_solid_voxel_count: u64,
    pub collision_revision: u64,
    pub mesh_revision: u64,
    pub dirty_chunk_count: u32,
    pub rebuilt_mesh_chunks: u32,
    pub reused_mesh_chunks: u32,
    pub removed_mesh_chunks: u32,
    pub mesh_microseconds: u64,
    /// Time spent installing the session's earlier deferred changes first:
    /// for a synchronous transaction, every one, waiting for those still
    /// building; for a deferred one, those already built.
    pub settle_microseconds: u64,
    /// Time spent reading the payload, writing the voxels and accounting
    /// the changed chunks.
    pub write_microseconds: u64,
    /// Wall time spent rebuilding the meshes and colliders the change
    /// reaches, or, for a deferred transaction, preparing the worker's copy
    /// of what it reads and starting it.
    pub rebuild_microseconds: u64,
}

/// Collision policy for one occupied material slot; visuals retain the cell.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelMaterialCollision {
    pub material_slot: u32,
    pub collidable: bool,
}

/// Configure a fresh session's product-owned material collision declarations.
/// Unlisted slots collide. Configure before residency or edits.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelMaterialCollisionRequest {
    pub session: NativeSpatialSessionHandle,
    pub materials: *const NativeVoxelMaterialCollision,
    pub materials_len: usize,
}

pub type NativeConfigureVoxelMaterialCollision = unsafe extern "C" fn(
    *mut c_void,
    *const NativeVoxelMaterialCollisionRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;

/// Whether one occupied material slot hides its neighbours' cube faces.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelMaterialOcclusion {
    pub material_slot: u32,
    pub occludes: bool,
}

/// Configure a session's product-owned material occlusion declarations.
/// Unlisted slots occlude. Two voxels of one non-occluding slot still hide
/// their shared face. Configuring again replaces the declarations and
/// remeshes every chunk.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelMaterialOcclusionRequest {
    pub session: NativeSpatialSessionHandle,
    pub materials: *const NativeVoxelMaterialOcclusion,
    pub materials_len: usize,
}

pub type NativeConfigureVoxelMaterialOcclusion = unsafe extern "C" fn(
    *mut c_void,
    *const NativeVoxelMaterialOcclusionRequest,
    *mut NativeOperationErrorReceipt,
) -> i32;

/// How one voxel material slot is surfaced.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeVoxelMaterialSurface {
    pub material_slot: u32,
    pub mode: crate::NativeVoxelSurfaceMode,
    /// Used by the reconstructed modes.
    pub character: crate::NativeSurfaceCharacter,
}

/// Replace a session's surface modes: `mode` for every unlisted material and
/// each listed material's own. Every chunk is remeshed and its collision
/// rebuilt; collision follows reconstructed materials' drawn surfaces.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelMaterialSurfaceRequest {
    pub session: NativeSpatialSessionHandle,
    pub mode: crate::NativeVoxelSurfaceMode,
    pub materials: *const NativeVoxelMaterialSurface,
    pub materials_len: usize,
}

pub type NativeConfigureVoxelMaterialSurfaces = unsafe extern "C" fn(
    *mut c_void,
    *const NativeVoxelMaterialSurfaceRequest,
    *mut NativeVoxelSceneReadout,
    *mut NativeOperationErrorReceipt,
) -> i32;

/// Give a session's reconstructed voxel surfaces terrain layer weights:
/// `slots` are distinct material slots drawn by the terrain layer material
/// bound to them, and each vertex weighs the solid voxels of each layer's
/// slots within `transition_cells` voxels (1 to 4, less than the chunk size).
/// Without `layers`, 1 to 32 slots are layers 0 to 31 in order. With them, 1
/// to 64 slots each take the layer (0 to 31) at the same index, so several
/// slots can share one layer. A chunk keeps the 16 layers its vertices weigh
/// most, and each pixel draws the four it weighs most. No slots removes the
/// weights. Every chunk is remeshed; geometry, material slots and collision
/// are unchanged.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelTerrainLayerRequest {
    pub session: NativeSpatialSessionHandle,
    pub slots: *const u32,
    pub slots_len: usize,
    pub transition_cells: u32,
    pub layers: *const u32,
    pub layers_len: usize,
}

pub type NativeConfigureVoxelTerrainLayers = unsafe extern "C" fn(
    *mut c_void,
    *const NativeVoxelTerrainLayerRequest,
    *mut NativeVoxelSceneReadout,
    *mut NativeOperationErrorReceipt,
) -> i32;

/// Darken every vertex of a session's surfaces by the solid voxels around
/// it, at mesh time: a reconstructed vertex by the fan of directions over
/// its normal, a cube face corner by the classic voxel rule. `strength` 0
/// (the default) turns it off, 1 applies the full occlusion; between scales
/// it. Every chunk is remeshed; geometry, material slots and collision are
/// unchanged.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelVertexOcclusionRequest {
    pub session: NativeSpatialSessionHandle,
    pub strength: f32,
}

pub type NativeConfigureVoxelVertexOcclusion = unsafe extern "C" fn(
    *mut c_void,
    *const NativeVoxelVertexOcclusionRequest,
    *mut NativeVoxelSceneReadout,
    *mut NativeOperationErrorReceipt,
) -> i32;

#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeVoxelDensityEditKind {
    /// Replace the densities of a box of voxels.
    #[default]
    Region = 0,
    /// Blend a shape into the densities.
    Brush = 1,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeVoxelDensityShape {
    #[default]
    Sphere = 0,
    Box = 1,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeVoxelDensityOperation {
    /// Union: newly solid voxels take the edit's material.
    #[default]
    Add = 0,
    /// Subtraction: voxels whose density turns non-negative empty.
    Subtract = 1,
    /// Move densities inside the shape toward their neighbours' mean by
    /// `strength` (0 to 1].
    Smooth = 2,
    /// Give solid voxels inside the shape the edit's material.
    Paint = 3,
}

/// One density edit. Densities are signed, negative inside, in voxel units:
/// a solid voxel without one reads -0.5, putting the surface on its cube
/// face. A Region replaces the densities of `size` voxels from `min`
/// (x-fastest) with `density_count` values from the transaction's densities;
/// where a density is negative the voxel is solid with the matching
/// transaction material, or keeps its own when material_count is zero. A
/// Brush blends a sphere (center, radius) or box (box_min, box_max) given in
/// the scene's local frame.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeVoxelDensityEdit {
    pub kind: NativeVoxelDensityEditKind,
    pub min: NativeVoxelAddress,
    pub size_x: u32,
    pub size_y: u32,
    pub size_z: u32,
    pub density_offset: u32,
    pub density_count: u32,
    pub material_offset: u32,
    pub material_count: u32,
    pub shape: NativeVoxelDensityShape,
    pub operation: NativeVoxelDensityOperation,
    pub center: NativeVec3,
    pub radius: f32,
    pub box_min: NativeVec3,
    pub box_max: NativeVec3,
    pub strength: f32,
    pub material_slot: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelDensityTransaction {
    pub session: NativeSpatialSessionHandle,
    pub edits: *const NativeVoxelDensityEdit,
    pub edits_len: usize,
    pub densities: *const f32,
    pub densities_len: usize,
    pub materials: *const u32,
    pub materials_len: usize,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelDensityReceipt {
    pub status: NativeVoxelEditStatus,
    pub revision_before: u64,
    pub accepted_revision: u64,
    /// Voxels whose density or material changed.
    pub changed_voxels: u32,
    /// Voxels that became solid or empty.
    pub solidity_changes: u32,
    pub changed_min: NativeVoxelAddress,
    pub changed_max_inclusive: NativeVoxelAddress,
    pub solid_voxel_count: u64,
    pub collision_revision: u64,
    pub mesh_revision: u64,
    pub dirty_chunk_count: u32,
    pub rebuilt_mesh_chunks: u32,
    pub reused_mesh_chunks: u32,
    pub removed_mesh_chunks: u32,
    pub mesh_microseconds: u64,
    /// Crossing normals (#9504) the batch stored for the surfaces its brushes
    /// and stamps cut; a voxel it changed lost its other edges' normals.
    pub hermite_normals: u32,
}

/// Stamp an implicit field node into a session's densities (#9505): the
/// node's surface applied as a density brush (Add, Subtract, Smooth or
/// Paint, with `strength` for Smooth and `material_slot` for what it
/// adds or paints) over the voxels whose centres lie in `bounds_min` to
/// `bounds_max` (the scene's frame, metres), plus the brush margin for Add
/// and Subtract. Field values are scaled by the field's gradient into
/// distances, so a stamp places its surface as a brush of the same shape
/// would. The field stays owned by ImplicitSurfaces and is read for the
/// call. Returns the density receipt.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelImplicitStampRequest {
    pub session: NativeSpatialSessionHandle,
    pub field: NativeImplicitFieldHandle,
    pub node: NativeImplicitNode,
    pub bounds_min: NativeVec3,
    pub bounds_max: NativeVec3,
    pub operation: NativeVoxelDensityOperation,
    pub strength: f32,
    pub material_slot: u32,
}

pub type NativeStampVoxelImplicit = unsafe extern "C" fn(
    *mut c_void,
    *const NativeVoxelImplicitStampRequest,
    *mut NativeVoxelDensityReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeApplyVoxelDensityEdits = unsafe extern "C" fn(
    *mut c_void,
    *const NativeVoxelDensityTransaction,
    *mut NativeVoxelDensityReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;

/// A box of `size` voxels from `min`, read x-fastest.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelDensityReadRequest {
    pub session: NativeSpatialSessionHandle,
    pub min: NativeVoxelAddress,
    pub size_x: u32,
    pub size_y: u32,
    pub size_z: u32,
}

/// One voxel's signed density and material (zero when empty). Voxels outside
/// the resident chunks are not resident and read as default-empty.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeVoxelDensitySample {
    pub density: f32,
    pub material_slot: u32,
    pub resident: bool,
}

/// Borrowed until the next Voxel call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelDensityResult {
    pub samples: *const NativeVoxelDensitySample,
    pub samples_len: usize,
}

pub type NativeReadVoxelDensities = unsafe extern "C" fn(
    *mut c_void,
    NativeVoxelDensityReadRequest,
    *mut NativeVoxelDensityResult,
    *mut NativeOperationErrorReceipt,
) -> i32;

/// The crossings of a box of voxels: where shapes and breaks said the surface
/// crosses from a voxel of the box to the next one along an axis, which may be
/// outside it. Cells are counted from the box's `min`. Borrowed until the next
/// Voxel call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelCrossingResult {
    pub crossings: *const crate::NativeVoxelBodyCrossing,
    pub crossings_len: usize,
}

pub type NativeReadVoxelCrossings = unsafe extern "C" fn(
    *mut c_void,
    NativeVoxelDensityReadRequest,
    *mut NativeVoxelCrossingResult,
    *mut NativeOperationErrorReceipt,
) -> i32;

/// Which voxels beside a cut nothing holds any more. Solid voxels hold together
/// by their faces, on a reconstructed surface too, and what reaches ground
/// stands. The scene is only read; earlier deferred changes are in it first.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelLooseRequest {
    pub session: NativeSpatialSessionHandle,
    /// The voxels that are gone or about to go: empty to the search, whatever
    /// the scene has there. It starts from those beside them.
    pub cut: *const NativeVoxelAddress,
    pub cut_len: usize,
    /// Boxes something changed in, such as those of a density edit's receipt.
    /// The search starts from every voxel in them and right beside them.
    pub cut_regions: *const NativeVoxelBodySceneRegion,
    pub cut_regions_len: usize,
    /// The solid voxels of these boxes and materials are ground. A place
    /// without a resident chunk is empty: a product that streams its scene
    /// names the edge of what is resident here.
    pub ground_regions: *const NativeVoxelBodySceneRegion,
    pub ground_regions_len: usize,
    pub ground_slots: *const u32,
    pub ground_slots_len: usize,
    /// The voxels of these boxes and materials neither hold nor come loose,
    /// as water does not. What is ground as well stays ground.
    pub ignored_regions: *const NativeVoxelBodySceneRegion,
    pub ignored_regions_len: usize,
    pub ignored_slots: *const u32,
    pub ignored_slots_len: usize,
    /// What has more voxels than this stands, which bounds the time a search
    /// takes. Zero is no limit.
    pub most_voxels: u32,
}

/// One piece that nothing holds: `count` of the result's voxels from `first`,
/// and the box about them.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeVoxelLoosePiece {
    pub first: u32,
    pub count: u32,
    pub region: NativeVoxelBodySceneRegion,
}

/// The pieces a cut left loose. They are in the scene still:
/// `VoxelBodies.Detach` makes a body of one, `ApplyEdits` clears it.
/// Borrowed until the next Voxel call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelLooseResult {
    /// The voxels of all pieces, one piece after another, each in the order of
    /// z, then y, then x.
    pub voxels: *const NativeVoxelAddress,
    pub voxels_len: usize,
    pub pieces: *const NativeVoxelLoosePiece,
    pub pieces_len: usize,
    /// How many parts beside the cut were given up at `most_voxels` and count
    /// as standing for that, whether or not they do.
    pub too_large_count: u32,
    /// How many voxels the search went over, and how long it took.
    pub visited_count: u64,
    pub microseconds: f32,
}

pub type NativeFindLooseVoxels = unsafe extern "C" fn(
    *mut c_void,
    *const NativeVoxelLooseRequest,
    *mut NativeVoxelLooseResult,
    *mut NativeOperationErrorReceipt,
) -> i32;

pub type NativeReadVoxelScene = unsafe extern "C" fn(
    *mut c_void,
    NativeVoxelSceneReadRequest,
    *mut NativeVoxelSceneReadout,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadVoxel = unsafe extern "C" fn(
    *mut c_void,
    NativeVoxelReadRequest,
    *mut NativeVoxelReadout,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeReadVoxelChunk = unsafe extern "C" fn(
    *mut c_void,
    NativeVoxelChunkReadRequest,
    *mut NativeVoxelChunkReadout,
    *mut NativeOperationErrorReceipt,
) -> i32;
/// How much debris there is in the game as a whole, from here on: for a video
/// option of the game, or to see what suits it while it runs.
pub type NativeConfigureVoxelDebris = unsafe extern "C" fn(
    *mut c_void,
    *const NativeVoxelDebrisSettings,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeApplyVoxelEdits = unsafe extern "C" fn(
    *mut c_void,
    *const NativeVoxelEditTransaction,
    *mut NativeVoxelEditReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;
pub type NativeApplyVoxelResidency = unsafe extern "C" fn(
    *mut c_void,
    *const NativeVoxelResidencyTransaction,
    *mut NativeVoxelResidencyReceipt,
    *mut NativeOperationErrorReceipt,
) -> i32;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelApi {
    pub context: *mut c_void,
    pub configure_material_collision: NativeConfigureVoxelMaterialCollision,
    pub configure_material_occlusion: NativeConfigureVoxelMaterialOcclusion,
    pub read_scene: NativeReadVoxelScene,
    pub read: NativeReadVoxel,
    pub sample_direct_lighting: NativeSampleVoxelDirectLighting,
    pub read_chunk: NativeReadVoxelChunk,
    pub apply_edits: NativeApplyVoxelEdits,
    pub apply_residency: NativeApplyVoxelResidency,
    pub configure_material_surfaces: NativeConfigureVoxelMaterialSurfaces,
    pub apply_density_edits: NativeApplyVoxelDensityEdits,
    pub read_densities: NativeReadVoxelDensities,
    pub read_crossings: NativeReadVoxelCrossings,
    pub configure_terrain_layers: NativeConfigureVoxelTerrainLayers,
    pub configure_vertex_occlusion: NativeConfigureVoxelVertexOcclusion,
    pub stamp_implicit: NativeStampVoxelImplicit,
    pub find_loose: NativeFindLooseVoxels,
    pub configure_debris: NativeConfigureVoxelDebris,
}

/// Samples direct incident light at address + offset (in voxel units). Descriptors
/// use local world coordinates, identical to unparented Graphics lights. Zero
/// normal measures incident light; nonzero normals select surface irradiance.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelLightSampleRequest {
    pub session: NativeSpatialSessionHandle,
    pub address: NativeVoxelAddress,
    pub offset: NativeVec3,
    pub normal: NativeVec3,
    pub directional_distance: f32,
    pub lights: *const NativeLightDescriptor,
    pub lights_len: usize,
}
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeVoxelLightSample {
    pub irradiance: NativeVec3,
    pub luminance: f32,
    pub contributing_lights: u32,
    pub occluded_lights: u32,
    pub source_revision: u64,
    pub collision_revision: u64,
    pub static_collision_revision: u64,
    pub rebase_revision: u64,
}
pub type NativeSampleVoxelDirectLighting = unsafe extern "C" fn(
    *mut c_void,
    *const NativeVoxelLightSampleRequest,
    *mut NativeVoxelLightSample,
    *mut NativeOperationErrorReceipt,
) -> i32;
