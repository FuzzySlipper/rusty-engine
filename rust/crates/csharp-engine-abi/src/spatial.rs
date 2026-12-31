use crate::*;
/// Opaque domain handles reserve typed direct service families without a
/// universal identity/capability table. Phase A needs the UI stream handle.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeSpatialSessionHandle {
    pub value: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NativeSpatialSessionConfig {
    pub collision_voxel_size: f64,
    pub collision_chunk_size: u32,
    /// The surface mode of every voxel material without its own surface
    /// (Voxel.ConfigureMaterialSurfaces). A reconstructed mode also makes
    /// collision follow the drawn surface.
    pub voxel_surface_mode: NativeVoxelSurfaceMode,
}

/// How voxels are drawn: cube faces, or a surface reconstructed from the
/// voxels (and their densities). The Engine retains the chosen modes through
/// later voxel edits, residency changes, and origin rebases.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeVoxelSurfaceMode {
    #[default]
    GreedyCubes = 0,
    MarchingCubes = 1,
    DualContouring = 2,
}

/// How a reconstructed material places each surface cell's vertex. Where
/// materials meet in one cell the sharper placement wins (Smooth, Sharp,
/// Blocky, then cube materials).
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeVertexPlacement {
    /// Minimizes the error to the crossings' planes: keeps corners and edges.
    #[default]
    Sharp = 0,
    /// The mean of the crossings: rounded, blob-like surfaces.
    Smooth = 1,
    /// Blocks on the voxel grid: crossings sit on voxel faces and normals snap
    /// to the axes, so a cube of material meshes as a cube.
    Blocky = 2,
}

/// The character of one material's reconstructed surface.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NativeSurfaceCharacter {
    pub placement: NativeVertexPlacement,
    /// Faces bending further than this from their vertex's normal shade flat;
    /// 0 shades every facet flat, 180 everything smooth.
    pub crease_angle_degrees: f32,
    /// Deterministic per-cell vertex displacement, 0 to 0.5 of a cell.
    pub roughness: f32,
}

/// Named source of a spatial query result. `None` is a miss, while the other
/// values identify the Engine-owned projection that produced the fact.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NativeSpatialHitKind {
    #[default]
    None = 0,
    Voxel = 1,
    StaticMesh = 2,
    Entity = 3,
}

/// Stable face vocabulary used by voxel raycasts and picking.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NativeSpatialFace {
    #[default]
    None = 0,
    PosX = 1,
    NegX = 2,
    PosY = 3,
    NegY = 4,
    PosZ = 5,
    NegZ = 6,
}

/// Trigger geometry is an explicit owner policy; the default keeps the
/// existing active-collision behavior while bounds-only sensors remain
/// available for products that do not want a trigger to be a solid obstacle.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NativeSpatialTriggerGeometry {
    #[default]
    ActiveCollision = 0,
    EntityBounds = 1,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NativeSpatialTriggerCause {
    #[default]
    Scheduled = 0,
    Spawn = 1,
    Movement = 2,
    Teleport = 3,
    ActivationChanged = 4,
    LifecycleChanged = 5,
    Restore = 6,
}

/// A bounded caller-owned entity collider. `min` and `max` are world-space
/// AABB endpoints. Group/mask are optional product filtering facts: zero on
/// either side means the ordinary unfiltered path.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSpatialEntityCollider {
    pub entity: u64,
    pub min: NativeVec3,
    pub max: NativeVec3,
    pub collision_group: u32,
    pub collision_mask: u32,
    pub enabled: bool,
    pub static_collider: bool,
    pub trigger: bool,
}

/// A query-level collision filter. The Engine applies the same symmetric
/// group/mask rule to caller-owned entity records; zero preserves all records.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSpatialQueryFilter {
    pub collision_group: u32,
    pub collision_mask: u32,
}

/// One bounded result fact shared by ray, segment, capsule, and overlap
/// operations. A miss has `kind == None`; voxel coordinates and face are only
/// meaningful for voxel hits, while IDs distinguish static meshes/entities.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSpatialHit {
    pub present: bool,
    pub kind: NativeSpatialHitKind,
    pub entity: u64,
    pub instance: u64,
    pub asset: u64,
    pub voxel_x: i64,
    pub voxel_y: i64,
    pub voxel_z: i64,
    pub face: NativeSpatialFace,
    pub point: NativeVec3,
    pub normal: NativeVec3,
    pub distance: f64,
    pub time_of_impact: f64,
    pub penetration_depth: f64,
    pub start_solid: bool,
    pub converged: bool,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSpatialProjectionReadout {
    pub source_revision: u64,
    pub collision_revision: u64,
    pub projection_version: u64,
    pub resident_chunk_count: u64,
    pub collider_chunk_count: u64,
    pub static_mesh_revision: u64,
    pub static_mesh_asset_count: u64,
    pub static_mesh_instance_count: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSpatialQueryReceipt {
    pub present: bool,
    pub blocked: bool,
    pub overlaps: u32,
    pub projection_version: u64,
    pub source_revision: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpatialProjectionReadRequest {
    pub session: NativeSpatialSessionHandle,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpatialContainsPointRequest {
    pub session: NativeSpatialSessionHandle,
    pub point: NativeVec3,
}

/// Shared combined ray request. Entity records, ignored IDs, and hitbox
/// overrides are borrowed only for the duration of the call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpatialRaycastRequest {
    pub session: NativeSpatialSessionHandle,
    pub origin: NativeVec3,
    pub direction: NativeVec3,
    pub max_distance: f64,
    pub filter: NativeSpatialQueryFilter,
    pub entities: *const NativeSpatialEntityCollider,
    pub entities_len: usize,
    pub ignored_entities: *const u64,
    pub ignored_entities_len: usize,
    pub hitbox_overrides: *const NativeSpatialEntityCollider,
    pub hitbox_overrides_len: usize,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpatialSegmentCastRequest {
    pub session: NativeSpatialSessionHandle,
    pub start: NativeVec3,
    pub end: NativeVec3,
    pub filter: NativeSpatialQueryFilter,
    pub entities: *const NativeSpatialEntityCollider,
    pub entities_len: usize,
    pub ignored_entities: *const u64,
    pub ignored_entities_len: usize,
    pub hitbox_overrides: *const NativeSpatialEntityCollider,
    pub hitbox_overrides_len: usize,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpatialAabbQueryRequest {
    pub session: NativeSpatialSessionHandle,
    pub min: NativeVec3,
    pub max: NativeVec3,
    pub translation: NativeVec3,
    pub filter: NativeSpatialQueryFilter,
    pub entities: *const NativeSpatialEntityCollider,
    pub entities_len: usize,
    pub ignored_entities: *const u64,
    pub ignored_entities_len: usize,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpatialCapsuleQueryRequest {
    pub session: NativeSpatialSessionHandle,
    pub center: NativeVec3,
    pub half_height: f64,
    pub radius: f64,
    pub translation: NativeVec3,
    pub contact_skin: f64,
    pub filter: NativeSpatialQueryFilter,
    pub entities: *const NativeSpatialEntityCollider,
    pub entities_len: usize,
    pub ignored_entities: *const u64,
    pub ignored_entities_len: usize,
}

/// Picks the first voxel a ray meets in the session's current collision.
/// Only voxels are cast against; a ray that meets none returns an absent hit.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpatialPickRequest {
    pub session: NativeSpatialSessionHandle,
    pub origin: NativeVec3,
    pub direction: NativeVec3,
    pub max_distance: f64,
}

/// One trigger registration keeps scope and an optional single tag as direct
/// UTF-8 values. Products that need richer tag sets can register multiple
/// named trigger entities; the spatial owner remains responsible for overlap
/// truth and event ordering.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpatialTriggerRegisterRequest {
    pub session: NativeSpatialSessionHandle,
    pub trigger: u64,
    pub scope: NativeUtf8Slice,
    pub tag: NativeUtf8Slice,
    pub geometry: NativeSpatialTriggerGeometry,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpatialTriggerReconcileRequest {
    pub session: NativeSpatialSessionHandle,
    pub tick: u64,
    pub cause: NativeSpatialTriggerCause,
    pub entities: *const NativeSpatialEntityCollider,
    pub entities_len: usize,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpatialTriggerSetActiveRequest {
    pub session: NativeSpatialSessionHandle,
    pub trigger: u64,
    pub active: bool,
    pub tick: u64,
}

/// One enter or exit edge between a trigger and a subject.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSpatialTriggerFact {
    pub enter: bool,
    pub trigger: u64,
    pub subject: u64,
    pub tick: u64,
    pub cause: NativeSpatialTriggerCause,
}

/// Borrowed result of one activation change. `facts` holds the exit edges of
/// a deactivation, points into Spatial bridge storage and stays valid until
/// the next call on the same context; the generated managed binding copies
/// it before returning.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpatialTriggerLifecycleResult {
    pub facts: *const NativeSpatialTriggerFact,
    pub facts_len: usize,
    pub trigger: u64,
    pub active: bool,
    pub removed_overlap_count: u32,
}

/// Replaces the active-trigger and current-overlap baseline after product
/// restore. The borrowed active IDs are the complete desired active set among
/// the session's registered definitions. No enter or exit facts are emitted.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpatialTriggerRestoreRequest {
    pub session: NativeSpatialSessionHandle,
    pub active_triggers: *const u64,
    pub active_triggers_len: usize,
    pub entities: *const NativeSpatialEntityCollider,
    pub entities_len: usize,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSpatialTriggerRestoreReceipt {
    pub registered_count: u32,
    pub active_count: u32,
    pub active_overlap_count: u32,
    pub diagnostic_count: u32,
}

/// Borrowed result of one reconcile: the enter and exit edges it produced.
/// `facts` points into Spatial bridge storage and stays valid until the next
/// call on the same context.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpatialTriggerReconcileResult {
    pub facts: *const NativeSpatialTriggerFact,
    pub facts_len: usize,
    pub tick: u64,
    pub cause: NativeSpatialTriggerCause,
    pub continued_count: u32,
    pub active_overlap_count: u32,
    pub diagnostic_count: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpatialTriggerReadRequest {
    pub session: NativeSpatialSessionHandle,
    pub trigger: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSpatialTriggerOverlapSubject {
    pub subject: u64,
}

/// Borrowed readout of one trigger: its active flag and every current
/// overlap subject. `subjects` points into Spatial bridge storage and stays
/// valid until the next call on the same context.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpatialTriggerReadResult {
    pub subjects: *const NativeSpatialTriggerOverlapSubject,
    pub subjects_len: usize,
    pub trigger: u64,
    pub active: bool,
}

/// Which registered triggers contain each of several world points. A
/// trigger's geometry is its collider row from the session's last trigger
/// reconcile or restore, sensed under the same rule (one sensing from active
/// collision needs it enabled); an inactive trigger contains nothing, and a
/// point on a face is outside, as a touching subject is. The points need not
/// be registered subjects, and the answer does not depend on the overlap
/// list.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpatialTriggerPointQueryRequest {
    pub session: NativeSpatialSessionHandle,
    pub points: *const NativeVec3,
    pub points_len: usize,
}

/// One point inside one trigger: the point's index in the request and the
/// trigger's id.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSpatialTriggerPointHit {
    pub point: u32,
    pub trigger: u64,
}

/// Borrowed result of one point query: every containment, in point then
/// trigger id order. `hits` points into Spatial bridge storage and stays
/// valid until the next call on the same context.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpatialTriggerPointQueryResult {
    pub hits: *const NativeSpatialTriggerPointHit,
    pub hits_len: usize,
    pub points: u32,
}

