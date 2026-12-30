//! `parry3d`-backed collision projection derived from voxel and static-mesh authority.
//!
//! # Lane
//!
//! `rust-service` — the **only** crate permitted the `parry3d-f64` dependency
//! (voxel-capability-11). It builds a collision world as a *derived projection*
//! from canonical voxel/chunk state (`svc-volume`/`svc-spatial`); it does **not**
//! own truth. It owns fast queries over projected truth and rebuilds when chunks
//! change.
//!
//! # Design soul
//!
//! - **Derived, not authoritative.** The owner of the voxel authority drives
//!   rebuilds from its own dirty chunks. Immutable triangle assets and
//!   caller-owned instances enter by id.
//! - **Typed boundary.** ASHA coordinate types (`WorldPos`, `VoxelGridSpec`) cross
//!   the public API; `parry3d` `Pose`/`Vector`/`Compound` (glam-backed) stay
//!   internal so coordinate-space distinctions are not erased.
//! - **f64 throughout** (`parry3d-f64`) to match `core-space`'s `WorldScalar`.
//! - **No raw parry-world mutation is exposed.** Callers build/reconcile and query;
//!   they never poke the parry compound directly.
//!
//! Each solid voxel becomes a world-positioned cuboid in a per-chunk `Compound`.
//! External static assets use bounded Parry triangle meshes; callers retain asset,
//! entity, transform, storage, and lifecycle authority.
//!
//! Queries are the **one shared vocabulary** for picking, camera, and placement:
//! [`CollisionProjection::contains_point`] (occupancy), [`CollisionProjection::raycast`]
//! (nearest authoritative [`VoxelHit`] with face/distance), and
//! [`CollisionProjection::aabb_overlaps_solid`] (placement/camera shape test), and
//! [`CollisionProjection::axis_swept_aabb_overlaps_solid`] (continuous axis-aligned
//! camera movement). There is no separate renderer-owned authoritative raycast;
//! renderer picks are hints revalidated here (#2259).

#![forbid(unsafe_code)]

mod blast;
mod cell_mass;
mod changes;
mod character_bodies;
mod contacts;
mod dynamics;
mod ground;
mod hull;
mod inspection;
mod joint;
mod model_surface;
mod near;
mod nested;
mod overlap;
mod ragdoll;
mod seams;
mod shape;
mod soft_body;
mod soft_body_skin;
mod static_mesh;
mod sweep;
mod tether;
#[cfg(not(target_family = "wasm"))]
mod threads;
mod touching;
mod voxel_body;
mod voxel_surface;
mod voxel_sweep;
mod water;
mod wedged;
mod wind;

pub use blast::{DynamicsBlast, DynamicsGust};
pub use cell_mass::DynamicsVoxelWeight;
pub use character_bodies::{
    cast_character_capsule_against_bodies, character_capsule_overlap_bodies, CharacterBody,
    SolidBox,
};
pub use contacts::{
    ContactPose, ContactQueryError, ContactShape, ContactSource, ContactTarget, ShapeContact,
};
pub use hull::{DynamicsHull, DynamicsHullCell, DynamicsHullDrag};
pub use inspection::{
    CollisionBox, CollisionParts, CollisionTriangle, InspectedCollider, InspectedColliderSource,
    CUBOID_LINES, TRIANGLE_LINES,
};
pub use near::{NearCollision, Surroundings};
pub use voxel_body::{DynamicsRayFilter, DynamicsRayHit, DynamicsVoxelBodyInput, DynamicsVoxelHit};
pub use voxel_surface::{voxel_body_block, VoxelBodyBlock, VOXEL_BODY_BLOCK};
pub use water::{
    shape_volume, submerged, submerged_under, DynamicsFluid, DynamicsWaterPlane,
    DynamicsWaterReadout, DynamicsWave, DynamicsWaves, Submerged, WaterSurface,
};
pub use wind::DynamicsWind;

pub use tether::{
    DynamicsRopeSolverConfig, DynamicsTether, DynamicsTetherEndpoint, DynamicsTetherError,
    DynamicsTetherReadout, TETHER_SOLVER_ITERATIONS, TETHER_SUBSTEPS,
};

pub use dynamics::{
    DynamicsAction, DynamicsAnchorObservation, DynamicsBodyId, DynamicsBodyInput,
    DynamicsBodyOutput, DynamicsContact, DynamicsEnvironmentReceipt, DynamicsError,
    DynamicsMassProperties, DynamicsPerceived, DynamicsSleep, DynamicsSolver, DynamicsStepReceipt,
};
pub use joint::{
    DynamicsJoint, DynamicsJointError, DynamicsJointFrame, DynamicsJointLimit, DynamicsJointMotor,
};
pub use model_surface::{ModelSurface, ModelSurfaceHit, ModelSurfacePoint, PlacedModelSurface};
pub use ragdoll::{
    DynamicsPlacement, RagdollBone, RagdollDrive, RagdollLink, RagdollMaterial, RagdollShape,
    RagdollSpawn,
};

pub use shape::{DynamicsCompound, DynamicsConvex, DynamicsPart, DynamicsShape};
pub use soft_body::{
    DynamicsSoftBodyBodyAttachment, DynamicsSoftBodyCellModel, DynamicsSoftBodyError,
    DynamicsSoftBodyForces, DynamicsSoftBodyId, DynamicsSoftBodyInput, DynamicsSoftBodyMaterial,
    DynamicsSoftBodyParticle, DynamicsSoftBodyReadout, DynamicsSoftBodySettings,
    DynamicsSoftBodyShape, DynamicsSoftBodySolver, DynamicsSoftBodySurface, DynamicsSoftness,
};
pub use soft_body_skin::DynamicsSoftBodySkin;

pub use static_mesh::{
    StaticMeshAssetId, StaticMeshBaked, StaticMeshBounds, StaticMeshColliderAsset,
    StaticMeshColliderInstance, StaticMeshCollisionError, StaticMeshCollisionProjection,
    StaticMeshCollisionReceipt, StaticMeshFootprints, StaticMeshHit, StaticMeshInstanceId,
    StaticMeshResidencyPlan, StaticMeshTransform,
};

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use core_space::{ChunkCoord, ChunkRegion, Face, VoxelCoord, VoxelGridSpec, WorldPos, WorldVec};
use core_voxel::VoxelValue;
use svc_spatial::VoxelWorld;
use svc_volume::VoxelChunk;

use crate::changes::ChunkChanges;
use crate::sweep::cast_capsule;
use parry3d_f64::bounding_volume::Aabb;
use parry3d_f64::math::{IVector, Pose, Real, Vector};
use parry3d_f64::query::{
    cast_shapes, contact, intersection_test, Contact, PointQueryWithLocation, Ray as ParryRay,
    RayCast, ShapeCastHit, ShapeCastOptions, ShapeCastStatus,
};
use parry3d_f64::shape::{
    Ball, Capsule, CompositeShapeRef, Compound, Cuboid, Shape, SharedShape, TriMesh, TriMeshFlags,
    Voxels,
};

/// Merged-box count above which a static chunk switches from a `Compound` of
/// `Cuboid`s to a Parry `Voxels` shape (crossover around 500–600 boxes on
/// 32³ 3.125 cm chunks; keeps lightly cratered walls on fast `Compound`s
/// while bounding heavy damage and checkerboards).
const VOXEL_COLLIDER_THRESHOLD: usize = 512;

/// Solid voxel geometry for a single chunk.
#[derive(Clone)]
enum ChunkCubes {
    Compound(Arc<Compound>),
    Voxels {
        shape: Arc<Voxels>,
        /// Translation from chunk-local voxel space (`0..dims`) into the
        /// projection's shape frame (`origin_low + world_offset - shape_shift`).
        pose: Pose,
        /// Exact occupancy bitset from `CellRows` (~4 KiB at 32³) for reuse
        /// and `collides_as` without storing `VoxelBox` lists.
        words: Arc<[u64]>,
    },
}

impl ChunkCubes {
    fn offset(&self) -> Vector {
        match self {
            Self::Compound(_) => Vector::ZERO,
            Self::Voxels { pose, .. } => pose.translation,
        }
    }

    fn world_aabb(&self) -> Option<WorldAabb> {
        match self {
            Self::Compound(cubes) => shape_world_aabb(&**cubes),
            Self::Voxels { shape, pose, .. } => shape_aabb_at(&**shape, pose),
        }
    }

    #[cfg(test)]
    fn as_compound(&self) -> Option<&Arc<Compound>> {
        match self {
            Self::Compound(cubes) => Some(cubes),
            Self::Voxels { .. } => None,
        }
    }

    /// Visits every solid collision box intersecting `query` (in the shape
    /// frame), yielding `(center, half_extents)` shifted into the runtime frame.
    pub(crate) fn visit_boxes(
        &self,
        query: &Aabb,
        shift: Vector,
        mut visit: impl FnMut(Vector, Vector) -> std::ops::ControlFlow<()>,
    ) -> std::ops::ControlFlow<()> {
        match self {
            Self::Compound(cubes) => {
                for index in cubes.bvh().intersect_aabb(query) {
                    let (pose, shape) = &cubes.shapes()[index as usize];
                    if let Some(cuboid) = shape.as_cuboid() {
                        visit(pose.translation + shift, cuboid.half_extents)?;
                    }
                }
            }
            Self::Voxels { shape, pose, .. } => {
                let shape_bounds = shape.compute_aabb(pose);
                let clamped_min = query.mins.max(shape_bounds.mins);
                let clamped_max = query.maxs.min(shape_bounds.maxs);
                if clamped_min.x <= clamped_max.x
                    && clamped_min.y <= clamped_max.y
                    && clamped_min.z <= clamped_max.z
                {
                    let local_query = Aabb::new(
                        clamped_min - pose.translation,
                        clamped_max - pose.translation,
                    );
                    let half = shape.voxel_size() * 0.5;
                    let runtime_offset = pose.translation + shift;
                    for vox in shape.voxels_intersecting_local_aabb(&local_query) {
                        if !vox.state.free_faces().is_empty() {
                            visit(vox.center + runtime_offset, half)?;
                        }
                    }
                }
            }
        }
        std::ops::ControlFlow::Continue(())
    }

    pub(crate) fn as_voxels_at(&self, shift: Vector) -> Option<(Aabb, Vector, Arc<Voxels>)> {
        match self {
            Self::Compound(_) => None,
            Self::Voxels { shape, pose, .. } => {
                let offset = pose.translation + shift;
                let local = shape.compute_local_aabb();
                let bounds = Aabb::new(local.mins + offset, local.maxs + offset);
                Some((bounds, offset, Arc::clone(shape)))
            }
        }
    }

    fn local_aabb_shifted(&self, shift: Vector) -> Aabb {
        match self {
            Self::Compound(cubes) => {
                let b = cubes.local_aabb();
                Aabb::new(b.mins + shift, b.maxs + shift)
            }
            Self::Voxels { shape, pose, .. } => {
                let b = shape.compute_aabb(pose);
                Aabb::new(b.mins + shift, b.maxs + shift)
            }
        }
    }

    fn ptr_eq(a: &Self, b: &Self) -> bool {
        match (a, b) {
            (Self::Compound(a), Self::Compound(b)) => Arc::ptr_eq(a, b),
            (Self::Voxels { shape: a, .. }, Self::Voxels { shape: b, .. }) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }

    fn shape(&self) -> &dyn Shape {
        match self {
            Self::Compound(cubes) => &**cubes,
            Self::Voxels { shape, .. } => &**shape,
        }
    }

    fn shared_shape(&self) -> (SharedShape, Vector) {
        match self {
            Self::Compound(cubes) => (SharedShape(cubes.clone()), Vector::ZERO),
            Self::Voxels { shape, pose, .. } => (SharedShape(shape.clone()), pose.translation),
        }
    }
}

/// How a voxel value participates in collision. Derived from the value/material;
/// per-material collision kinds (decision 1) are deferred behind this enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollisionClass {
    /// Does not collide (empty space, and — once modelled — non-solid materials).
    None,
    /// A solid obstacle.
    Solid,
}

/// Map a voxel value to its collision class. Today: solids collide, empty does not
/// (mirrors `core_voxel::VoxelValue::is_collidable`); transparency/per-material
/// behaviour is deferred.
pub fn collision_class(value: VoxelValue) -> CollisionClass {
    if value.is_collidable() {
        CollisionClass::Solid
    } else {
        CollisionClass::None
    }
}

// ── Typed boundary (ASHA ↔ parry) ──────────────────────────────────────────────

#[inline]
fn world_to_point(p: WorldPos) -> Vector {
    Vector::new(p.x, p.y, p.z)
}

#[inline]
fn identity() -> Pose {
    Pose::from_translation(Vector::ZERO)
}

/// How a face is chosen when a ray strikes exactly on a shared **edge or corner**,
/// where the surface normal is ambiguous between two or three axes.
///
/// This is a *signposted* policy rather than an accident of float-comparison order:
/// an exact edge/corner hit must always name the same face so picking is
/// deterministic and reproducible across platforms. New policies (e.g. "prefer the
/// face most opposed to the ray direction") can be added as variants without
/// changing the raycast call sites.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FaceAmbiguityPolicy {
    /// Default: pick the axis with the largest `|component|`; break ties by the
    /// fixed axis priority **X > Y > Z**, then **positive over negative** within
    /// the winning axis. So a normal of `(1,1,0)` resolves to `+X`, `(0,1,1)` to
    /// `+Y`, `(1,1,1)` to `+X`, and `(-1,-1,0)` to `-X`.
    #[default]
    AxisPriorityXyzPositiveFirst,
}

impl FaceAmbiguityPolicy {
    /// Resolve a (possibly ambiguous) outward normal to a single [`Face`] under
    /// this policy. Axis-aligned normals are unambiguous; the tie-break only bites
    /// on exact edge/corner hits where two or three components are equal.
    pub fn resolve(self, n: Vector) -> Face {
        match self {
            FaceAmbiguityPolicy::AxisPriorityXyzPositiveFirst => {
                let (ax, ay, az) = (n.x.abs(), n.y.abs(), n.z.abs());
                // `>=` encodes the X > Y > Z priority: on a tie the earlier axis wins.
                if ax >= ay && ax >= az {
                    if n.x >= 0.0 {
                        Face::PosX
                    } else {
                        Face::NegX
                    }
                } else if ay >= az {
                    if n.y >= 0.0 {
                        Face::PosY
                    } else {
                        Face::NegY
                    }
                } else if n.z >= 0.0 {
                    Face::PosZ
                } else {
                    Face::NegZ
                }
            }
        }
    }
}

/// Map an axis-aligned outward normal (from a cuboid hit) to a [`Face`] using the
/// default [`FaceAmbiguityPolicy`].
fn normal_to_face(n: Vector) -> Face {
    FaceAmbiguityPolicy::default().resolve(n)
}

// ── Query vocabulary ───────────────────────────────────────────────────────────

/// A world-space ray (typed; the renderer constructs it from screen coords).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ray {
    pub origin: WorldPos,
    pub dir: WorldVec,
}

impl Ray {
    pub fn new(origin: WorldPos, dir: WorldVec) -> Self {
        Self { origin, dir }
    }
}

/// An **authoritative** ray hit against the collision projection (derived from
/// authoritative voxel state). Renderer-side picks are only hints and must be
/// revalidated through this service before driving edits (see #2259).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoxelHit {
    /// The solid voxel that was hit.
    pub voxel: VoxelCoord,
    /// The chunk containing [`voxel`](Self::voxel).
    pub chunk: ChunkCoord,
    /// The face of the voxel that was struck (outward normal direction) — the
    /// anchor a "place" edit builds against (`voxel.neighbor(face)`).
    pub face: Face,
    /// The world-space point of impact.
    pub point: WorldPos,
    /// The unit surface normal at the impact: a face axis on a cube, the
    /// triangle's normal on a reconstructed surface.
    pub normal: WorldVec,
    /// Distance from the ray origin along the (unit-normalised) direction.
    pub distance: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CollisionHit {
    Voxel(VoxelHit),
    StaticMesh(StaticMeshHit),
}

impl CollisionHit {
    pub fn distance(self) -> f64 {
        match self {
            Self::Voxel(hit) => hit.distance,
            Self::StaticMesh(hit) => hit.distance,
        }
    }
}

// ── Projection ─────────────────────────────────────────────────────────────────

/// The collision projection of a single resident chunk. A chunk with no
/// collidable part has no collider entry.
#[derive(Clone)]
struct ChunkCollider {
    /// World-positioned solid cuboids, or a `Voxels` fallback past
    /// [`VOXEL_COLLIDER_THRESHOLD`] merged boxes.
    cubes: Option<ChunkCubes>,
    /// The canonical voxels of each Compound child, in the same order as
    /// `cubes.shapes()`. A cube voxel's own cuboid names its voxel exactly:
    /// a ray may strike a top face precisely at an adjacent sparse-cell
    /// boundary. A merged box names the voxel under the impact. Shared, as
    /// the shapes are, so a copy of the projection does not copy them.
    boxes: Arc<[VoxelBox]>,
    /// The reconstructed surface drawn for this chunk, when its materials are
    /// not drawn as cubes.
    surface: Option<ChunkSurface>,
    /// Conservatively cached world-space bounds for outer character-query
    /// pruning. `None` deliberately means "unknown": queries fail open to
    /// the established full scan instead of risking a false negative.
    bounds: Option<WorldAabb>,
}

/// An inclusive box of voxels: one collided cuboid, or the voxels owning a
/// merged surface face. A ray hit names the voxel just inside it at the
/// impact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VoxelBox {
    pub min: VoxelCoord,
    pub max: VoxelCoord,
}

impl VoxelBox {
    pub const fn single(voxel: VoxelCoord) -> Self {
        Self {
            min: voxel,
            max: voxel,
        }
    }
}

/// One chunk's collider parts, built by
/// [`CollisionProjection::prepare_chunk_parts`] or
/// [`CollisionProjection::prepare_chunk`].
pub struct PreparedChunkParts {
    boxes: Arc<[VoxelBox]>,
    cubes: Option<ChunkCubes>,
    surface: Option<ChunkSurface>,
}

/// One chunk's reconstructed surface, in parts so an edit replaces only
/// those it reaches.
#[derive(Clone)]
struct ChunkSurface {
    /// The caller's identity of the triangles, so unchanged ones are reused.
    key: u64,
    /// By the caller's part number, ascending. Shared, as the shapes are.
    parts: Arc<[ChunkSurfacePart]>,
}

#[derive(Clone)]
struct ChunkSurfacePart {
    part: u32,
    /// Oriented, so a point near the surface can be classified inside or out.
    shape: Arc<TriMesh>,
    /// The voxels owning each triangle.
    owners: Arc<[VoxelBox]>,
    /// Its bounds where it was built, to pass over it as a chunk is passed
    /// over; `None` is unknown, and never passed over.
    bounds: Option<WorldAabb>,
}

/// The reconstructed surface [`CollisionProjection::prepare_chunk_parts`]
/// gives a chunk, each part under a number of the caller's.
pub enum ChunkSurfaceParts {
    /// Every part.
    Whole(Vec<(u32, ChunkSurfaceCollider)>),
    /// The parts to put in place of those numbered `replaced`; the chunk
    /// keeps its others.
    Changed {
        replaced: Vec<u32>,
        parts: Vec<(u32, ChunkSurfaceCollider)>,
    },
}

impl ChunkCollider {
    fn surfaces(&self) -> &[ChunkSurfacePart] {
        self.surface.as_ref().map_or(&[], |surface| &surface.parts)
    }

    /// The shapes a query within `query` (in the shapes' frame) can touch,
    /// each paired with its translation offset relative to the projection's
    /// shape pose.
    fn shapes_within(
        &self,
        query: Option<WorldAabb>,
    ) -> impl Iterator<Item = (Vector, &dyn Shape)> {
        self.cubes
            .iter()
            .map(|cubes| (cubes.offset(), cubes.shape()))
            .chain(
                self.surfaces_within(query)
                    .map(|shape| (Vector::ZERO, shape)),
            )
    }

    /// The surface parts of [`Self::shapes_within`].
    fn surfaces_within(&self, query: Option<WorldAabb>) -> impl Iterator<Item = &dyn Shape> {
        self.surfaces()
            .iter()
            .filter(move |part| character_query_may_intersect(query, part.bounds))
            .map(|part| &*part.shape as &dyn Shape)
    }
}

/// One chunk's reconstructed surface in collision space: world-positioned
/// triangles (vertices may repeat) and the voxels owning each triangle: one
/// voxel, or the box under a merged face.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChunkSurfaceCollider {
    pub positions: Vec<[f64; 3]>,
    pub triangles: Vec<[u32; 3]>,
    pub owners: Vec<VoxelBox>,
}

fn same_mesh(a: &TriMesh, b: &TriMesh) -> bool {
    a.vertices() == b.vertices() && a.indices() == b.indices()
}

/// How far from a reconstructed surface [`CollisionProjection::contains_point`]
/// looks for it, in voxels. Solid voxels deeper than this are covered by the
/// interior cuboids the owner supplies with the surface.
const SURFACE_CONTAINMENT_REACH_VOXELS: f64 = 2.0;

/// How far outside a shape's bounds a cast still counts as meeting them, so
/// rounding cannot lose a hit on a flat face that lies in them; in metres.
const APPROACH_SLACK: f64 = 1.0e-6;

/// One of a chunk's shapes, as a cast comes to it.
struct Approached<'a> {
    /// How far along the cast its bounds are entered: nothing of it is met
    /// sooner.
    entry: Real,
    /// Its place among the shapes in chunk order, cuboids first.
    order: usize,
    coord: &'a ChunkCoord,
    collider: &'a ChunkCollider,
    /// The chunk's cuboids where none.
    part: Option<&'a ChunkSurfacePart>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct WorldAabb {
    min: WorldPos,
    max: WorldPos,
}

impl WorldAabb {
    pub(crate) fn corners(self) -> (WorldPos, WorldPos) {
        (self.min, self.max)
    }

    pub(crate) fn shifted(self, by: WorldVec) -> Self {
        Self {
            min: self.min + by,
            max: self.max + by,
        }
    }

    fn union(self, other: Self) -> Self {
        Self {
            min: WorldPos::new(
                self.min.x.min(other.min.x),
                self.min.y.min(other.min.y),
                self.min.z.min(other.min.z),
            ),
            max: WorldPos::new(
                self.max.x.max(other.max.x),
                self.max.y.max(other.max.y),
                self.max.z.max(other.max.z),
            ),
        }
    }

    fn intersects(self, other: Self) -> bool {
        self.min.x <= other.max.x
            && self.max.x >= other.min.x
            && self.min.y <= other.max.y
            && self.max.y >= other.min.y
            && self.min.z <= other.max.z
            && self.max.z >= other.min.z
    }
}