/// The kind of a contact query shape or a posed entity part.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NativeSpatialShapeKind {
    #[default]
    Box = 0,
    Capsule = 1,
    Sphere = 2,
    Segment = 3,
}

/// A shape in its own frame. A `Box` is centred on `center` with
/// `half_extents`; a `Capsule` runs from `a` to `b` with `radius`; a
/// `Sphere` is centred on `center` with `radius`; a `Segment` runs from `a`
/// to `b`. Fields another kind reads are ignored.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSpatialShape {
    pub kind: NativeSpatialShapeKind,
    pub center: NativeVec3,
    pub half_extents: NativeVec3,
    pub a: NativeVec3,
    pub b: NativeVec3,
    pub radius: f64,
}

/// Where a shape's frame stands in the world. An all-zero rotation is the
/// identity.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSpatialPose {
    pub translation: NativeVec3,
    pub rotation: NativeQuat,
}

/// One caller-posed part of an entity for contact queries: an oriented box,
/// capsule, sphere or segment in the world, the caller's `part` id (a bone or
/// hit group) and the entity `holder` holding it (zero when none: a weapon or
/// shield names the character holding it). Group/mask filter as an entity
/// collider's do; a disabled part is left out. An ignored entity also
/// ignores the parts it holds.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSpatialEntityPart {
    pub entity: u64,
    pub part: u32,
    pub holder: u64,
    pub shape: NativeSpatialShape,
    pub pose: NativeSpatialPose,
    pub collision_group: u32,
    pub collision_mask: u32,
    pub enabled: bool,
}

/// A contact query: `shape` placed at `start` (an overlap) or moving from
/// `start` to `end` (a sweep), its `pivot` (in the shape's frame) travelling
/// in a straight line while the shape turns about it by the shortest
/// rotation between the two poses. Entity colliders answer as boxes with
/// part 0; trigger colliders are left out unless `include_triggers`, and
/// disabled ones always. The world (voxels and static meshes) answers
/// unless `exclude_world`. `max_contacts` keeps that many contacts, in
/// order; zero keeps every one. Borrowed inputs live only for the call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpatialContactQueryRequest {
    pub session: NativeSpatialSessionHandle,
    pub shape: NativeSpatialShape,
    pub start: NativeSpatialPose,
    pub end: NativeSpatialPose,
    pub pivot: NativeVec3,
    pub filter: NativeSpatialQueryFilter,
    pub entities: *const NativeSpatialEntityCollider,
    pub entities_len: usize,
    pub parts: *const NativeSpatialEntityPart,
    pub parts_len: usize,
    pub ignored_entities: *const u64,
    pub ignored_entities_len: usize,
    pub include_triggers: bool,
    pub exclude_world: bool,
    pub max_contacts: u32,
}

/// One contact: what was touched (`kind`; entity, part and holder for an
/// entity, instance/asset/geometry hash for a static mesh), the point on its
/// surface and that surface's outward normal in world space, where along a
/// sweep it begins (`fraction`, 0 for an overlap), how deep an overlap (or a
/// sweep's starting overlap) is, and whether the sweep started inside it.
/// The normal is zero for an overlap too deep to measure one.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSpatialContact {
    pub kind: NativeSpatialHitKind,
    pub entity: u64,
    pub part: u32,
    pub holder: u64,
    pub instance: u64,
    pub asset: u64,
    pub point: NativeVec3,
    pub normal: NativeVec3,
    pub fraction: f64,
    pub penetration_depth: f64,
    pub start_solid: bool,
}

/// Borrowed contacts of one query, ordered by fraction, then the world
/// (voxels, then static meshes by instance) before entities, then entity and
/// part. Each target answers once: voxels as one contact (the deepest, or
/// earliest), each static-mesh instance and entity part as one.
/// `world_contact` is true when the world answered, before any truncation;
/// `truncated` when `max_contacts` left contacts out. `contacts` points into
/// Spatial bridge storage until the next call on the same context.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpatialContactResult {
    pub contacts: *const NativeSpatialContact,
    pub contacts_len: usize,
    pub world_contact: bool,
    pub truncated: bool,
    pub projection_version: u64,
    pub source_revision: u64,
}

/// A diagnostic readout of the session's resident collision in a world box,
/// `min` to `max` (corners in either order), in the frame `CastRay` uses:
/// the voxel chunks' reconstructed surface triangles and collision cuboids,
/// and the static-mesh instances' placed triangles. `max_parts` keeps that
/// many triangles and boxes together; zero keeps every one. It reads only
/// what is resident and changes nothing.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpatialCollisionGeometryRequest {
    pub session: NativeSpatialSessionHandle,
    pub min: NativeVec3,
    pub max: NativeVec3,
    pub max_parts: u32,
}

/// One collision triangle in world space, vertices in their stored winding.
/// `kind` is `Voxel`, with the chunk's address, or `StaticMesh`, with the
/// instance, its asset and geometry hash; the other source fields are zero.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSpatialCollisionTriangle {
    pub kind: NativeSpatialHitKind,
    pub chunk_x: i64,
    pub chunk_y: i64,
    pub chunk_z: i64,
    pub instance: u64,
    pub asset: u64,
    pub a: NativeVec3,
    pub b: NativeVec3,
    pub c: NativeVec3,
}

/// One voxel chunk's collision cuboid, as its world-space corners.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSpatialCollisionBox {
    pub chunk_x: i64,
    pub chunk_y: i64,
    pub chunk_z: i64,
    pub min: NativeVec3,
    pub max: NativeVec3,
}

/// The parts whose bounds meet the box, unclipped. The colliders (voxel
/// chunks and static-mesh instances) whose bounds meet it come nearest its
/// centre first; a chunk gives its surface triangles, then its cuboids, each
/// in its own order. `max_parts` keeps the first so many in that order and
/// sets `truncated`. `triangles` and `boxes` point into Spatial bridge
/// storage until the next call on the same context.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpatialCollisionGeometryResult {
    pub triangles: *const NativeSpatialCollisionTriangle,
    pub triangles_len: usize,
    pub boxes: *const NativeSpatialCollisionBox,
    pub boxes_len: usize,
    pub truncated: bool,
    pub projection_version: u64,
    pub source_revision: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeMeshResourceReference {
    /// Zero preserves the borrowed raw-range collision input path.
    pub value: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeStaticMeshAsset {
    pub id: u64,
    /// A live inline Graphics mesh copied into Spatial during this call.
    pub mesh_resource: NativeMeshResourceReference,
    pub first_vertex: u32,
    pub vertex_count: u32,
    pub first_triangle: u32,
    pub triangle_count: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeTriangle {
    pub a: u32,
    pub b: u32,
    pub c: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeStaticMeshInstance {
    pub id: u64,
    pub asset: u64,
    pub transform: NativeTransform,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCollisionReplaceRequest {
    pub session: NativeSpatialSessionHandle,
    pub assets: *const NativeStaticMeshAsset,
    pub assets_len: usize,
    pub vertices: *const NativeVec3,
    pub vertices_len: usize,
    pub triangles: *const NativeTriangle,
    pub triangles_len: usize,
    pub instances: *const NativeStaticMeshInstance,
    pub instances_len: usize,
}

/// Atomically removes and upserts selected static collision identities. Geometry
/// is copied into the Spatial owner. Unmentioned assets/instances remain resident.
/// Instance transforms are in the session's current local origin frame.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCollisionResidencyRequest {
    pub session: NativeSpatialSessionHandle,
    pub assets: *const NativeStaticMeshAsset,
    pub assets_len: usize,
    pub vertices: *const NativeVec3,
    pub vertices_len: usize,
    pub triangles: *const NativeTriangle,
    pub triangles_len: usize,
    pub instances: *const NativeStaticMeshInstance,
    pub instances_len: usize,
    pub removed_assets: *const u64,
    pub removed_assets_len: usize,
    pub removed_instances: *const u64,
    pub removed_instances_len: usize,
    /// Copy the batch now and validate, bake and install it off the update:
    /// batches bake in the order they were made, one at a time, and each
    /// installs at the start of the first Engine call into the product after
    /// it is baked. A change to the session that is not deferred installs
    /// them first, waiting. The receipt names the batch;
    /// `ReadCollisionResidency` says when it is live and how far it is.
    pub deferred: bool,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCollisionReplaceReceipt {
    pub revision_before: u64,
    pub revision_after: u64,
    pub asset_count: u64,
    pub instance_count: u64,
    pub projection_hash: u64,
    /// A deferred batch's number, live once the session's readout reaches it
    /// (`NativeCollisionResidencyReadout::completed_batch`); 0 when the
    /// change applied before the call returned, as the counts above show.
    pub deferred_batch: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeCollisionResidencyReadRequest {
    pub session: NativeSpatialSessionHandle,
}

/// How far a session's deferred static collision and spatial content batches
/// are.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeCollisionResidencyReadout {
    /// The last deferred batch installed or refused: every batch numbered up
    /// to it is done.
    pub completed_batch: u64,
    /// Batches made and not yet done.
    pub pending_batches: u32,
    /// Instances the batch now baking has baked, of those it bakes (0 of 0
    /// while it validates its assets).
    pub baked_instances: u64,
    pub planned_instances: u64,
    /// Navigation cells the spatial content batch now admitting has taken
    /// out of and put into the composition, of those it changes; its
    /// navigation is built after the last. 0 of 0 for a collision batch.
    pub composed_cells: u64,
    pub planned_cells: u64,
    /// Deferred batches refused when they were validated or installed; the
    /// host log names why. A refused batch changes nothing.
    pub refused_batches: u64,
    /// The latest refused batch's number, 0 before any.
    pub last_refused_batch: u64,
    /// The static collision revision live now.
    pub static_collision_revision: u64,
}

/// One spatial content artifact placed beside the session's others, under a
/// stable product identity. It turns `quarter_turns` times 90 degrees about +Y
/// around its own origin (a quarter turn takes +X to -Z; four is a full turn),
/// then moves by whole navigation cells from the session's navigation grid
/// (columns along x, levels of the artifact's level quantum along y, rows
/// along z), followed by the finite continuous `translation` in world units.
/// Rotation is about the artifact origin; the continuous translation is
/// applied after the integer placement and rotation.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpatialContentArtifactInstance {
    pub id: u64,
    pub content: NativeContentReferenceHandle,
    pub column_offset: i64,
    pub level_offset: i64,
    pub row_offset: i64,
    pub quarter_turns: u32,
    pub translation: NativeVec3,
}

/// Admits and removes placed spatial artifacts in one session: their
/// collision joins the session's static collision, and planar navigation
/// becomes the union of the base artifact's cells and every placed one's.
/// Removals apply first, so one request can replace an identity. The
/// content references are borrowed for this call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpatialContentArtifactResidencyRequest {
    pub session: NativeSpatialSessionHandle,
    pub admitted: *const NativeSpatialContentArtifactInstance,
    pub admitted_len: usize,
    pub removed: *const u64,
    pub removed_len: usize,
    pub navigation_grid_id: u64,
    pub navigation_chunk_size: u32,
    pub navigation_max_step_cells: u32,
    /// Read the references now and admit the change off the update: an
    /// Engine worker parses the artifacts, bakes their collision and composes
    /// the navigation. It is a batch in the session's deferred collision
    /// residency order, installed at the start of the first Engine call into
    /// the product after it is done; `ReadCollisionResidency` says when.
    pub deferred: bool,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeSpatialContentArtifactResidencyReceipt {
    pub collision_revision_before: u64,
    pub collision_revision_after: u64,
    pub navigation_revision: u64,
    /// Placed artifacts now resident, not counting the base.
    pub instance_count: u64,
    pub navigation_cell_count: u64,
    pub collision_projection_hash: u64,
    pub navigation_projection_hash: u64,
    /// A deferred change's batch number, live once the session's
    /// `NativeCollisionResidencyReadout::completed_batch` reaches it; 0 when
    /// it applied before the call returned. A deferred receipt's revisions,
    /// counts and hashes are those live when the call returned.
    pub deferred_batch: u64,
}

/// Replaces retained collision and planar navigation from one immutable
/// Engine-admitted spatial artifact. The content reference is borrowed for
/// this call; the resulting Spatial state retains copied mechanism facts and
/// immutable source identity only.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpatialContentArtifactReplaceRequest {
    pub session: NativeSpatialSessionHandle,
    pub content: NativeContentReferenceHandle,
    pub navigation_grid_id: u64,
    pub navigation_chunk_size: u32,
    pub navigation_max_step_cells: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeSpatialContentArtifactReplaceReceipt {
    /// Non-owning identity of the Content reference used for this admission.
    /// The original managed `ContentReference` retains sole disposal ownership.
    pub content_reference_value: u64,
    pub collision_revision_before: u64,
    pub collision_revision_after: u64,
    pub navigation_revision: u64,
    pub collision_vertex_count: u64,
    pub collision_triangle_count: u64,
    pub navigation_cell_count: u64,
    pub collision_projection_hash: u64,
    pub navigation_projection_hash: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpatialContentArtifactReadRequest {
    pub session: NativeSpatialSessionHandle,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeSpatialContentArtifactReadout {
    pub present: bool,
    /// Non-owning identity of the Content reference used for this admission.
    pub content_reference_value: u64,
    pub collision_revision: u64,
    pub navigation_revision: u64,
    pub collision_vertex_count: u64,
    pub collision_triangle_count: u64,
    pub navigation_cell_count: u64,
    pub collision_projection_hash: u64,
    pub navigation_projection_hash: u64,
}

/// Where a step leads from a cell of a planar grid.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NativeNavigationSteps {
    /// To the four cells beside it, along X and Z.
    #[default]
    Straight = 0,
    /// Also to the four across its corners, where both cells beside that
    /// corner are open. A weighted path pays 1.41 times the cost of the cell a
    /// diagonal step enters, rounded down.
    Diagonal = 1,
    /// Only along the request's `Edges`; without any, no cell leads to
    /// another.
    Edges = 2,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativePlanarNavConfig {
    pub grid_id: u64,
    pub cell_size: f64,
    pub chunk_size: u32,
    /// How many levels up or down a step leads. `NavigationSteps.Edges` takes
    /// it from each edge instead.
    pub max_step_cells: u32,
    /// Where a step leads: `Straight` by default.
    pub steps: NativeNavigationSteps,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativePlanarNavCell {
    pub x: i64,
    pub y: i64,
    pub z: i64,
}

/// One way from a cell to another, for `NavigationSteps.Edges`. It leads one
/// way: a step that can be taken back has a second edge.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeNavigationEdge {
    pub from: NativePlanarNavCell,
    /// A cell beside `from`, across its corner, above or below it, or any
    /// distance away, such as the far side of a bridge. One beside it or across its corner lies at
    /// most 255 levels up or down.
    pub to: NativePlanarNavCell,
    /// What a weighted path pays for the edge beyond the cost of the cell it
    /// enters, which for an edge across a corner is 1.41 times that cost.
    pub extra_cost: u64,
}

/// Lays a planar grid of the product's own cells under its `GridId`. Grids
/// under other ids stay. The records are borrowed only for this call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeNavigationReplaceRequest {
    pub session: NativeSpatialSessionHandle,
    pub config: NativePlanarNavConfig,
    pub cells: *const NativePlanarNavCell,
    pub cells_len: usize,
    /// The ways between the cells, read where the configuration's `Steps` is
    /// `Edges`. One from or to a cell that is not in `Cells` leads nowhere.
    pub edges: *const NativeNavigationEdge,
    pub edges_len: usize,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeNavigationReplaceReceipt {
    pub walkable_cell_count: u64,
    pub projection_hash: u64,
    pub navigation_revision: u64,
}

/// One purpose-neutral traversal rule. `allowed == false` prevents entry;
/// omitted cells remain allowed with traversal cost one. A cost is at least
/// one, which the planar A* estimate relies on; a rule for a cell the
/// projection does not walk is kept and never read.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeNavigationTraversalCell {
    pub cell: NativePlanarNavCell,
    pub allowed: bool,
    pub traversal_cost: u64,
}

/// Replaces the rules for cells of a planar grid as it is laid now: whichever
/// is laid under its id after it begins without any. What is to outlast that is
/// an area. The records are borrowed only for this call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeNavigationTraversalReplaceRequest {
    pub session: NativeSpatialSessionHandle,
    pub cells: *const NativeNavigationTraversalCell,
    pub cells_len: usize,
    /// The grid to read; 0 is the one published last.
    pub grid_id: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeNavigationTraversalReplaceReceipt {
    pub traversal_cell_count: u64,
    pub navigation_revision: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeNavigationTraversalClearRequest {
    pub session: NativeSpatialSessionHandle,
    /// The grid to read; 0 is the one published last.
    pub grid_id: u64,
}

/// What an area of a grid is to those who walk there.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NativeNavigationAreaKind {
    /// Nobody walks in it. It takes every column it reaches into, however thin
    /// it is, where feet stand between its bottom and its top; one it only
    /// touches, by less than a centimetre, it leaves.
    #[default]
    Closed = 0,
    /// It takes the same cells, and they count for `traversal_cost`.
    Dear = 1,
    /// It closes what collision of its shape would: the cells where the body
    /// the grid was derived for would touch it wherever it stood there, and the
    /// steps between two open cells that would go through it. A body steps over
    /// one no higher than its step. On a grid that was not derived from
    /// collision, which knows no body, it closes what a closed one does.
    Solid = 2,
}

/// A box in the session's frame that is closed, solid or dear to walk in: a
/// square under fire, a door that is shut.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeNavigationArea {
    /// The product's own number, to change it or take it away by.
    pub id: u64,
    pub min: NativeVec3,
    pub max: NativeVec3,
    /// Radians the box is turned about the vertical through its middle, from +z
    /// towards +x as a rotation about +y is; 0 lies along the axes.
    pub turn: f32,
    pub kind: NativeNavigationAreaKind,
    /// What a cell in a dear one counts for, against 1 for any other.
    pub traversal_cost: u64,
}

/// Sets areas of a planar grid, and takes others away. They belong to the
/// grid's id: they count at once on the grid that is there and on each one laid
/// under that id later, deferred or not, until they are taken away or
/// `ClearNavigation` drops the grid, and they go along when the world's origin
/// moves. Where areas and listed cells meet, closed wins and else the highest
/// cost.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeNavigationAreasRequest {
    pub session: NativeSpatialSessionHandle,
    pub areas: *const NativeNavigationArea,
    pub areas_len: usize,
    pub removed: *const u64,
    pub removed_len: usize,
    /// The grid they lie on, which need not be there yet; 0 is the one
    /// published last.
    pub grid_id: u64,
}

/// A box in the session's frame, turned about the vertical through its middle:
/// the leaf of a door.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSpatialBox {
    /// The product's own number.
    pub id: u64,
    pub min: NativeVec3,
    pub max: NativeVec3,
    /// Radians from +z towards +x, as a rotation about +y is; 0 lies along the
    /// axes.
    pub turn: f32,
}

/// Makes boxes solid for sound, each new or in the place of the one with its
/// number, and takes others away. What is heard goes round them or is muffled
/// by them, however thin they are; nothing else meets them. They stay until
/// they are taken away or the session goes, and go along when the world's
/// origin moves.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSoundSolidsRequest {
    pub session: NativeSpatialSessionHandle,
    pub solids: *const NativeSpatialBox,
    pub solids_len: usize,
    pub removed: *const u64,
    pub removed_len: usize,
}

/// Where light falls, in the session's frame.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSpatialLightPoint {
    pub position: NativeVec3,
    /// The way the surface there faces; zero counts light from every side.
    pub normal: NativeVec3,
}

/// Samples the direct light on points in the session's frame, in which
/// unparented Graphics lights lie as well. A light that asks for shadows is kept
/// off by the session's collision and by `blockers`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpatialLightRequest {
    pub session: NativeSpatialSessionHandle,
    pub points: *const NativeSpatialLightPoint,
    pub points_len: usize,
    pub lights: *const NativeLightDescriptor,
    pub lights_len: usize,
    /// Boxes for this call alone, such as doors that are shut.
    pub blockers: *const NativeSpatialBox,
    pub blockers_len: usize,
    /// Metres towards a directional light in which something may block it.
    pub directional_distance: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSpatialLightSample {
    pub irradiance: NativeVec3,
    pub luminance: f32,
    pub contributing_lights: u32,
    pub occluded_lights: u32,
}

/// One sample for each point, in their order, in Spatial bridge storage until
/// the next call on the same context.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpatialLightResult {
    pub samples: *const NativeSpatialLightSample,
    pub samples_len: usize,
}

/// One purpose-neutral traversal rule for volumetric navigation. Volumetric
/// occupancy is admitted dynamically by the query, and since that search
/// uses no distance estimate a cost may be zero.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeNavigationVolumetricTraversalCell {
    pub cell: NativePlanarNavCell,
    pub allowed: bool,
    pub traversal_cost: u64,
}

/// Replaces the retained traversal overlay for the session's voxel-derived
/// volumetric navigation source. Records are borrowed only for this call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeNavigationVolumetricTraversalReplaceRequest {
    pub session: NativeSpatialSessionHandle,
    pub cells: *const NativeNavigationVolumetricTraversalCell,
    pub cells_len: usize,
    /// The grid to read; 0 is the one published last.
    pub grid_id: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeNavigationVolumetricTraversalReplaceReceipt {
    pub traversal_cell_count: u64,
    pub volumetric_source_hash: u64,
    pub navigation_revision: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeNavigationVolumetricTraversalClearRequest {
    pub session: NativeSpatialSessionHandle,
    /// The grid to read; 0 is the one published last.
    pub grid_id: u64,
}

/// The admitted Engine-owned substrate for a navigation projection. Host cells
/// are already-walkable facts; voxel-derived projections remain derived by the
/// pathfinding owner from admitted solid voxels and agent dimensions.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NativeNavigationProjectionKind {
    #[default]
    None = 0,
    HostWalkableCells = 1,
    VoxelDerived = 2,
    CollisionDerived = 3,
    /// Places on floors, walls and ceilings for a surface crawler
    /// (`ReplaceSurfaceNavigation`); planar requests refuse it.
    CollisionSurface = 4,
}