/// A `parry3d`-backed collision world derived from a [`VoxelWorld`].
#[derive(Clone)]
pub struct CollisionProjection {
    grid: VoxelGridSpec,
    /// Translation from canonical voxel coordinates into the runtime coordinate
    /// frame queried by cameras, combat, and picking.
    world_offset: WorldVec,
    /// Translation from the frame the chunk shapes (and their cached bounds)
    /// were built in to the runtime frame: a world-origin rebase adds to it
    /// and keeps the shapes ([`Self::rebase`]), and later shapes are built
    /// in the same frame. Queries place the shapes with [`Self::shape_pose`].
    shape_shift: WorldVec,
    /// Only chunks with at least one solid voxel appear here (deterministic order).
    chunks: BTreeMap<ChunkCoord, ChunkCollider>,
    changes: ChunkChanges,
    /// A reconstructed surface has been installed: its triangles may reach up
    /// to a cell past their chunk, so box queries look one cell further.
    has_surfaces: bool,
    /// Chunks whose collider bounds could not be computed. Character queries
    /// scan every chunk while any exist rather than risk missing one.
    unbounded: BTreeSet<ChunkCoord>,
    static_meshes: StaticMeshCollisionProjection,
    /// Bumped on every (re)build so downstream can cheaply detect projection changes.
    version: u64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterCapsule {
    pub center: WorldPos,
    /// Half the central line segment, excluding the spherical caps.
    pub half_height: f64,
    pub radius: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterObstacle {
    pub id: u64,
    pub center: WorldPos,
    pub half_extents: WorldVec,
    pub linear_velocity: WorldVec,
    pub angular_velocity: WorldVec,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CharacterCollisionSource {
    VoxelChunk(ChunkCoord),
    StaticMesh {
        instance: StaticMeshInstanceId,
        asset: StaticMeshAssetId,
    },
    ActiveEntity(u64),
    DynamicsBody(DynamicsBodyId),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterCapsuleCastHit {
    pub source: CharacterCollisionSource,
    /// Fraction in `[0, 1]` of the requested translation.
    pub time_of_impact: f64,
    pub point: WorldPos,
    /// World-space surface normal pointing away from the obstacle.
    pub normal: WorldVec,
    pub start_solid: bool,
    pub converged: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterCapsuleOverlap {
    pub source: CharacterCollisionSource,
    pub point: WorldPos,
    /// World-space separation direction for the capsule.
    pub normal: WorldVec,
    pub penetration_depth: f64,
}

/// The surface nearest a ball: where it is, the direction from it to the
/// ball's centre, and how far the centre is from it (less than the radius
/// when the ball overlaps it).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharacterSurfaceContact {
    pub source: CharacterCollisionSource,
    pub point: WorldPos,
    pub normal: WorldVec,
    pub distance: f64,
}

/// Per logical capsule query fan-out. Candidate counts are projection entries
/// whose cached conservative bounds intersected the capsule query bounds;
/// narrow-phase counts are the Parry calls actually made. Active obstacles are
/// call-local and currently have no cached projection bounds, so each valid
/// obstacle is both a candidate and a narrow-phase call.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CharacterCollisionQueryStats {
    pub voxel_candidates: u64,
    pub voxel_narrow_phase_queries: u64,
    pub static_mesh_candidates: u64,
    pub static_mesh_narrow_phase_queries: u64,
    pub active_obstacle_candidates: u64,
    pub active_obstacle_narrow_phase_queries: u64,
}

impl CharacterCollisionQueryStats {
    pub fn candidate_count(self) -> u64 {
        self.voxel_candidates
            .saturating_add(self.static_mesh_candidates)
            .saturating_add(self.active_obstacle_candidates)
    }

    pub fn narrow_phase_count(self) -> u64 {
        self.voxel_narrow_phase_queries
            .saturating_add(self.static_mesh_narrow_phase_queries)
            .saturating_add(self.active_obstacle_narrow_phase_queries)
    }

    pub fn saturating_add_assign(&mut self, other: Self) {
        self.voxel_candidates = self.voxel_candidates.saturating_add(other.voxel_candidates);
        self.voxel_narrow_phase_queries = self
            .voxel_narrow_phase_queries
            .saturating_add(other.voxel_narrow_phase_queries);
        self.static_mesh_candidates = self
            .static_mesh_candidates
            .saturating_add(other.static_mesh_candidates);
        self.static_mesh_narrow_phase_queries = self
            .static_mesh_narrow_phase_queries
            .saturating_add(other.static_mesh_narrow_phase_queries);
        self.active_obstacle_candidates = self
            .active_obstacle_candidates
            .saturating_add(other.active_obstacle_candidates);
        self.active_obstacle_narrow_phase_queries = self
            .active_obstacle_narrow_phase_queries
            .saturating_add(other.active_obstacle_narrow_phase_queries);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CharacterCollisionQueryError {
    InvalidCapsule,
    InvalidTranslation,
    InvalidContactSkin,
    UnsupportedBackendQuery,
}

impl std::fmt::Display for CharacterCollisionQueryError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "character collision query rejected: {self:?}")
    }
}

impl std::error::Error for CharacterCollisionQueryError {}

pub fn cast_character_capsule_against_obstacles(
    capsule: CharacterCapsule,
    translation: WorldVec,
    contact_skin: f64,
    obstacles: &[CharacterObstacle],
) -> Result<Option<CharacterCapsuleCastHit>, CharacterCollisionQueryError> {
    cast_character_capsule_against_obstacles_with_stats(
        capsule,
        translation,
        contact_skin,
        obstacles,
    )
    .map(|(hit, _)| hit)
}

pub fn cast_character_capsule_against_obstacles_with_stats(
    capsule: CharacterCapsule,
    translation: WorldVec,
    contact_skin: f64,
    obstacles: &[CharacterObstacle],
) -> Result<
    (
        Option<CharacterCapsuleCastHit>,
        CharacterCollisionQueryStats,
    ),
    CharacterCollisionQueryError,
> {
    let (capsule, contact_skin) = admit_character_query(capsule, translation, contact_skin)?;
    let moving_pose = Pose::translation(capsule.center.x, capsule.center.y, capsule.center.z);
    let moving_shape = Capsule::new_y(capsule.half_height, capsule.radius);
    let velocity = Vector::new(translation.x, translation.y, translation.z);
    let options = ShapeCastOptions {
        max_time_of_impact: 1.0,
        target_distance: contact_skin,
        stop_at_penetration: true,
        compute_impact_geometry_on_penetration: true,
    };
    let mut best = None;
    let mut stats = CharacterCollisionQueryStats::default();
    for obstacle in obstacles {
        validate_obstacle(*obstacle)?;
        stats.active_obstacle_candidates = stats.active_obstacle_candidates.saturating_add(1);
        stats.active_obstacle_narrow_phase_queries =
            stats.active_obstacle_narrow_phase_queries.saturating_add(1);
        let obstacle_pose =
            Pose::translation(obstacle.center.x, obstacle.center.y, obstacle.center.z);
        let obstacle_shape = Cuboid::new(Vector::new(
            obstacle.half_extents.x,
            obstacle.half_extents.y,
            obstacle.half_extents.z,
        ));
        let hit = cast_shapes(
            &moving_pose,
            velocity,
            &moving_shape,
            &obstacle_pose,
            Vector::ZERO,
            &obstacle_shape,
            options,
        )
        .map_err(|_| CharacterCollisionQueryError::UnsupportedBackendQuery)?;
        let hit = hit.map(|mut hit| {
            hit.witness2 += Vector::new(obstacle.center.x, obstacle.center.y, obstacle.center.z);
            hit
        });
        keep_nearest_character_hit(
            &mut best,
            CharacterCollisionSource::ActiveEntity(obstacle.id),
            hit,
        );
    }
    Ok((best, stats))
}

pub fn character_capsule_overlap_obstacles(
    capsule: CharacterCapsule,
    obstacles: &[CharacterObstacle],
) -> Result<Option<CharacterCapsuleOverlap>, CharacterCollisionQueryError> {
    character_capsule_overlap_obstacles_with_stats(capsule, obstacles).map(|(overlap, _)| overlap)
}

pub fn character_capsule_overlap_obstacles_with_stats(
    capsule: CharacterCapsule,
    obstacles: &[CharacterObstacle],
) -> Result<
    (
        Option<CharacterCapsuleOverlap>,
        CharacterCollisionQueryStats,
    ),
    CharacterCollisionQueryError,
> {
    let (capsule, _) = admit_character_query(capsule, WorldVec::ZERO, 0.0)?;
    let capsule_pose = Pose::translation(capsule.center.x, capsule.center.y, capsule.center.z);
    let capsule_shape = Capsule::new_y(capsule.half_height, capsule.radius);
    let mut best = None;
    let mut stats = CharacterCollisionQueryStats::default();
    for obstacle in obstacles {
        validate_obstacle(*obstacle)?;
        stats.active_obstacle_candidates = stats.active_obstacle_candidates.saturating_add(1);
        stats.active_obstacle_narrow_phase_queries =
            stats.active_obstacle_narrow_phase_queries.saturating_add(1);
        let obstacle_pose =
            Pose::translation(obstacle.center.x, obstacle.center.y, obstacle.center.z);
        let obstacle_shape = Cuboid::new(Vector::new(
            obstacle.half_extents.x,
            obstacle.half_extents.y,
            obstacle.half_extents.z,
        ));
        let result = contact(
            &capsule_pose,
            &capsule_shape,
            &obstacle_pose,
            &obstacle_shape,
            0.0,
        )
        .map_err(|_| CharacterCollisionQueryError::UnsupportedBackendQuery)?;
        keep_deepest_character_overlap(
            &mut best,
            CharacterCollisionSource::ActiveEntity(obstacle.id),
            result,
        );
    }
    Ok((best, stats))
}

impl CollisionProjection {
    /// Build a fresh projection over every resident chunk of `world`.
    pub fn build(world: &VoxelWorld) -> Self {
        Self::build_with_offset(world, WorldVec::ZERO)
    }

    /// Build a projection translated into a runtime coordinate frame.
    ///
    /// The canonical voxel world remains unchanged. This is used when a generated
    /// volume is authored in grid-local positive coordinates but its runtime room
    /// frame is centered around the origin.
    pub fn build_with_offset(world: &VoxelWorld, world_offset: WorldVec) -> Self {
        let mut proj = Self {
            grid: world.grid(),
            world_offset,
            shape_shift: WorldVec::ZERO,
            chunks: BTreeMap::new(),
            changes: ChunkChanges::default(),
            has_surfaces: false,
            unbounded: BTreeSet::new(),
            static_meshes: StaticMeshCollisionProjection::default(),
            version: 0,
        };
        for (coord, chunk) in world.resident_chunks() {
            proj.set_chunk(coord, chunk);
        }
        proj.version = 1;
        proj
    }

    pub fn grid(&self) -> VoxelGridSpec {
        self.grid
    }

    /// Move the projection into the frame of a world origin moved by
    /// `delta` (the old origin less the new), where `grid` places the
    /// voxels. The shapes stay as built: only the translation queries place
    /// them with changes, so this costs the same with any number of chunks
    /// or static meshes resident. The version stays: the same shapes stand
    /// in a moved frame, and a character's support survives it.
    pub fn rebase(
        &mut self,
        grid: VoxelGridSpec,
        delta: WorldVec,
    ) -> Result<(), StaticMeshCollisionError> {
        self.static_meshes.rebase(delta)?;
        self.grid = grid;
        self.shape_shift = self.shape_shift + delta;
        Ok(())
    }

    /// Where the chunk shapes sit in the runtime frame.
    fn shape_pose(&self) -> Pose {
        let shift = self.shape_shift;
        Pose::translation(shift.x, shift.y, shift.z)
    }

    /// A runtime-frame point in the frame the chunk shapes were built in.
    fn shape_point(&self, point: WorldPos) -> Vector {
        world_to_point(point - self.shape_shift)
    }

    /// A chunk collider's cached bounds in the runtime frame.
    fn collider_bounds(&self, collider: &ChunkCollider) -> Option<WorldAabb> {
        collider
            .bounds
            .map(|bounds| bounds.shifted(self.shape_shift))
    }

    /// The projection version (incremented on each build/rebuild/reconcile change).
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Number of chunks that currently have a collider (non-empty chunks).
    pub fn collider_count(&self) -> usize {
        self.chunks.len()
    }

    pub fn static_mesh_revision(&self) -> u64 {
        self.static_meshes.revision()
    }

    pub fn static_mesh_asset_count(&self) -> usize {
        self.static_meshes.asset_count()
    }

    pub fn static_mesh_instance_count(&self) -> usize {
        self.static_meshes.instance_count()
    }

    /// Return one retained static-mesh instance's authored identity and current
    /// pose. The returned transform is a value snapshot for a call-local
    /// consumer; collision queries continue using the retained shape.
    pub fn static_mesh_instance(
        &self,
        id: StaticMeshInstanceId,
    ) -> Option<(StaticMeshAssetId, StaticMeshTransform)> {
        self.static_meshes.instance_descriptor(id)
    }

    /// Stable identity for retained static-mesh collision topology. Pose is
    /// excluded only for explicitly admitted moving instances; all other
    /// retained instances keep their complete pose in the identity.
    pub fn static_mesh_collision_topology_hash_excluding_pose(
        &self,
        moving_instances: &std::collections::BTreeSet<StaticMeshInstanceId>,
    ) -> u64 {
        self.static_meshes
            .topology_hash_excluding_pose(moving_instances)
    }

    /// Cast a local +Y capsule through the immutable voxel/static-mesh snapshot.
    /// Exact-distance ties retain deterministic source order: voxel chunks first,
    /// then static-mesh instance identity.
    pub fn cast_character_capsule(
        &self,
        capsule: CharacterCapsule,
        translation: WorldVec,
        contact_skin: f64,
    ) -> Result<Option<CharacterCapsuleCastHit>, CharacterCollisionQueryError> {
        self.cast_character_capsule_with_stats(capsule, translation, contact_skin)
            .map(|(hit, _)| hit)
    }

    /// The existing cast result together with internal fan-out facts. This
    /// preserves the source-compatible query while diagnostics can distinguish
    /// logical casts from actual Parry work.
    pub fn cast_character_capsule_with_stats(
        &self,
        capsule: CharacterCapsule,
        translation: WorldVec,
        contact_skin: f64,
    ) -> Result<
        (
            Option<CharacterCapsuleCastHit>,
            CharacterCollisionQueryStats,
        ),
        CharacterCollisionQueryError,
    > {
        let (capsule, contact_skin) = admit_character_query(capsule, translation, contact_skin)?;
        let moving_pose = Pose::translation(capsule.center.x, capsule.center.y, capsule.center.z);
        let moving_shape = Capsule::new_y(capsule.half_height, capsule.radius);
        let velocity = Vector::new(translation.x, translation.y, translation.z);
        let (obstacle_pose, static_pose) = (self.shape_pose(), self.static_meshes.shape_pose());
        let options = character_cast_options(contact_skin);
        let mut best: Option<CharacterCapsuleCastHit> = None;
        let query_bounds = swept_capsule_bounds(capsule, translation, contact_skin);
        let start = self.shape_point(capsule.center);
        let around = capsule.radius + contact_skin;
        let (candidates, approached) = self.approached(
            query_bounds,
            &ParryRay::new(start, velocity),
            options.max_time_of_impact,
            Vector::new(around, around + capsule.half_height, around),
        );
        let mut stats = CharacterCollisionQueryStats {
            voxel_candidates: candidates,
            ..CharacterCollisionQueryStats::default()
        };
        for Approached {
            entry,
            coord,
            collider,
            part,
            ..
        } in approached
        {
            let source = CharacterCollisionSource::VoxelChunk(*coord);
            // The nearest hit stands against what is met no sooner; of equal
            // times, the first source's does.
            if best.as_ref().is_some_and(|best| {
                best.time_of_impact < entry || best.time_of_impact == entry && best.source <= source
            }) {
                continue;
            }
            let (shape_pose, shape): (Pose, &dyn Shape) = match (part, &collider.cubes) {
                (Some(part), _) => (obstacle_pose, &*part.shape),
                (None, Some(cubes)) => (
                    Pose::from_translation(obstacle_pose.translation + cubes.offset()),
                    cubes.shape(),
                ),
                (None, None) => continue,
            };
            stats.voxel_narrow_phase_queries = stats.voxel_narrow_phase_queries.saturating_add(1);
            let hit = cast_capsule(
                &moving_pose,
                velocity,
                &moving_shape,
                &shape_pose,
                shape,
                best.as_ref().map_or(1.0, |best| best.time_of_impact),
                options,
            )
            .map_err(|_| CharacterCollisionQueryError::UnsupportedBackendQuery)?;
            keep_nearest_character_hit(&mut best, source, placed(hit, &shape_pose));
        }
        for (instance, asset, shape) in self.static_meshes.near(query_bounds) {
            stats.static_mesh_candidates = stats.static_mesh_candidates.saturating_add(1);
            stats.static_mesh_narrow_phase_queries =
                stats.static_mesh_narrow_phase_queries.saturating_add(1);
            let hit = cast_capsule(
                &moving_pose,
                velocity,
                &moving_shape,
                &static_pose,
                shape.as_ref(),
                best.as_ref().map_or(1.0, |best| best.time_of_impact),
                options,
            )
            .map_err(|_| CharacterCollisionQueryError::UnsupportedBackendQuery)?;
            keep_nearest_character_hit(
                &mut best,
                CharacterCollisionSource::StaticMesh { instance, asset },
                placed(hit, &static_pose),
            );
        }
        Ok((best, stats))
    }

    /// Return the deepest current capsule overlap, with deterministic source
    /// ordering on equal penetration. Repeated calls after bounded correction
    /// let the character service recover multiple simultaneous overlaps.
    pub fn character_capsule_overlap(
        &self,
        capsule: CharacterCapsule,
    ) -> Result<Option<CharacterCapsuleOverlap>, CharacterCollisionQueryError> {
        self.character_capsule_overlap_with_stats(capsule)
            .map(|(overlap, _)| overlap)
    }

    /// Whether the capsule overlaps any voxel or static-mesh collision, the
    /// same overlap [`Self::character_capsule_overlap`] finds, stopping at the
    /// first rather than measuring the deepest.
    pub fn character_capsule_intersects(
        &self,
        capsule: CharacterCapsule,
    ) -> Result<bool, CharacterCollisionQueryError> {
        let meets = self.character_capsule_meets(capsule, WorldVec::ZERO)?;
        Ok(meets == Some(true))
    }

    pub fn character_capsule_overlap_with_stats(
        &self,
        capsule: CharacterCapsule,
    ) -> Result<
        (
            Option<CharacterCapsuleOverlap>,
            CharacterCollisionQueryStats,
        ),
        CharacterCollisionQueryError,
    > {
        let (capsule, _) = admit_character_query(capsule, WorldVec::ZERO, 0.0)?;
        let capsule_pose = Pose::translation(capsule.center.x, capsule.center.y, capsule.center.z);
        let capsule_shape = Capsule::new_y(capsule.half_height, capsule.radius);
        let (obstacle_pose, static_pose) = (self.shape_pose(), self.static_meshes.shape_pose());
        let mut best = None;
        let query_bounds = swept_capsule_bounds(capsule, WorldVec::ZERO, 0.0);
        let built_bounds = self.where_built(query_bounds);
        let mut stats = CharacterCollisionQueryStats::default();
        // The capsule where the cube shapes were built.
        let built = CharacterCapsule {
            center: capsule.center - self.shape_shift,
            ..capsule
        };
        for (coord, collider) in self.character_candidates(query_bounds) {
            if !character_query_may_intersect(query_bounds, self.collider_bounds(collider)) {
                continue;
            }
            stats.voxel_candidates = stats.voxel_candidates.saturating_add(1);
            let source = CharacterCollisionSource::VoxelChunk(*coord);
            if let Some(cubes) = &collider.cubes {
                stats.voxel_narrow_phase_queries =
                    stats.voxel_narrow_phase_queries.saturating_add(1);
                let contact = match cubes {
                    ChunkCubes::Compound(compound) => overlap::capsule_in_boxes(built, compound)
                        .map(|mut contact| {
                            contact.point1 += obstacle_pose.translation;
                            contact.point2 += obstacle_pose.translation;
                            contact
                        }),
                    ChunkCubes::Voxels { shape, pose, .. } => {
                        let chunk_pose =
                            Pose::from_translation(obstacle_pose.translation + pose.translation);
                        overlap::capsule_in_shape(
                            &capsule_pose,
                            &capsule_shape,
                            &chunk_pose,
                            &**shape,
                        )
                        .map_err(|_| CharacterCollisionQueryError::UnsupportedBackendQuery)?
                    }
                };
                keep_deepest_character_overlap(&mut best, source, contact);
            }
            for shape in collider.surfaces_within(built_bounds) {
                stats.voxel_narrow_phase_queries =
                    stats.voxel_narrow_phase_queries.saturating_add(1);
                let result =
                    overlap::capsule_in_shape(&capsule_pose, &capsule_shape, &obstacle_pose, shape)
                        .map_err(|_| CharacterCollisionQueryError::UnsupportedBackendQuery)?;
                keep_deepest_character_overlap(&mut best, source, result);
            }
        }
        for (instance, asset, shape) in self.static_meshes.near(query_bounds) {
            stats.static_mesh_candidates = stats.static_mesh_candidates.saturating_add(1);
            stats.static_mesh_narrow_phase_queries =
                stats.static_mesh_narrow_phase_queries.saturating_add(1);
            let result = overlap::capsule_in_shape(
                &capsule_pose,
                &capsule_shape,
                &static_pose,
                shape.as_ref(),
            )
            .map_err(|_| CharacterCollisionQueryError::UnsupportedBackendQuery)?;
            keep_deepest_character_overlap(
                &mut best,
                CharacterCollisionSource::StaticMesh { instance, asset },
                result,
            );
        }
        Ok((best, stats))
    }

    /// The voxel or static-mesh surface nearest a ball within `reach` of its
    /// rim, or the deepest overlap when the ball is inside collision. The
    /// normal points from the surface to the ball's centre, so near a convex
    /// edge it turns about the edge as the ball moves past it.
    pub fn nearest_character_surface(
        &self,
        center: WorldPos,
        radius: f64,
        reach: f64,
    ) -> Result<Option<CharacterSurfaceContact>, CharacterCollisionQueryError> {
        let probe = CharacterCapsule {
            center,
            half_height: 0.0,
            radius,
        };
        let (probe, reach) = admit_character_query(probe, WorldVec::ZERO, reach)?;
        let radius = probe.radius;
        let ball_pose = Pose::translation(center.x, center.y, center.z);
        let ball = Ball::new(radius);
        let (obstacle_pose, static_pose) = (self.shape_pose(), self.static_meshes.shape_pose());
        let query_bounds = swept_capsule_bounds(probe, WorldVec::ZERO, reach);
        let built_bounds = self.where_built(query_bounds);
        let mut best: Option<CharacterSurfaceContact> = None;
        let mut keep = |source: CharacterCollisionSource, pose: &Pose, shape: &dyn Shape| {
            let found = contact(&ball_pose, &ball, pose, shape, reach)
                .map_err(|_| CharacterCollisionQueryError::UnsupportedBackendQuery)?;
            let Some(found) = found else {
                return Ok(());
            };
            let distance = found.dist + radius;
            if best.as_ref().is_some_and(|current| {
                current.distance < distance
                    || (current.distance == distance && current.source <= source)
            }) {
                return Ok(());
            }
            let point = WorldPos::new(found.point2.x, found.point2.y, found.point2.z);
            let away = center - point;
            let length = away.length();
            // Off the surface the normal is the way back to the centre; in
            // or on it, the surface's own.
            let normal = if found.dist > 0.0 && length > 1.0e-9 {
                WorldVec::new(away.x / length, away.y / length, away.z / length)
            } else {
                WorldVec::new(found.normal2.x, found.normal2.y, found.normal2.z)
            };
            best = Some(CharacterSurfaceContact {
                source,
                point,
                normal,
                distance,
            });
            Ok::<_, CharacterCollisionQueryError>(())
        };
        for (coord, collider) in self.character_candidates(query_bounds) {
            if !character_query_may_intersect(query_bounds, self.collider_bounds(collider)) {
                continue;
            }
            for (offset, shape) in collider.shapes_within(built_bounds) {
                let pose = Pose::from_translation(obstacle_pose.translation + offset);
                keep(CharacterCollisionSource::VoxelChunk(*coord), &pose, shape)?;
            }
        }
        for (instance, asset, shape) in self.static_meshes.near(query_bounds) {
            keep(
                CharacterCollisionSource::StaticMesh { instance, asset },
                &static_pose,
                shape.as_ref(),
            )?;
        }
        Ok(best)
    }

    #[cfg(test)]
    fn cast_character_capsule_full_scan_for_test(
        &self,
        capsule: CharacterCapsule,
        translation: WorldVec,
        contact_skin: f64,
    ) -> Result<Option<CharacterCapsuleCastHit>, CharacterCollisionQueryError> {
        let (capsule, contact_skin) = admit_character_query(capsule, translation, contact_skin)?;
        let moving_pose = Pose::translation(capsule.center.x, capsule.center.y, capsule.center.z);
        let moving_shape = Capsule::new_y(capsule.half_height, capsule.radius);
        let velocity = Vector::new(translation.x, translation.y, translation.z);
        let options = ShapeCastOptions {
            max_time_of_impact: 1.0,
            target_distance: contact_skin,
            stop_at_penetration: true,
            compute_impact_geometry_on_penetration: true,
        };
        let (obstacle_pose, static_pose) = (self.shape_pose(), self.static_meshes.shape_pose());
        let mut best = None;
        for (coord, collider) in &self.chunks {
            for (offset, shape) in collider.shapes_within(None) {
                let pose = Pose::from_translation(obstacle_pose.translation + offset);
                let hit = cast_shapes(
                    &moving_pose,
                    velocity,
                    &moving_shape,
                    &pose,
                    Vector::ZERO,
                    shape,
                    options,
                )
                .map_err(|_| CharacterCollisionQueryError::UnsupportedBackendQuery)?;
                keep_nearest_character_hit(
                    &mut best,
                    CharacterCollisionSource::VoxelChunk(*coord),
                    placed(hit, &pose),
                );
            }
        }
        for (instance, asset, shape, _) in self.static_meshes.character_shapes() {
            let hit = cast_shapes(
                &moving_pose,
                velocity,
                &moving_shape,
                &static_pose,
                Vector::ZERO,
                shape.as_ref(),
                options,
            )
            .map_err(|_| CharacterCollisionQueryError::UnsupportedBackendQuery)?;
            keep_nearest_character_hit(
                &mut best,
                CharacterCollisionSource::StaticMesh { instance, asset },
                placed(hit, &static_pose),
            );
        }
        Ok(best)
    }

    pub fn replace_static_meshes(
        &mut self,
        assets: impl IntoIterator<Item = StaticMeshColliderAsset>,
        instances: impl IntoIterator<Item = StaticMeshColliderInstance>,
    ) -> Result<StaticMeshCollisionReceipt, StaticMeshCollisionError> {
        self.static_meshes.replace_all(assets, instances)
    }

    pub fn apply_static_mesh_residency(
        &mut self,
        assets: impl IntoIterator<Item = StaticMeshColliderAsset>,
        instances: impl IntoIterator<Item = StaticMeshColliderInstance>,
        removed_assets: impl IntoIterator<Item = StaticMeshAssetId>,
        removed_instances: impl IntoIterator<Item = StaticMeshInstanceId>,
    ) -> Result<StaticMeshCollisionReceipt, StaticMeshCollisionError> {
        self.static_meshes
            .apply_residency(assets, instances, removed_assets, removed_instances)
    }

    /// The static-mesh colliders, to plan a residency delta against
    /// ([`StaticMeshCollisionProjection::plan_residency`]).
    pub fn static_meshes(&self) -> &StaticMeshCollisionProjection {
        &self.static_meshes
    }

    /// Install a planned static-mesh delta and its baked instances.
    pub fn install_static_mesh_residency(
        &mut self,
        plan: StaticMeshResidencyPlan,
        baked: StaticMeshBaked,
    ) -> Result<StaticMeshCollisionReceipt, StaticMeshCollisionError> {
        self.static_meshes.install_residency(plan, baked)
    }

    /// Preserve the caller-owned derived static-mesh projection while voxel
    /// authority is rebuilt transactionally.
    pub fn copy_static_meshes_from(&mut self, source: &Self) {
        self.static_meshes = source.static_meshes.clone();
    }

    /// Whether `chunk` currently has a collider in the projection.
    pub fn has_collider(&self, chunk: ChunkCoord) -> bool {
        self.chunks.contains_key(&chunk)
    }

    /// Deterministic iterator over chunks that have colliders.
    pub fn collider_chunks(&self) -> impl Iterator<Item = ChunkCoord> + '_ {
        self.chunks.keys().copied()
    }

    /// Build/replace the collider for one chunk from its current voxels, as
    /// merged boxes. Drops the entry if the chunk has become all-empty.
    fn set_chunk(&mut self, coord: ChunkCoord, chunk: &VoxelChunk) {
        let prepared = self.prepare_chunk(coord, chunk);
        self.install_chunk_parts(coord, prepared);
    }

    /// A projection holding only the colliders of `coords`: everything
    /// [`Self::prepare_chunk`] and [`Self::prepare_chunk_parts`] read for
    /// them, so their replacements can be prepared on another thread.
    pub fn chunk_subset(&self, coords: impl IntoIterator<Item = ChunkCoord>) -> Self {
        Self {
            grid: self.grid,
            world_offset: self.world_offset,
            shape_shift: self.shape_shift,
            chunks: coords
                .into_iter()
                .filter_map(|coord| Some((coord, self.chunks.get(&coord)?.clone())))
                .collect(),
            changes: ChunkChanges::unknown(),
            has_surfaces: false,
            unbounded: BTreeSet::new(),
            static_meshes: StaticMeshCollisionProjection::default(),
            version: self.version,
        }
    }

    /// The parts [`Self::set_chunk`] would install for a chunk of cube
    /// voxels, built without changing the projection.
    pub fn prepare_chunk(&self, coord: ChunkCoord, chunk: &VoxelChunk) -> PreparedChunkParts {
        self.prepare_colliding_chunk(coord, chunk, |_| true)
    }

    /// [`Self::prepare_chunk`] with only the solid voxels `collides` takes.
    pub fn prepare_colliding_chunk(
        &self,
        coord: ChunkCoord,
        chunk: &VoxelChunk,
        collides: impl Fn(VoxelValue) -> bool,
    ) -> PreparedChunkParts {
        let mut cells = CellRows::new(&self.grid);
        cells.put_chunk(chunk, |value| {
            collision_class(value) == CollisionClass::Solid && collides(value)
        });
        self.prepare_parts(coord, cells, 0, |_| ChunkSurfaceParts::Whole(Vec::new()))
    }

    /// Reconcile a batch of changed chunks (e.g. the partition's drained dirty set)
    /// deterministically. One version bump for the whole batch.
    pub fn reconcile(&mut self, world: &VoxelWorld, changed: &[ChunkCoord]) {
        for &coord in changed {
            match world.get(coord) {
                Some(chunk) => self.set_chunk(coord, chunk),
                None => {
                    self.drop_collider(coord);
                }
            }
        }
        self.version += 1;
    }

    /// The parts [`Self::install_chunk_parts`] installs, built without
    /// changing the projection, so several chunks' can be built at once.
    /// `surface` is asked for the chunk's surface when `surface_key` is not
    /// that of the surface it has, and is given that one's key.
    pub fn prepare_chunk_parts(
        &self,
        coord: ChunkCoord,
        cube_voxels: &[VoxelCoord],
        surface_key: u64,
        surface: impl FnOnce(Option<u64>) -> ChunkSurfaceParts,
    ) -> PreparedChunkParts {
        let mut cells = CellRows::new(&self.grid);
        let origin = self.grid.chunk_origin_voxel(coord);
        for voxel in cube_voxels {
            cells.put([voxel.x - origin.x, voxel.y - origin.y, voxel.z - origin.z]);
        }
        self.prepare_parts(coord, cells, surface_key, surface)
    }

    fn prepare_parts(
        &self,
        coord: ChunkCoord,
        cells: CellRows,
        surface_key: u64,
        surface: impl FnOnce(Option<u64>) -> ChunkSurfaceParts,
    ) -> PreparedChunkParts {
        let origin = self.grid.chunk_origin_voxel(coord);
        let previous = self.chunks.get(&coord);
        let (boxes, cubes): (Arc<[VoxelBox]>, Option<ChunkCubes>) = match cells
            .merge_boxes_up_to(origin, VOXEL_COLLIDER_THRESHOLD)
        {
            Some(boxes) => {
                let kept_cubes = previous
                    .filter(|previous| {
                        matches!(previous.cubes, Some(ChunkCubes::Compound(_)) | None)
                            && *previous.boxes == *boxes
                    })
                    .map(|previous| previous.cubes.clone());
                let cubes = kept_cubes.unwrap_or_else(|| {
                    (!boxes.is_empty()).then(|| {
                        let parts = boxes
                            .iter()
                            .map(|cells| {
                                let (low, _) = self.grid.voxel_bounds_world(cells.min);
                                let (_, high) = self.grid.voxel_bounds_world(cells.max);
                                let center = WorldPos::new(
                                    (low.x + high.x) * 0.5,
                                    (low.y + high.y) * 0.5,
                                    (low.z + high.z) * 0.5,
                                ) + self.world_offset
                                    - self.shape_shift;
                                (
                                    Pose::translation(center.x, center.y, center.z),
                                    SharedShape::cuboid(
                                        (high.x - low.x) * 0.5,
                                        (high.y - low.y) * 0.5,
                                        (high.z - low.z) * 0.5,
                                    ),
                                )
                            })
                            .collect();
                        ChunkCubes::Compound(Arc::new(Compound::new(parts)))
                    })
                });
                (boxes.into(), cubes)
            }
            None => {
                let kept = previous.and_then(|previous| match &previous.cubes {
                    Some(ChunkCubes::Voxels { shape, pose, words })
                        if words.as_ref() == cells.words.as_slice() =>
                    {
                        Some(ChunkCubes::Voxels {
                            shape: Arc::clone(shape),
                            pose: *pose,
                            words: Arc::clone(words),
                        })
                    }
                    _ => None,
                });
                let cubes = kept.unwrap_or_else(|| {
                    let keys = cells.voxel_keys();
                    let (low, _) = self.grid.voxel_bounds_world(origin);
                    let base = low + self.world_offset - self.shape_shift;
                    ChunkCubes::Voxels {
                        shape: Arc::new(Voxels::new(Vector::splat(self.grid.voxel_size()), &keys)),
                        pose: Pose::translation(base.x, base.y, base.z),
                        words: Arc::from(cells.words.into_boxed_slice()),
                    }
                });
                (Arc::from([]), Some(cubes))
            }
        };
        let kept_surface = previous
            .and_then(|previous| previous.surface.as_ref())
            .filter(|previous| previous.key == surface_key)
            .cloned();
        let surface = kept_surface.or_else(|| {
            let installed = previous.and_then(|previous| previous.surface.as_ref());
            let (mut parts, built) = match surface(installed.map(|surface| surface.key)) {
                ChunkSurfaceParts::Whole(built) => (Vec::new(), built),
                ChunkSurfaceParts::Changed { replaced, parts } => (
                    installed.map_or_else(Vec::new, |surface| {
                        surface
                            .parts
                            .iter()
                            .filter(|part| !replaced.contains(&part.part))
                            .cloned()
                            .collect()
                    }),
                    parts,
                ),
            };
            parts.extend(
                built
                    .into_iter()
                    .filter_map(|(part, surface)| self.surface_part(part, surface)),
            );
            parts.sort_by_key(|part| part.part);
            (!parts.is_empty()).then(|| ChunkSurface {
                key: surface_key,
                parts: parts.into(),
            })
        });
        PreparedChunkParts {
            boxes,
            cubes,
            surface,
        }
    }

    fn surface_part(&self, part: u32, surface: ChunkSurfaceCollider) -> Option<ChunkSurfacePart> {
        if surface.triangles.is_empty() {
            return None;
        }
        let offset = self.world_offset - self.shape_shift;
        let vertices = surface
            .positions
            .iter()
            .map(|p| Vector::new(p[0] + offset.x, p[1] + offset.y, p[2] + offset.z))
            .collect();
        // Containment reads the nearest triangle's own normal, so the mesh
        // needs no merged topology. What slides over it would catch on the
        // edges between its triangles without their normals, but few parts
        // are ever touched.
        let flags = TriMeshFlags::FIX_INTERNAL_EDGES_ONCE_TOUCHED;
        let shape = TriMesh::with_flags(vertices, surface.triangles, flags).ok()?;
        debug_assert_eq!(shape.indices().len(), surface.owners.len());
        Some(ChunkSurfacePart {
            part,
            bounds: shape_world_aabb(&shape),
            shape: Arc::new(shape),
            owners: surface.owners.into(),
        })
    }

    /// Install one chunk's parts from [`Self::prepare_chunk_parts`] or
    /// [`Self::prepare_chunk`]. Does not bump the version.
    pub fn install_chunk_parts(&mut self, coord: ChunkCoord, prepared: PreparedChunkParts) {
        let PreparedChunkParts {
            boxes,
            cubes,
            surface,
        } = prepared;
        self.has_surfaces |= surface.is_some();
        if cubes.is_none() && surface.is_none() {
            self.drop_collider(coord);
            return;
        }
        // One part of unknown bounds leaves the chunk's unknown.
        let bounds = cubes
            .iter()
            .map(ChunkCubes::world_aabb)
            .chain(
                surface
                    .iter()
                    .flat_map(|surface| surface.parts.iter().map(|part| part.bounds)),
            )
            .reduce(|left, right| Some(left?.union(right?)))
            .expect("an empty collider was removed");
        self.note_bounds(coord, bounds);
        self.chunks.insert(
            coord,
            ChunkCollider {
                cubes,
                boxes,
                surface,
                bounds,
            },
        );
        self.changes.note(coord, self.chunks.len());
    }

    /// Drop one chunk's collider. Does not bump the version.
    pub fn remove_chunk(&mut self, coord: ChunkCoord) {
        self.drop_collider(coord);
    }

    fn drop_collider(&mut self, coord: ChunkCoord) {
        if self.chunks.remove(&coord).is_some() {
            self.changes.note(coord, self.chunks.len());
        }
        self.unbounded.remove(&coord);
    }

    fn note_bounds(&mut self, coord: ChunkCoord, bounds: Option<WorldAabb>) {
        if bounds.is_some() {
            self.unbounded.remove(&coord);
        } else {
            self.unbounded.insert(coord);
        }
    }

    /// The chunk colliders a character query sweeping through `bounds` can
    /// touch, in chunk order: those in the chunks the bounds cover (one cell
    /// wider with reconstructed surfaces, as for box queries), or every chunk
    /// when the bounds or a collider's bounds are unknown.
    fn character_candidates(
        &self,
        bounds: Option<WorldAabb>,
    ) -> Vec<(&ChunkCoord, &ChunkCollider)> {
        // A box spanning more chunk cells than there are colliders is
        // cheaper to answer by scanning them; this also keeps far or unbounded
        // queries out of the chunk arithmetic.
        let chunk_extent = |low: f64, high: f64, cells: u32| {
            (high - low) / (self.grid.voxel_size() * f64::from(cells)) + 3.0
        };
        let dims = self.grid.chunk_dims();
        let compact = |bounds: &WorldAabb| {
            let cells = chunk_extent(bounds.min.x, bounds.max.x, dims.x())
                * chunk_extent(bounds.min.y, bounds.max.y, dims.y())
                * chunk_extent(bounds.min.z, bounds.max.z, dims.z());
            cells.is_finite() && cells < self.chunks.len() as f64
        };
        match bounds {
            Some(bounds) if self.unbounded.is_empty() && compact(&bounds) => {
                // A query touching a chunk boundary meets the voxel faces on
                // both sides of it, so the span reaches one voxel further.
                let voxel = self.grid.voxel_size();
                let margin = WorldVec::new(voxel, voxel, voxel);
                let span = self.chunk_span(bounds.min - margin, bounds.max + margin);
                let mut candidates: Vec<_> = span
                    .iter()
                    .filter_map(|chunk| self.chunks.get_key_value(&chunk))
                    .collect();
                candidates.sort_unstable_by_key(|(chunk, _)| **chunk);
                candidates
            }
            _ => self.chunks.iter().collect(),
        }
    }

    /// Visit resident chunk colliders whose padded box
    /// `[c * span - pad, (c + 1) * span + pad]` intersects the ray
    /// `ray_origin + t * ray_dir` for `t in [0, max_t]`.
    ///
    /// When the projection has no unbounded colliders and the ray stays within
    /// safe integer chunk coordinates with a bounded step count, traverses only
    /// pierced chunks in non-decreasing padded-box entry order via a 3D
    /// Amanatides-Woo active-box DDA with zero heap allocation. The visitor may
    /// tighten `*reach` (causing the DDA to exit early once the next chunk's
    /// entry exceeds `*reach`) or return `true` to stop immediately.
    ///
    /// `scan_multiplier` bounds how many estimated DDA chunk lookups are
    /// allowed relative to `self.chunks.len()` before falling back to scanning
    /// resident chunks (higher for early-exiting rays, `1.0` when all pierced
    /// chunks must be collected).
    fn visit_ray_chunks<'a>(
        &'a self,
        ray_origin: WorldPos,
        ray_dir: [f64; 3],
        max_t: f64,
        pad: [f64; 3],
        scan_multiplier: f64,
        mut visit: impl FnMut(&'a ChunkCoord, &'a ChunkCollider, &mut f64) -> bool,
    ) {
        if self.chunks.is_empty() {
            return;
        }
        let mut reach = max_t;
        // Safe chunk-coordinate envelope where `coord * span ± pad` retains
        // comfortable precision above `APPROACH_SLACK` and never overflows `i64`.
        const SAFE_CHUNK_ABS: f64 = 1.0e8;

        let dims = self.grid.chunk_dims().to_array();
        let voxel = self.grid.voxel_size();
        let span = [
            f64::from(dims[0]) * voxel,
            f64::from(dims[1]) * voxel,
            f64::from(dims[2]) * voxel,
        ];
        let origin_world = self.grid.origin_world() + self.world_offset;
        let grid_origin = [origin_world.x, origin_world.y, origin_world.z];
        let ray_start = [ray_origin.x, ray_origin.y, ray_origin.z];

        let can_dda = self.unbounded.is_empty()
            && (0..3).all(|a| {
                let end_world = ray_start[a] + ray_dir[a] * max_t;
                let start_c = (ray_start[a] - grid_origin[a]) / span[a];
                let end_c = (end_world - grid_origin[a]) / span[a];
                let pad_c = pad[a] / span[a];
                start_c.is_finite()
                    && end_c.is_finite()
                    && pad_c.is_finite()
                    && ray_start[a].abs() + pad[a] < SAFE_CHUNK_ABS
                    && end_world.abs() + pad[a] < SAFE_CHUNK_ABS
                    && start_c.abs() + pad_c < SAFE_CHUNK_ABS
                    && end_c.abs() + pad_c < SAFE_CHUNK_ABS
            });

        if can_dda {
            let mut lo = [0_i64; 3];
            let mut hi = [0_i64; 3];
            let mut slab_width = [1.0_f64; 3];
            let mut crossings = [0.0_f64; 3];
            for a in 0..3 {
                lo[a] = ((ray_start[a] - grid_origin[a] - pad[a]) / span[a]).floor() as i64;
                hi[a] = ((ray_start[a] - grid_origin[a] + pad[a]) / span[a]).floor() as i64;
                if ray_dir[a] == 0.0 {
                    slab_width[a] = (hi[a] - lo[a] + 1) as f64;
                    crossings[a] = 0.0;
                } else {
                    slab_width[a] = ((2.0 * pad[a]) / span[a]).ceil() + 1.0;
                    crossings[a] = (max_t * ray_dir[a].abs() / span[a]).ceil() + 1.0;
                }
            }
            let init_cells = ((hi[0] - lo[0] + 1) as f64)
                * ((hi[1] - lo[1] + 1) as f64)
                * ((hi[2] - lo[2] + 1) as f64);
            let est_lookups = init_cells
                + crossings[0] * slab_width[1] * slab_width[2]
                + crossings[1] * slab_width[0] * slab_width[2]
                + crossings[2] * slab_width[0] * slab_width[1];
            let limit = (self.chunks.len() as f64 * scan_multiplier)
                .max(if scan_multiplier > 1.0 { 256.0 } else { 0.0 });

            if est_lookups.is_finite() && est_lookups <= limit {
                // `ChunkCoord` is ordered by `(x, y, z)`, so first/last give
                // exact resident X bounds in O(log N) for cheap out-of-world culling.
                let min_x = self.chunks.first_key_value().expect("non-empty chunks").0.x;
                let max_x = self.chunks.last_key_value().expect("non-empty chunks").0.x;
                if ray_dir[0] == 0.0 && (hi[0] < min_x || lo[0] > max_x) {
                    return;
                }
                if (ray_dir[0] > 0.0 && lo[0] > max_x) || (ray_dir[0] < 0.0 && hi[0] < min_x) {
                    return;
                }

                // Test the initial active chunk box at `t = 0`.
                let x_lo = lo[0].max(min_x);
                let x_hi = hi[0].min(max_x);
                for x in x_lo..=x_hi {
                    for y in lo[1]..=hi[1] {
                        for z in lo[2]..=hi[2] {
                            let coord = ChunkCoord::new(x, y, z);
                            if let Some((coord, collider)) = self.chunks.get_key_value(&coord) {
                                if visit(coord, collider, &mut reach) {
                                    return;
                                }
                            }
                        }
                    }
                }

                let enter_time = |a: usize, lo: &[i64; 3], hi: &[i64; 3]| -> f64 {
                    if ray_dir[a] > 0.0 {
                        let plane = grid_origin[a] + (hi[a] + 1) as f64 * span[a] - pad[a];
                        (plane - ray_start[a]) / ray_dir[a]
                    } else if ray_dir[a] < 0.0 {
                        let plane = grid_origin[a] + lo[a] as f64 * span[a] + pad[a];
                        (plane - ray_start[a]) / ray_dir[a]
                    } else {
                        f64::INFINITY
                    }
                };
                let exit_time = |a: usize, lo: &[i64; 3], hi: &[i64; 3]| -> f64 {
                    if ray_dir[a] > 0.0 {
                        let plane = grid_origin[a] + (lo[a] + 1) as f64 * span[a] + pad[a];
                        (plane - ray_start[a]) / ray_dir[a]
                    } else if ray_dir[a] < 0.0 {
                        let plane = grid_origin[a] + hi[a] as f64 * span[a] - pad[a];
                        (plane - ray_start[a]) / ray_dir[a]
                    } else {
                        f64::INFINITY
                    }
                };

                let mut t_enter = [
                    enter_time(0, &lo, &hi),
                    enter_time(1, &lo, &hi),
                    enter_time(2, &lo, &hi),
                ];
                let mut t_exit = [
                    exit_time(0, &lo, &hi),
                    exit_time(1, &lo, &hi),
                    exit_time(2, &lo, &hi),
                ];

                loop {
                    let enter_axis = if t_enter[0] <= t_enter[1] && t_enter[0] <= t_enter[2] {
                        0
                    } else if t_enter[1] <= t_enter[2] {
                        1
                    } else {
                        2
                    };
                    let exit_axis = if t_exit[0] <= t_exit[1] && t_exit[0] <= t_exit[2] {
                        0
                    } else if t_exit[1] <= t_exit[2] {
                        1
                    } else {
                        2
                    };
                    let next_enter = t_enter[enter_axis];
                    let next_exit = t_exit[exit_axis];
                    if next_enter > reach {
                        break;
                    }
                    // Process strictly earlier exits before enters; on ties
                    // process enters first so corner-touching chunks are never
                    // dropped.
                    if next_exit < next_enter {
                        let a = exit_axis;
                        if ray_dir[a] > 0.0 {
                            lo[a] += 1;
                            if a == 0 && lo[0] > max_x {
                                break;
                            }
                        } else {
                            hi[a] -= 1;
                            if a == 0 && hi[0] < min_x {
                                break;
                            }
                        }
                        t_exit[a] = exit_time(a, &lo, &hi);
                        continue;
                    }

                    let a = enter_axis;
                    let new_coord = if ray_dir[a] > 0.0 {
                        hi[a] += 1;
                        hi[a]
                    } else {
                        lo[a] -= 1;
                        lo[a]
                    };
                    t_enter[a] = enter_time(a, &lo, &hi);

                    match a {
                        0 => {
                            if (min_x..=max_x).contains(&new_coord) {
                                for y in lo[1]..=hi[1] {
                                    for z in lo[2]..=hi[2] {
                                        let coord = ChunkCoord::new(new_coord, y, z);
                                        if let Some((coord, collider)) =
                                            self.chunks.get_key_value(&coord)
                                        {
                                            if visit(coord, collider, &mut reach) {
                                                return;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        1 => {
                            let x_lo = lo[0].max(min_x);
                            let x_hi = hi[0].min(max_x);
                            for x in x_lo..=x_hi {
                                for z in lo[2]..=hi[2] {
                                    let coord = ChunkCoord::new(x, new_coord, z);
                                    if let Some((coord, collider)) =
                                        self.chunks.get_key_value(&coord)
                                    {
                                        if visit(coord, collider, &mut reach) {
                                            return;
                                        }
                                    }
                                }
                            }
                        }
                        _ => {
                            let x_lo = lo[0].max(min_x);
                            let x_hi = hi[0].min(max_x);
                            for x in x_lo..=x_hi {
                                for y in lo[1]..=hi[1] {
                                    let coord = ChunkCoord::new(x, y, new_coord);
                                    if let Some((coord, collider)) =
                                        self.chunks.get_key_value(&coord)
                                    {
                                        if visit(coord, collider, &mut reach) {
                                            return;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                return;
            }
        }

        for (coord, collider) in &self.chunks {
            if visit(coord, collider, &mut reach) {
                return;
            }
        }
    }

    /// The chunk shapes a box of half extents `around` can meet moving along
    /// `ray` (where the shapes were built) no further than `reach`, soonest
    /// first, and how many chunks they are of. `bounds` holds the whole
    /// movement.
    fn approached(
        &self,
        _bounds: Option<WorldAabb>,
        ray: &ParryRay,
        reach: Real,
        around: Vector,
    ) -> (u64, Vec<Approached<'_>>) {
        let around = around + Vector::splat(APPROACH_SLACK);
        // Unknown bounds are never passed over.
        let entry = |bounds: Option<WorldAabb>| match bounds {
            Some(WorldAabb { min, max }) => Aabb::new(
                Vector::new(min.x, min.y, min.z) - around,
                Vector::new(max.x, max.y, max.z) + around,
            )
            .cast_local_ray(ray, reach, true),
            None => Some(0.0),
        };
        let surface_pad = if self.has_surfaces {
            self.grid.voxel_size()
        } else {
            0.0
        };
        let pad = [
            around.x + surface_pad,
            around.y + surface_pad,
            around.z + surface_pad,
        ];
        let runtime_origin = WorldPos::new(
            ray.origin.x + self.shape_shift.x,
            ray.origin.y + self.shape_shift.y,
            ray.origin.z + self.shape_shift.z,
        );
        let mut chunks = 0;
        let mut approached = Vec::new();
        self.visit_ray_chunks(
            runtime_origin,
            [ray.dir.x, ray.dir.y, ray.dir.z],
            reach,
            pad,
            1.0,
            |coord, collider, _| {
                let Some(chunk_entry) = entry(collider.bounds) else {
                    return false;
                };
                chunks += 1;
                let cubes = collider.cubes.as_ref().map(|_| (chunk_entry, None));
                let parts = collider
                    .surfaces()
                    .iter()
                    .filter_map(|part| Some((entry(part.bounds)?, Some(part))));
                for (entry, part) in cubes.into_iter().chain(parts) {
                    approached.push(Approached {
                        entry,
                        order: approached.len(),
                        coord,
                        collider,
                        part,
                    });
                }
                false
            },
        );
        approached.sort_unstable_by(|a, b| {
            a.entry
                .total_cmp(&b.entry)
                .then_with(|| a.coord.cmp(b.coord))
                .then_with(|| a.part.map(|p| p.part).cmp(&b.part.map(|p| p.part)))
                .then_with(|| a.order.cmp(&b.order))
        });
        (chunks, approached)
    }

    /// Mark a batch of [`Self::install_chunk_parts`] changes with one version bump.
    pub fn touch(&mut self) {
        self.version += 1;
    }

    /// Occupancy query: is `p` inside a solid voxel's collider? The first query over
    /// the projection (ray/shape queries follow in #2258). Routes to the single
    /// chunk that can contain `p`, then tests the projected cuboids.
    pub fn contains_point(&self, p: WorldPos) -> bool {
        let voxel = self.grid.world_to_voxel(p - self.world_offset);
        let chunk = self.grid.voxel_to_chunk(voxel);
        let point = self.shape_point(p);
        if let Some(cubes) = self.chunks.get(&chunk).and_then(|c| c.cubes.as_ref()) {
            match cubes {
                ChunkCubes::Compound(cubes) => {
                    let part_contains = |part: u32| {
                        let (pose, shape) = &cubes.shapes()[part as usize];
                        shape.contains_point(pose, point)
                    };
                    let at = Aabb::new(point, point);
                    if cubes.bvh().intersect_aabb(&at).any(part_contains) {
                        return true;
                    }
                }
                ChunkCubes::Voxels { shape, pose, .. } => {
                    let key = shape.voxel_at_point(point - pose.translation);
                    if shape.voxel_state(key).is_some_and(|v| !v.is_empty()) {
                        return true;
                    }
                }
            }
        }
        self.surface_contains(chunk, point)
    }

    /// Whether `point` (in the shapes' frame) lies behind the nearest
    /// reconstructed surface triangle of its chunk and the chunks around
    /// it, within reach.
    fn surface_contains(&self, chunk: ChunkCoord, point: Vector) -> bool {
        let reach = self.grid.voxel_size() * SURFACE_CONTAINMENT_REACH_VOXELS;
        let around = WorldAabb {
            min: WorldPos::new(point.x - reach, point.y - reach, point.z - reach),
            max: WorldPos::new(point.x + reach, point.y + reach, point.z + reach),
        };
        let mut nearest: Option<(Real, bool)> = None;
        for dz in -1..=1 {
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let candidate = ChunkCoord::new(chunk.x + dx, chunk.y + dy, chunk.z + dz);
                    let Some(collider) = self.chunks.get(&candidate) else {
                        continue;
                    };
                    for part in collider.surfaces() {
                        if !character_query_may_intersect(Some(around), part.bounds) {
                            continue;
                        }
                        let Some((projection, (triangle, _))) = part
                            .shape
                            .project_local_point_and_get_location_with_max_dist(
                                point, false, reach,
                            )
                        else {
                            continue;
                        };
                        let distance = (projection.point - point).length();
                        if nearest.is_none_or(|(best, _)| distance < best) {
                            let normal = part.shape.triangle(triangle).scaled_normal();
                            nearest =
                                Some((distance, (point - projection.point).dot(normal) <= 0.0));
                        }
                    }
                }
            }
        }
        nearest.is_some_and(|(_, inside)| inside)
    }

    /// Cast a ray against the projection and return the nearest authoritative hit
    /// within `max_distance`, or `None` on a miss. The shared picking/camera/
    /// placement query — there is no separate renderer-owned authoritative raycast.
    ///
    /// Tests the chunks whose colliders meet the ray's segment and keeps the
    /// nearest hit.
    /// The voxel of `cells` just inside what the ray hit: the only one, or
    /// the one under the impact for a box of several.
    fn voxel_at_impact(
        &self,
        cells: VoxelBox,
        ray: Ray,
        dir: WorldVec,
        hit: &parry3d_f64::query::RayIntersection,
    ) -> VoxelCoord {
        if cells.min == cells.max {
            return cells.min;
        }
        let toi = hit.time_of_impact;
        let inward = self.grid.voxel_size() * 1.0e-3;
        let point = WorldPos::new(
            ray.origin.x + dir.x * toi - hit.normal.x * inward,
            ray.origin.y + dir.y * toi - hit.normal.y * inward,
            ray.origin.z + dir.z * toi - hit.normal.z * inward,
        );
        let at = self.grid.world_to_voxel(point - self.world_offset);
        VoxelCoord::new(
            at.x.clamp(cells.min.x, cells.max.x),
            at.y.clamp(cells.min.y, cells.max.y),
            at.z.clamp(cells.min.z, cells.max.z),
        )
    }

    pub fn raycast(&self, ray: Ray, max_distance: f64) -> Option<VoxelHit> {
        let len = ray.dir.length();
        if !len.is_finite() || len <= 0.0 || !max_distance.is_finite() || max_distance <= 0.0 {
            return None;
        }
        let inv = 1.0 / len;
        let dir = WorldVec::new(ray.dir.x * inv, ray.dir.y * inv, ray.dir.z * inv);
        let parry_ray = ParryRay::new(
            self.shape_point(ray.origin),
            Vector::new(dir.x, dir.y, dir.z),
        );
        let slack = Vector::splat(APPROACH_SLACK);
        let entry = |bounds: Option<WorldAabb>, reach: Real| match bounds {
            Some(WorldAabb { min, max }) => Aabb::new(
                Vector::new(min.x, min.y, min.z) - slack,
                Vector::new(max.x, max.y, max.z) + slack,
            )
            .cast_local_ray(&parry_ray, reach, true),
            None => Some(0.0),
        };
        let overhang = APPROACH_SLACK
            + if self.has_surfaces {
                self.grid.voxel_size()
            } else {
                0.0
            };
        // The nearest hit, with `(chunk, surface_part)` as deterministic
        // tie-breaker for equal distances (cubes before surfaces, matching
        // chunk order).
        let mut best: Option<(Real, ChunkCoord, Option<u32>, Vector, VoxelCoord)> = None;
        self.visit_ray_chunks(
            ray.origin,
            [dir.x, dir.y, dir.z],
            max_distance,
            [overhang; 3],
            4.0,
            |coord, collider, reach| {
                if entry(collider.bounds, *reach).is_none() {
                    return false;
                }
                if let Some(cubes) = collider.cubes.as_ref() {
                    let hit = match cubes {
                        ChunkCubes::Compound(cubes) => CompositeShapeRef(&**cubes)
                            .cast_local_ray_and_get_normal(&parry_ray, *reach, true)
                            .and_then(|(primitive, hit)| {
                                let Some(&cells) = collider.boxes.get(primitive as usize) else {
                                    debug_assert!(
                                        false,
                                        "a ray's primitive must retain a voxel owner"
                                    );
                                    return None;
                                };
                                Some((hit, self.voxel_at_impact(cells, ray, dir, &hit)))
                            }),
                        ChunkCubes::Voxels { shape, pose, .. } => {
                            let local_ray =
                                ParryRay::new(parry_ray.origin - pose.translation, parry_ray.dir);
                            shape
                                .cast_local_ray_and_get_normal(&local_ray, *reach, true)
                                .map(|hit| {
                                    let origin = self.grid.chunk_origin_voxel(*coord);
                                    let voxel = match shape.voxel_at_flat_id(hit.subshape) {
                                        Some(local) => VoxelCoord::new(
                                            origin.x + local.x,
                                            origin.y + local.y,
                                            origin.z + local.z,
                                        ),
                                        None => {
                                            let dims = self.grid.chunk_dims().to_array();
                                            let cells = VoxelBox {
                                                min: origin,
                                                max: VoxelCoord::new(
                                                    origin.x + i64::from(dims[0]) - 1,
                                                    origin.y + i64::from(dims[1]) - 1,
                                                    origin.z + i64::from(dims[2]) - 1,
                                                ),
                                            };
                                            self.voxel_at_impact(cells, ray, dir, &hit)
                                        }
                                    };
                                    (hit, voxel)
                                })
                        }
                    };
                    if let Some((hit, voxel)) = hit {
                        let key = (*coord, None);
                        if best.is_none_or(|(distance, best_coord, best_part, _, _)| {
                            hit.time_of_impact < distance
                                || hit.time_of_impact == distance && key < (best_coord, best_part)
                        }) {
                            *reach = hit.time_of_impact;
                            best = Some((hit.time_of_impact, *coord, None, hit.normal, voxel));
                        }
                    }
                }
                for part in collider.surfaces() {
                    if entry(part.bounds, *reach).is_none() {
                        continue;
                    }
                    let Some((primitive, hit)) = CompositeShapeRef(&*part.shape)
                        .cast_local_ray_and_get_normal(&parry_ray, *reach, true)
                    else {
                        continue;
                    };
                    let Some(&cells) = part.owners.get(primitive as usize) else {
                        debug_assert!(false, "a ray's primitive must retain a voxel owner");
                        continue;
                    };
                    let voxel = self.voxel_at_impact(cells, ray, dir, &hit);
                    let key = (*coord, Some(part.part));
                    if best.is_none_or(|(distance, best_coord, best_part, _, _)| {
                        hit.time_of_impact < distance
                            || hit.time_of_impact == distance && key < (best_coord, best_part)
                    }) {
                        *reach = hit.time_of_impact;
                        best = Some((
                            hit.time_of_impact,
                            *coord,
                            Some(part.part),
                            hit.normal,
                            voxel,
                        ));
                    }
                }
                false
            },
        );

        let (toi, _, _, normal, voxel) = best?;
        let point = WorldPos::new(
            ray.origin.x + dir.x * toi,
            ray.origin.y + dir.y * toi,
            ray.origin.z + dir.z * toi,
        );
        Some(VoxelHit {
            voxel,
            chunk: self.grid.voxel_to_chunk(voxel),
            face: normal_to_face(normal),
            point,
            normal: WorldVec::new(normal.x, normal.y, normal.z),
            distance: toi,
        })
    }

    /// Whether a ray meets any voxel collider within `max_distance`, returning
    /// on the first intersecting shape without finding the nearest hit or
    /// computing surface normals.
    pub fn raycast_any(&self, ray: Ray, max_distance: f64) -> bool {
        let len = ray.dir.length();
        if !len.is_finite() || len <= 0.0 || !max_distance.is_finite() || max_distance <= 0.0 {
            return false;
        }
        let inv = 1.0 / len;
        let dir = WorldVec::new(ray.dir.x * inv, ray.dir.y * inv, ray.dir.z * inv);
        let parry_ray = ParryRay::new(
            self.shape_point(ray.origin),
            Vector::new(dir.x, dir.y, dir.z),
        );
        let slack = Vector::splat(APPROACH_SLACK);
        let meets_bounds = |bounds: Option<WorldAabb>| match bounds {
            Some(WorldAabb { min, max }) => Aabb::new(
                Vector::new(min.x, min.y, min.z) - slack,
                Vector::new(max.x, max.y, max.z) + slack,
            )
            .intersects_local_ray(&parry_ray, max_distance),
            None => true,
        };
        let overhang = APPROACH_SLACK
            + if self.has_surfaces {
                self.grid.voxel_size()
            } else {
                0.0
            };
        let mut hit = false;
        self.visit_ray_chunks(
            ray.origin,
            [dir.x, dir.y, dir.z],
            max_distance,
            [overhang; 3],
            4.0,
            |_, collider, _| {
                if !meets_bounds(collider.bounds) {
                    return false;
                }
                if let Some(cubes) = collider.cubes.as_ref() {
                    let cubes_hit = match cubes {
                        ChunkCubes::Compound(cubes) => cubes
                            .bvh()
                            .leaves(|node| node.cast_ray(&parry_ray, max_distance) <= max_distance)
                            .any(|part| {
                                let (pose, shape) = &cubes.shapes()[part as usize];
                                shape.intersects_ray(pose, &parry_ray, max_distance)
                            }),
                        ChunkCubes::Voxels { shape, pose, .. } => {
                            let local_ray =
                                ParryRay::new(parry_ray.origin - pose.translation, parry_ray.dir);
                            shape
                                .cast_local_ray(&local_ray, max_distance, true)
                                .is_some()
                        }
                    };
                    if cubes_hit {
                        hit = true;
                        return true;
                    }
                }
                for part in collider.surfaces() {
                    if !meets_bounds(part.bounds) {
                        continue;
                    }
                    let surface_hit = part
                        .shape
                        .bvh()
                        .leaves(|node| node.cast_ray(&parry_ray, max_distance) <= max_distance)
                        .any(|tri| {
                            part.shape
                                .triangle(tri)
                                .intersects_local_ray(&parry_ray, max_distance)
                        });
                    if surface_hit {
                        hit = true;
                        return true;
                    }
                }
                false
            },
        );
        hit
    }

    /// Cast against voxel and external static-mesh colliders and return the
    /// nearest hit. Exact-distance ties prefer voxel authority so existing voxel
    /// edit anchors remain deterministic.
    pub fn raycast_world(&self, ray: Ray, max_distance: f64) -> Option<CollisionHit> {
        let voxel = self.raycast(ray, max_distance).map(CollisionHit::Voxel);
        let mesh_reach = voxel.map_or(max_distance, CollisionHit::distance);
        let static_mesh = self
            .static_meshes
            .raycast(ray, mesh_reach)
            .map(CollisionHit::StaticMesh);
        match (voxel, static_mesh) {
            (Some(voxel), Some(static_mesh)) => {
                if static_mesh.distance() < voxel.distance() {
                    Some(static_mesh)
                } else {
                    Some(voxel)
                }
            }
            (Some(hit), None) | (None, Some(hit)) => Some(hit),
            (None, None) => None,
        }
    }

    /// Whether a ray meets any voxel or external static-mesh collider within
    /// `max_distance`, returning immediately on the first hit.
    pub fn raycast_world_any(&self, ray: Ray, max_distance: f64) -> bool {
        self.raycast_any(ray, max_distance)
            || self.static_meshes.raycast(ray, max_distance).is_some()
    }
}

#[cfg(test)]
mod raycast_dda_tests {
    use super::*;
    use core_space::{ChunkDims, GridId, LocalVoxelCoord};

    fn brute_force_raycast(
        proj: &CollisionProjection,
        ray: Ray,
        max_distance: f64,
    ) -> Option<VoxelHit> {
        let len = ray.dir.length();
        if !len.is_finite() || len <= 0.0 || !max_distance.is_finite() || max_distance <= 0.0 {
            return None;
        }
        let inv = 1.0 / len;
        let dir = WorldVec::new(ray.dir.x * inv, ray.dir.y * inv, ray.dir.z * inv);
        let parry_ray = ParryRay::new(
            proj.shape_point(ray.origin),
            Vector::new(dir.x, dir.y, dir.z),
        );
        let mut best: Option<(Real, ChunkCoord, Option<u32>, Vector, VoxelCoord)> = None;
        for (coord, collider) in &proj.chunks {
            if let Some(cubes) = collider.cubes.as_ref() {
                let hit = match cubes {
                    ChunkCubes::Compound(cubes) => CompositeShapeRef(&**cubes)
                        .cast_local_ray_and_get_normal(&parry_ray, max_distance, true)
                        .and_then(|(primitive, hit)| {
                            let cells = *collider.boxes.get(primitive as usize)?;
                            Some((hit, proj.voxel_at_impact(cells, ray, dir, &hit)))
                        }),
                    ChunkCubes::Voxels { shape, pose, .. } => {
                        let local_ray =
                            ParryRay::new(parry_ray.origin - pose.translation, parry_ray.dir);
                        shape
                            .cast_local_ray_and_get_normal(&local_ray, max_distance, true)
                            .map(|hit| {
                                let origin = proj.grid.chunk_origin_voxel(*coord);
                                let voxel = match shape.voxel_at_flat_id(hit.subshape) {
                                    Some(local) => VoxelCoord::new(
                                        origin.x + local.x,
                                        origin.y + local.y,
                                        origin.z + local.z,
                                    ),
                                    None => {
                                        let dims = proj.grid.chunk_dims().to_array();
                                        let cells = VoxelBox {
                                            min: origin,
                                            max: VoxelCoord::new(
                                                origin.x + i64::from(dims[0]) - 1,
                                                origin.y + i64::from(dims[1]) - 1,
                                                origin.z + i64::from(dims[2]) - 1,
                                            ),
                                        };
                                        proj.voxel_at_impact(cells, ray, dir, &hit)
                                    }
                                };
                                (hit, voxel)
                            })
                    }
                };
                if let Some((hit, voxel)) = hit {
                    let key = (*coord, None);
                    if best.is_none_or(|(distance, bc, bp, _, _)| {
                        hit.time_of_impact < distance
                            || hit.time_of_impact == distance && key < (bc, bp)
                    }) {
                        best = Some((hit.time_of_impact, *coord, None, hit.normal, voxel));
                    }
                }
            }
            for part in collider.surfaces() {
                if let Some((primitive, hit)) = CompositeShapeRef(&*part.shape)
                    .cast_local_ray_and_get_normal(&parry_ray, max_distance, true)
                {
                    let cells = part.owners[primitive as usize];
                    let voxel = proj.voxel_at_impact(cells, ray, dir, &hit);
                    let key = (*coord, Some(part.part));
                    if best.is_none_or(|(distance, bc, bp, _, _)| {
                        hit.time_of_impact < distance
                            || hit.time_of_impact == distance && key < (bc, bp)
                    }) {
                        best = Some((
                            hit.time_of_impact,
                            *coord,
                            Some(part.part),
                            hit.normal,
                            voxel,
                        ));
                    }
                }
            }
        }
        let (toi, _, _, normal, voxel) = best?;
        Some(VoxelHit {
            voxel,
            chunk: proj.grid.voxel_to_chunk(voxel),
            face: normal_to_face(normal),
            point: WorldPos::new(
                ray.origin.x + dir.x * toi,
                ray.origin.y + dir.y * toi,
                ray.origin.z + dir.z * toi,
            ),
            normal: WorldVec::new(normal.x, normal.y, normal.z),
            distance: toi,
        })
    }

    #[test]
    fn chunk_grid_dda_matches_brute_force_at_3cm_across_all_ray_shapes() {
        let grid =
            VoxelGridSpec::new(GridId::new(1), 0.03125, ChunkDims::cubic(32).unwrap()).unwrap();
        let mut world = VoxelWorld::new(grid);
        // Scatter solid features across positive and negative chunks (including
        // boundary faces and a checkerboard chunk that promotes to `ChunkCubes::Voxels`).
        for &(cx, cy, cz) in &[
            (-3, 0, -2),
            (-1, 0, 0),
            (0, 0, 0),
            (1, 0, 1),
            (4, 2, 3),
            (8, 5, 7),
            (12, 0, 12),
            (-4, -1, 5),
        ] {
            let mut chunk = VoxelChunk::from_spec(&grid);
            for a in 0..16_u32 {
                for b in 0..16_u32 {
                    chunk
                        .set(LocalVoxelCoord::new(a, b, 0), VoxelValue::solid_raw(1))
                        .unwrap();
                }
            }
            for i in 0..4_u32 {
                chunk
                    .set(
                        LocalVoxelCoord::new(31, 16 + i, 31),
                        VoxelValue::solid_raw(1),
                    )
                    .unwrap();
            }
            world.insert(ChunkCoord::new(cx, cy, cz), chunk);
        }
        // Dense checkerboard chunk -> `ChunkCubes::Voxels`.
        let mut checker = VoxelChunk::from_spec(&grid);
        for z in 0..16_u32 {
            for y in 0..16_u32 {
                for x in 0..16_u32 {
                    if (x + y + z).is_multiple_of(2) {
                        checker
                            .set(LocalVoxelCoord::new(x, y, z), VoxelValue::solid_raw(2))
                            .unwrap();
                    }
                }
            }
        }
        world.insert(ChunkCoord::new(2, 1, 2), checker);
        let proj = CollisionProjection::build(&world);
        assert!(matches!(
            proj.chunks[&ChunkCoord::new(2, 1, 2)].cubes,
            Some(ChunkCubes::Voxels { .. })
        ));

        let mut rays = vec![
            // Long diagonal rays across many 1 m chunks (positive & negative).
            (
                WorldPos::new(-5.2, -1.3, -4.1),
                WorldVec::new(1.0, 0.4, 0.9),
                30.0,
            ),
            (
                WorldPos::new(15.5, 6.2, 14.8),
                WorldVec::new(-1.0, -0.35, -0.95),
                35.0,
            ),
            // Axis-aligned rays along every axis (positive & negative).
            (
                WorldPos::new(-4.0, 0.05, 0.01),
                WorldVec::new(1.0, 0.0, 0.0),
                25.0,
            ),
            (
                WorldPos::new(14.0, 0.55, 0.98),
                WorldVec::new(-1.0, 0.0, 0.0),
                25.0,
            ),
            (
                WorldPos::new(0.98, -2.0, 0.98),
                WorldVec::new(0.0, 1.0, 0.0),
                10.0,
            ),
            (
                WorldPos::new(0.98, 4.0, 0.98),
                WorldVec::new(0.0, -1.0, 0.0),
                10.0,
            ),
            (
                WorldPos::new(2.1, 1.1, -3.0),
                WorldVec::new(0.0, 0.0, 1.0),
                15.0,
            ),
            (
                WorldPos::new(2.1, 1.1, 8.0),
                WorldVec::new(0.0, 0.0, -1.0),
                15.0,
            ),
            // Boundary-grazing rays sitting right on exact chunk planes (x = 1.0, z = 1.0).
            (
                WorldPos::new(1.0, 2.5, 1.0),
                WorldVec::new(0.0, -1.0, 0.0),
                6.0,
            ),
            (
                WorldPos::new(1.0, 0.55, -2.0),
                WorldVec::new(0.0, 0.0, 1.0),
                10.0,
            ),
            (
                WorldPos::new(0.0, 0.0, 0.0),
                WorldVec::new(1.0, 1.0, 1.0),
                25.0,
            ),
            // Inside-chunk rays: origin inside solid voxel and inside empty pocket.
            (
                WorldPos::new(0.01, 0.01, 0.01),
                WorldVec::new(1.0, 0.2, 0.3),
                10.0,
            ),
            (
                WorldPos::new(2.05, 1.05, 2.05),
                WorldVec::new(0.6, 0.5, 0.4),
                10.0,
            ),
            (
                WorldPos::new(0.5, 0.5, 0.5),
                WorldVec::new(1.0, 0.0, 0.0),
                10.0,
            ),
            // Far miss & short max_distance.
            (
                WorldPos::new(-5.0, 20.0, -5.0),
                WorldVec::new(1.0, 0.0, 1.0),
                50.0,
            ),
            (
                WorldPos::new(-5.2, -1.3, -4.1),
                WorldVec::new(1.0, 0.4, 0.9),
                0.5,
            ),
        ];
        // Add deterministic pseudo-random rays, aiming half at the populated
        // chunks so we get heavy hit + miss coverage across Compound & Voxels.
        let targets = [
            [-3.0, 0.0, -2.0],
            [-1.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 1.0],
            [2.0, 1.0, 2.0],
            [4.0, 2.0, 3.0],
            [8.0, 5.0, 7.0],
            [12.0, 0.0, 12.0],
            [-4.0, -1.0, 5.0],
        ];
        let mut seed = 0x517c_c1b7_2722_0a95_u64;
        let mut next = || {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 11) as f64 / (1_u64 << 53) as f64
        };
        for i in 0..200_usize {
            let origin =
                WorldPos::new(next() * 18.0 - 5.0, next() * 8.0 - 2.0, next() * 18.0 - 4.0);
            let dir = if i.is_multiple_of(2) {
                let target = targets[i % targets.len()];
                WorldVec::new(
                    target[0] + next() * 0.5 - origin.x,
                    target[1] + next() * 0.5 - origin.y,
                    target[2] + next() * 0.5 - origin.z,
                )
            } else {
                WorldVec::new(next() * 2.0 - 1.0, next() * 2.0 - 1.0, next() * 2.0 - 1.0)
            };
            let max_d = 5.0 + next() * 25.0;
            rays.push((origin, dir, max_d));
        }

        let mut hits = 0;
        for (origin, dir, max_distance) in rays {
            let ray = Ray::new(origin, dir);
            let actual = proj.raycast(ray, max_distance);
            let expected = brute_force_raycast(&proj, ray, max_distance);
            assert_eq!(actual, expected, "ray={ray:?} max_distance={max_distance}");
            assert_eq!(
                proj.raycast_any(ray, max_distance),
                expected.is_some(),
                "raycast_any mismatch for ray={ray:?} max_distance={max_distance}"
            );
            hits += usize::from(actual.is_some());
        }
        assert!(hits > 30, "expected substantial hit coverage, got {hits}");

        // Rebased projection must still match brute force identically.
        let mut rebased = proj.clone();
        let delta = WorldVec::new(-4.0, 2.0, 3.0);
        rebased
            .rebase(grid.with_origin(grid.origin_world() + delta), delta)
            .unwrap();
        let ray = Ray::new(
            WorldPos::new(-5.2, -1.3, -4.1) + delta,
            WorldVec::new(1.0, 0.4, 0.9),
        );
        assert_eq!(
            rebased.raycast(ray, 30.0),
            brute_force_raycast(&rebased, ray, 30.0)
        );
        assert_eq!(
            rebased.raycast_any(ray, 30.0),
            rebased.raycast(ray, 30.0).is_some()
        );
    }

    #[test]
    fn chunk_grid_dda_handles_overhanging_surfaces_and_early_exits_on_any_hit() {
        let grid =
            VoxelGridSpec::new(GridId::new(1), 0.03125, ChunkDims::cubic(32).unwrap()).unwrap();
        let mut proj = CollisionProjection::build(&VoxelWorld::new(grid));
        // Install a reconstructed surface in chunk (0,0,0) whose triangle faces
        // -Z at z = 0.5 and overhangs up to one voxel past x = 1.0 into chunk (1,0,0).
        let prepared = proj.prepare_chunk_parts(ChunkCoord::new(0, 0, 0), &[], 1, |_| {
            ChunkSurfaceParts::Whole(vec![(
                0,
                ChunkSurfaceCollider {
                    positions: vec![[0.95, 0.0, 0.5], [1.03, 0.0, 0.5], [1.03, 1.0, 0.5]],
                    triangles: vec![[0, 1, 2]],
                    owners: vec![VoxelBox::single(VoxelCoord::new(31, 4, 16))],
                },
            )])
        });
        proj.install_chunk_parts(ChunkCoord::new(0, 0, 0), prepared);
        // Add a line of 39 solid chunks along +X (`cx = 1..=39`) so `proj` has
        // 40 chunks total (`cx = 0..=39`) in ascending BTreeMap key order.
        for cx in 1..=39 {
            let coord = ChunkCoord::new(cx, 0, 0);
            let prepared = proj.prepare_chunk_parts(
                coord,
                &[VoxelCoord::new(cx * 32 + 16, 16, 16)],
                0,
                |_| ChunkSurfaceParts::Whole(Vec::new()),
            );
            proj.install_chunk_parts(coord, prepared);
        }
        proj.touch();

        // Ray along +Z at x = 1.02 (inside chunk 1, within 1 voxel of chunk 0).
        let overhang_ray = Ray::new(WorldPos::new(1.02, 0.2, -0.5), WorldVec::new(0.0, 0.0, 1.0));
        assert_eq!(
            proj.raycast(overhang_ray, 5.0),
            brute_force_raycast(&proj, overhang_ray, 5.0)
        );
        assert!(proj.raycast(overhang_ray, 5.0).is_some());
        assert!(proj.raycast_any(overhang_ray, 5.0));

        // Shoot along `-X` from chunk 39 toward chunk 0: DDA visits strictly
        // descending X (`39, 38, ...`), opposite of ascending `BTreeMap` key
        // order (`0, 1, ...`), proving the DDA path (not fallback) ran.
        let reverse_corridor = Ray::new(
            WorldPos::new(39.95, 0.515, 0.515),
            WorldVec::new(-1.0, 0.0, 0.0),
        );
        let pad = [APPROACH_SLACK + grid.voxel_size(); 3];

        // 1. Immediate stop (`return true`, as `raycast_any` does): visits
        //    strictly `[39, 38]` in descending order and stops.
        let mut stop_visited = Vec::new();
        proj.visit_ray_chunks(
            reverse_corridor.origin,
            [-1.0, 0.0, 0.0],
            40.0,
            pad,
            4.0,
            |coord, _, _| {
                stop_visited.push(coord.x);
                coord.x == 38
            },
        );
        assert_eq!(
            stop_visited,
            vec![39, 38],
            "immediate stop must traverse via DDA in descending X and halt at chunk 38"
        );

        // 2. Nearest-hit `*reach` tightening (`return false`, as `raycast`
        //    does): lowering `*reach` at chunk 38 to 1.5 m (entry to chunk 37
        //    is ~1.92 m > 1.5 m) must prune all remaining 38 chunks.
        let mut reach_visited = Vec::new();
        proj.visit_ray_chunks(
            reverse_corridor.origin,
            [-1.0, 0.0, 0.0],
            40.0,
            pad,
            4.0,
            |coord, _, reach| {
                reach_visited.push(coord.x);
                if coord.x == 38 {
                    *reach = (*reach).min(1.5);
                }
                false
            },
        );
        assert_eq!(
            reach_visited,
            vec![39, 38],
            "lowering *reach without returning true must prune chunks beyond the nearest hit"
        );

        // 3. Lowering `*reach` at chunk 39 to 0.5 m (entry to chunk 38 is
        //    ~0.92 m > 0.5 m) must stop after visiting only chunk 39.
        let mut single_visited = Vec::new();
        proj.visit_ray_chunks(
            reverse_corridor.origin,
            [-1.0, 0.0, 0.0],
            40.0,
            pad,
            4.0,
            |coord, _, reach| {
                single_visited.push(coord.x);
                if coord.x == 39 {
                    *reach = (*reach).min(0.5);
                }
                false
            },
        );
        assert_eq!(single_visited, vec![39]);

        assert_eq!(
            proj.raycast(reverse_corridor, 40.0),
            brute_force_raycast(&proj, reverse_corridor, 40.0)
        );
        assert!(proj.raycast_world_any(reverse_corridor, 40.0));
    }
}

impl CollisionProjection {
    /// Whether another projection has the same collision in the same place,
    /// built in the same frame: every query answers alike in both. What both
    /// share is not read.
    pub fn collides_as(&self, other: &Self) -> bool {
        let surface = |a: &ChunkSurfacePart, b: &ChunkSurfacePart| {
            a.part == b.part && (Arc::ptr_eq(&a.shape, &b.shape) || same_mesh(&a.shape, &b.shape))
        };
        let chunk = |a: &ChunkCollider, b: &ChunkCollider| {
            let parts = |chunk: &ChunkCollider| chunk.surface.as_ref().map(|it| it.parts.clone());
            let (a_parts, b_parts) = (parts(a), parts(b));
            let (a_parts, b_parts) = (a_parts.as_deref(), b_parts.as_deref());
            let cubes_same = match (&a.cubes, &b.cubes) {
                (Some(a_c), Some(b_c)) if ChunkCubes::ptr_eq(a_c, b_c) => true,
                (Some(ChunkCubes::Compound(_)), Some(ChunkCubes::Compound(_))) => {
                    Arc::ptr_eq(&a.boxes, &b.boxes) || a.boxes == b.boxes
                }
                (
                    Some(ChunkCubes::Voxels {
                        pose: ap,
                        words: aw,
                        ..
                    }),
                    Some(ChunkCubes::Voxels {
                        pose: bp,
                        words: bw,
                        ..
                    }),
                ) => ap == bp && (Arc::ptr_eq(aw, bw) || aw == bw),
                (None, None) => true,
                _ => false,
            };
            cubes_same
                && a_parts.map(<[_]>::len) == b_parts.map(<[_]>::len)
                && (a_parts.into_iter().flatten())
                    .zip(b_parts.into_iter().flatten())
                    .all(|(a, b)| surface(a, b))
        };
        self.grid == other.grid
            && self.world_offset == other.world_offset
            && self.shape_shift == other.shape_shift
            && self.chunks.len() == other.chunks.len()
            && (self.chunks.iter().zip(&other.chunks))
                .all(|((at, a), (to, b))| at == to && chunk(a, b))
            && self.static_meshes.collides_as(&other.static_meshes)
    }

    /// World-space query bounds in the frame the shapes were built in.
    fn where_built(&self, query: Option<WorldAabb>) -> Option<WorldAabb> {
        query.map(|query| query.shifted(WorldVec::ZERO - self.shape_shift))
    }

    /// Whether the world-space AABB between corners `min` and `max`, in
    /// either order, overlaps any solid voxel or static-mesh collider. The
    /// placement/camera-basics shape query. Only resident chunks the AABB
    /// spans are tested.
    pub fn aabb_overlaps_solid(&self, min: WorldPos, max: WorldPos) -> bool {
        self.aabb_overlaps_voxels(min, max) || self.static_meshes.aabb_overlaps(min, max)
    }

    /// Whether an AABB translated along one axis intersects any solid collider
    /// anywhere on its path. The swept volume of an axis-aligned box moving on a
    /// single axis is itself an AABB, so this continuous query cannot tunnel past
    /// an intervening voxel the way an endpoint-only overlap test can.
    ///
    /// Callers must pass a translation with at most one non-zero component. The
    /// query is intentionally conservative and returns `true` for invalid vectors;
    /// authority callers validate and bound movement before reaching this service.
    pub fn axis_swept_aabb_overlaps_solid(
        &self,
        min: WorldPos,
        max: WorldPos,
        translation: WorldVec,
    ) -> bool {
        let components = [translation.x, translation.y, translation.z];
        if !components.iter().all(|component| component.is_finite())
            || components
                .iter()
                .filter(|component| **component != 0.0)
                .count()
                > 1
        {
            return true;
        }
        let destination_min = WorldPos::new(
            min.x + translation.x,
            min.y + translation.y,
            min.z + translation.z,
        );
        let destination_max = WorldPos::new(
            max.x + translation.x,
            max.y + translation.y,
            max.z + translation.z,
        );
        let swept_min = WorldPos::new(
            min.x.min(destination_min.x),
            min.y.min(destination_min.y),
            min.z.min(destination_min.z),
        );
        let swept_max = WorldPos::new(
            max.x.max(destination_max.x),
            max.y.max(destination_max.y),
            max.z.max(destination_max.z),
        );
        let voxel_overlap = self.aabb_overlaps_voxels(swept_min, swept_max);
        voxel_overlap
            || self
                .static_meshes
                .swept_aabb_overlaps(min, max, translation)
    }

    fn aabb_overlaps_voxels(&self, min: WorldPos, max: WorldPos) -> bool {
        let lo = WorldPos::new(min.x.min(max.x), min.y.min(max.y), min.z.min(max.z));
        let hi = WorldPos::new(min.x.max(max.x), min.y.max(max.y), min.z.max(max.z));
        let half = Vector::new(
            (hi.x - lo.x) * 0.5,
            (hi.y - lo.y) * 0.5,
            (hi.z - lo.z) * 0.5,
        );
        let cuboid = Cuboid::new(half);
        let pose = Pose::from_translation(Vector::new(
            (lo.x + hi.x) * 0.5,
            (lo.y + hi.y) * 0.5,
            (lo.z + hi.z) * 0.5,
        ));
        let built = self.where_built(Some(WorldAabb { min: lo, max: hi }));
        self.aabb_overlaps_chunks(self.chunk_span(lo, hi), built, &pose, &cuboid)
    }

    /// The chunks a box query over `[lo, hi]` tests: those the box covers,
    /// widened by one voxel when reconstructed surfaces are installed, since
    /// a surface's triangles reach up to a cell past their owning chunk.
    fn chunk_span(&self, lo: WorldPos, hi: WorldPos) -> ChunkRegion {
        let mut vmin = self.grid.world_to_voxel(lo - self.world_offset);
        let mut vmax = self.grid.world_to_voxel(hi - self.world_offset);
        // A far or unbounded box saturates at the lattice's ends.
        if self.has_surfaces {
            vmin = VoxelCoord::new(
                vmin.x.saturating_sub(1),
                vmin.y.saturating_sub(1),
                vmin.z.saturating_sub(1),
            );
            vmax = VoxelCoord::new(
                vmax.x.saturating_add(1),
                vmax.y.saturating_add(1),
                vmax.z.saturating_add(1),
            );
        }
        let last = self.grid.voxel_to_chunk(vmax);
        ChunkRegion::new(
            self.grid.voxel_to_chunk(vmin),
            ChunkCoord::new(
                last.x.saturating_add(1),
                last.y.saturating_add(1),
                last.z.saturating_add(1),
            ),
        )
    }

    /// A box overlaps a chunk's solid when it meets a cuboid or surface
    /// triangle, or lies wholly behind a reconstructed surface.
    /// `built` is the box where the shapes were built.
    fn aabb_overlaps_chunks(
        &self,
        span: ChunkRegion,
        built: Option<WorldAabb>,
        pose: &Pose,
        cuboid: &Cuboid,
    ) -> bool {
        let shapes = self.shape_pose();
        let mut surfaces = false;
        let mut overlaps = |collider: &ChunkCollider| {
            surfaces |= collider.surface.is_some();
            collider.shapes_within(built).any(|(offset, shape)| {
                let shape_pose = Pose::from_translation(shapes.translation + offset);
                intersection_test(pose, cuboid, &shape_pose, shape)
                    .is_ok_and(|hit| hit.intersecting)
            })
        };
        // A span covering more chunk cells than there are colliders is
        // cheaper to answer by scanning the colliders inside it, as character
        // queries do; a far or unbounded box then costs the resident count.
        let hit = if span_cells(span) <= self.chunks.len() as f64 {
            span.iter()
                .filter_map(|chunk| self.chunks.get(&chunk))
                .any(&mut overlaps)
        } else {
            self.chunks
                .iter()
                .filter(|(chunk, _)| span.contains(**chunk))
                .any(|(_, collider)| overlaps(collider))
        };
        if hit {
            return true;
        }
        surfaces
            && self.contains_point(WorldPos::new(
                pose.translation.x,
                pose.translation.y,
                pose.translation.z,
            ))
    }
}

/// How many chunk cells `span` covers. Each axis's count is taken exactly
/// before it is widened: chunk coordinates past 2^53 lose their difference
/// in f64, and a far box's one-chunk axis read as 0 cells would walk every
/// chunk cell of its other axes (2^61 for a box 2e38 tall), never returning.
fn span_cells(span: ChunkRegion) -> f64 {
    [
        (span.min.x, span.max.x),
        (span.min.y, span.max.y),
        (span.min.z, span.max.z),
    ]
    .into_iter()
    .map(|(low, high)| (i128::from(high) - i128::from(low)).max(0) as f64)
    .product()
}

/// One chunk's colliding cells: a bit each, in words along X.
struct CellRows {
    size: [usize; 3],
    /// Words in a row along X.
    row_words: usize,
    /// Rows along X, then along Y, then along Z.
    words: Vec<u64>,
}

impl CellRows {
    fn new(grid: &VoxelGridSpec) -> Self {
        let size = grid.chunk_dims().to_array().map(|value| value as usize);
        let row_words = size[0].div_ceil(u64::BITS as usize);
        Self {
            size,
            row_words,
            words: vec![0; row_words * size[1] * size[2]],
        }
    }

    fn put(&mut self, cell: [i64; 3]) {
        debug_assert!((0..3).all(|axis| (0..self.size[axis] as i64).contains(&cell[axis])));
        let [x, y, z] = cell.map(|value| value as usize);
        let row = (z * self.size[1] + y) * self.row_words;
        self.words[row + x / 64] |= 1 << (x % 64);
    }

    /// The cells of a chunk at `origin` that are in one of `before` and `after`
    /// and not in the other. In neither does a box overlap another.
    fn differing(
        grid: &VoxelGridSpec,
        origin: VoxelCoord,
        before: &[VoxelBox],
        after: &[VoxelBox],
    ) -> Self {
        let mut cells = Self::new(grid);
        for VoxelBox { min, max } in before.iter().chain(after) {
            let local = |cell: &VoxelCoord| {
                [cell.x - origin.x, cell.y - origin.y, cell.z - origin.z].map(|at| at as usize)
            };
            let (min, max) = (local(min), local(max));
            for z in min[2]..=max[2] {
                for y in min[1]..=max[1] {
                    let row = (z * cells.size[1] + y) * cells.row_words;
                    // A box stays within a word along X.
                    let run = (u64::MAX >> (63 - (max[0] - min[0]))) << (min[0] % 64);
                    cells.words[row + min[0] / 64] ^= run;
                }
            }
        }
        cells
    }

    /// Whether any cell of the chunk at `origin` from `min` to `max` is set.
    fn any_within(&self, origin: VoxelCoord, min: VoxelCoord, max: VoxelCoord) -> bool {
        let span = |min: i64, max: i64, origin: i64, size: usize| {
            (min - origin).max(0) as usize..(max - origin + 1).clamp(0, size as i64) as usize
        };
        let [x, y, z] = [
            span(min.x, max.x, origin.x, self.size[0]),
            span(min.y, max.y, origin.y, self.size[1]),
            span(min.z, max.z, origin.z, self.size[2]),
        ];
        z.into_iter().any(|z| {
            y.clone().any(|y| {
                let row = (z * self.size[1] + y) * self.row_words;
                (x.clone()).any(|x| self.words[row + x / 64] >> (x % 64) & 1 != 0)
            })
        })
    }

    fn put_chunk(&mut self, chunk: &VoxelChunk, collides: impl Fn(VoxelValue) -> bool) {
        for z in 0..self.size[2] {
            for y in 0..self.size[1] {
                let row = (z * self.size[1] + y) * self.row_words;
                let mut x = 0;
                for (value, length) in chunk.row(y as u32, z as u32).runs() {
                    let end = x + length;
                    if !collides(value) {
                        x = end;
                    }
                    while x < end {
                        // The cells of the run in this word.
                        let bits = (end - x).min(64 - x % 64);
                        let run = u64::MAX >> (64 - bits);
                        self.words[row + x / 64] |= run << (x % 64);
                        x += bits;
                    }
                }
            }
        }
    }

    /// Merge the cells into boxes in a chunk at `origin`, returning `None`
    /// without finishing if more than `limit` boxes would be produced.
    /// Deterministic for a given set of cells.
    fn merge_boxes_up_to(&self, origin: VoxelCoord, limit: usize) -> Option<Vec<VoxelBox>> {
        let mut words = self.words.clone();
        let [_, height, depth] = self.size;
        let mut boxes = Vec::new();
        for z in 0..depth {
            for y in 0..height {
                for word in 0..self.row_words {
                    let at = |y: usize, z: usize| (z * height + y) * self.row_words + word;
                    while words[at(y, z)] != 0 {
                        if boxes.len() >= limit {
                            return None;
                        }
                        let open = words[at(y, z)];
                        let first = open.trailing_zeros();
                        let length = (open >> first).trailing_ones();
                        let run = (u64::MAX >> (u64::BITS - length)) << first;
                        let covered = |y, z| words[at(y, z)] & run == run;
                        let mut end_y = y + 1;
                        while end_y < height && covered(end_y, z) {
                            end_y += 1;
                        }
                        let mut end_z = z + 1;
                        while end_z < depth && (y..end_y).all(|y| covered(y, end_z)) {
                            end_z += 1;
                        }
                        for z in z..end_z {
                            for y in y..end_y {
                                words[at(y, z)] &= !run;
                            }
                        }
                        let first = word * 64 + first as usize;
                        let cell = |x: usize, y: usize, z: usize| {
                            VoxelCoord::new(
                                origin.x + x as i64,
                                origin.y + y as i64,
                                origin.z + z as i64,
                            )
                        };
                        boxes.push(VoxelBox {
                            min: cell(first, y, z),
                            max: cell(first + length as usize - 1, end_y - 1, end_z - 1),
                        });
                    }
                }
            }
        }
        Some(boxes)
    }

    /// Chunk-local `(x, y, z)` coordinates for every set cell bit.
    fn voxel_keys(&self) -> Vec<IVector> {
        let [_, height, depth] = self.size;
        let mut keys = Vec::new();
        for z in 0..depth {
            for y in 0..height {
                let row = (z * height + y) * self.row_words;
                for word in 0..self.row_words {
                    let mut bits = self.words[row + word];
                    while bits != 0 {
                        let bit = bits.trailing_zeros() as usize;
                        bits &= bits - 1;
                        keys.push(IVector::new((word * 64 + bit) as i64, y as i64, z as i64));
                    }
                }
            }
        }
        keys
    }
}

fn shape_world_aabb(shape: &dyn Shape) -> Option<WorldAabb> {
    shape_aabb_at(shape, &identity())
}

fn shape_aabb_at(shape: &dyn Shape, pose: &Pose) -> Option<WorldAabb> {
    let bounds = shape.compute_aabb(pose);
    let min = WorldPos::new(bounds.mins.x, bounds.mins.y, bounds.mins.z);
    let max = WorldPos::new(bounds.maxs.x, bounds.maxs.y, bounds.maxs.z);
    if [min.x, min.y, min.z, max.x, max.y, max.z]
        .into_iter()
        .all(f64::is_finite)
        && min.x <= max.x
        && min.y <= max.y
        && min.z <= max.z
    {
        Some(WorldAabb { min, max })
    } else {
        None
    }
}

/// A conservative swept bound for the local +Y capsule. Every arithmetic
/// result is checked: a nonfinite/overflowed result intentionally disables
/// pruning for that query rather than excluding a potential collider.
fn swept_capsule_bounds(
    capsule: CharacterCapsule,
    translation: WorldVec,
    contact_skin: f64,
) -> Option<WorldAabb> {
    let end = WorldPos::new(
        capsule.center.x + translation.x,
        capsule.center.y + translation.y,
        capsule.center.z + translation.z,
    );
    let horizontal = capsule.radius + contact_skin;
    let vertical = capsule.half_height + capsule.radius + contact_skin;
    let min = WorldPos::new(
        capsule.center.x.min(end.x) - horizontal,
        capsule.center.y.min(end.y) - vertical,
        capsule.center.z.min(end.z) - horizontal,
    );
    let max = WorldPos::new(
        capsule.center.x.max(end.x) + horizontal,
        capsule.center.y.max(end.y) + vertical,
        capsule.center.z.max(end.z) + horizontal,
    );
    if [
        end.x, end.y, end.z, horizontal, vertical, min.x, min.y, min.z, max.x, max.y, max.z,
    ]
    .into_iter()
    .all(f64::is_finite)
    {
        Some(WorldAabb { min, max })
    } else {
        None
    }
}

fn character_query_may_intersect(query: Option<WorldAabb>, collider: Option<WorldAabb>) -> bool {
    match (query, collider) {
        (Some(query), Some(collider)) => query.intersects(collider),
        // Unknown derived bounds are never allowed to turn into a prune.
        _ => true,
    }
}

/// Admits a capsule query. It refuses only a capsule, translation or contact
/// skin that is not finite: parry's GJK asserts its bounds are finite
/// (`gjk.rs` `closest_points` and `minkowski_ray_cast`). A negative half
/// height, radius or skin is taken as zero (a zero radius is a segment parry
/// holds); its caller's configuration is where such a value is perceived.
fn admit_character_query(
    mut capsule: CharacterCapsule,
    translation: WorldVec,
    contact_skin: f64,
) -> Result<(CharacterCapsule, f64), CharacterCollisionQueryError> {
    if ![
        capsule.center.x,
        capsule.center.y,
        capsule.center.z,
        capsule.half_height,
        capsule.radius,
    ]
    .into_iter()
    .all(f64::is_finite)
    {
        return Err(CharacterCollisionQueryError::InvalidCapsule);
    }
    if ![translation.x, translation.y, translation.z]
        .into_iter()
        .all(f64::is_finite)
    {
        return Err(CharacterCollisionQueryError::InvalidTranslation);
    }
    if !contact_skin.is_finite() {
        return Err(CharacterCollisionQueryError::InvalidContactSkin);
    }
    capsule.half_height = capsule.half_height.max(0.0);
    capsule.radius = capsule.radius.max(0.0);
    Ok((capsule, contact_skin.max(0.0)))
}

/// An obstacle box that is not finite would reach parry's GJK assertion.
/// Its velocities are not read by a query (the character controller reads
/// them, and goes on without a non-finite one).
fn validate_obstacle(obstacle: CharacterObstacle) -> Result<(), CharacterCollisionQueryError> {
    if ![
        obstacle.center.x,
        obstacle.center.y,
        obstacle.center.z,
        obstacle.half_extents.x,
        obstacle.half_extents.y,
        obstacle.half_extents.z,
    ]
    .into_iter()
    .all(f64::is_finite)
    {
        Err(CharacterCollisionQueryError::InvalidCapsule)
    } else {
        Ok(())
    }
}

/// A cast hit on a shape translated by `pose`: parry gives the shape's
/// witness in the shape's own frame.
fn placed(hit: Option<ShapeCastHit>, pose: &Pose) -> Option<ShapeCastHit> {
    hit.map(|mut hit| {
        hit.witness2 += pose.translation;
        hit
    })
}

fn keep_nearest_character_hit(
    best: &mut Option<CharacterCapsuleCastHit>,
    source: CharacterCollisionSource,
    hit: Option<ShapeCastHit>,
) {
    let Some(hit) = hit.map(ShapeCastHit::swapped) else {
        return;
    };
    if best.as_ref().is_some_and(|current| {
        current.time_of_impact < hit.time_of_impact
            || (current.time_of_impact == hit.time_of_impact && current.source <= source)
    }) {
        return;
    }
    *best = Some(character_hit(source, &hit));
}

fn character_cast_options(contact_skin: f64) -> ShapeCastOptions {
    ShapeCastOptions {
        max_time_of_impact: 1.0,
        target_distance: contact_skin,
        stop_at_penetration: true,
        compute_impact_geometry_on_penetration: true,
    }
}

/// A character's hit, from one seen from what it meets.
fn character_hit(source: CharacterCollisionSource, hit: &ShapeCastHit) -> CharacterCapsuleCastHit {
    CharacterCapsuleCastHit {
        source,
        time_of_impact: hit.time_of_impact.clamp(0.0, 1.0),
        point: WorldPos::new(hit.witness1.x, hit.witness1.y, hit.witness1.z),
        normal: WorldVec::new(hit.normal1.x, hit.normal1.y, hit.normal1.z),
        start_solid: starts_solid(hit),
        converged: hit.status == ShapeCastStatus::Converged,
    }
}

/// Whether a cast starts in contact: overlapping, or within (or exactly at)
/// its target distance, which is where a character rests on a surface. A
/// cast whose time of impact is below parry's own start-of-contact
/// threshold counts, whatever its status: parry 0.31 reports a start
/// exactly at the target distance as converged, and the controller must not
/// sink by its contact skin or stop there.
pub(crate) fn starts_solid(hit: &ShapeCastHit) -> bool {
    hit.status == ShapeCastStatus::PenetratingOrWithinTargetDist
        || hit.time_of_impact < START_CONTACT_TIME
}

/// parry's shape casts take a time of impact below this (a share of the
/// cast) as starting in contact.
const START_CONTACT_TIME: f64 = 1.0e-4;

fn keep_deepest_character_overlap(
    best: &mut Option<CharacterCapsuleOverlap>,
    source: CharacterCollisionSource,
    contact: Option<Contact>,
) {
    let Some(contact) = contact.filter(|contact| contact.dist < 0.0) else {
        return;
    };
    let depth = -contact.dist;
    if best.as_ref().is_some_and(|current| {
        current.penetration_depth > depth
            || (current.penetration_depth == depth && current.source <= source)
    }) {
        return;
    }
    *best = Some(CharacterCapsuleOverlap {
        source,
        point: WorldPos::new(contact.point2.x, contact.point2.y, contact.point2.z),
        normal: WorldVec::new(contact.normal2.x, contact.normal2.y, contact.normal2.z),
        penetration_depth: depth,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    impl CollisionProjection {
        fn set_chunk_parts(
            &mut self,
            coord: ChunkCoord,
            cube_voxels: &[VoxelCoord],
            surface_key: u64,
            surface: impl FnOnce(Option<u64>) -> ChunkSurfaceParts,
        ) {
            let prepared = self.prepare_chunk_parts(coord, cube_voxels, surface_key, surface);
            self.install_chunk_parts(coord, prepared);
        }
    }
    use core_space::{ChunkDims, GridId, LocalVoxelCoord, VoxelCoord};

    /// A surface in one part.
    fn whole(surface: ChunkSurfaceCollider) -> ChunkSurfaceParts {
        ChunkSurfaceParts::Whole(vec![(0, surface)])
    }

    fn spec() -> VoxelGridSpec {
        VoxelGridSpec::new(GridId::new(0), 1.0, ChunkDims::cubic(8).unwrap()).unwrap()
    }

    /// Boxes grown one cell at a time: along X, then Y, then Z.
    fn boxes_by_cell(size: [usize; 3], mut open: BTreeSet<[usize; 3]>) -> Vec<VoxelBox> {
        let mut boxes = Vec::new();
        // The first open cell in storage order.
        while let Some([z, y, x]) = open.first().copied() {
            let covered = |x_end: usize, ys: std::ops::Range<usize>, zs: std::ops::Range<usize>| {
                zs.clone().all(|z| {
                    ys.clone()
                        .all(|y| (x..x_end).all(|x| open.contains(&[z, y, x])))
                })
            };
            let grow = |from: usize, size: usize, fits: &dyn Fn(usize) -> bool| {
                (from + 1..=size).take_while(|end| fits(*end)).last()
            };
            let end_x = grow(x, size[0], &|end| covered(end, y..y + 1, z..z + 1)).unwrap();
            let end_y = grow(y, size[1], &|end| covered(end_x, y..end, z..z + 1)).unwrap();
            let end_z = grow(z, size[2], &|end| covered(end_x, y..end_y, z..end)).unwrap();
            open.retain(|[cz, cy, cx]| {
                !((x..end_x).contains(cx) && (y..end_y).contains(cy) && (z..end_z).contains(cz))
            });
            let at = |x, y, z| VoxelCoord::new(x as i64, y as i64, z as i64);
            boxes.push(VoxelBox {
                min: at(x, y, z),
                max: at(end_x - 1, end_y - 1, end_z - 1),
            });
        }
        boxes
    }

    /// Words merge a chunk into the boxes a cell at a time would.
    #[test]
    fn chunks_merge_into_the_same_boxes_as_cell_by_cell() {
        type Shape = fn([usize; 3]) -> bool;
        let shapes: [(&str, Shape); 5] = [
            ("block", |_| true),
            ("checkerboard", |[x, y, z]| (x + y + z) % 2 == 0),
            ("hills", |[x, y, z]| y < 3 + (x * 5 + z * 3) % 4),
            ("room", |cell| !cell.iter().all(|at| (1..4).contains(at))),
            ("noise", |[x, y, z]| {
                (x * 7 + y * 13 + z * 29 + x * y * z) % 5 != 0
            }),
        ];
        for size in [[16, 16, 16], [5, 8, 6], [64, 5, 4]] {
            let dims = ChunkDims::new(size[0] as u32, size[1] as u32, size[2] as u32).unwrap();
            let grid = VoxelGridSpec::new(GridId::new(0), 1.0, dims).unwrap();
            for (name, shape) in shapes {
                let mut cells = CellRows::new(&grid);
                let mut open = BTreeSet::new();
                for z in 0..size[2] {
                    for y in 0..size[1] {
                        for x in (0..size[0]).filter(|x| shape([*x, y, z])) {
                            cells.put([x, y, z].map(|at| at as i64));
                            open.insert([z, y, x]);
                        }
                    }
                }
                assert_eq!(
                    cells
                        .merge_boxes_up_to(VoxelCoord::new(0, 0, 0), usize::MAX)
                        .expect("unbounded merge"),
                    boxes_by_cell(size, open),
                    "{name} {size:?}"
                );
            }
        }
    }

    fn world_with(coord: ChunkCoord, solids: &[LocalVoxelCoord]) -> VoxelWorld {
        let mut w = VoxelWorld::new(spec());
        let mut chunk = VoxelChunk::from_spec(&spec());
        for &l in solids {
            chunk.set(l, VoxelValue::solid_raw(1)).unwrap();
        }
        w.insert(coord, chunk);
        w
    }

    fn world_with_chunks(chunks: &[(ChunkCoord, &[LocalVoxelCoord])]) -> VoxelWorld {
        let mut world = VoxelWorld::new(spec());
        for (coord, solids) in chunks {
            let mut chunk = VoxelChunk::from_spec(&spec());
            for local in *solids {
                chunk.set(*local, VoxelValue::solid_raw(1)).unwrap();
            }
            world.insert(*coord, chunk);
        }
        world
    }

    #[test]
    fn dynamics_reuses_immutable_chunk_shapes_across_snapshots() {
        let coord = ChunkCoord::new(0, 0, 0);
        let mut world = world_with(coord, &[LocalVoxelCoord::new(0, 0, 0)]);
        let mut projection = CollisionProjection::build(&world);
        let snapshot = projection.clone();
        assert!(ChunkCubes::ptr_eq(
            projection.chunks[&coord].cubes.as_ref().unwrap(),
            snapshot.chunks[&coord].cubes.as_ref().unwrap()
        ));
        // Replacing a chunk must leave the prior snapshot intact.
        world
            .get_mut(coord)
            .unwrap()
            .set(LocalVoxelCoord::new(1, 0, 0), VoxelValue::solid_raw(1))
            .unwrap();
        projection.reconcile(&world, &[coord]);
        assert!(!ChunkCubes::ptr_eq(
            projection.chunks[&coord].cubes.as_ref().unwrap(),
            snapshot.chunks[&coord].cubes.as_ref().unwrap()
        ));
        assert_eq!(
            snapshot.chunks[&coord]
                .cubes
                .as_ref()
                .unwrap()
                .as_compound()
                .unwrap()
                .shapes()
                .len(),
            1
        );
        // The two neighbouring voxels merge into one box.
        assert_eq!(
            *projection.chunks[&coord].boxes,
            [VoxelBox {
                min: VoxelCoord::new(0, 0, 0),
                max: VoxelCoord::new(1, 0, 0),
            }]
        );
    }

    #[test]
    fn a_rebased_projection_keeps_its_shapes_and_answers_as_one_built_there() {
        // A world-origin rebase 370 km along x: the voxels move by `delta`.
        let delta = WorldVec::new(-370_000.0, 0.0, 16.0);
        let at = |x: f64, y: f64, z: f64| WorldPos::new(x, y, z) + delta;
        let coord = ChunkCoord::new(0, 0, 0);
        let cubes: Vec<_> = (0..4)
            .flat_map(|x| (0..2).flat_map(move |y| (0..3).map(move |z| VoxelCoord::new(x, y, z))))
            .collect();
        let surface = |offset: WorldVec| ChunkSurfaceCollider {
            positions: [[0.0, 3.0, 0.0], [0.0, 3.0, 8.0], [8.0, 3.0, 0.0]]
                .map(|p| [p[0] + offset.x, p[1] + offset.y, p[2] + offset.z])
                .to_vec(),
            triangles: vec![[0, 1, 2]],
            owners: vec![VoxelBox::single(VoxelCoord::new(1, 2, 1))],
        };
        let ramp = || {
            StaticMeshColliderAsset::new(
                StaticMeshAssetId(3),
                vec![[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 2.0, 0.0]],
                vec![[0, 1, 2]],
            )
            .unwrap()
        };
        let placed = |offset: WorldVec| StaticMeshColliderInstance {
            id: StaticMeshInstanceId(9),
            asset: StaticMeshAssetId(3),
            transform: StaticMeshTransform {
                translation: [5.0 + offset.x, offset.y, -1.0 + offset.z],
                ..StaticMeshTransform::IDENTITY
            },
        };
        let mut rebased = CollisionProjection::build(&VoxelWorld::new(spec()));
        rebased.set_chunk_parts(coord, &cubes, 7, |_| whole(surface(WorldVec::ZERO)));
        rebased
            .replace_static_meshes([ramp()], [placed(WorldVec::ZERO)])
            .unwrap();
        let moved = spec().with_origin(WorldPos::new(delta.x, delta.y, delta.z));
        let mut built = CollisionProjection::build(&VoxelWorld::new(moved));
        built.set_chunk_parts(coord, &cubes, 7, |_| whole(surface(delta)));
        built
            .replace_static_meshes([ramp()], [placed(delta)])
            .unwrap();
        let shapes = rebased.chunks[&coord].cubes.clone().unwrap();
        let version = rebased.version();
        rebased.rebase(moved, delta).unwrap();
        assert!(ChunkCubes::ptr_eq(
            &shapes,
            rebased.chunks[&coord].cubes.as_ref().unwrap()
        ));
        assert_eq!(rebased.version(), version);
        // A chunk set after the rebase is built in the frame of the others.
        let later = ChunkCoord::new(1, 0, 0);
        let more = [VoxelCoord::new(8, 0, 0), VoxelCoord::new(9, 1, 0)];
        rebased.set_chunk_parts(later, &more, 0, |_| ChunkSurfaceParts::Whole(Vec::new()));
        built.set_chunk_parts(later, &more, 0, |_| ChunkSurfaceParts::Whole(Vec::new()));

        let near = |a: WorldPos, b: WorldPos| (a - b).length() < 1.0e-6;
        for (origin, direction) in [
            (at(-2.0, 1.5, 2.5), WorldVec::new(1.0, 0.0, 0.0)),
            (at(1.5, 5.0, 1.5), WorldVec::new(0.0, -1.0, 0.0)),
            (at(8.5, 5.0, 0.5), WorldVec::new(0.0, -1.0, 0.0)),
            (at(5.5, 3.0, -1.0), WorldVec::new(0.0, 0.0, 1.0)),
            (at(20.0, 5.0, 0.0), WorldVec::new(0.0, -1.0, 0.0)),
        ] {
            let ray = Ray::new(origin, direction);
            let (left, right) = (
                rebased.raycast_world(ray, 10.0),
                built.raycast_world(ray, 10.0),
            );
            assert_eq!(left.is_some(), right.is_some(), "{origin:?}");
            if let (Some(left), Some(right)) = (left, right) {
                assert!((left.distance() - right.distance()).abs() < 1.0e-6);
            }
            assert_eq!(
                rebased.raycast(ray, 10.0).map(|hit| hit.voxel),
                built.raycast(ray, 10.0).map(|hit| hit.voxel)
            );
        }
        for center in [
            at(1.5, 2.2, 1.5),
            at(1.5, 1.0, 1.5),
            at(5.5, 3.5, -1.0),
            at(8.5, 1.4, 0.5),
        ] {
            let capsule = CharacterCapsule {
                center,
                half_height: 0.4,
                radius: 0.3,
            };
            let down = WorldVec::new(0.0, -2.0, 0.0);
            let (left, right) = (
                rebased.cast_character_capsule(capsule, down, 0.01).unwrap(),
                built.cast_character_capsule(capsule, down, 0.01).unwrap(),
            );
            assert_eq!(left.map(|hit| hit.source), right.map(|hit| hit.source));
            if let (Some(left), Some(right)) = (left, right) {
                assert!(near(left.point, right.point), "{left:?} {right:?}");
                assert!((left.time_of_impact - right.time_of_impact).abs() < 1.0e-6);
            }
            let (left, right) = (
                rebased.character_capsule_overlap(capsule).unwrap(),
                built.character_capsule_overlap(capsule).unwrap(),
            );
            assert_eq!(left.map(|hit| hit.source), right.map(|hit| hit.source));
            if let (Some(left), Some(right)) = (left, right) {
                assert!(near(left.point, right.point), "{left:?} {right:?}");
            }
            assert_eq!(
                rebased.character_capsule_intersects(capsule).unwrap(),
                built.character_capsule_intersects(capsule).unwrap()
            );
            let (left, right) = (
                rebased.nearest_character_surface(center, 0.3, 1.0).unwrap(),
                built.nearest_character_surface(center, 0.3, 1.0).unwrap(),
            );
            assert_eq!(left.map(|hit| hit.source), right.map(|hit| hit.source));
            if let (Some(left), Some(right)) = (left, right) {
                assert!(near(left.point, right.point), "{left:?} {right:?}");
            }
            assert_eq!(rebased.contains_point(center), built.contains_point(center));
            let (low, high) = (
                center - WorldVec::new(0.2, 0.2, 0.2),
                center + WorldVec::new(0.2, 0.2, 0.2),
            );
            assert_eq!(
                rebased.aabb_overlaps_solid(low, high),
                built.aabb_overlaps_solid(low, high)
            );
        }
        let (low, high) = (at(-1.0, -1.0, -2.0), at(12.0, 4.0, 9.0));
        let close = |left: &[[f64; 3]], right: &[[f64; 3]]| {
            left.len() == right.len()
                && left
                    .iter()
                    .zip(right)
                    .all(|(a, b)| (0..3).all(|axis| (a[axis] - b[axis]).abs() < 1.0e-6))
        };
        let (left, right) = (
            rebased.inspect_region(low, high, 1000),
            built.inspect_region(low, high, 1000),
        );
        assert_eq!(left.len(), right.len());
        for (left, right) in left.iter().zip(&right) {
            assert_eq!(left.source, right.source);
            assert!(close(&[left.min, left.max], &[right.min, right.max]));
            assert!(close(&left.boxes.concat(), &right.boxes.concat()));
            assert!(close(&left.triangles.concat(), &right.triangles.concat()));
        }
        let (left, right) = (
            rebased.collision_parts(low, high, 100),
            built.collision_parts(low, high, 100),
        );
        let corners = |parts: &CollisionParts| {
            parts
                .triangles
                .iter()
                .flat_map(|triangle| triangle.vertices)
                .chain(parts.boxes.iter().flat_map(|part| [part.min, part.max]))
                .collect::<Vec<_>>()
        };
        assert!(close(&corners(&left), &corners(&right)));
    }

    #[test]
    fn merged_part_boxes_name_the_voxel_under_a_ray_and_surfaces_classify_points() {
        let coord = ChunkCoord::new(0, 0, 0);
        let mut projection = CollisionProjection::build(&VoxelWorld::new(spec()));
        // A 4 x 2 x 3 slab of cuboid voxels, and one surface triangle above it.
        let cubes: Vec<_> = (0..4)
            .flat_map(|x| (0..2).flat_map(move |y| (0..3).map(move |z| VoxelCoord::new(x, y, z))))
            .collect();
        let surface = ChunkSurfaceCollider {
            positions: vec![[0.0, 3.0, 0.0], [0.0, 3.0, 8.0], [8.0, 3.0, 0.0]],
            triangles: vec![[0, 1, 2]],
            owners: vec![VoxelBox::single(VoxelCoord::new(1, 2, 1))],
        };
        projection.set_chunk_parts(coord, &cubes, 7, |_| whole(surface.clone()));
        projection.touch();
        assert_eq!(projection.chunks[&coord].boxes.len(), 1);
        let side = projection
            .raycast(
                Ray::new(WorldPos::new(-2.0, 1.5, 2.5), WorldVec::new(1.0, 0.0, 0.0)),
                10.0,
            )
            .unwrap();
        assert_eq!(side.voxel, VoxelCoord::new(0, 1, 2));
        assert_eq!(side.face, Face::NegX);
        let top = projection
            .raycast(
                Ray::new(WorldPos::new(1.5, 2.5, 1.5), WorldVec::new(0.0, -1.0, 0.0)),
                10.0,
            )
            .unwrap();
        assert_eq!(top.voxel, VoxelCoord::new(1, 1, 1));
        let surface_hit = projection
            .raycast(
                Ray::new(WorldPos::new(1.0, 6.0, 1.0), WorldVec::new(0.0, -1.0, 0.0)),
                10.0,
            )
            .unwrap();
        assert_eq!(surface_hit.voxel, VoxelCoord::new(1, 2, 1));
        assert!((surface_hit.normal.y - 1.0).abs() < 1.0e-9);
        // Below the triangle reads inside, above it outside.
        assert!(projection.contains_point(WorldPos::new(1.0, 2.6, 1.0)));
        assert!(!projection.contains_point(WorldPos::new(1.0, 3.4, 1.0)));
        // Unchanged parts are kept rather than rebuilt.
        let kept = projection.chunks[&coord].surfaces()[0].shape.clone();
        projection.set_chunk_parts(coord, &cubes, 7, |_| panic!("the surface is unchanged"));
        assert!(Arc::ptr_eq(
            &kept,
            &projection.chunks[&coord].surfaces()[0].shape
        ));
    }

    #[test]
    fn collision_class_maps_solid_and_empty() {
        assert_eq!(collision_class(VoxelValue::EMPTY), CollisionClass::None);
        assert_eq!(
            collision_class(VoxelValue::solid_raw(3)),
            CollisionClass::Solid
        );
    }

    #[test]
    fn character_capsule_cast_returns_toi_normal_and_stable_source() {
        let world = world_with(ChunkCoord::new(0, 0, 0), &[LocalVoxelCoord::new(2, 0, 2)]);
        let projection = CollisionProjection::build(&world);
        let hit = projection
            .cast_character_capsule(
                CharacterCapsule {
                    center: WorldPos::new(0.5, 1.0, 2.5),
                    half_height: 0.5,
                    radius: 0.4,
                },
                WorldVec::new(3.0, 0.0, 0.0),
                0.0,
            )
            .unwrap()
            .expect("wall hit");
        assert_eq!(
            hit.source,
            CharacterCollisionSource::VoxelChunk(ChunkCoord::new(0, 0, 0))
        );
        assert!((hit.time_of_impact - (1.1 / 3.0)).abs() < 1.0e-6);
        assert!(hit.normal.x < -0.99);
        assert!(!hit.start_solid);
    }

    #[test]
    fn character_capsule_pruning_matches_full_scan_for_ground_wall_no_hit_and_zero_motion() {
        let world = world_with_chunks(&[
            (ChunkCoord::new(0, 0, 0), &[LocalVoxelCoord::new(2, 0, 2)]),
            (ChunkCoord::new(5, 0, 0), &[LocalVoxelCoord::new(0, 0, 0)]),
            (ChunkCoord::new(-5, 0, 0), &[LocalVoxelCoord::new(0, 0, 0)]),
        ]);
        let projection = CollisionProjection::build(&world);
        let cases = [
            // Ground probe.
            (
                CharacterCapsule {
                    center: WorldPos::new(2.5, 3.0, 2.5),
                    half_height: 0.5,
                    radius: 0.4,
                },
                WorldVec::new(0.0, -3.0, 0.0),
                0.02,
            ),
            // Wall sweep.
            (
                CharacterCapsule {
                    center: WorldPos::new(0.5, 1.0, 2.5),
                    half_height: 0.5,
                    radius: 0.4,
                },
                WorldVec::new(3.0, 0.0, 0.0),
                0.02,
            ),
            // No hit through the gap between resident chunk bounds.
            (
                CharacterCapsule {
                    center: WorldPos::new(20.5, 1.0, 20.5),
                    half_height: 0.5,
                    radius: 0.4,
                },
                WorldVec::new(1.0, 0.0, 0.0),
                0.02,
            ),
            // Zero motion retains inclusive current-capsule candidates.
            (
                CharacterCapsule {
                    center: WorldPos::new(2.5, 1.0, 2.5),
                    half_height: 0.5,
                    radius: 0.4,
                },
                WorldVec::ZERO,
                0.0,
            ),
        ];
        for (capsule, translation, skin) in cases {
            let (pruned, stats) = projection
                .cast_character_capsule_with_stats(capsule, translation, skin)
                .unwrap();
            let full = projection
                .cast_character_capsule_full_scan_for_test(capsule, translation, skin)
                .unwrap();
            assert_eq!(pruned, full);
            assert!(stats.voxel_candidates <= 3);
            assert_eq!(stats.voxel_candidates, stats.voxel_narrow_phase_queries);
        }
    }

    #[test]
    fn capsule_pruning_keeps_coincident_voxel_static_order_and_inclusive_touching_candidates() {
        let world = world_with_chunks(&[
            (ChunkCoord::new(0, 0, 0), &[LocalVoxelCoord::new(0, 0, 2)]),
            (ChunkCoord::new(6, 0, 0), &[LocalVoxelCoord::new(0, 0, 0)]),
        ]);
        let mut projection = CollisionProjection::build(&world);
        let asset = StaticMeshColliderAsset::new(
            StaticMeshAssetId(41),
            vec![[-1.0, -1.0, 2.0], [2.0, -1.0, 2.0], [0.5, 2.0, 2.0]],
            vec![[0, 1, 2]],
        )
        .unwrap();
        projection
            .replace_static_meshes(
                [asset],
                [StaticMeshColliderInstance {
                    id: StaticMeshInstanceId(41),
                    asset: StaticMeshAssetId(41),
                    transform: StaticMeshTransform::IDENTITY,
                }],
            )
            .unwrap();
        let capsule = CharacterCapsule {
            center: WorldPos::new(0.5, 0.5, 0.0),
            half_height: 0.0,
            radius: 0.25,
        };
        let (pruned, stats) = projection
            .cast_character_capsule_with_stats(capsule, WorldVec::new(0.0, 0.0, 3.0), 0.0)
            .unwrap();
        let full = projection
            .cast_character_capsule_full_scan_for_test(capsule, WorldVec::new(0.0, 0.0, 3.0), 0.0)
            .unwrap();
        assert_eq!(pruned, full);
        assert!(pruned.is_some());
        assert_eq!(stats.voxel_candidates, 1);
        assert_eq!(stats.static_mesh_candidates, 1);
        assert_eq!(stats.narrow_phase_count(), 2);
    }

    #[test]
    fn character_capsule_overlap_reports_separation_depth() {
        let world = world_with(ChunkCoord::new(0, 0, 0), &[LocalVoxelCoord::new(2, 0, 2)]);
        let projection = CollisionProjection::build(&world);
        let overlap = projection
            .character_capsule_overlap(CharacterCapsule {
                center: WorldPos::new(1.8, 1.0, 2.5),
                half_height: 0.5,
                radius: 0.4,
            })
            .unwrap()
            .expect("overlap");
        assert!((overlap.penetration_depth - 0.2).abs() < 1.0e-6);
        assert!(overlap.normal.x < -0.99);
    }

    #[test]
    fn active_character_obstacle_ties_use_identity_and_report_world_points() {
        let capsule = CharacterCapsule {
            center: WorldPos::new(0.0, 1.0, 0.0),
            half_height: 0.5,
            radius: 0.4,
        };
        let obstacle = |id| CharacterObstacle {
            id,
            center: WorldPos::new(2.0, 1.0, 0.0),
            half_extents: WorldVec::new(0.5, 0.5, 0.5),
            linear_velocity: WorldVec::ZERO,
            angular_velocity: WorldVec::ZERO,
        };
        for obstacles in [[obstacle(9), obstacle(3)], [obstacle(3), obstacle(9)]] {
            let hit = cast_character_capsule_against_obstacles(
                capsule,
                WorldVec::new(3.0, 0.0, 0.0),
                0.0,
                &obstacles,
            )
            .unwrap()
            .unwrap();
            assert_eq!(hit.source, CharacterCollisionSource::ActiveEntity(3));
            assert!((hit.point.x - 1.5).abs() < 1.0e-6);
        }
    }

    #[test]
    fn obstacle_half_extents_are_read_by_magnitude() {
        let capsule = CharacterCapsule {
            center: WorldPos::new(0.0, 1.0, 0.0),
            half_height: 0.5,
            radius: 0.4,
        };
        let cast = |half_extents| {
            cast_character_capsule_against_obstacles(
                capsule,
                WorldVec::new(3.0, 0.0, 0.0),
                0.0,
                &[CharacterObstacle {
                    id: 1,
                    center: WorldPos::new(2.0, 1.0, 0.0),
                    half_extents,
                    linear_velocity: WorldVec::ZERO,
                    angular_velocity: WorldVec::ZERO,
                }],
            )
            .unwrap()
            .map(|hit| hit.point.x)
        };
        let positive = cast(WorldVec::new(0.5, 0.5, 0.5)).expect("hit");
        assert!((positive - 1.5).abs() < 1.0e-6);
        assert_eq!(cast(WorldVec::new(-0.5, -0.5, -0.5)), Some(positive));
        // A flat obstacle is still met.
        assert!(cast(WorldVec::new(0.0, 0.5, 0.5)).is_some());
    }

    #[test]
    fn character_query_stats_saturate_without_wrapping() {
        let mut stats = CharacterCollisionQueryStats {
            voxel_candidates: u64::MAX,
            voxel_narrow_phase_queries: u64::MAX,
            static_mesh_candidates: u64::MAX,
            static_mesh_narrow_phase_queries: u64::MAX,
            active_obstacle_candidates: u64::MAX,
            active_obstacle_narrow_phase_queries: u64::MAX,
        };
        stats.saturating_add_assign(CharacterCollisionQueryStats {
            voxel_candidates: 1,
            voxel_narrow_phase_queries: 1,
            static_mesh_candidates: 1,
            static_mesh_narrow_phase_queries: 1,
            active_obstacle_candidates: 1,
            active_obstacle_narrow_phase_queries: 1,
        });
        assert_eq!(stats.candidate_count(), u64::MAX);
        assert_eq!(stats.narrow_phase_count(), u64::MAX);
    }

    #[test]
    fn build_skips_empty_chunks_and_keeps_solid_ones() {
        let world = world_with(ChunkCoord::new(0, 0, 0), &[LocalVoxelCoord::new(2, 2, 2)]);
        let proj = CollisionProjection::build(&world);
        assert_eq!(proj.collider_count(), 1);
        assert!(proj.has_collider(ChunkCoord::new(0, 0, 0)));

        // An all-empty resident chunk produces no collider.
        let empty = {
            let mut w = VoxelWorld::new(spec());
            w.insert(ChunkCoord::new(1, 0, 0), VoxelChunk::from_spec(&spec()));
            w
        };
        assert_eq!(CollisionProjection::build(&empty).collider_count(), 0);
    }

    #[test]
    fn contains_point_hits_solid_and_misses_empty_and_negatives() {
        // Solid voxel at local (2,2,2) of chunk 0 → world voxel (2,2,2), cube [2,3)³.
        let world = world_with(ChunkCoord::new(0, 0, 0), &[LocalVoxelCoord::new(2, 2, 2)]);
        let proj = CollisionProjection::build(&world);
        assert!(proj.contains_point(WorldPos::new(2.5, 2.5, 2.5))); // center
        assert!(!proj.contains_point(WorldPos::new(3.5, 2.5, 2.5))); // neighbouring empty cell
        assert!(!proj.contains_point(WorldPos::new(-1.0, -1.0, -1.0))); // outside any chunk

        // A solid in a negative chunk, at a chunk-boundary voxel.
        let neg = world_with(ChunkCoord::new(-1, 0, 0), &[LocalVoxelCoord::new(7, 0, 0)]);
        let negp = CollisionProjection::build(&neg);
        // Chunk -1 local (7,0,0) → world voxel (-1,0,0), cube [-1,0)×[0,1)².
        assert_eq!(
            spec().chunk_local_to_voxel(ChunkCoord::new(-1, 0, 0), LocalVoxelCoord::new(7, 0, 0)),
            VoxelCoord::new(-1, 0, 0)
        );
        assert!(negp.contains_point(WorldPos::new(-0.5, 0.5, 0.5)));
        assert!(!negp.contains_point(WorldPos::new(0.5, 0.5, 0.5)));
    }

    #[test]
    fn rebuilding_a_chunk_follows_its_edits_and_unload() {
        let mut world = world_with(ChunkCoord::new(0, 0, 0), &[LocalVoxelCoord::new(0, 0, 0)]);
        let mut proj = CollisionProjection::build(&world);
        let chunk = ChunkCoord::new(0, 0, 0);
        world
            .get_mut(chunk)
            .unwrap()
            .set(LocalVoxelCoord::new(1, 1, 1), VoxelValue::solid_raw(1))
            .unwrap();
        let before = proj.version();
        proj.reconcile(&world, &[chunk]);
        assert!(proj.version() > before);
        assert!(proj.contains_point(WorldPos::new(1.5, 1.5, 1.5)));

        world.remove(chunk).unwrap();
        proj.reconcile(&world, &[chunk]);
        assert!(!proj.has_collider(chunk));
    }

    #[test]
    fn first_solid_in_an_empty_chunk_builds_its_collider() {
        let mut world = VoxelWorld::new(spec());
        let chunk = ChunkCoord::new(2, 0, 0);
        world.insert(chunk, VoxelChunk::from_spec(&spec()));
        let mut proj = CollisionProjection::build(&world);
        assert!(!proj.has_collider(chunk));
        world
            .get_mut(chunk)
            .unwrap()
            .set(LocalVoxelCoord::new(0, 0, 0), VoxelValue::solid_raw(1))
            .unwrap();
        proj.reconcile(&world, &[chunk]);
        assert!(proj.has_collider(chunk));
    }

    // ── ray / shape queries (#2258) ────────────────────────────────────────────

    #[test]
    fn raycast_hits_nearest_solid_with_correct_face_and_distance() {
        // Solid at world voxel (5,0,0) → cube x in [5,6). Ray from x=0 toward +X
        // along y=z=0.5 strikes the -X face at x=5.
        let world = world_with(ChunkCoord::new(0, 0, 0), &[LocalVoxelCoord::new(5, 0, 0)]);
        let proj = CollisionProjection::build(&world);
        let hit = proj
            .raycast(
                Ray::new(WorldPos::new(0.0, 0.5, 0.5), WorldVec::new(1.0, 0.0, 0.0)),
                100.0,
            )
            .expect("ray should hit");
        assert_eq!(hit.voxel, VoxelCoord::new(5, 0, 0));
        assert_eq!(hit.chunk, ChunkCoord::new(0, 0, 0));
        assert_eq!(hit.face, Face::NegX);
        assert!((hit.distance - 5.0).abs() < 1e-9);
        assert!((hit.point.x - 5.0).abs() < 1e-9);
        // The "place" anchor is the empty neighbour across the struck face.
        assert_eq!(hit.voxel.neighbor(hit.face), VoxelCoord::new(4, 0, 0));
    }

    #[test]
    fn raycast_picks_the_nearest_of_several() {
        let world = world_with(
            ChunkCoord::new(0, 0, 0),
            &[LocalVoxelCoord::new(2, 0, 0), LocalVoxelCoord::new(5, 0, 0)],
        );
        let proj = CollisionProjection::build(&world);
        let hit = proj
            .raycast(
                Ray::new(WorldPos::new(0.0, 0.5, 0.5), WorldVec::new(1.0, 0.0, 0.0)),
                100.0,
            )
            .unwrap();
        assert_eq!(hit.voxel, VoxelCoord::new(2, 0, 0)); // nearer one
    }

    #[test]
    fn a_boundary_hit_survives_distant_residency() {
        // Enough distant chunks switch the ray to its compact chunk lookup,
        // which must still include the chunk whose face the ray touches.
        let mut world = world_with(ChunkCoord::new(0, 0, 0), &[LocalVoxelCoord::new(7, 3, 6)]);
        let ray = Ray::new(WorldPos::new(8.0, 5.0, 7.0), WorldVec::new(0.0, -1.0, 0.0));
        let before = CollisionProjection::build(&world).raycast(ray, 10.0);
        assert!(before.is_some());
        for i in 10..110 {
            let mut chunk = VoxelChunk::from_spec(&spec());
            chunk
                .set(LocalVoxelCoord::new(0, 0, 0), VoxelValue::solid_raw(1))
                .unwrap();
            world.insert(ChunkCoord::new(i, 0, 0), chunk);
        }
        let after = CollisionProjection::build(&world).raycast(ray, 10.0);
        assert_eq!(after, before);
    }

    #[test]
    fn raycast_keeps_the_owning_voxel_at_a_sparse_top_face_boundary() {
        // This is the streamed-residency failure shape: the ray enters the top
        // face of one sparse voxel exactly where two empty neighbouring cells
        // meet it. Deriving a coordinate from that boundary point would name
        // (8,3,7), which is not solid; the hit must retain its Compound child.
        let world = world_with(ChunkCoord::new(0, 0, 0), &[LocalVoxelCoord::new(7, 3, 6)]);
        let projection = CollisionProjection::build(&world);
        let hit = projection
            .raycast(
                Ray::new(WorldPos::new(8.0, 5.0, 7.0), WorldVec::new(0.0, -1.0, 0.0)),
                10.0,
            )
            .expect("ray should retain the sparse voxel hit");

        assert_eq!(hit.voxel, VoxelCoord::new(7, 3, 6));
        assert_eq!(hit.face, Face::PosY);
        assert!(projection.contains_point(spec().voxel_center_world(hit.voxel)));
    }

    #[test]
    fn raycast_misses_empty_space_and_respects_max_distance() {
        let world = world_with(ChunkCoord::new(0, 0, 0), &[LocalVoxelCoord::new(5, 0, 0)]);
        let proj = CollisionProjection::build(&world);
        // Parallel ray that never enters the solid cell.
        assert!(proj
            .raycast(
                Ray::new(WorldPos::new(0.0, 2.5, 0.5), WorldVec::new(1.0, 0.0, 0.0)),
                100.0
            )
            .is_none());
        // Hits exist but are beyond max_distance.
        assert!(proj
            .raycast(
                Ray::new(WorldPos::new(0.0, 0.5, 0.5), WorldVec::new(1.0, 0.0, 0.0)),
                3.0
            )
            .is_none());
        // Degenerate ray.
        assert!(proj
            .raycast(
                Ray::new(WorldPos::new(0.0, 0.5, 0.5), WorldVec::ZERO),
                100.0
            )
            .is_none());
    }

    #[test]
    fn raycast_traverses_chunk_boundary_and_negatives() {
        // Solid in a negative chunk; ray travels in -X from positive space.
        let world = world_with(ChunkCoord::new(-1, 0, 0), &[LocalVoxelCoord::new(7, 0, 0)]);
        let proj = CollisionProjection::build(&world);
        // World voxel (-1,0,0), cube x in [-1,0). Ray from x=5 toward -X strikes +X face at x=0.
        let hit = proj
            .raycast(
                Ray::new(WorldPos::new(5.0, 0.5, 0.5), WorldVec::new(-1.0, 0.0, 0.0)),
                100.0,
            )
            .unwrap();
        assert_eq!(hit.voxel, VoxelCoord::new(-1, 0, 0));
        assert_eq!(hit.chunk, ChunkCoord::new(-1, 0, 0));
        assert_eq!(hit.face, Face::PosX);
        assert!((hit.distance - 5.0).abs() < 1e-9);
    }

    #[test]
    fn aabb_overlap_detects_solid_and_clears_empty() {
        let world = world_with(ChunkCoord::new(0, 0, 0), &[LocalVoxelCoord::new(2, 2, 2)]);
        let proj = CollisionProjection::build(&world);
        // Box around the solid cube [2,3)³ overlaps.
        assert!(
            proj.aabb_overlaps_solid(WorldPos::new(2.2, 2.2, 2.2), WorldPos::new(2.8, 2.8, 2.8))
        );
        // Box in empty space does not.
        assert!(
            !proj.aabb_overlaps_solid(WorldPos::new(5.0, 5.0, 5.0), WorldPos::new(5.5, 5.5, 5.5))
        );
    }

    #[test]
    fn aabb_overlap_spans_chunks() {
        let mut world = VoxelWorld::new(spec());
        let mut c1 = VoxelChunk::from_spec(&spec());
        c1.set(LocalVoxelCoord::new(7, 0, 0), VoxelValue::solid_raw(1))
            .unwrap(); // world (7,0,0)
        world.insert(ChunkCoord::new(0, 0, 0), c1);
        world.insert(ChunkCoord::new(1, 0, 0), VoxelChunk::from_spec(&spec()));
        let proj = CollisionProjection::build(&world);
        // AABB straddling the chunk-0/chunk-1 boundary still finds the solid in chunk 0.
        assert!(
            proj.aabb_overlaps_solid(WorldPos::new(7.5, 0.5, 0.5), WorldPos::new(8.5, 0.5, 0.5))
        );
    }

    #[test]
    fn far_and_unbounded_aabb_queries_walk_only_resident_chunks() {
        // One resident chunk, with and without a reconstructed surface (which
        // widens the span by a voxel at the lattice's ends).
        let world = world_with(ChunkCoord::new(0, 0, 0), &[LocalVoxelCoord::new(2, 2, 2)]);
        let cubes = CollisionProjection::build(&world);
        let mut surfaced = CollisionProjection::build(&VoxelWorld::new(spec()));
        surfaced.set_chunk_parts(
            ChunkCoord::new(0, 0, 0),
            &[VoxelCoord::new(2, 2, 2)],
            7,
            |_| {
                whole(ChunkSurfaceCollider {
                    positions: vec![[0.0, 6.0, 0.0], [0.0, 6.0, 8.0], [8.0, 6.0, 0.0]],
                    triangles: vec![[0, 1, 2]],
                    owners: vec![VoxelBox::single(VoxelCoord::new(1, 5, 1))],
                })
            },
        );
        surfaced.touch();
        let inf = f64::INFINITY;
        let started = std::time::Instant::now();
        for projection in [&cubes, &surfaced] {
            // A 10 km cube around the solid voxel finds it; one beside it does not.
            assert!(projection.aabb_overlaps_solid(
                WorldPos::new(-5_000.0, -5_000.0, -5_000.0),
                WorldPos::new(5_000.0, 5_000.0, 5_000.0),
            ));
            assert!(!projection.aabb_overlaps_solid(
                WorldPos::new(-5_000.0, -5_000.0, 100.0),
                WorldPos::new(5_000.0, 5_000.0, 10_100.0),
            ));
            // Swept 10 km through the voxel, and past it.
            assert!(projection.axis_swept_aabb_overlaps_solid(
                WorldPos::new(-5_000.0, 2.1, 2.1),
                WorldPos::new(-4_999.0, 2.9, 2.9),
                WorldVec::new(10_000.0, 0.0, 0.0),
            ));
            assert!(!projection.axis_swept_aabb_overlaps_solid(
                WorldPos::new(-5_000.0, 3.1, 2.1),
                WorldPos::new(-4_999.0, 3.9, 2.9),
                WorldVec::new(10_000.0, 0.0, 0.0),
            ));
            // Unbounded boxes answer without walking the lattice.
            projection.aabb_overlaps_solid(
                WorldPos::new(-inf, -inf, -inf),
                WorldPos::new(inf, inf, inf),
            );
            projection
                .aabb_overlaps_solid(WorldPos::new(0.0, 0.0, 0.0), WorldPos::new(inf, inf, inf));
            projection.axis_swept_aabb_overlaps_solid(
                WorldPos::new(-inf, 0.0, 0.0),
                WorldPos::new(inf, 1.0, 1.0),
                WorldVec::new(1.0, 0.0, 0.0),
            );
        }
        let elapsed = started.elapsed();
        assert!(
            elapsed < std::time::Duration::from_millis(250),
            "far box queries took {elapsed:?}"
        );
    }

    /// A finite box past the lattice's end on one axis is one chunk thick
    /// there, at chunk coordinates whose difference f64 cannot hold; its
    /// wide axes are still answered from the resident chunks.
    #[test]
    fn a_box_one_far_chunk_thick_does_not_walk_its_wide_axes() {
        let world = world_with(ChunkCoord::new(0, 0, 0), &[LocalVoxelCoord::new(2, 2, 2)]);
        let projection = CollisionProjection::build(&world);
        let (min, max) = (
            WorldPos::new(2.0e38, -1.0e38, 0.0),
            WorldPos::new(3.0e38, 1.0e38, 1.0),
        );
        let span = projection.chunk_span(min, max);
        let far = span.min.x;
        assert_eq!(span.max.x - far, 1, "saturated at the lattice's end");
        assert!(far > 1 << 53);
        let tall = (i128::from(span.max.y) - i128::from(span.min.y)) as f64;
        assert_eq!(span_cells(span), tall);
        assert_eq!(
            span_cells(ChunkRegion::new(
                ChunkCoord::new(far, 0, 0),
                ChunkCoord::new(far + 1, 2, 3),
            )),
            6.0
        );
        // These walked 2^61 chunk cells and never returned.
        assert!(!projection.aabb_overlaps_solid(min, max));
        assert!(!projection.axis_swept_aabb_overlaps_solid(min, max, WorldVec::new(0.0, 0.0, 1.0)));
    }

    /// `contact` answers in world space already: the point is on the
    /// obstacle where it stands, not offset by its centre again.
    #[test]
    fn a_capsule_overlapping_a_far_obstacle_reports_a_point_on_it() {
        let overlap = character_capsule_overlap_obstacles(
            CharacterCapsule {
                center: WorldPos::new(10.0, 0.0, 0.0),
                half_height: 0.5,
                radius: 0.5,
            },
            &[CharacterObstacle {
                id: 1,
                center: WorldPos::new(10.8, 0.0, 0.0),
                half_extents: WorldVec::new(0.5, 0.5, 0.5),
                linear_velocity: WorldVec::ZERO,
                angular_velocity: WorldVec::ZERO,
            }],
        )
        .unwrap()
        .unwrap();
        assert!((overlap.point.x - 10.3).abs() < 1e-6, "{:?}", overlap.point);
    }

    #[test]
    fn axis_swept_aabb_detects_intervening_solid_without_endpoint_overlap() {
        let world = world_with(ChunkCoord::new(0, 0, 0), &[LocalVoxelCoord::new(2, 0, 0)]);
        let proj = CollisionProjection::build(&world);
        let min = WorldPos::new(0.1, 0.1, 0.1);
        let max = WorldPos::new(0.9, 0.9, 0.9);

        assert!(
            !proj.aabb_overlaps_solid(WorldPos::new(4.1, 0.1, 0.1), WorldPos::new(4.9, 0.9, 0.9))
        );
        assert!(proj.axis_swept_aabb_overlaps_solid(min, max, WorldVec::new(4.0, 0.0, 0.0)));
        assert!(!proj.axis_swept_aabb_overlaps_solid(
            WorldPos::new(0.1, 2.1, 0.1),
            WorldPos::new(0.9, 2.9, 0.9),
            WorldVec::new(4.0, 0.0, 0.0)
        ));
    }

    #[test]
    fn axis_swept_aabb_fails_closed_for_non_axis_translation() {
        let projection = CollisionProjection::build(&VoxelWorld::new(spec()));
        let min = WorldPos::new(0.0, 0.0, 0.0);
        let max = WorldPos::new(1.0, 1.0, 1.0);

        assert!(projection.axis_swept_aabb_overlaps_solid(min, max, WorldVec::new(1.0, 1.0, 0.0)));
        assert!(projection.axis_swept_aabb_overlaps_solid(
            min,
            max,
            WorldVec::new(f64::INFINITY, 0.0, 0.0)
        ));
    }

    #[test]
    fn voxel_and_static_mesh_colliders_share_nearest_hit_and_sweep_queries() {
        let world = world_with(ChunkCoord::new(0, 0, 0), &[LocalVoxelCoord::new(0, 0, 4)]);
        let mut projection = CollisionProjection::build(&world);
        let asset = StaticMeshColliderAsset::new(
            StaticMeshAssetId(3),
            vec![[-1.0, -1.0, 2.0], [1.0, -1.0, 2.0], [0.0, 1.0, 2.0]],
            vec![[0, 1, 2]],
        )
        .unwrap();
        projection
            .replace_static_meshes(
                [asset],
                [StaticMeshColliderInstance {
                    id: StaticMeshInstanceId(9),
                    asset: StaticMeshAssetId(3),
                    transform: StaticMeshTransform::IDENTITY,
                }],
            )
            .unwrap();

        let ray = Ray::new(WorldPos::new(0.0, 0.0, 0.0), WorldVec::new(0.0, 0.0, 1.0));
        assert_eq!(projection.raycast(ray, 10.0).unwrap().voxel.z, 4);
        assert!(matches!(
            projection.raycast_world(ray, 10.0),
            Some(CollisionHit::StaticMesh(StaticMeshHit {
                instance: StaticMeshInstanceId(9),
                distance,
                ..
            })) if (distance - 2.0).abs() < 1.0e-9
        ));
        assert!(projection.axis_swept_aabb_overlaps_solid(
            WorldPos::new(-0.25, -0.25, 0.0),
            WorldPos::new(0.25, 0.25, 0.5),
            WorldVec::new(0.0, 0.0, 3.0),
        ));
    }

    #[test]
    fn translated_projection_queries_runtime_frame_and_reports_canonical_voxel() {
        let world = world_with(ChunkCoord::ORIGIN, &[LocalVoxelCoord::new(2, 1, 4)]);
        let offset = WorldVec::new(-2.5, -1.0, -4.5);
        let projection = CollisionProjection::build_with_offset(&world, offset);
        let runtime_center = WorldPos::new(0.0, 0.5, 0.0);

        assert!(projection.contains_point(runtime_center));
        assert!(!projection.contains_point(WorldPos::new(2.5, 1.5, 4.5)));

        let hit = projection
            .raycast(
                Ray::new(WorldPos::new(0.0, 0.5, -2.0), WorldVec::new(0.0, 0.0, 1.0)),
                4.0,
            )
            .expect("translated collider is hit in the runtime frame");
        assert_eq!(hit.voxel, VoxelCoord::new(2, 1, 4));
        assert_eq!(hit.point, WorldPos::new(0.0, 0.5, -0.5));
    }

    #[test]
    fn face_ambiguity_policy_resolves_edge_and_corner_ties_deterministically() {
        use parry3d_f64::math::Vector;
        let p = FaceAmbiguityPolicy::default();
        // Axis-aligned normals are unambiguous.
        assert_eq!(p.resolve(Vector::new(1.0, 0.0, 0.0)), Face::PosX);
        assert_eq!(p.resolve(Vector::new(0.0, -1.0, 0.0)), Face::NegY);
        assert_eq!(p.resolve(Vector::new(0.0, 0.0, 1.0)), Face::PosZ);
        // Exact EDGE hits (two equal components) → fixed axis priority X > Y > Z.
        assert_eq!(p.resolve(Vector::new(1.0, 1.0, 0.0)), Face::PosX);
        assert_eq!(p.resolve(Vector::new(0.0, 1.0, 1.0)), Face::PosY);
        assert_eq!(p.resolve(Vector::new(1.0, 0.0, 1.0)), Face::PosX);
        // Exact CORNER hit (three equal components) → X wins.
        assert_eq!(p.resolve(Vector::new(1.0, 1.0, 1.0)), Face::PosX);
        // Sign tie-break keeps the winning axis's own sign.
        assert_eq!(p.resolve(Vector::new(-1.0, -1.0, 0.0)), Face::NegX);
        assert_eq!(p.resolve(Vector::new(0.0, -1.0, -1.0)), Face::NegY);
    }

    #[test]
    fn dense_chunk_falls_back_to_voxels_and_preserves_queries_and_rebase() {
        let grid =
            VoxelGridSpec::new(GridId::new(1), 0.03125, ChunkDims::cubic(16).unwrap()).unwrap();
        let coord = ChunkCoord::new(1, 0, 0);
        let mut world = VoxelWorld::new(grid);
        let mut chunk = VoxelChunk::from_spec(&grid);
        // 3D checkerboard inside a 16³ chunk gives > 200 disjoint boxes.
        for z in 0..16 {
            for y in 0..16 {
                for x in 0..16 {
                    if (x + y + z) % 2 == 0 {
                        chunk
                            .set(LocalVoxelCoord::new(x, y, z), VoxelValue::solid_raw(1))
                            .unwrap();
                    }
                }
            }
        }
        world.insert(coord, chunk);
        let mut projection = CollisionProjection::build(&world);
        let cubes = projection.chunks[&coord].cubes.as_ref().unwrap();
        assert!(matches!(cubes, ChunkCubes::Voxels { .. }));
        assert!(projection.chunks[&coord].boxes.is_empty());

        // Check occupancy and raycast on a known solid cell (16, 0, 0).
        let (low, high) = grid.voxel_bounds_world(VoxelCoord::new(16, 0, 0));
        let center = WorldPos::new(
            (low.x + high.x) * 0.5,
            (low.y + high.y) * 0.5,
            (low.z + high.z) * 0.5,
        );
        assert!(projection.contains_point(center));
        let (empty_low, empty_high) = grid.voxel_bounds_world(VoxelCoord::new(17, 0, 0));
        assert!(!projection.contains_point(WorldPos::new(
            (empty_low.x + empty_high.x) * 0.5,
            (empty_low.y + empty_high.y) * 0.5,
            (empty_low.z + empty_high.z) * 0.5,
        )));
        let hit = projection
            .raycast(
                Ray::new(
                    WorldPos::new(center.x, center.y + 1.0, center.z),
                    WorldVec::new(0.0, -1.0, 0.0),
                ),
                2.0,
            )
            .expect("ray hits dense Voxels chunk");
        assert_eq!(hit.voxel.x, 16);
        assert_eq!(hit.voxel.z, 0);
        assert_eq!(hit.face, Face::PosY);
        assert!(projection.aabb_overlaps_solid(low, high));

        // Near queries, capsule meets, inspection, and collision_parts all see
        // the dense Voxels chunk before rebase.
        let half_box = WorldVec::new(0.05, 0.05, 0.05);
        let capsule_at = |at: WorldPos| CharacterCapsule {
            center: at,
            half_height: 0.0,
            radius: 0.01,
        };
        assert_eq!(
            projection
                .character_capsule_meets(capsule_at(center), WorldVec::ZERO)
                .unwrap(),
            Some(true)
        );
        let near = projection.near_collision(center - half_box, center + half_box);
        assert_eq!(near.meets(capsule_at(center), WorldVec::ZERO), Some(true));
        let inspected = projection.inspect_region(center - half_box, center + half_box, 1024);
        assert_eq!(inspected.len(), 1);
        assert!(!inspected[0].boxes.is_empty());
        assert_eq!(inspected[0].omitted, 0);
        let tightly_budgeted = projection.inspect_region(
            center - half_box,
            center + half_box,
            crate::inspection::CUBOID_LINES,
        );
        assert_eq!(tightly_budgeted[0].boxes.len(), 1);
        assert!(tightly_budgeted[0].omitted > 0);
        let parts = projection.collision_parts(center - half_box, center + half_box, usize::MAX);
        assert!(!parts.boxes.is_empty() && !parts.truncated);
        let capped_parts = projection.collision_parts(center - half_box, center + half_box, 1);
        assert_eq!(capped_parts.boxes.len(), 1);
        assert!(capped_parts.truncated);

        // Reconcile unchanged keeps the exact same Arc<Voxels>.
        let before = cubes.clone();
        projection.reconcile(&world, &[coord]);
        assert!(ChunkCubes::ptr_eq(
            &before,
            projection.chunks[&coord].cubes.as_ref().unwrap()
        ));

        // Rebase keeps the Arc<Voxels> and shifts queries identically.
        let delta = WorldVec::new(-12.5, 3.0, 7.25);
        let moved = grid.with_origin(WorldPos::new(delta.x, delta.y, delta.z));
        projection.rebase(moved, delta).unwrap();
        assert!(ChunkCubes::ptr_eq(
            &before,
            projection.chunks[&coord].cubes.as_ref().unwrap()
        ));
        assert!(projection.contains_point(center + delta));
        let rebased_hit = projection
            .raycast(
                Ray::new(
                    WorldPos::new(
                        center.x + delta.x,
                        center.y + delta.y + 1.0,
                        center.z + delta.z,
                    ),
                    WorldVec::new(0.0, -1.0, 0.0),
                ),
                2.0,
            )
            .expect("ray hits rebased dense Voxels chunk");
        assert_eq!(rebased_hit.voxel, hit.voxel);

        // Rebased dense Voxels chunk stays visible to near_collision,
        // character_capsule_meets, inspect_region, and collision_parts.
        let shifted = center + delta;
        assert_eq!(
            projection
                .character_capsule_meets(capsule_at(shifted), WorldVec::ZERO)
                .unwrap(),
            Some(true)
        );
        let rebased_near = projection.near_collision(shifted - half_box, shifted + half_box);
        assert_eq!(
            rebased_near.meets(capsule_at(shifted), WorldVec::ZERO),
            Some(true)
        );
        let rebased_inspected =
            projection.inspect_region(shifted - half_box, shifted + half_box, 1024);
        assert_eq!(rebased_inspected.len(), 1);
        assert_eq!(rebased_inspected[0].boxes.len(), inspected[0].boxes.len());
        let rebased_parts =
            projection.collision_parts(shifted - half_box, shifted + half_box, usize::MAX);
        assert_eq!(rebased_parts.boxes.len(), parts.boxes.len());
        assert!(rebased_parts.boxes.iter().any(|b| {
            shifted.x >= b.min[0]
                && shifted.x <= b.max[0]
                && shifted.y >= b.min[1]
                && shifted.y <= b.max[1]
                && shifted.z >= b.min[2]
                && shifted.z <= b.max[2]
        }));

        // Filling the chunk solid merges back to 1 cuboid (`Compound`).
        let mut solid = VoxelChunk::from_spec(&grid);
        for z in 0..16 {
            for y in 0..16 {
                for x in 0..16 {
                    solid
                        .set(LocalVoxelCoord::new(x, y, z), VoxelValue::solid_raw(1))
                        .unwrap();
                }
            }
        }
        world.insert(coord, solid);
        let mut rebuilt = CollisionProjection::build(&world);
        assert!(matches!(
            rebuilt.chunks[&coord].cubes.as_ref().unwrap(),
            ChunkCubes::Compound(_)
        ));
        rebuilt.rebase(moved, delta).unwrap();
        assert!(!projection.collides_as(&rebuilt));
    }

    #[test]
    fn dense_voxels_grazing_rays_always_report_a_solid_voxel() {
        let cell = 0.03125;
        let grid = VoxelGridSpec::new(GridId::new(1), cell, ChunkDims::cubic(16).unwrap()).unwrap();
        let coord = ChunkCoord::new(1, 0, 0);
        let mut world = VoxelWorld::new(grid);
        let mut chunk = VoxelChunk::from_spec(&grid);
        for z in 0..16 {
            for y in 0..16 {
                for x in 0..16 {
                    if (x + y + z) % 2 == 0 {
                        chunk
                            .set(LocalVoxelCoord::new(x, y, z), VoxelValue::solid_raw(1))
                            .unwrap();
                    }
                }
            }
        }
        world.insert(coord, chunk);
        let projection = CollisionProjection::build(&world);
        assert!(matches!(
            projection.chunks[&coord].cubes.as_ref().unwrap(),
            ChunkCubes::Voxels { .. }
        ));
        let origin = grid.chunk_origin_voxel(coord);
        // Aim rays straight along voxel face boundaries, edges, and corners.
        let mut hits = 0usize;
        for iz in 0..=16i64 {
            for iy in 0..=16i64 {
                let (low, _) = grid.voxel_bounds_world(VoxelCoord::new(
                    origin.x,
                    origin.y + iy,
                    origin.z + iz,
                ));
                let ray = Ray::new(
                    WorldPos::new(low.x - 0.5, low.y, low.z),
                    WorldVec::new(1.0, 0.0, 0.0),
                );
                if let Some(hit) = projection.raycast(ray, 2.0) {
                    let lx = hit.voxel.x - origin.x;
                    let ly = hit.voxel.y - origin.y;
                    let lz = hit.voxel.z - origin.z;
                    assert_eq!(
                        (lx + ly + lz).rem_euclid(2),
                        0,
                        "grazing edge ray hit empty voxel ({lx}, {ly}, {lz})"
                    );
                    hits += 1;
                }
            }
        }
        // Diagonal rays passing right through corners of solid/empty cells.
        for iy in 1..15i64 {
            for ix in 1..15i64 {
                let (low, _) = grid.voxel_bounds_world(VoxelCoord::new(
                    origin.x + ix,
                    origin.y + iy,
                    origin.z,
                ));
                let ray = Ray::new(
                    WorldPos::new(low.x - 0.5, low.y - 0.5, low.z - 0.5),
                    WorldVec::new(1.0, 1.0, 1.0),
                );
                if let Some(hit) = projection.raycast(ray, 4.0) {
                    let lx = hit.voxel.x - origin.x;
                    let ly = hit.voxel.y - origin.y;
                    let lz = hit.voxel.z - origin.z;
                    assert_eq!(
                        (lx + ly + lz).rem_euclid(2),
                        0,
                        "grazing corner ray hit empty voxel ({lx}, {ly}, {lz})"
                    );
                    hits += 1;
                }
            }
        }
        assert!(hits > 100, "expected grazing hits, got {hits}");
    }
}