/// Typed, non-exceptional navigation query outcomes. A query failure is an
/// ordinary Engine fact, not a product-defined error protocol.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NativeNavigationPathOutcome {
    #[default]
    Reached = 0,
    NoPath = 1,
    BudgetExhausted = 2,
    InvalidQueryBudget = 3,
    StartNotWalkable = 4,
    GoalNotWalkable = 5,
    StartNotTraversable = 6,
    GoalNotTraversable = 7,
    InvalidAgentVolume = 8,
    InvalidStep = 9,
    NonFinitePosition = 10,
    ProjectionUnavailable = 11,
    InvalidAgentHeight = 12,
    StartBlocked = 13,
    GoalBlocked = 14,
    CostOverflow = 15,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeNavigationVoxelReplaceRequest {
    pub session: NativeSpatialSessionHandle,
    pub config: NativePlanarNavConfig,
    pub agent_height_voxels: u32,
    pub require_solid_floor: bool,
    pub solid_cells: *const NativePlanarNavCell,
    pub solid_cells_len: usize,
}

/// Bounded agent policy for deriving a planar navigation projection from the
/// session's retained voxel and static-mesh collision authority. The default
/// configuration (`default_collision_navigation_config`) is a starting point
/// to vary one option at a time.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCollisionNavigationConfig {
    pub grid_id: u64,
    pub cell_size: f64,
    pub chunk_size: u32,
    pub maximum_cells: u32,
    /// The body navigation stands and steps with, as the product's character
    /// controller uses it: shape radius, standing height and contact skin;
    /// surface maximum slope, maximum step height (metres up), minimum step
    /// width and floor snap; recovery tolerances.
    pub character: NativeCharacterControllerConfig,
    /// Farthest a one-way downward edge may fall, in metres.
    pub maximum_drop: f64,
    /// How many cell levels up or down a neighbouring support is searched
    /// for. The step height and drop decide which of those are edges; a
    /// neighbour beyond this reach is never considered.
    pub vertical_search_cells: u32,
    /// Surfaces sampled per X/Z column, top down; a deeper layer is unknown.
    pub supports_per_column: u32,
    /// Also connect diagonal neighbours. A diagonal is one path step, as an
    /// orthogonal neighbour is.
    pub diagonal_neighbors: bool,
    /// How far a query point may lie above a support and still stand on it.
    pub snap_above: f64,
    /// How far a query point may lie below a support and still stand on it.
    pub snap_below: f64,
    /// How far beyond the footprint of the cell containing a query point a
    /// support may be taken from; zero keeps the containing cell only.
    pub snap_across: f64,
    /// Also connect a neighbour too high to step onto when the character's
    /// own standing jump (`character.vertical.jump_speed` and `gravity`,
    /// moving across with the controller's air acceleration up to
    /// `character.air.maximum_speed`) clears it.
    pub jump_ledges: bool,
    /// Also connect supports straight across a gap of up to this many cells,
    /// along X or Z or, with `diagonal_neighbors`, diagonally, with no
    /// support near the jump's height, when the same jump carries there;
    /// zero for none.
    pub jump_gap_cells: u32,
    /// What a weighted path pays for a jump edge beyond its destination
    /// cell's cost, so a planner can prefer walking.
    pub jump_cost: u32,
    /// How high a level of cells is, in metres: a support's `Y` is its height
    /// over this, rounded down, and `vertical_search_cells` counts levels.
    /// Zero for `cell_size`. Two floors over one another that are less than a
    /// level apart can fall in one cell, and the lower is then left out, so
    /// cells wider than a bridge is high need lower levels.
    pub level_height: f64,
}

/// How a path reaches one of its cells from the one before.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NativeNavigationPathEdge {
    pub kind: NativeNavigationEdgeKind,
}

/// How a path reaches one of its cells from the one before.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NativeNavigationEdgeKind {
    /// Walking, stepping up or down within the step height, or along a slope;
    /// also the path's first cell.
    #[default]
    Walk = 0,
    /// Falling to a support lower than the step height.
    Drop = 1,
    /// The character's jump, up a ledge or across a gap.
    Jump = 2,
}

/// Why one surface a collision-navigation column sampled is or is not a
/// support.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NativeCollisionNavigationSampleOutcome {
    #[default]
    Support = 0,
    /// Steeper than the character's maximum slope.
    TooSteep = 1,
    /// The standing capsule overlaps collision; the overlap source says what.
    CapsuleOverlap = 2,
    /// A higher support already holds this cell.
    SameCell = 3,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCollisionNavigationSample {
    pub outcome: NativeCollisionNavigationSampleOutcome,
    pub hit_kind: NativeSpatialHitKind,
    pub surface_y: f64,
    pub normal_y: f64,
    /// Where the capsule's feet stand: above the surface on a slope.
    pub standing_y: f64,
    pub cell: NativePlanarNavCell,
    /// For `CapsuleOverlap`: what the capsule overlaps (a voxel collision
    /// chunk or a static-mesh instance) and the deepest contact point.
    pub overlap_kind: NativeCharacterCollisionSourceKind,
    pub overlap_instance: u64,
    pub overlap_asset: u64,
    pub overlap_chunk_x: i64,
    pub overlap_chunk_y: i64,
    pub overlap_chunk_z: i64,
    pub overlap_point: NativeVec3,
    /// For `Support`: whether ways lead over the cell now, and what it counts
    /// for, by the cells listed and the areas set.
    pub allowed: bool,
    pub traversal_cost: u64,
    /// For `Support`: where a body's feet stand in the cell, in the session's
    /// local frame: across from the column's centre where it has to, and aside
    /// of a solid area that is set there.
    pub stand: NativeVec3,
}

/// One X/Z column of the session's collision-derived navigation, derived
/// again against current collision with the published policy and range.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCollisionNavigationColumnRequest {
    pub session: NativeSpatialSessionHandle,
    pub x: i64,
    pub z: i64,
    /// The grid to read; 0 is the one published last.
    pub grid_id: u64,
}

/// Borrowed until the next Spatial call. No samples means the column hit
/// nothing in the published vertical range.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCollisionNavigationColumnResult {
    pub samples: *const NativeCollisionNavigationSample,
    pub samples_len: usize,
    /// Sampling stopped at the per-column budget, not at the range's bottom.
    pub budget_exhausted: bool,
    pub navigation_revision: u64,
}

impl Default for NativeCollisionNavigationColumnResult {
    fn default() -> Self {
        Self {
            samples: std::ptr::null(),
            samples_len: 0,
            budget_exhausted: false,
            navigation_revision: 0,
        }
    }
}

/// Why a directed collision-navigation edge is or is not traversable.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NativeCollisionNavigationEdgeOutcome {
    #[default]
    Traversable = 0,
    FromNotSupport = 1,
    ToNotSupport = 2,
    /// Not a neighbour under the published neighbourhood and reach.
    NotNeighbor = 3,
    RiseOverStep = 4,
    DropOverMaximum = 5,
    StartOverlap = 6,
    EndOverlap = 7,
    /// A level or downward move is blocked at the start height, and neither a
    /// step nor a walk over ground within the maximum slope clears it.
    HorizontalSweepBlocked = 8,
    /// The fall onto the lower support is blocked.
    DescentBlocked = 9,
    /// The rise-forward-drop step manoeuvre found no landing on the target.
    StepManeuverFailed = 10,
    /// Too high to step onto, but the character's jump clears it.
    JumpTraversable = 11,
    /// Too high for the jump's peak.
    RiseOverJump = 12,
    /// The capsule cannot rise straight up to the jump's peak.
    JumpHeadroomBlocked = 13,
    /// The capsule meets collision along the jump's arc.
    JumpArcBlocked = 14,
    /// Farther than the jump carries at the maximum air speed.
    GapTooWide = 15,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCollisionNavigationEdgeRequest {
    pub session: NativeSpatialSessionHandle,
    pub from: NativePlanarNavCell,
    pub to: NativePlanarNavCell,
    /// The grid to read; 0 is the one published last.
    pub grid_id: u64,
}

/// The edge evaluated against current collision with the published policy;
/// `admitted` says whether the installed navigation holds it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCollisionNavigationEdgeReadout {
    pub outcome: NativeCollisionNavigationEdgeOutcome,
    pub admitted: bool,
    /// Whether areas and listed cells leave it open.
    pub allowed: bool,
    pub from_y: f64,
    pub to_y: f64,
    pub navigation_revision: u64,
}

/// Atomically replaces the grid `config.grid_id` names, leaving the session's
/// other collision-derived grids as they are, by sampling the coherent Engine
/// collision scene in the explicit finite world region.
/// The product supplies policy and bounds only; the derivation reads the
/// collision in the Engine. Collision triangles cross the ABI only as the
/// diagnostic copy `ReadCollisionGeometry` returns.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCollisionNavigationReplaceRequest {
    pub session: NativeSpatialSessionHandle,
    pub world_min: NativeVec3,
    pub world_max: NativeVec3,
    pub config: NativeCollisionNavigationConfig,
    /// Check the request now and derive the grid on an Engine worker from the
    /// session's collision as it is at the call, without waiting for deferred
    /// collision batches. The receipt says `Pending`; the grid installs at the
    /// start of the first Engine call into the product after it is derived,
    /// and until then the grid's previous publication, or none, answers.
    /// `ReadCollisionNavigation` says when it is installed. Disposing the
    /// session, replacing or clearing the grid, replacing every grid or a
    /// world-origin rebase drops a derivation still running. A deferred
    /// derivation derives every column, on one worker thread for every four
    /// cores the machine has (at least one).
    pub deferred: bool,
}

/// A collision-derived publication keeps the previous one's columns wherever
/// neither the box, the policy, the vertical range nor the collision there
/// changed; the counts show how many columns were derived and how many kept.
/// `edge_test_count` is the support-to-support edges tested with capsule
/// casts, and `derivation_microseconds` the time deriving and installing took,
/// for budgeting a republish. `component_count` is how many groups the cells
/// fall into with no edge between the groups in either direction: a query
/// across groups is `NoPath` without a search.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCollisionNavigationReplaceReceipt {
    pub walkable_cell_count: u64,
    pub projection_hash: u64,
    pub navigation_revision: u64,
    pub derived_column_count: u64,
    pub reused_column_count: u64,
    pub edge_test_count: u64,
    pub derivation_microseconds: u64,
    pub component_count: u64,
    /// A deferred request's derivation has started and every other field is
    /// 0; `ReadCollisionNavigation` reports the grid once it is installed.
    pub pending: bool,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeCollisionNavigationReadRequest {
    pub session: NativeSpatialSessionHandle,
    /// The grid id the replace request's configuration named.
    pub grid_id: u64,
}

/// A collision-derived grid's deferred derivation and its installed
/// publication.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCollisionNavigationReadout {
    /// A deferred derivation of the grid is running or waits to install.
    pub pending: bool,
    /// The grid's latest deferred derivation failed and changed nothing; the
    /// host log says why. A later publication of the grid clears it.
    pub refused: bool,
    /// The receipt of the grid's installed collision-derived publication,
    /// deferred or not; all 0 when the grid has none. A deferred one's
    /// `derivation_microseconds` is the worker's time.
    pub installed: NativeCollisionNavigationReplaceReceipt,
    /// The columns of the grid's box that collision changed in or within
    /// about a cell of since the grid was derived, or, while `pending`, since
    /// that derivation was asked for: what publishing the same box again
    /// would derive. All of them after a change that is not known to lie
    /// anywhere; 0 without a collision-derived grid.
    pub changed_column_count: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeCollisionNavigationChangesRequest {
    pub session: NativeSpatialSessionHandle,
    /// The publication whose columns the caller knows: the
    /// `navigation_revision` of its receipt.
    pub since_revision: u64,
    /// The grid to read; 0 is the one published last.
    pub grid_id: u64,
}

/// One X/Z column of a planar navigation grid.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeNavigationColumn {
    pub x: i64,
    pub z: i64,
}

/// The columns of a collision-derived grid to ask for again. Borrowed until
/// the next Spatial call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCollisionNavigationChangesResult {
    /// The columns that collision changed in or within about a cell of, and
    /// those that came into the grid's box or left it, each once. Their
    /// supports may be the same as before; those of every other column are.
    pub columns: *const NativeNavigationColumn,
    pub columns_len: usize,
    /// Every column may be different, and `columns` is empty: another
    /// publication came between, the world's origin moved, or the change is
    /// not known to lie anywhere.
    pub everything: bool,
    /// The publication they are the columns of; 0 where the grid has no
    /// collision-derived one.
    pub navigation_revision: u64,
}

impl Default for NativeCollisionNavigationChangesResult {
    fn default() -> Self {
        Self {
            columns: std::ptr::null(),
            columns_len: 0,
            everything: false,
            navigation_revision: 0,
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeNavigationProjectionReadRequest {
    pub session: NativeSpatialSessionHandle,
    /// The grid to read; 0 is the one published last.
    pub grid_id: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeNavigationProjectionReadout {
    pub present: bool,
    pub kind: NativeNavigationProjectionKind,
    pub walkable_cell_count: u64,
    pub projection_hash: u64,
    pub navigation_revision: u64,
    pub agent_height_voxels: u32,
    pub require_solid_floor: bool,
    pub max_step_cells: u32,
    pub traversal_cell_count: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeNavigationGridsRequest {
    pub session: NativeSpatialSessionHandle,
}

/// One navigation grid a session holds. The agent and what it covers are
/// collision-derived navigation's; other kinds leave them zero.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeNavigationGridInfo {
    pub grid_id: u64,
    pub kind: NativeNavigationProjectionKind,
    /// Requests naming no grid read this one.
    pub latest: bool,
    pub walkable_cell_count: u64,
    pub projection_hash: u64,
    pub navigation_revision: u64,
    pub cell_size: f64,
    pub agent_radius: f32,
    pub agent_height: f32,
    /// The columns it covers, inclusive.
    pub min_x: i64,
    pub max_x: i64,
    pub min_z: i64,
    pub max_z: i64,
}

/// Borrowed until the next Spatial call, lowest grid first.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeNavigationGridsResult {
    pub grids: *const NativeNavigationGridInfo,
    pub grids_len: usize,
}

impl Default for NativeNavigationGridsResult {
    fn default() -> Self {
        Self {
            grids: std::ptr::null(),
            grids_len: 0,
        }
    }
}

/// A bounded, full planar path request over one of the session's grids: the
/// fewest steps over what listed cells and areas leave open, whatever the open
/// ones cost.
/// `max_visited` bounds both the owner search and the retained indexed result.
/// `ignored_areas` is borrowed only for the duration of the call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeNavigationPathRequest {
    pub session: NativeSpatialSessionHandle,
    pub start: NativePlanarNavCell,
    pub goal: NativePlanarNavCell,
    pub max_visited: u32,
    /// The grid to read; 0 is the one published last.
    pub grid_id: u64,
    /// Numbers of `Dear` or `Closed` navigation areas on this grid that do not
    /// count for this search; empty leaves nothing out.
    pub ignored_areas: *const u64,
    pub ignored_areas_len: usize,
}

impl Default for NativeNavigationPathRequest {
    fn default() -> Self {
        Self {
            session: NativeSpatialSessionHandle::default(),
            start: NativePlanarNavCell::default(),
            goal: NativePlanarNavCell::default(),
            max_visited: 0,
            grid_id: 0,
            ignored_areas: std::ptr::null(),
            ignored_areas_len: 0,
        }
    }
}

/// Borrowed result of one path request. `path` lists the path cells from
/// start to goal, points into Spatial bridge storage and stays valid until
/// the next call on the same context; the generated managed binding copies
/// it before returning.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeNavigationPathResult {
    pub path: *const NativePlanarNavCell,
    pub path_len: usize,
    /// How each path cell is reached from the one before, borrowed like
    /// `path` and as long.
    pub edges: *const NativeNavigationPathEdge,
    pub edges_len: usize,
    pub outcome: NativeNavigationPathOutcome,
    pub kind: NativeNavigationProjectionKind,
    pub visited: u32,
    pub navigation_revision: u64,
    pub projection_hash: u64,
}

impl Default for NativeNavigationPathResult {
    fn default() -> Self {
        Self {
            path: std::ptr::null(),
            path_len: 0,
            edges: std::ptr::null(),
            edges_len: 0,
            outcome: Default::default(),
            kind: Default::default(),
            visited: 0,
            navigation_revision: 0,
            projection_hash: 0,
        }
    }
}

/// A bounded full planar minimum-cost path request over the session's
/// projection and retained traversal overlay. `ignored_areas` is borrowed only
/// for the duration of the call.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeNavigationWeightedPathRequest {
    pub session: NativeSpatialSessionHandle,
    pub start: NativePlanarNavCell,
    pub goal: NativePlanarNavCell,
    pub max_visited: u32,
    /// The grid to read; 0 is the one published last.
    pub grid_id: u64,
    /// Numbers of `Dear` or `Closed` navigation areas on this grid that do not
    /// count for this search; empty leaves nothing out.
    pub ignored_areas: *const u64,
    pub ignored_areas_len: usize,
}

impl Default for NativeNavigationWeightedPathRequest {
    fn default() -> Self {
        Self {
            session: NativeSpatialSessionHandle::default(),
            start: NativePlanarNavCell::default(),
            goal: NativePlanarNavCell::default(),
            max_visited: 0,
            grid_id: 0,
            ignored_areas: std::ptr::null(),
            ignored_areas_len: 0,
        }
    }
}

/// Borrowed result of one weighted planar path request; `path` is borrowed
/// like [`NativeNavigationPathResult::path`].
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeNavigationWeightedPathResult {
    pub path: *const NativePlanarNavCell,
    pub path_len: usize,
    /// How each path cell is reached from the one before, borrowed like
    /// `path` and as long.
    pub edges: *const NativeNavigationPathEdge,
    pub edges_len: usize,
    pub outcome: NativeNavigationPathOutcome,
    pub kind: NativeNavigationProjectionKind,
    pub visited: u32,
    pub total_traversal_cost: u64,
    pub navigation_revision: u64,
    pub projection_hash: u64,
}

impl Default for NativeNavigationWeightedPathResult {
    fn default() -> Self {
        Self {
            path: std::ptr::null(),
            path_len: 0,
            edges: std::ptr::null(),
            edges_len: 0,
            outcome: Default::default(),
            kind: Default::default(),
            visited: 0,
            total_traversal_cost: 0,
            navigation_revision: 0,
            projection_hash: 0,
        }
    }
}

/// A bounded full 3D minimum-cost path request over the session's retained
/// voxel-derived navigation source and volumetric traversal overlay.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeNavigationVolumetricWeightedPathRequest {
    pub session: NativeSpatialSessionHandle,
    pub start: NativePlanarNavCell,
    pub goal: NativePlanarNavCell,
    pub max_visited: u32,
    pub config: NativeNavigationVolumetricConfig,
    /// The grid to read; 0 is the one published last.
    pub grid_id: u64,
}

/// Borrowed result of one weighted volumetric path request; `path` is
/// borrowed like [`NativeNavigationPathResult::path`].
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeNavigationVolumetricWeightedPathResult {
    pub path: *const NativePlanarNavCell,
    pub path_len: usize,
    pub outcome: NativeNavigationPathOutcome,
    pub kind: NativeNavigationProjectionKind,
    pub visited: u32,
    pub total_traversal_cost: u64,
    pub navigation_revision: u64,
    pub volumetric_source_hash: u64,
}

impl Default for NativeNavigationVolumetricWeightedPathResult {
    fn default() -> Self {
        Self {
            path: std::ptr::null(),
            path_len: 0,
            outcome: Default::default(),
            kind: Default::default(),
            visited: 0,
            total_traversal_cost: 0,
            navigation_revision: 0,
            volumetric_source_hash: 0,
        }
    }
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NativeNavigationVolumetricNeighborSet {
    Planar4 = 0,
    #[default]
    Faces6 = 1,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NativeNavigationVolumetricVerticalPolicy {
    DisallowVertical = 0,
    #[default]
    AllowVertical = 1,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NativeNavigationVolumetricTraversalRule {
    #[default]
    EmptyCells = 0,
    SolidCells = 1,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeNavigationVolumetricConfig {
    pub size_x: u32,
    pub size_y: u32,
    pub size_z: u32,
    pub neighbor_set: NativeNavigationVolumetricNeighborSet,
    pub vertical_policy: NativeNavigationVolumetricVerticalPolicy,
    pub traversal_rule: NativeNavigationVolumetricTraversalRule,
}

/// A bounded full 3D path over a retained voxel-derived navigation source.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeNavigationVolumetricPathRequest {
    pub session: NativeSpatialSessionHandle,
    pub start: NativePlanarNavCell,
    pub goal: NativePlanarNavCell,
    pub max_visited: u32,
    pub config: NativeNavigationVolumetricConfig,
    /// The grid to read; 0 is the one published last.
    pub grid_id: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeNavigationClearRequest {
    pub session: NativeSpatialSessionHandle,
    /// The grid to clear; 0 clears every grid.
    pub grid_id: u64,
}

/// The continuity facts the C# product retains between Engine-owned proposal calls.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default)]
pub enum NativeCharacterStance {
    #[default]
    Standing = 0,
    Crouched = 1,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, Default)]
pub enum NativeCharacterSupportLifecycle {
    #[default]
    Active = 0,
    Disabled = 1,
    Destroyed = 2,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, Default)]
pub enum NativeCharacterContactKind {
    #[default]
    None = 0,
    Ground = 1,
    SteepSlope = 2,
    Wall = 3,
    Ceiling = 4,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, Default)]
pub enum NativeCharacterCollisionSourceKind {
    #[default]
    None = 0,
    VoxelChunk = 1,
    StaticMesh = 2,
    ActiveEntity = 3,
    /// A body of the Dynamics world the step was given.
    DynamicsBody = 4,
}

/// Bitwise summary of the finite controller block vocabulary. Every combined
/// value is named so Rust never needs to construct an invalid enum while C#
/// receives a normal flags-shaped enum rather than an untyped integer.
#[repr(u32)]
#[derive(Debug, Clone, Copy, Default)]
pub enum NativeCharacterBlockFlags {
    #[default]
    None = 0,
    Wall = 1,
    Ceiling = 2,
    WallCeiling = 3,
    SteepSlope = 4,
    WallSteepSlope = 5,
    CeilingSteepSlope = 6,
    WallCeilingSteepSlope = 7,
    StartSolid = 8,
    WallStartSolid = 9,
    CeilingStartSolid = 10,
    WallCeilingStartSolid = 11,
    SteepSlopeStartSolid = 12,
    WallSteepSlopeStartSolid = 13,
    CeilingSteepSlopeStartSolid = 14,
    WallCeilingSteepSlopeStartSolid = 15,
    SolverBudget = 16,
    WallSolverBudget = 17,
    CeilingSolverBudget = 18,
    WallCeilingSolverBudget = 19,
    SteepSlopeSolverBudget = 20,
    WallSteepSlopeSolverBudget = 21,
    CeilingSteepSlopeSolverBudget = 22,
    WallCeilingSteepSlopeSolverBudget = 23,
    StartSolidSolverBudget = 24,
    WallStartSolidSolverBudget = 25,
    CeilingStartSolidSolverBudget = 26,
    WallCeilingStartSolidSolverBudget = 27,
    SteepSlopeStartSolidSolverBudget = 28,
    WallSteepSlopeStartSolidSolverBudget = 29,
    CeilingSteepSlopeStartSolidSolverBudget = 30,
    WallCeilingSteepSlopeStartSolidSolverBudget = 31,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCharacterMotion {
    pub tether_attached: bool,
    pub tether_id: u64,
    pub tether_length: f32,
    pub tether_taut: bool,
    pub tether_anchor_id: u64,
    pub tether_anchor_point: NativeVec3,
    pub tether_local_anchor: NativeVec3,
    /// Its speed over what holds it. In the world it moves by the sum of this,
    /// `external_velocity` and `support_point_velocity`.
    pub controlled_velocity: NativeVec3,
    /// What knocks gave it.
    pub external_velocity: NativeVec3,
    /// It stands on ground.
    pub grounded: bool,
    /// Faces too steep to stand on hold it up, with no ground in reach, as in a
    /// groove or on the rims of a hole. It does not fall, and may jump or step up
    /// from there. Never together with `grounded`: this is no landing.
    pub wedged: bool,
    pub stance: NativeCharacterStance,
    pub jump_buffer_remaining: f32,
    pub coyote_remaining: f32,
    pub landing_lockout_remaining: f32,
    pub support_entity_present: bool,
    pub support_entity: u64,
    /// The Dynamics body it stands on, zero for none. It names a body only
    /// while that lives, so a captured continuation leaves it out.
    pub support_body: NativeDynamicsBodyReference,
    pub support_local_anchor: NativeVec3,
    pub support_previous_translation: NativeVec3,
    pub support_previous_rotation: NativeQuat,
    /// How fast the place that holds it moves. In the air, what it still has of
    /// that from the support it left, until it lands.
    pub support_point_velocity: NativeVec3,
    /// The height of the ground it last stood on, or of the lowest place since
    /// where it was wedged. A jump from where it is wedged gets no higher than one
    /// from here would.
    pub fall_origin_y: f32,
    pub peak_y: f32,
    pub last_command_sequence: u64,
    pub collision_world_hash: u64,
}

/// The bodies of a Dynamics world a character step meets by their own shapes,
/// where they stand at the call. The default meets none.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCharacterDynamics {
    /// Zero for none.
    pub world: NativeDynamicsWorldReference,
    /// Bodies in any of these collision groups.
    pub collision_mask: u32,
    /// A body the character does not meet, such as one it holds.
    pub ignore: NativeDynamicsBodyReference,
    /// In kilograms. A lighter body neither stops the character nor holds it up:
    /// it goes through it, and the receipt's touch says so.
    pub solid_mass: f32,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NativeCharacterBodyTouchKind {
    /// They went through each other: the body is lighter than the request's
    /// solid mass, or crossed the character within one step.
    #[default]
    Passed = 0,
    /// The body stopped the character, turned it aside or holds it up.
    Met = 1,
    /// The body moved into the character, which was moved out of its way.
    Pushed = 2,
    /// The body moved into the character, which had nowhere to go. The body
    /// does not hold it for this step.
    Crushed = 3,
}

/// A Dynamics body a character touched in one step.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCharacterBodyTouch {
    pub present: bool,
    pub kind: NativeCharacterBodyTouchKind,
    /// Which body, where on it, and how fast it moves there.
    pub anchor: NativeDynamicsAnchorObservation,
    /// Out of the body, towards the character.
    pub normal: NativeVec3,
    /// How fast they came together along `normal`, in metres a second.
    pub approach_speed: f32,
    /// How deep the body was in the character, in metres.
    pub depth: f32,
    /// What the character gives the body there, in newton seconds: what stops
    /// them coming together, by its `authored_mass` and no more than its
    /// `maximum_dynamic_impulse`, and its weight over the step if it stands
    /// there. Nothing is applied until the product does.
    pub impulse: NativeVec3,
}

/// The current call's support-entity facts. This is deliberately borrowed by
/// value into one controller proposal; spatial sessions never retain product
/// entities or poses.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCharacterSupport {
    pub present: bool,
    pub lifecycle: NativeCharacterSupportLifecycle,
    pub entity: u64,
    pub transform: NativeTransform,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCharacterShapeConfig {
    pub standing_height: f32,
    pub crouched_height: f32,
    pub radius: f32,
    pub contact_skin: f32,
    pub clearance_padding: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCharacterGroundConfig {
    pub forward_speed: f32,
    pub backward_speed: f32,
    pub strafe_speed: f32,
    pub acceleration: f32,
    pub braking: f32,
    pub friction: f32,
    pub stop_speed: f32,
    pub direction_change_multiplier: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCharacterAirConfig {
    pub maximum_speed: f32,
    pub acceleration: f32,
    pub braking: f32,
    pub wish_speed_cap: f32,
    pub lateral_control: f32,
    pub drag: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCharacterVerticalConfig {
    pub gravity: f32,
    pub terminal_rise_speed: f32,
    pub terminal_fall_speed: f32,
    pub jump_speed: f32,
    pub grounded_downward_bias: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCharacterJumpConfig {
    pub buffer_seconds: f32,
    pub coyote_seconds: f32,
    pub landing_lockout_seconds: f32,
    pub held_input_retriggers: bool,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCharacterSurfaceConfig {
    pub maximum_slope_radians: f32,
    pub slope_hysteresis_radians: f32,
    pub steep_slide_acceleration: f32,
    pub steep_slide_speed: f32,
    pub maximum_step_height: f32,
    pub minimum_step_width: f32,
    pub floor_snap_distance: f32,
    pub floor_snap_speed_limit: f32,
    pub ledge_support_fraction: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCharacterRecoveryConfig {
    pub maximum_distance: f32,
    pub maximum_speed: f32,
    pub normal_nudge: f32,
    pub unresolved_tolerance: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCharacterPlatformConfig {
    pub carry_translation: bool,
    pub carry_rotation: bool,
    pub inherit_departure_velocity: bool,
    pub departure_velocity_factor: f32,
    pub support_loss_grace_seconds: f32,
    pub crush_tolerance: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCharacterExternalMotionConfig {
    pub impulse_scale: f32,
    pub external_decay_per_second: f32,
    pub maximum_external_speed: f32,
    pub authored_mass: f32,
    pub maximum_dynamic_impulse: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCharacterSolverConfig {
    pub maximum_slide_planes: u32,
    pub maximum_cast_iterations: u32,
    pub maximum_recovery_passes: u32,
    pub maximum_contacts: u32,
    pub maximum_step_attempts: u32,
    pub maximum_displacement_per_step: f32,
    pub maximum_queries_per_step: u32,
}

/// Complete typed tuning for one Engine-owned character proposal. Product code
/// selects tuning; Engine validates and performs the collision solve.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCharacterControllerConfig {
    pub shape: NativeCharacterShapeConfig,
    pub ground: NativeCharacterGroundConfig,
    pub air: NativeCharacterAirConfig,
    pub vertical: NativeCharacterVerticalConfig,
    pub jump: NativeCharacterJumpConfig,
    pub surface: NativeCharacterSurfaceConfig,
    pub recovery: NativeCharacterRecoveryConfig,
    pub platform: NativeCharacterPlatformConfig,
    pub external_motion: NativeCharacterExternalMotionConfig,
    pub solver: NativeCharacterSolverConfig,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NativeCharacterMovementMode {
    #[default]
    Walking = 0,
    Swimming = 1,
    Climbing = 2,
    Flying = 3,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCharacterMovementRequest {
    pub mode: NativeCharacterMovementMode,
    pub vertical_intent: f32,
    pub speed: f32,
    pub acceleration: f32,
    pub drag: f32,
    /// The water's box, or the ends of a climb rail for the character's center.
    pub minimum: NativeVec3,
    pub maximum: NativeVec3,
    pub gravity_scale: f32,
    pub buoyancy: f32,
    pub climb_reach: f32,
    /// The Dynamics body a climb rail is part of, zero for none: its ends are
    /// then in the body's frame.
    pub rail_body: NativeDynamicsBodyReference,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCharacterMovementFact {
    pub mode: NativeCharacterMovementMode,
    pub immersion: f32,
    pub head_submerged: bool,
    pub climb_attached: bool,
    pub climb_at_bottom: bool,
    pub climb_at_top: bool,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCharacterControllerCommand {
    pub movement: NativeCharacterMovementRequest,
    pub planar_intent: NativeVec2,
    pub heading_yaw_radians: f32,
    pub jump_pressed: bool,
    pub jump_held: bool,
    pub crouch_requested: bool,
    pub external_velocity: NativeVec3,
    pub external_impulse: NativeVec3,
    pub step_seconds: f32,
    pub sequence: u64,
}

/// Complete values borrowed for validation only. The Engine retains neither
/// the configuration nor the command and performs no controller mutation.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCharacterControllerValidationRequest {
    pub config: NativeCharacterControllerConfig,
    pub command: NativeCharacterControllerCommand,
}

/// One product-authored collider borrowed for a single character proposal.
/// Bounds are translation-offset AABBs local to `transform`; rotation is used
/// by platform carry and scale must remain one. The Engine retains neither
/// this value nor the entity it describes after the direct call returns.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCharacterObstacle {
    pub entity: u64,
    pub transform: NativeTransform,
    pub bounds_min: NativeVec3,
    pub bounds_max: NativeVec3,
    pub collision_enabled: bool,
    pub linear_velocity: NativeVec3,
    pub angular_velocity: NativeVec3,
}

/// One retained collision-resident mesh instance admitted for a single
/// character proposal. The instance identity selects the already-copied
/// Engine Spatial mesh and its current transform; the product supplies only
/// the stable entity identity and current motion facts needed for support and
/// carry. No native handle or product-owned bounds are borrowed here.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCharacterMeshInstance {
    pub instance: u64,
    pub entity: u64,
    pub linear_velocity: NativeVec3,
    pub angular_velocity: NativeVec3,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCharacterStepRequest {
    pub tether: NativeCharacterTetherRequest,
    pub session: NativeSpatialSessionHandle,
    pub position: NativeVec3,
    pub motion: NativeCharacterMotion,
    pub support: NativeCharacterSupport,
    pub obstacles: *const NativeCharacterObstacle,
    pub obstacles_len: usize,
    pub mesh_instances: *const NativeCharacterMeshInstance,
    pub mesh_instances_len: usize,
    pub dynamics: NativeCharacterDynamics,
    pub config: NativeCharacterControllerConfig,
    pub command: NativeCharacterControllerCommand,
}

/// Captures the latest admitted controller continuation from one Spatial
/// session. A session's latest step can belong to any character the product
/// steps there, so `expected_generation` names the step whose motion to
/// capture and a later step refuses the capture.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCharacterContinuationCaptureRequest {
    pub session: NativeSpatialSessionHandle,
    pub expected_generation: u64,
}

/// Copied controller continuation facts: a value, never a borrowed result or
/// session handle. Product persistence may retain it and supply its motion
/// and configuration to the next character step in any session; that step
/// probes the collision it finds as it does after any content change. The
/// source identity and generation are diagnostic provenance from the capture.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCharacterContinuationCheckpoint {
    pub source_session_identity: u64,
    pub source_generation: u64,
    pub config: NativeCharacterControllerConfig,
    pub motion: NativeCharacterMotion,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCharacterContact {
    pub present: bool,
    pub kind: NativeCharacterContactKind,
    pub start_solid: bool,
    pub point: NativeVec3,
    pub normal: NativeVec3,
    pub time_of_impact: f32,
    pub source_kind: NativeCharacterCollisionSourceKind,
    pub source_entity: u64,
    pub source_body: NativeDynamicsBodyReference,
    pub source_instance: u64,
    pub source_asset: u64,
    pub source_voxel_x: i64,
    pub source_voxel_y: i64,
    pub source_voxel_z: i64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCharacterGround {
    pub present: bool,
    pub point: NativeVec3,
    pub normal: NativeVec3,
    pub snapped_distance: f32,
    pub source_kind: NativeCharacterCollisionSourceKind,
    pub source_entity: u64,
    pub source_body: NativeDynamicsBodyReference,
    pub source_instance: u64,
    pub source_asset: u64,
    pub source_voxel_x: i64,
    pub source_voxel_y: i64,
    pub source_voxel_z: i64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCharacterFloorProbe {
    pub present: bool,
    pub rejected_hit: NativeCharacterContact,
    pub accepted_support: NativeCharacterGround,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCharacterStanceFact {
    pub requested: NativeCharacterStance,
    pub accepted: NativeCharacterStance,
    pub blocked: bool,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCharacterStep {
    pub present: bool,
    pub attempted: bool,
    pub accepted: bool,
    pub rise: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCharacterPlatform {
    pub present: bool,
    pub entity: u64,
    /// The Dynamics body that carries it, in place of an entity.
    pub body: NativeDynamicsBodyReference,
    pub carried_displacement: NativeVec3,
    pub point_velocity: NativeVec3,
    pub departed: bool,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCharacterControllerReadRequest {
    pub session: NativeSpatialSessionHandle,
}

/// Borrowed, session-scoped diagnostic readout of the latest proposal.
/// Character motion remains product-held continuity returned by every
/// proposal; disposing the session drops this observation only. `contacts`
/// points into Spatial bridge storage and stays valid until the next call on
/// the same Spatial context; the generated managed binding copies it before
/// returning.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCharacterControllerResult {
    pub contacts: *const NativeCharacterContact,
    pub contacts_len: usize,
    /// The Dynamics bodies the character touched, each once, hardest first.
    pub body_touches: *const NativeCharacterBodyTouch,
    pub body_touches_len: usize,
    pub present: bool,
    pub generation: u64,
    pub entity: u64,
    pub command_sequence: u64,
    pub grounded: bool,
    pub block_count: u32,
    pub collision_world_hash: u64,
    pub recovery_distance: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCharacterStepReceipt {
    pub movement: NativeCharacterMovementFact,
    pub tether: NativeCharacterTetherFact,
    pub generation: u64,
    /// Always 0: a proposal names no character entity. The product owns its
    /// character's identity, and every obstacle, mesh and support identity
    /// it supplies is its own.
    pub entity: u64,
    pub command_sequence: u64,
    pub transform_before: NativeTransform,
    pub transform: NativeTransform,
    pub motion: NativeCharacterMotion,
    pub wish_velocity: NativeVec3,
    pub displacement: NativeVec3,
    pub contact: NativeCharacterContact,
    pub ground: NativeCharacterGround,
    pub floor_probe: NativeCharacterFloorProbe,
    pub stance: NativeCharacterStanceFact,
    pub step: NativeCharacterStep,
    pub platform: NativeCharacterPlatform,
    pub block_flags: NativeCharacterBlockFlags,
    pub contact_count: u32,
    pub cast_count: u32,
    pub recovery_passes: u32,
    pub recovery_distance: f32,
    /// The Dynamics body it touched hardest: one it was crushed by before one
    /// that pushed it, before one it met, before one it passed through, and of
    /// two such the one that came faster.
    pub body_touch: NativeCharacterBodyTouch,
    /// How many bodies it touched. The controller readout tells them all.
    pub body_touch_count: u32,
}

/// A surface crawler's body and movement. The ball is its whole collision
/// body; its up direction follows the surface it is on. The default
/// configuration (`default_crawler_config`) is a starting point.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCrawlerConfig {
    /// The ball's radius in metres.
    pub radius: f32,
    /// How far off a surface the ball rests; less than the radius.
    pub contact_skin: f32,
    /// Top speed along a surface, metres per second.
    pub speed: f32,
    /// Speed gained each second toward a commanded direction.
    pub acceleration: f32,
    /// Speed lost each second with no direction commanded.
    pub braking: f32,
    /// Downward acceleration while falling.
    pub gravity: f32,
    pub terminal_fall_speed: f32,
    /// How far beyond its skin a surface may fall away, as at a convex edge,
    /// and still be held.
    pub stick_distance: f32,
    /// A surface at most this far from level is a floor (held without
    /// `cling`); as far from upside down, a ceiling; between, a wall.
    pub floor_maximum_slope_radians: f32,
}

/// What a crawler carries from one step to the next; the product holds it
/// and passes the last receipt's back. The default is a crawler not yet on a
/// surface, upright, facing +Z: its first step holds a surface within reach
/// or falls onto one.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCrawlerMotion {
    /// On a surface rather than falling.
    pub attached: bool,
    /// The normal of the surface it is on; zero reads as +Y.
    pub up: NativeVec3,
    /// The heading along the surface; zero reads as +Z.
    pub forward: NativeVec3,
    pub velocity: NativeVec3,
    pub last_sequence: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCrawlerCommand {
    /// Where to go, in the world. It is laid onto the surface the crawler is
    /// on, so toward a point up a wall it drives a crawler on the floor into
    /// the wall and up it. Longer than one is one; zero brakes.
    pub direction: NativeVec3,
    /// Hold walls and ceilings. Without it a crawler on one lets go and
    /// falls, and holds only floors.
    pub cling: bool,
    /// The interval this command covers, from 1 ms to 1 s.
    pub step_seconds: f32,
    pub sequence: u64,
}

/// One crawler step against the session's voxel and static-mesh collision.
/// The Engine retains nothing.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeCrawlerStepRequest {
    pub session: NativeSpatialSessionHandle,
    /// The ball's centre.
    pub position: NativeVec3,
    pub motion: NativeCrawlerMotion,
    pub config: NativeCrawlerConfig,
    pub command: NativeCrawlerCommand,
}

/// Which kind of surface a crawler is on.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NativeCrawlerSurface {
    /// Falling.
    #[default]
    None = 0,
    Floor = 1,
    Wall = 2,
    Ceiling = 3,
}

/// What became of a crawler's hold during a step: the last thing that
/// happened.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NativeCrawlerTransition {
    #[default]
    None = 0,
    /// Moved onto a surface it met, as from a floor up a wall.
    Concave = 1,
    /// Rounded an edge onto the surface beyond, as over a lip.
    Convex = 2,
    /// Let go of a wall or ceiling without `cling`.
    Detached = 3,
    /// Took hold of a surface after falling.
    Landed = 4,
    /// Nothing within reach to hold; falling.
    Lost = 5,
}

/// The surface a crawler holds after its step and what it is.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCrawlerContact {
    pub present: bool,
    pub point: NativeVec3,
    pub normal: NativeVec3,
    /// From the ball's centre to the surface.
    pub distance: f32,
    pub source_kind: NativeCharacterCollisionSourceKind,
    pub source_instance: u64,
    pub source_asset: u64,
    /// For a voxel collision chunk, its chunk coordinate.
    pub source_chunk_x: i64,
    pub source_chunk_y: i64,
    pub source_chunk_z: i64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCrawlerStepReceipt {
    /// The ball's centre.
    pub position: NativeVec3,
    /// Turns +Y to `motion.up` and +Z to `motion.forward`: the drawn body's
    /// rotation.
    pub rotation: NativeQuat,
    pub surface: NativeCrawlerSurface,
    pub transition: NativeCrawlerTransition,
    pub contact: NativeCrawlerContact,
    pub motion: NativeCrawlerMotion,
    pub displacement: NativeVec3,
    /// The sub-steps the command was solved as.
    pub sub_steps: u32,
}

/// Which way a surface faces: its open side, where a crawler's ball rests.
/// `PositiveY` is a floor and `NegativeY` a ceiling.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NativeSurfaceFace {
    #[default]
    PositiveX = 0,
    NegativeX = 1,
    PositiveY = 2,
    NegativeY = 3,
    PositiveZ = 4,
    NegativeZ = 5,
}

/// One place of a surface grid: a cell and the facing of the surface in it.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NativeSurfaceCell {
    pub x: i64,
    pub y: i64,
    pub z: i64,
    pub face: NativeSurfaceFace,
}

/// A surface grid's crawler, cells and costs. The default configuration
/// (`default_surface_navigation_config`) is a starting point to vary one
/// option at a time.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSurfaceNavigationConfig {
    /// Not 0, and not a planar grid's; the default is 0, so the product
    /// names it.
    pub grid_id: u64,
    /// At least the ball's diameter plus its skin on both sides.
    pub cell_size: f64,
    /// The most cells the region may cover.
    pub maximum_cells: u32,
    /// The crawler the grid is for: its radius, contact skin and floor
    /// slope; the rest is movement.
    pub crawler: NativeCrawlerConfig,
    /// What a path pays to enter a place on a floor, wall or ceiling (at
    /// least 1).
    pub floor_cost: u32,
    pub wall_cost: u32,
    pub ceiling_cost: u32,
    /// How far a path's start or goal may lie from the centre of the ball
    /// resting on a place and still start or end there.
    pub snap_distance: f64,
}

/// Replaces the surface grid `config.grid_id` names, derived from the
/// session's voxel and static-mesh collision in the explicit finite world
/// region. Every publication derives the whole region.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSurfaceNavigationReplaceRequest {
    pub session: NativeSpatialSessionHandle,
    pub world_min: NativeVec3,
    pub world_max: NativeVec3,
    pub config: NativeSurfaceNavigationConfig,
    /// Derive on an Engine worker from the session's collision as it is at
    /// the call, as a deferred collision-derived grid does: the receipt says
    /// `Pending`, the grid installs at the start of the first Engine call
    /// after it is derived, and `ReadSurfaceNavigation` says when.
    pub deferred: bool,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSurfaceNavigationReplaceReceipt {
    pub surface_cell_count: u64,
    /// Directed edges: each joined pair counts twice.
    pub edge_count: u64,
    /// Pairs of neighbouring places swept to test an edge.
    pub edge_test_count: u64,
    /// Groups of places with no edge between groups: a path across groups
    /// is `NoPath` without a search.
    pub component_count: u64,
    pub navigation_revision: u64,
    pub derivation_microseconds: u64,
    /// A deferred request's derivation has started and every other field is
    /// 0.
    pub pending: bool,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NativeSurfaceNavigationReadRequest {
    pub session: NativeSpatialSessionHandle,
    pub grid_id: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSurfaceNavigationReadout {
    /// A deferred derivation of the grid is running or waits to install.
    pub pending: bool,
    /// The grid's latest deferred derivation failed and changed nothing; the
    /// host log says why.
    pub refused: bool,
    /// The installed publication's receipt; all 0 when there is none.
    pub installed: NativeSurfaceNavigationReplaceReceipt,
}

/// How a path enters a place from the one before.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NativeSurfaceEdgeKind {
    /// Along one facing to the next cell, or one up or down a slope; also
    /// the path's first place.
    #[default]
    Along = 0,
    /// Into another facing in the same cell, as floor into wall.
    Concave = 1,
    /// Over a lip onto the facing beyond.
    Convex = 2,
}

#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NativeSurfaceNavigationPathOutcome {
    #[default]
    Reached = 0,
    /// No path joins them; `nearest` is the reachable place nearest the goal.
    NoPath = 1,
    /// The search visited `max_visited` places first; `nearest` is the
    /// visited place estimated nearest the goal.
    BudgetExhausted = 2,
    /// No place lies within the snap distance of the start.
    StartOffSurface = 3,
    GoalOffSurface = 4,
    /// The session holds no surface grid with this id.
    Unavailable = 5,
}

/// One place of a surface path.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSurfaceWaypoint {
    pub cell: NativeSurfaceCell,
    /// The ball's centre resting on the place: steer a crawler toward it.
    pub position: NativeVec3,
    pub normal: NativeVec3,
    pub surface: NativeCrawlerSurface,
    /// How it is entered from the waypoint before.
    pub edge: NativeSurfaceEdgeKind,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSurfaceNavigationPathRequest {
    pub session: NativeSpatialSessionHandle,
    pub grid_id: u64,
    /// World positions, each snapped to the nearest place.
    pub from: NativeVec3,
    pub to: NativeVec3,
    pub max_visited: u32,
}

/// Borrowed until the next Spatial call; the generated binding copies it.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSurfaceNavigationPathResult {
    /// Start to goal when reached; empty otherwise.
    pub waypoints: *const NativeSurfaceWaypoint,
    pub waypoints_len: usize,
    pub outcome: NativeSurfaceNavigationPathOutcome,
    /// What entering each waypoint after the first costs, summed.
    pub total_cost: u64,
    pub visited: u32,
    /// The goal when reached; else the place nearest it (see `outcome`).
    pub nearest: NativeSurfaceWaypoint,
    pub navigation_revision: u64,
}

impl Default for NativeSurfaceNavigationPathResult {
    fn default() -> Self {
        Self {
            waypoints: std::ptr::null(),
            waypoints_len: 0,
            outcome: Default::default(),
            total_cost: 0,
            visited: 0,
            nearest: Default::default(),
            navigation_revision: 0,
        }
    }
}

/// Why a cell of a surface grid holds a surface of a facing or not.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NativeSurfaceCellOutcome {
    #[default]
    Surface = 0,
    /// The cell's line meets no surface of this facing in the cell.
    NoSurface = 1,
    /// The surface there leans along another axis more: that facing holds
    /// it.
    OtherFacing = 2,
    /// The ball resting on it overlaps collision; `overlap` says what.
    BallOverlap = 3,
    /// Outside the grid's region.
    OutsideGrid = 4,
    /// The resting ball's centre is inside collision: the cell's line met the
    /// surface from inside rock.
    InsideCollision = 5,
}

/// One place of a surface grid, sampled again against current collision
/// with the published crawler and region.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSurfaceNavigationCellRequest {
    pub session: NativeSpatialSessionHandle,
    pub grid_id: u64,
    pub cell: NativeSurfaceCell,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSurfaceNavigationCellReadout {
    pub outcome: NativeSurfaceCellOutcome,
    /// The installed grid holds the place.
    pub admitted: bool,
    /// The surface the cell's line meets, its source and the ball's
    /// distance from it; absent with no surface.
    pub surface_contact: NativeCrawlerContact,
    /// The ball's centre resting on it.
    pub position: NativeVec3,
    pub surface: NativeCrawlerSurface,
    /// For `BallOverlap`: what the resting ball overlaps and where.
    pub overlap: NativeCrawlerContact,
    pub navigation_revision: u64,
}

/// Why an edge between two places of a surface grid is or is not
/// traversable.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NativeSurfaceEdgeOutcome {
    #[default]
    Traversable = 0,
    FromNotSurface = 1,
    ToNotSurface = 2,
    /// Not neighbours: neither beside each other on one facing, in one cell,
    /// nor either side of a lip.
    NotNeighbor = 3,
    /// The ball meets collision on the way; `blocker` says what and where,
    /// and a concave or convex edge names its `corner`.
    Blocked = 4,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSurfaceNavigationEdgeRequest {
    pub session: NativeSpatialSessionHandle,
    pub grid_id: u64,
    pub from: NativeSurfaceCell,
    pub to: NativeSurfaceCell,
}

/// The edge swept again against current collision; `admitted` says whether
/// the installed grid holds it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSurfaceNavigationEdgeReadout {
    pub outcome: NativeSurfaceEdgeOutcome,
    pub kind: NativeSurfaceEdgeKind,
    pub admitted: bool,
    /// What entering `to` costs a path.
    pub cost: u32,
    /// Where the two surfaces meet, for a concave or convex edge.
    pub corner_present: bool,
    pub corner: NativeVec3,
    /// The ball's centre where it stopped, for `Blocked`.
    pub blocked_at: NativeVec3,
    /// For `Blocked`: the collision met, its normal and source.
    pub blocker: NativeCrawlerContact,
    pub navigation_revision: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeNavigationStepRequest {
    pub session: NativeSpatialSessionHandle,
    pub from: NativeVec3,
    pub target: NativeVec3,
    pub max_step_units: f32,
    pub max_visited: u32,
    /// The grid to read; 0 is the one published last.
    pub grid_id: u64,
    /// Numbers of `Dear` or `Closed` navigation areas on this grid that do not
    /// count for this search; empty leaves nothing out.
    pub ignored_areas: *const u64,
    pub ignored_areas_len: usize,
}

impl Default for NativeNavigationStepRequest {
    fn default() -> Self {
        Self {
            session: NativeSpatialSessionHandle::default(),
            from: NativeVec3::default(),
            target: NativeVec3::default(),
            max_step_units: 0.0,
            max_visited: 0,
            grid_id: 0,
            ignored_areas: std::ptr::null(),
            ignored_areas_len: 0,
        }
    }
}

/// Borrowed result of one navigation step evaluation. `path` is the full
/// path the step follows and is borrowed like
/// [`NativeNavigationPathResult::path`].
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeNavigationStepResult {
    pub path: *const NativePlanarNavCell,
    pub path_len: usize,
    /// How each path cell is reached from the one before, borrowed like
    /// `path` and as long.
    pub edges: *const NativeNavigationPathEdge,
    pub edges_len: usize,
    pub outcome: NativeNavigationPathOutcome,
    pub next_waypoint: NativeVec3,
    pub next_path_cell: NativePlanarNavCell,
    /// How the next path cell is reached: a jump means the mover jumps now,
    /// standing at its cell's centre.
    pub next_edge_kind: NativeNavigationEdgeKind,
    /// For a jump, seconds after it jumps at which the mover starts holding
    /// toward the next path cell, until it lands; zero otherwise.
    pub next_jump_departure: f32,
    pub reached: u32,
    pub visited: u32,
    pub navigation_revision: u64,
    pub projection_hash: u64,
    /// On `NoPath` or `BudgetExhausted`, the visited cell nearest the goal
    /// and where it stands.
    pub nearest_present: bool,
    pub nearest_cell: NativePlanarNavCell,
    pub nearest: NativeVec3,
    /// Where a body stands in the cell the path starts in. From there the way
    /// to the next path cell is clear, which `next_waypoint` does not promise
    /// from `from`. Zero where `from` is in no open cell.
    pub start: NativeVec3,
}

impl Default for NativeNavigationStepResult {
    fn default() -> Self {
        Self {
            path: std::ptr::null(),
            path_len: 0,
            edges: std::ptr::null(),
            edges_len: 0,
            next_edge_kind: Default::default(),
            next_jump_departure: 0.0,
            outcome: Default::default(),
            next_waypoint: Default::default(),
            next_path_cell: Default::default(),
            reached: 0,
            visited: 0,
            nearest_present: false,
            nearest_cell: Default::default(),
            nearest: Default::default(),
            start: Default::default(),
            navigation_revision: 0,
            projection_hash: 0,
        }
    }
}

/// One navigation step without the path it follows: the fields of
/// [`NativeNavigationStepResult`] by value, for a caller that only moves, so
/// nothing is copied for a long route.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeNavigationWaypointReadout {
    pub outcome: NativeNavigationPathOutcome,
    pub next_waypoint: NativeVec3,
    pub next_path_cell: NativePlanarNavCell,
    pub next_edge_kind: NativeNavigationEdgeKind,
    pub next_jump_departure: f32,
    /// How many cells the path has, the start and goal included.
    pub path_cells: u32,
    pub reached: u32,
    pub visited: u32,
    pub navigation_revision: u64,
    pub projection_hash: u64,
    pub nearest_present: bool,
    pub nearest_cell: NativePlanarNavCell,
    pub nearest: NativeVec3,
    pub start: NativeVec3,
}

/// Bounded world-aligned X/Z observation. Collision is sampled over each cell's
/// full footprint and the explicit Y interval; navigation samples cell centers.
/// Caller-owned colliders are borrowed for this observation only.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpatialMapRequest {
    pub session: NativeSpatialSessionHandle,
    pub origin: NativeVec3,
    pub cell_size: f64,
    pub columns: u32,
    pub rows: u32,
    pub collision_min_y: f64,
    pub collision_max_y: f64,
    pub navigation_min_y: f64,
    pub navigation_max_y: f64,
    pub entities: *const NativeSpatialEntityCollider,
    pub entities_len: usize,
}

/// No navigation sample means unknown, not traversable. Multiple support levels
/// remain explicit. Collision occupancy is not a character-clearance guarantee.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeSpatialMapCell {
    pub static_collision: bool,
    pub dynamic_collision_count: u32,
    pub first_dynamic_entity: u64,
    pub navigation_samples: u32,
    pub navigation_allowed_samples: u32,
    pub minimum_support_y: f64,
    pub maximum_support_y: f64,
}

/// Row-major cells (+X across, +Z down), copied before the generated call returns.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct NativeSpatialMapResult {
    pub cells: *const NativeSpatialMapCell,
    pub cells_len: usize,
    pub projection_identity: u64,
    pub source_revision: u64,
    pub collision_revision: u64,
    pub navigation_revision: u64,
    pub navigation_present: bool,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCharacterTetherRequest {
    pub enabled: bool,
    pub id: u64,
    pub local_anchor: NativeVec3,
    pub dynamic: bool,
    pub fixed_anchor: NativeVec3,
    pub dynamic_anchor: NativeDynamicsAnchorObservation,
    pub maximum_length: f32,
    pub target_length: f32,
    pub reel_speed: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeCharacterTetherFact {
    pub id: u64,
    pub attached: bool,
    pub released: bool,
    pub invalidated: bool,
    pub taut: bool,
    pub caught: bool,
    pub saturated: bool,
    pub unresolved: bool,
    pub character_point: NativeVec3,
    pub anchor_point: NativeVec3,
    pub maximum_length: f32,
    pub distance: f32,
    pub radial_velocity: f32,
    pub tangential_velocity: NativeVec3,
    pub correction: NativeVec3,
    pub reaction: NativeDynamicsAnchorReaction,
}
