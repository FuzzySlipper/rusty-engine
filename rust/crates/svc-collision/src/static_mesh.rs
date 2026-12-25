use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

use core_space::{WorldPos, WorldVec};
use parry3d_f64::bounding_volume::Aabb;
use parry3d_f64::math::{Pose, Real, Vector};
use parry3d_f64::partitioning::{Bvh, BvhNode};
use parry3d_f64::query::{cast_shapes, intersection_test, Ray as ParryRay, ShapeCastOptions};
use parry3d_f64::shape::{Cuboid, Shape, SharedShape};

use crate::{identity, same_mesh, world_to_point, Ray, WorldAabb};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StaticMeshAssetId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StaticMeshInstanceId(pub u64);

/// A box's minimum and maximum corners in world space.
pub type StaticMeshBounds = ([f64; 3], [f64; 3]);

#[derive(Debug, Clone, PartialEq)]
pub struct StaticMeshColliderAsset {
    pub id: StaticMeshAssetId,
    pub positions: Vec<[f64; 3]>,
    pub triangles: Vec<[u32; 3]>,
}

impl StaticMeshColliderAsset {
    pub fn new(
        id: StaticMeshAssetId,
        positions: Vec<[f64; 3]>,
        triangles: Vec<[u32; 3]>,
    ) -> Result<Self, StaticMeshCollisionError> {
        validate_geometry(&positions, &triangles)?;
        Ok(Self {
            id,
            positions,
            triangles,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StaticMeshTransform {
    pub translation: [f64; 3],
    /// Quaternion in `[x, y, z, w]` order.
    pub rotation: [f64; 4],
    pub scale: [f64; 3],
}

impl StaticMeshTransform {
    pub const IDENTITY: Self = Self {
        translation: [0.0; 3],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
    };
}

impl Default for StaticMeshTransform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StaticMeshColliderInstance {
    pub id: StaticMeshInstanceId,
    pub asset: StaticMeshAssetId,
    pub transform: StaticMeshTransform,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StaticMeshCollisionReceipt {
    pub revision_before: u64,
    pub revision_after: u64,
    pub asset_count: usize,
    pub instance_count: usize,
    pub projection_hash: u64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StaticMeshHit {
    pub instance: StaticMeshInstanceId,
    pub asset: StaticMeshAssetId,
    pub point: WorldPos,
    pub normal: WorldVec,
    pub distance: f64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StaticMeshCollisionError {
    RevisionExhausted,
    MissingAsset {
        id: StaticMeshAssetId,
    },
    EmptyGeometry,
    NonFiniteVertex,
    InvalidTriangleIndex {
        index: u32,
        vertex_count: usize,
    },
    InvalidTransform,
    InvalidTriangleMesh,
    /// The projection changed after the delta was planned.
    Superseded,
}

#[derive(Clone)]
struct PreparedInstance {
    asset: StaticMeshAssetId,
    /// The revision of the asset's geometry it was baked from.
    geometry: u64,
    transform: StaticMeshTransform,
    shape: SharedShape,
    /// Cached at admission so character queries never rebuild geometry
    /// bounds. `None` is an intentional fail-open sentinel.
    bounds: Option<WorldAabb>,
    /// Its leaf in [`Places`], once it is installed.
    leaf: u32,
    /// Topology contributions computed once at admission: with and without
    /// the translation/rotation that an admitted moving instance may change.
    posed_topology: u64,
    moving_topology: u64,
}

impl PreparedInstance {
    /// Bake an instance's triangles where `transform` places them, less
    /// `shift` (the projection's [`StaticMeshCollisionProjection::shape_pose`]).
    fn bake(
        id: StaticMeshInstanceId,
        asset: &PlannedAsset,
        transform: StaticMeshTransform,
        shift: Vector,
    ) -> Result<Self, StaticMeshCollisionError> {
        validate_transform(transform)?;
        let PlannedAsset { asset, geometry } = asset;
        let vertices = asset
            .positions
            .iter()
            .copied()
            .map(|position| transform_position(position, transform))
            .map(|position| Vector::new(position[0], position[1], position[2]) - shift)
            .collect();
        let shape = SharedShape::trimesh(vertices, asset.triangles.clone())
            .map_err(|_| StaticMeshCollisionError::InvalidTriangleMesh)?;
        let bounds = shape_world_aabb(shape.as_ref());
        Ok(Self {
            asset: asset.id,
            geometry: *geometry,
            transform,
            shape,
            bounds,
            leaf: 0,
            posed_topology: instance_topology(id, asset.id, *geometry, transform, true),
            moving_topology: instance_topology(id, asset.id, *geometry, transform, false),
        })
    }
}

/// A residency delta checked against a projection, with the instances it
/// bakes ([`StaticMeshCollisionProjection::plan_residency`]).
pub struct StaticMeshResidencyPlan {
    /// The projection's revision the plan was checked against.
    revision_before: u64,
    /// The projection's shift then: its instances bake in that frame.
    shift: Vector,
    admitted: BTreeMap<StaticMeshAssetId, PlannedAsset>,
    removed_assets: BTreeSet<StaticMeshAssetId>,
    removed_instances: BTreeSet<StaticMeshInstanceId>,
    bakes: Vec<(StaticMeshInstanceId, PlannedAsset, StaticMeshTransform)>,
}

/// An asset's geometry and the revision that names it: a projection counts
/// each geometry it admits, so an instance's identity changes when its
/// asset's geometry does, and a re-sent geometry equal to the resident one
/// keeps its revision.
#[derive(Clone)]
struct PlannedAsset {
    asset: Arc<StaticMeshColliderAsset>,
    geometry: u64,
}

impl StaticMeshResidencyPlan {
    /// The instances the plan bakes.
    pub fn instance_count(&self) -> usize {
        self.bakes.len()
    }

    /// Bake the plan's instances on the threads available, counting each
    /// one baked in `progress`. Changes no projection, so it can run away
    /// from the one it installs into.
    pub fn bake(
        &self,
        progress: &AtomicUsize,
    ) -> Result<StaticMeshBaked, StaticMeshCollisionError> {
        bake_all(&self.bakes, self.shift, progress).map(StaticMeshBaked)
    }
}

/// The instances a plan baked, for [`StaticMeshCollisionProjection::install_residency`].
pub struct StaticMeshBaked(Vec<(StaticMeshInstanceId, PreparedInstance)>);

/// The instances of a projection and where they stand, by id.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StaticMeshFootprints(Vec<Footprint>);

#[derive(Debug, Clone, PartialEq)]
struct Footprint {
    id: StaticMeshInstanceId,
    asset: StaticMeshAssetId,
    geometry: u64,
    transform: StaticMeshTransform,
    /// `None` where they could not be computed.
    bounds: Option<StaticMeshBounds>,
}

impl Footprint {
    /// All but the id.
    fn standing(&self) -> (StaticMeshAssetId, u64, [u64; 10]) {
        let StaticMeshTransform {
            translation: [x, y, z],
            rotation: [i, j, k, w],
            scale: [across, up, along],
        } = self.transform;
        let transform = [x, y, z, i, j, k, w, across, up, along].map(f64::to_bits);
        (self.asset, self.geometry, transform)
    }
}

impl StaticMeshFootprints {
    /// The bounds of what stands otherwise than `before`, as it stood and as
    /// it stands. An instance that took another's id and place is no change:
    /// a product that lists its instances anew may number them anew.
    pub fn changed_since(&self, before: &Self) -> Vec<Option<StaticMeshBounds>> {
        let (mut gone, mut come) = (Vec::new(), Vec::new());
        let mut stood = before.0.iter().peekable();
        for now in &self.0 {
            while let Some(was) = stood.next_if(|was| was.id < now.id) {
                gone.push(was);
            }
            let was = stood.next_if(|was| was.id == now.id);
            if was.is_none_or(|was| was.standing() != now.standing()) {
                gone.extend(was);
                come.push(now);
            }
        }
        gone.extend(stood);
        gone.sort_by_cached_key(|was| was.standing());
        come.sort_by_cached_key(|now| now.standing());
        let mut changed = Vec::new();
        let mut gone = gone.into_iter().peekable();
        for now in come {
            while let Some(was) = gone.next_if(|was| was.standing() < now.standing()) {
                changed.push(was.bounds);
            }
            if gone
                .next_if(|was| was.standing() == now.standing())
                .is_none()
            {
                changed.push(now.bounds);
            }
        }
        changed.extend(gone.map(|was| was.bounds));
        changed
    }
}

/// Bake each instance, in parallel when there are several, in input order.
fn bake_all(
    bakes: &[(StaticMeshInstanceId, PlannedAsset, StaticMeshTransform)],
    shift: Vector,
    progress: &AtomicUsize,
) -> Result<Vec<(StaticMeshInstanceId, PreparedInstance)>, StaticMeshCollisionError> {
    let bake =
        |(id, asset, transform): &(StaticMeshInstanceId, PlannedAsset, StaticMeshTransform)| {
            let baked = PreparedInstance::bake(*id, asset, *transform, shift);
            progress.fetch_add(1, Ordering::Relaxed);
            baked.map(|baked| (*id, baked))
        };
    let threads = std::thread::available_parallelism()
        .map_or(1, |threads| threads.get())
        .min(bakes.len());
    if threads <= 1 {
        return bakes.iter().map(bake).collect();
    }
    // Instances differ widely in size: threads take the next one as they
    // finish rather than a fixed share.
    let next = AtomicUsize::new(0);
    let mut results: Vec<_> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut done = Vec::new();
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(item) = bakes.get(index) else {
                            break done;
                        };
                        done.push((index, bake(item)));
                    }
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().expect("baking does not panic"))
            .collect()
    });
    results.sort_by_key(|(index, _)| *index);
    results.into_iter().map(|(_, baked)| baked).collect()
}

#[derive(Clone)]
struct ResidentAsset {
    asset: PlannedAsset,
    /// The instances baked from this asset.
    users: BTreeSet<StaticMeshInstanceId>,
}

/// Where the instances are, so that a query visits those near it and not every
/// one of a wide scene.
#[derive(Clone, Default)]
struct Places {
    /// Over the instances' bounds as baked, each widened by [`BOUNDS_SLACK`];
    /// one of unknown bounds is everywhere.
    tree: Bvh,
    /// The instance of each leaf.
    leaves: Vec<StaticMeshInstanceId>,
    /// The leaves whose instance is gone, for the next ones.
    free: Vec<u32>,
}

impl Places {
    fn insert(&mut self, id: StaticMeshInstanceId, bounds: Option<WorldAabb>) -> u32 {
        let around = match bounds.map(WorldAabb::corners) {
            Some((min, max)) => Aabb::new(world_to_point(min), world_to_point(max)),
            None => Aabb::new(Vector::splat(-Real::MAX), Vector::splat(Real::MAX)),
        };
        let leaf = self.free.pop().unwrap_or(self.leaves.len() as u32);
        match self.leaves.get_mut(leaf as usize) {
            Some(place) => *place = id,
            None => self.leaves.push(id),
        }
        let slack = Vector::splat(BOUNDS_SLACK);
        let around = Aabb::new(around.mins - slack, around.maxs + slack);
        self.tree.insert(around, leaf);
        leaf
    }

    fn remove(&mut self, leaf: u32) {
        self.tree.remove(leaf);
        self.free.push(leaf);
    }
}

/// Query-optimized projection of immutable static-mesh assets and caller-owned
/// instances, changed by id; callers retain authored identity, transforms,
/// persistence, and mutation policy.
#[derive(Clone, Default)]
pub struct StaticMeshCollisionProjection {
    assets: BTreeMap<StaticMeshAssetId, ResidentAsset>,
    instances: BTreeMap<StaticMeshInstanceId, PreparedInstance>,
    places: Places,
    revision: u64,
    /// The geometries admitted so far; the last one's revision.
    geometries: u64,
    /// Order-independent sum of every asset and posed instance contribution,
    /// maintained by each change so identity reads stay O(moving).
    topology: u64,
    /// Translation from the frame the instances' shapes and bounds were
    /// baked in to the frame of their transforms: a world-origin rebase adds
    /// to it and keeps the shapes ([`Self::rebase`]).
    shift: Vector,
}

impl StaticMeshCollisionProjection {
    /// Whether another projection has the same meshes in the same places
    /// under the same ids, baked in the same frame.
    pub(crate) fn collides_as(&self, other: &Self) -> bool {
        let same = |a: &SharedShape, b: &SharedShape| {
            Arc::ptr_eq(&a.0, &b.0)
                || (a.as_trimesh().zip(b.as_trimesh())).is_some_and(|(a, b)| same_mesh(a, b))
        };
        self.shift == other.shift
            && self.instances.len() == other.instances.len()
            && (self.instances.iter().zip(&other.instances))
                .all(|((id, a), (other, b))| id == other && same(&a.shape, &b.shape))
    }

    pub(crate) fn character_shapes(
        &self,
    ) -> impl Iterator<
        Item = (
            StaticMeshInstanceId,
            StaticMeshAssetId,
            &SharedShape,
            Option<WorldAabb>,
        ),
    > {
        self.instances.iter().map(|(id, instance)| {
            (
                *id,
                instance.asset,
                &instance.shape,
                self.frame_bounds(instance),
            )
        })
    }

    /// The instances whose bounds meet `query`, by id; unknown bounds on either
    /// side meet everything.
    pub(crate) fn near(
        &self,
        query: Option<WorldAabb>,
    ) -> impl Iterator<Item = (StaticMeshInstanceId, StaticMeshAssetId, &SharedShape)> {
        let built = query.map(|query| {
            let (min, max) = query.corners();
            let [min, max] = [min, max].map(|corner| world_to_point(corner) - self.shift);
            BvhNode::leaf(Aabb::new(min, max), 0)
        });
        self.leaves(move |node| built.is_none_or(|query| node.intersects(&query)))
            .filter(move |(_, instance)| may_meet(query, self.frame_bounds(instance)))
            .map(|(id, instance)| (id, instance.asset, &instance.shape))
    }

    /// The shapes of the instances whose bounds may meet `query`, as [`Self::near`]
    /// finds them but in no order.
    pub(crate) fn shapes_near(
        &self,
        query: Option<WorldAabb>,
    ) -> impl Iterator<Item = (StaticMeshInstanceId, StaticMeshAssetId, &SharedShape)> {
        let built = query.map(|query| {
            let (min, max) = query.corners();
            let [min, max] = [min, max].map(|corner| world_to_point(corner) - self.shift);
            BvhNode::leaf(Aabb::new(min, max), 0)
        });
        let meets = move |node: &BvhNode| built.is_none_or(|query| node.intersects(&query));
        let leaves = self.places.tree.leaves(meets);
        leaves.map(|leaf| {
            let id = self.places.leaves[leaf as usize];
            let instance = &self.instances[&id];
            (id, instance.asset, &instance.shape)
        })
    }

    /// The instances of the leaves that `meets` leads to in the tree over the
    /// bounds as baked, by id.
    fn leaves(
        &self,
        meets: impl Fn(&BvhNode) -> bool,
    ) -> impl Iterator<Item = (StaticMeshInstanceId, &PreparedInstance)> {
        let leaves = self.places.tree.leaves(meets);
        let mut found: Vec<_> = leaves
            .map(|leaf| self.places.leaves[leaf as usize])
            .collect();
        found.sort_unstable();
        found.into_iter().map(|id| (id, &self.instances[&id]))
    }

    /// Where the baked shapes sit in the frame of the instances' transforms.
    pub(crate) fn shape_pose(&self) -> Pose {
        Pose::from_translation(self.shift)
    }

    /// An instance's cached bounds in the frame of its transform.
    fn frame_bounds(&self, instance: &PreparedInstance) -> Option<WorldAabb> {
        let shift = WorldVec::new(self.shift.x, self.shift.y, self.shift.z);
        instance.bounds.map(|bounds| bounds.shifted(shift))
    }

    /// One instance's baked shape, in the frame [`Self::shape_pose`] places.
    pub(crate) fn instance_shape(&self, id: StaticMeshInstanceId) -> &SharedShape {
        &self.instances[&id].shape
    }

    /// Return the retained authored identity and pose for one collision
    /// instance. The pose is a copied fact for a caller-owned bridge; the
    /// projection remains the collision authority and retains its own shape.
    pub(crate) fn instance_descriptor(
        &self,
        id: StaticMeshInstanceId,
    ) -> Option<(StaticMeshAssetId, StaticMeshTransform)> {
        self.instances
            .get(&id)
            .map(|instance| (instance.asset, instance.transform))
    }

    /// Stable collision identity for retained mesh topology while allowing
    /// explicitly admitted moving instances to change pose. Unadmitted
    /// instances retain their complete pose in this identity so unrelated
    /// static collision changes still invalidate controller continuity.
    pub(crate) fn topology_hash_excluding_pose(
        &self,
        moving_instances: &BTreeSet<StaticMeshInstanceId>,
    ) -> u64 {
        moving_instances
            .iter()
            .filter_map(|id| self.instances.get(id))
            .fold(self.topology, |hash, instance| {
                hash.wrapping_sub(instance.posed_topology)
                    .wrapping_add(instance.moving_topology)
            })
    }

    pub(crate) fn dynamics_shapes(&self) -> impl Iterator<Item = SharedShape> + '_ {
        self.instances
            .values()
            .map(|instance| instance.shape.clone())
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// What stands where: what a reader keeps to learn where a later revision
    /// changed.
    pub fn footprints(&self) -> StaticMeshFootprints {
        let instances = self.instances.iter().map(|(id, instance)| Footprint {
            id: *id,
            asset: instance.asset,
            geometry: instance.geometry,
            transform: instance.transform,
            bounds: self.frame_bounds(instance).map(|bounds| {
                let (min, max) = bounds.corners();
                ([min.x, min.y, min.z], [max.x, max.y, max.z])
            }),
        });
        StaticMeshFootprints(instances.collect())
    }

    /// Move every instance by `delta`, as a world-origin rebase moves the
    /// frame: their transforms and identities change, and their baked
    /// triangles stay, placed by the shift ([`Self::shape_pose`]).
    pub(crate) fn rebase(&mut self, delta: WorldVec) -> Result<(), StaticMeshCollisionError> {
        if ![delta.x, delta.y, delta.z].into_iter().all(f64::is_finite) {
            return Err(StaticMeshCollisionError::InvalidTransform);
        }
        for (id, instance) in &mut self.instances {
            instance.transform.translation[0] += delta.x;
            instance.transform.translation[1] += delta.y;
            instance.transform.translation[2] += delta.z;
            let posed = instance_topology(
                *id,
                instance.asset,
                instance.geometry,
                instance.transform,
                true,
            );
            self.topology = self
                .topology
                .wrapping_sub(instance.posed_topology)
                .wrapping_add(posed);
            instance.posed_topology = posed;
        }
        self.shift += Vector::new(delta.x, delta.y, delta.z);
        Ok(())
    }

    pub fn asset_count(&self) -> usize {
        self.assets.len()
    }

    /// The order-independent hash of the resident assets and placed
    /// instances, as receipts report it.
    pub fn projection_hash(&self) -> u64 {
        self.topology
    }

    /// The instances baked from one resident asset.
    pub fn asset_users(
        &self,
        id: StaticMeshAssetId,
    ) -> impl Iterator<Item = StaticMeshInstanceId> + '_ {
        self.assets
            .get(&id)
            .into_iter()
            .flat_map(|asset| asset.users.iter().copied())
    }

    pub fn instance_count(&self) -> usize {
        self.instances.len()
    }

    /// Replace the complete asset and instance set: everything not listed
    /// is removed, and listed entries are applied as by
    /// [`Self::apply_residency`].
    pub fn replace_all(
        &mut self,
        assets: impl IntoIterator<Item = StaticMeshColliderAsset>,
        instances: impl IntoIterator<Item = StaticMeshColliderInstance>,
    ) -> Result<StaticMeshCollisionReceipt, StaticMeshCollisionError> {
        let assets: Vec<_> = assets.into_iter().collect();
        let instances: Vec<_> = instances.into_iter().collect();
        let listed_assets: BTreeSet<_> = assets.iter().map(|asset| asset.id).collect();
        let listed_instances: BTreeSet<_> = instances.iter().map(|instance| instance.id).collect();
        let removed_assets: Vec<_> = self
            .assets
            .keys()
            .filter(|id| !listed_assets.contains(id))
            .copied()
            .collect();
        let removed_instances: Vec<_> = self
            .instances
            .keys()
            .filter(|id| !listed_instances.contains(id))
            .copied()
            .collect();
        self.apply_residency(assets, instances, removed_assets, removed_instances)
    }

    /// Applies a residency delta by id, touching only the named assets and
    /// instances and the instances baked from a replaced asset. Removals
    /// precede upserts; a later entry for an id replaces an earlier one.
    /// Removing an absent identity is idempotent. Assets still used by a
    /// retained instance cannot be removed. A refusal changes nothing.
    pub fn apply_residency(
        &mut self,
        assets: impl IntoIterator<Item = StaticMeshColliderAsset>,
        instances: impl IntoIterator<Item = StaticMeshColliderInstance>,
        removed_assets: impl IntoIterator<Item = StaticMeshAssetId>,
        removed_instances: impl IntoIterator<Item = StaticMeshInstanceId>,
    ) -> Result<StaticMeshCollisionReceipt, StaticMeshCollisionError> {
        let plan = self.plan_residency(assets, instances, removed_assets, removed_instances)?;
        let baked = plan.bake(&AtomicUsize::new(0))?;
        self.install_residency(plan, baked)
    }

    /// Check a residency delta as [`Self::apply_residency`] does, without
    /// baking or changing anything: the plan names the instances to bake.
    pub fn plan_residency(
        &self,
        assets: impl IntoIterator<Item = StaticMeshColliderAsset>,
        instances: impl IntoIterator<Item = StaticMeshColliderInstance>,
        removed_assets: impl IntoIterator<Item = StaticMeshAssetId>,
        removed_instances: impl IntoIterator<Item = StaticMeshInstanceId>,
    ) -> Result<StaticMeshResidencyPlan, StaticMeshCollisionError> {
        self.revision
            .checked_add(1)
            .ok_or(StaticMeshCollisionError::RevisionExhausted)?;
        // Assets were validated when constructed.
        let mut admitted: BTreeMap<_, _> =
            assets.into_iter().map(|asset| (asset.id, asset)).collect();
        let removed_assets: BTreeSet<_> = removed_assets
            .into_iter()
            .filter(|id| self.assets.contains_key(id) && !admitted.contains_key(id))
            .collect();
        // Re-admitting an asset's geometry keeps it and its instances: a
        // re-sent asset is compared with the resident one, not hashed.
        admitted.retain(|id, asset| {
            self.assets.get(id).is_none_or(|resident| {
                resident.asset.asset.positions != asset.positions
                    || resident.asset.asset.triangles != asset.triangles
            })
        });
        let admitted: BTreeMap<_, _> = admitted
            .into_values()
            .zip(self.geometries + 1..)
            .map(|(asset, geometry)| {
                (
                    asset.id,
                    PlannedAsset {
                        asset: Arc::new(asset),
                        geometry,
                    },
                )
            })
            .collect();
        let upserts: BTreeMap<_, _> = instances
            .into_iter()
            .map(|instance| (instance.id, instance))
            .collect();
        let removed_instances: BTreeSet<_> = removed_instances
            .into_iter()
            .filter(|id| self.instances.contains_key(id) && !upserts.contains_key(id))
            .collect();
        let asset_after = |id: StaticMeshAssetId| {
            admitted.get(&id).or_else(|| {
                (!removed_assets.contains(&id))
                    .then(|| self.assets.get(&id).map(|resident| &resident.asset))
                    .flatten()
            })
        };

        let mut bakes = Vec::new();
        for (id, instance) in &upserts {
            let asset = asset_after(instance.asset)
                .ok_or(StaticMeshCollisionError::MissingAsset { id: instance.asset })?;
            let unchanged = self.instances.get(id).is_some_and(|previous| {
                previous.asset == asset.asset.id
                    && previous.geometry == asset.geometry
                    && previous.transform == instance.transform
            });
            if !unchanged {
                validate_transform(instance.transform)?;
                bakes.push((*id, asset.clone(), instance.transform));
            }
        }
        for (asset_id, asset) in &admitted {
            let Some(resident) = self.assets.get(asset_id) else {
                continue;
            };
            for id in &resident.users {
                if !removed_instances.contains(id) && !upserts.contains_key(id) {
                    bakes.push((*id, asset.clone(), self.instances[id].transform));
                }
            }
        }
        for asset_id in &removed_assets {
            let retained = self.assets[asset_id]
                .users
                .iter()
                .any(|id| !removed_instances.contains(id) && !upserts.contains_key(id));
            if retained {
                return Err(StaticMeshCollisionError::MissingAsset { id: *asset_id });
            }
        }
        Ok(StaticMeshResidencyPlan {
            revision_before: self.revision,
            shift: self.shift,
            admitted,
            removed_assets,
            removed_instances,
            bakes,
        })
    }

    /// Install a planned delta and the instances baked for it. A projection
    /// changed since the plan refuses it, changing nothing.
    pub fn install_residency(
        &mut self,
        plan: StaticMeshResidencyPlan,
        baked: StaticMeshBaked,
    ) -> Result<StaticMeshCollisionReceipt, StaticMeshCollisionError> {
        // A plan baked before a rebase baked in the frame it left.
        if plan.revision_before != self.revision || plan.shift != self.shift {
            return Err(StaticMeshCollisionError::Superseded);
        }
        let revision_before = self.revision;
        let revision_after = revision_before
            .checked_add(1)
            .ok_or(StaticMeshCollisionError::RevisionExhausted)?;
        for id in plan
            .removed_instances
            .iter()
            .chain(baked.0.iter().map(|(id, _)| id))
        {
            self.detach(*id);
        }
        for id in plan.removed_assets {
            let resident = self.assets.remove(&id).expect("removed asset is resident");
            self.topology = self.topology.wrapping_sub(asset_topology(&resident.asset));
        }
        for (id, asset) in plan.admitted {
            self.geometries = self.geometries.max(asset.geometry);
            self.topology = self.topology.wrapping_add(asset_topology(&asset));
            let users = match self.assets.remove(&id) {
                Some(previous) => {
                    self.topology = self.topology.wrapping_sub(asset_topology(&previous.asset));
                    previous.users
                }
                None => BTreeSet::new(),
            };
            self.assets.insert(id, ResidentAsset { asset, users });
        }
        for (id, mut instance) in baked.0 {
            instance.leaf = self.places.insert(id, instance.bounds);
            self.topology = self.topology.wrapping_add(instance.posed_topology);
            self.assets
                .get_mut(&instance.asset)
                .expect("an instance's asset is resident")
                .users
                .insert(id);
            self.instances.insert(id, instance);
        }
        self.revision = revision_after;
        Ok(StaticMeshCollisionReceipt {
            revision_before,
            revision_after,
            asset_count: self.assets.len(),
            instance_count: self.instances.len(),
            projection_hash: self.topology,
        })
    }

    /// Take one instance out of the projection and its asset's users.
    fn detach(&mut self, id: StaticMeshInstanceId) {
        let Some(instance) = self.instances.remove(&id) else {
            return;
        };
        self.places.remove(instance.leaf);
        self.topology = self.topology.wrapping_sub(instance.posed_topology);
        if let Some(asset) = self.assets.get_mut(&instance.asset) {
            asset.users.remove(&id);
        }
    }

    pub fn raycast(&self, ray: Ray, max_distance: f64) -> Option<StaticMeshHit> {
        let len = ray.dir.length();
        if !len.is_finite() || len <= 0.0 || !max_distance.is_finite() || max_distance <= 0.0 {
            return None;
        }
        let inv = 1.0 / len;
        let direction = WorldVec::new(ray.dir.x * inv, ray.dir.y * inv, ray.dir.z * inv);
        let parry_ray = ParryRay::new(
            world_to_point(ray.origin),
            Vector::new(direction.x, direction.y, direction.z),
        );
        let pose = self.shape_pose();
        let built = ParryRay::new(parry_ray.origin - self.shift, parry_ray.dir);
        let mut best = None;
        let meets = |node: &BvhNode| node.cast_ray(&built, max_distance) <= max_distance;
        for leaf in self.places.tree.leaves(meets) {
            let instance_id = self.places.leaves[leaf as usize];
            let instance = &self.instances[&instance_id];
            // An instance whose bounds the segment misses has no triangle it
            // meets, so its mesh is not descended.
            if self
                .frame_bounds(instance)
                .is_some_and(|bounds| !segment_meets(bounds, ray.origin, direction, max_distance))
            {
                continue;
            }
            if let Some(hit) =
                instance
                    .shape
                    .cast_ray_and_get_normal(&pose, &parry_ray, max_distance, false)
            {
                if best
                    .as_ref()
                    // Of two as near, that of the first by id.
                    .is_none_or(|current: &StaticMeshHit| {
                        (hit.time_of_impact, instance_id) < (current.distance, current.instance)
                    })
                {
                    best = Some(StaticMeshHit {
                        instance: instance_id,
                        asset: instance.asset,
                        point: WorldPos::new(
                            ray.origin.x + direction.x * hit.time_of_impact,
                            ray.origin.y + direction.y * hit.time_of_impact,
                            ray.origin.z + direction.z * hit.time_of_impact,
                        ),
                        normal: WorldVec::new(hit.normal.x, hit.normal.y, hit.normal.z),
                        distance: hit.time_of_impact,
                    });
                }
            }
        }
        best
    }

    /// Every surface the ray crosses within `max_distance`, nearest first:
    /// its distance, and +1 where the ray goes into its mesh (the triangle's
    /// own winding, outward by the right-hand rule and turned by a mirroring
    /// transform, faces against the ray) or -1 where it comes out; at one
    /// distance, entries first.
    ///
    /// The test is watertight: seen along the ray, a ray through an edge two
    /// triangles share is claimed by exactly one of them, and one through a
    /// vertex by exactly one triangle of its fan ([`claims_edge`]). So every
    /// closed surface counts each crossing once whatever its triangulation,
    /// and coincident faces of separate solids (touching blocks, overlapping
    /// boxes in one mesh) each count.
    pub fn crossings(&self, ray: Ray, max_distance: f64) -> Vec<(f64, i32)> {
        let mut crossings = Vec::new();
        let len = ray.dir.length();
        if !len.is_finite() || len <= 0.0 || !max_distance.is_finite() || max_distance <= 0.0 {
            return crossings;
        }
        let inv = 1.0 / len;
        let direction = WorldVec::new(ray.dir.x * inv, ray.dir.y * inv, ray.dir.z * inv);
        // The triangles stay where they were baked: the ray goes there.
        let origin = world_to_point(ray.origin) - self.shift;
        let dir = Vector::new(direction.x, direction.y, direction.z);
        let parry_ray = ParryRay::new(origin, dir);
        // A frame across the ray, the same for every triangle and for the
        // line run either way, so a line and its reverse claim the same
        // edges.
        let line = if [dir.x, dir.y, dir.z]
            .into_iter()
            .find(|component| *component != 0.0)
            .is_some_and(|component| component < 0.0)
        {
            -dir
        } else {
            dir
        };
        let across = if line.x.abs() < 0.9 {
            line.cross(Vector::X)
        } else {
            line.cross(Vector::Y)
        }
        .normalize();
        let up = line.cross(across);
        let flat = |point: Vector| {
            let offset = point - origin;
            [offset.dot(across), offset.dot(up)]
        };
        let along = |node: &BvhNode| node.cast_ray(&parry_ray, max_distance) <= max_distance;
        for (_, instance) in self.leaves(along) {
            if self
                .frame_bounds(instance)
                .is_some_and(|bounds| !segment_meets(bounds, ray.origin, direction, max_distance))
            {
                continue;
            }
            let Some(mesh) = instance.shape.as_trimesh() else {
                continue;
            };
            let mirrored = instance.transform.scale.iter().product::<f64>() < 0.0;
            for leaf in mesh.bvh().leaves(along) {
                let triangle = mesh.triangle(leaf);
                let corners = [flat(triangle.a), flat(triangle.b), flat(triangle.c)];
                if !covers_ray(corners) {
                    continue;
                }
                let normal = (triangle.b - triangle.a).cross(triangle.c - triangle.a);
                let facing = normal.dot(dir);
                if facing == 0.0 {
                    continue;
                }
                let distance = normal.dot(triangle.a - origin) / facing;
                if !(0.0..=max_distance).contains(&distance) {
                    continue;
                }
                let entering = (facing < 0.0) != mirrored;
                crossings.push((distance, if entering { 1 } else { -1 }));
            }
        }
        crossings.sort_by(|left, right| left.0.total_cmp(&right.0));
        // Crossings a rounding apart are at one distance, entries first: a
        // line touching a solid at an edge goes in and out there, through no
        // solid, whichever of the two faces' distances rounded lower.
        let mut start = 0;
        while start < crossings.len() {
            let at = crossings[start].0;
            let end = start
                + crossings[start..]
                    .iter()
                    .take_while(|(distance, _)| distance - at <= COINCIDENT_METRES)
                    .count();
            let run = &mut crossings[start..end];
            run.sort_by_key(|crossing| std::cmp::Reverse(crossing.1));
            for crossing in run {
                crossing.0 = at;
            }
            start = end;
        }
        crossings
    }

    pub fn aabb_overlaps(&self, min: WorldPos, max: WorldPos) -> bool {
        let (pose, cuboid) = query_cuboid(min, max);
        let collider_pose = self.shape_pose();
        let query = span(min, max, WorldVec::new(0.0, 0.0, 0.0));
        self.near(query).any(|(_, _, shape)| {
            intersection_test(&pose, &cuboid, &collider_pose, shape.as_ref())
                .is_ok_and(|hit| hit.intersecting)
        })
    }

    pub fn swept_aabb_overlaps(&self, min: WorldPos, max: WorldPos, translation: WorldVec) -> bool {
        if ![translation.x, translation.y, translation.z]
            .into_iter()
            .all(f64::is_finite)
        {
            return true;
        }
        let (pose, cuboid) = query_cuboid(min, max);
        let velocity = Vector::new(translation.x, translation.y, translation.z);
        let collider_pose = self.shape_pose();
        let query = span(min, max, translation);
        self.near(query).any(|(_, _, shape)| {
            cast_shapes(
                &pose,
                velocity,
                &cuboid,
                &collider_pose,
                Vector::ZERO,
                shape.as_ref(),
                ShapeCastOptions::with_max_time_of_impact(1.0),
            )
            .map_or(true, |hit| hit.is_some())
        })
    }
}

/// How far an instance's bounds are widened before a query is rejected
/// against them, so a hit on their very surface is never lost to rounding.
const BOUNDS_SLACK: f64 = 1.0e-6;

/// Whether a ray from `origin` along the unit `direction` meets `bounds`
/// within `max_distance` (slab test, bounds widened by [`BOUNDS_SLACK`]).
/// Crossings closer than this along a ray are at one distance.
const COINCIDENT_METRES: f64 = 1e-9;

/// The 2D cross product `p × q`: twice the signed area of the origin, `p`
/// and `q`. Swapping `p` and `q` negates it exactly.
fn cross_2d(p: [f64; 2], q: [f64; 2]) -> f64 {
    p[0] * q[1] - p[1] * q[0]
}

/// Whether a triangle edge running `p` to `q` (counter-clockwise round its
/// triangle) owns the points on it: those running up, or level and to the
/// left. Of an edge's two directions exactly one owns it, so two triangles
/// sharing an edge never both or neither count a point on it.
fn claims_edge(p: [f64; 2], q: [f64; 2]) -> bool {
    let (dx, dy) = (q[0] - p[0], q[1] - p[1]);
    dy > 0.0 || (dy == 0.0 && dx < 0.0)
}

/// Whether a triangle seen along the ray (the ray at the origin) covers it,
/// either way round, with points on an edge or vertex going to the triangle
/// that owns them ([`claims_edge`]). Edge-on triangles cover nothing.
fn covers_ray(corners: [[f64; 2]; 3]) -> bool {
    let [a, b, c] = corners;
    let area = cross_2d(a, b) + cross_2d(b, c) + cross_2d(c, a);
    let [a, b, c] = if area > 0.0 {
        [a, b, c]
    } else if area < 0.0 {
        [a, c, b]
    } else {
        return false;
    };
    [(a, b), (b, c), (c, a)].into_iter().all(|(p, q)| {
        let side = cross_2d(p, q);
        side > 0.0 || (side == 0.0 && claims_edge(p, q))
    })
}

fn segment_meets(
    bounds: WorldAabb,
    origin: WorldPos,
    direction: WorldVec,
    max_distance: f64,
) -> bool {
    let (mut near, mut far) = (0.0_f64, max_distance);
    for (from, along, low, high) in [
        (origin.x, direction.x, bounds.min.x, bounds.max.x),
        (origin.y, direction.y, bounds.min.y, bounds.max.y),
        (origin.z, direction.z, bounds.min.z, bounds.max.z),
    ] {
        let (low, high) = (low - BOUNDS_SLACK, high + BOUNDS_SLACK);
        if along == 0.0 {
            if from < low || from > high {
                return false;
            }
            continue;
        }
        let (enter, leave) = ((low - from) / along, (high - from) / along);
        near = near.max(enter.min(leave));
        far = far.min(enter.max(leave));
        if near > far {
            return false;
        }
    }
    true
}

/// The box a query box between corners `min` and `max` (either order)
/// covers moving by `translation`, widened by [`BOUNDS_SLACK`]; none when
/// not finite, which rejects nothing.
fn span(min: WorldPos, max: WorldPos, translation: WorldVec) -> Option<WorldAabb> {
    let low = |a: f64, b: f64, t: f64| a.min(b).min(a.min(b) + t) - BOUNDS_SLACK;
    let high = |a: f64, b: f64, t: f64| a.max(b).max(a.max(b) + t) + BOUNDS_SLACK;
    let bounds = WorldAabb {
        min: WorldPos::new(
            low(min.x, max.x, translation.x),
            low(min.y, max.y, translation.y),
            low(min.z, max.z, translation.z),
        ),
        max: WorldPos::new(
            high(min.x, max.x, translation.x),
            high(min.y, max.y, translation.y),
            high(min.z, max.z, translation.z),
        ),
    };
    [
        bounds.min.x,
        bounds.min.y,
        bounds.min.z,
        bounds.max.x,
        bounds.max.y,
        bounds.max.z,
    ]
    .into_iter()
    .all(f64::is_finite)
    .then_some(bounds)
}

/// Whether a query may meet an instance: unknown bounds on either side never
/// reject.
fn may_meet(query: Option<WorldAabb>, instance: Option<WorldAabb>) -> bool {
    match (query, instance) {
        (Some(query), Some(instance)) => query.intersects(instance),
        _ => true,
    }
}

fn shape_world_aabb(shape: &dyn Shape) -> Option<WorldAabb> {
    let bounds = shape.compute_aabb(&identity());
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

/// What each instance's trimesh needs from its asset: geometry to build it
/// from (parry refuses only an empty index list), finite positions, and
/// indices that name vertices, which parry and `bake` index without checking.
fn validate_geometry(
    positions: &[[f64; 3]],
    triangles: &[[u32; 3]],
) -> Result<(), StaticMeshCollisionError> {
    if positions.is_empty() || triangles.is_empty() {
        return Err(StaticMeshCollisionError::EmptyGeometry);
    }
    if positions.iter().flatten().any(|value| !value.is_finite()) {
        return Err(StaticMeshCollisionError::NonFiniteVertex);
    }
    for triangle in triangles {
        if let Some(index) = triangle
            .iter()
            .copied()
            .find(|index| *index as usize >= positions.len())
        {
            return Err(StaticMeshCollisionError::InvalidTriangleIndex {
                index,
                vertex_count: positions.len(),
            });
        }
    }
    Ok(())
}

pub(crate) fn validate_transform(
    transform: StaticMeshTransform,
) -> Result<(), StaticMeshCollisionError> {
    if !transform
        .translation
        .iter()
        .chain(&transform.rotation)
        .chain(&transform.scale)
        .all(|value| value.is_finite())
        || transform
            .scale
            .iter()
            .any(|value| value.abs() <= f64::EPSILON)
    {
        return Err(StaticMeshCollisionError::InvalidTransform);
    }
    let length_squared = transform
        .rotation
        .iter()
        .map(|value| value * value)
        .sum::<f64>();
    if length_squared <= f64::EPSILON {
        return Err(StaticMeshCollisionError::InvalidTransform);
    }
    Ok(())
}

pub(crate) fn transform_position(position: [f64; 3], transform: StaticMeshTransform) -> [f64; 3] {
    let scaled = [
        position[0] * transform.scale[0],
        position[1] * transform.scale[1],
        position[2] * transform.scale[2],
    ];
    let [x, y, z, w] = transform.rotation;
    let inverse_length = 1.0 / (x * x + y * y + z * z + w * w).sqrt();
    let (x, y, z, w) = (
        x * inverse_length,
        y * inverse_length,
        z * inverse_length,
        w * inverse_length,
    );
    let q = Vector::new(x, y, z);
    let v = Vector::new(scaled[0], scaled[1], scaled[2]);
    let rotated = v + 2.0 * q.cross(q.cross(v) + w * v);
    [
        rotated.x + transform.translation[0],
        rotated.y + transform.translation[1],
        rotated.z + transform.translation[2],
    ]
}

fn query_cuboid(min: WorldPos, max: WorldPos) -> (Pose, Cuboid) {
    let lo = WorldPos::new(min.x.min(max.x), min.y.min(max.y), min.z.min(max.z));
    let hi = WorldPos::new(min.x.max(max.x), min.y.max(max.y), min.z.max(max.z));
    (
        Pose::translation(
            (lo.x + hi.x) * 0.5,
            (lo.y + hi.y) * 0.5,
            (lo.z + hi.z) * 0.5,
        ),
        Cuboid::new(Vector::new(
            (hi.x - lo.x) * 0.5,
            (hi.y - lo.y) * 0.5,
            (hi.z - lo.z) * 0.5,
        )),
    )
}

const ASSET_TOPOLOGY_TAG: u8 = 1;
const INSTANCE_TOPOLOGY_TAG: u8 = 2;

fn asset_topology(asset: &PlannedAsset) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    write_hash(&mut hash, &[ASSET_TOPOLOGY_TAG]);
    write_hash(&mut hash, &asset.asset.id.0.to_le_bytes());
    write_hash(&mut hash, &asset.geometry.to_le_bytes());
    hash
}

/// One instance's topology contribution. Without `posed`, translation and
/// rotation are omitted so an admitted moving instance keeps its identity.
fn instance_topology(
    id: StaticMeshInstanceId,
    asset: StaticMeshAssetId,
    geometry: u64,
    transform: StaticMeshTransform,
    posed: bool,
) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    write_hash(&mut hash, &[INSTANCE_TOPOLOGY_TAG]);
    write_hash(&mut hash, &id.0.to_le_bytes());
    write_hash(&mut hash, &asset.0.to_le_bytes());
    write_hash(&mut hash, &geometry.to_le_bytes());
    if posed {
        for value in transform.translation.iter().chain(&transform.rotation) {
            write_hash(&mut hash, &value.to_bits().to_le_bytes());
        }
    }
    for value in transform.scale {
        write_hash(&mut hash, &value.to_bits().to_le_bytes());
    }
    hash
}

fn write_hash(hash: &mut u64, bytes: &[u8]) {
    for byte in bytes {
        *hash ^= u64::from(*byte);
        *hash = hash.wrapping_mul(0x100000001b3);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp() -> StaticMeshColliderAsset {
        StaticMeshColliderAsset::new(
            StaticMeshAssetId(7),
            vec![
                [0.0, 0.0, -1.0],
                [2.0, 2.0, -1.0],
                [2.0, 2.0, 1.0],
                [0.0, 0.0, 1.0],
                [3.0, 0.0, -1.0],
                [3.0, 3.0, -1.0],
                [3.0, 3.0, 1.0],
                [3.0, 0.0, 1.0],
            ],
            vec![[0, 1, 2], [0, 2, 3], [4, 5, 6], [4, 6, 7]],
        )
        .unwrap()
    }

    #[test]
    fn residency_reuses_untouched_geometry_and_rejects_orphaning_atomically() {
        let first = ramp();
        let mut projection = StaticMeshCollisionProjection::default();
        let first_instance = StaticMeshColliderInstance {
            id: StaticMeshInstanceId(11),
            asset: first.id,
            transform: StaticMeshTransform::IDENTITY,
        };
        projection
            .apply_residency([first], [first_instance], [], [])
            .unwrap();
        let retained_asset = Arc::clone(&projection.assets[&StaticMeshAssetId(7)].asset.asset);
        let retained_shape = projection.instances[&StaticMeshInstanceId(11)]
            .shape
            .clone();
        let mut second = ramp();
        second.id = StaticMeshAssetId(8);
        let mut second_instance = first_instance;
        second_instance.id = StaticMeshInstanceId(12);
        second_instance.asset = second.id;
        second_instance.transform.translation[0] = 10.0;
        projection
            .apply_residency([second], [second_instance], [], [])
            .unwrap();
        assert!(Arc::ptr_eq(
            &retained_asset,
            &projection.assets[&StaticMeshAssetId(7)].asset.asset
        ));
        assert!(std::ptr::eq(
            retained_shape.as_ref(),
            projection.instances[&StaticMeshInstanceId(11)]
                .shape
                .as_ref()
        ));
        let none = BTreeSet::new();
        let identity = projection.topology_hash_excluding_pose(&none);
        assert!(matches!(
            projection.apply_residency([], [], [StaticMeshAssetId(7)], []),
            Err(StaticMeshCollisionError::MissingAsset { .. })
        ));
        assert_eq!(projection.revision(), 2);
        assert_eq!(projection.topology_hash_excluding_pose(&none), identity);
        projection
            .apply_residency([], [], [StaticMeshAssetId(7)], [StaticMeshInstanceId(11)])
            .unwrap();
        assert_eq!(projection.asset_count(), 1);
        let mut shifted = projection.clone();
        shifted.rebase(WorldVec::new(-10.0, 0.0, 0.0)).unwrap();
        let hit = shifted
            .raycast(
                Ray::new(WorldPos::new(1.0, 3.0, 0.0), WorldVec::new(0.0, -1.0, 0.0)),
                10.0,
            )
            .unwrap();
        assert_eq!(hit.instance, StaticMeshInstanceId(12));
    }

    /// A ramp numbered anew where it stood is no change; one that turned where
    /// it stands, moved, came or went is, once for each place.
    #[test]
    fn footprints_change_where_what_stands_changes() {
        let ramp_at = |id: u64, x: f64, turn: f64| StaticMeshColliderInstance {
            id: StaticMeshInstanceId(id),
            asset: StaticMeshAssetId(7),
            transform: StaticMeshTransform {
                translation: [x, 0.0, 0.0],
                rotation: [0.0, (turn * 0.5).sin(), 0.0, (turn * 0.5).cos()],
                ..StaticMeshTransform::IDENTITY
            },
        };
        let mut projection = StaticMeshCollisionProjection::default();
        let mut put = |cubes: &[StaticMeshColliderInstance]| {
            projection.replace_all([ramp()], cubes.to_vec()).unwrap();
            projection.footprints()
        };
        let wests = |changed: Vec<Option<StaticMeshBounds>>| {
            let west = |(low, _): StaticMeshBounds| low[0].round();
            let mut wests: Vec<_> = changed.into_iter().flatten().map(west).collect();
            wests.sort_by(f64::total_cmp);
            wests
        };
        let quarter = std::f64::consts::FRAC_PI_2;
        let stood = put(&[
            ramp_at(1, 0.0, 0.0),
            ramp_at(2, 5.0, 0.0),
            ramp_at(3, 9.0, 0.0),
        ]);
        let numbered = put(&[
            ramp_at(2, 0.0, 0.0),
            ramp_at(3, 5.0, 0.0),
            ramp_at(8, 9.0, 0.0),
        ]);
        assert_eq!(wests(numbered.changed_since(&stood)), []);
        let turned = put(&[
            ramp_at(2, 0.0, quarter),
            ramp_at(3, 5.0, 0.0),
            ramp_at(8, 9.0, 0.0),
        ]);
        assert_eq!(wests(turned.changed_since(&stood)).len(), 2);
        let moved = put(&[
            ramp_at(1, 0.0, 0.0),
            ramp_at(2, 7.0, 0.0),
            ramp_at(9, 12.0, 0.0),
        ]);
        assert_eq!(wests(moved.changed_since(&stood)), [5.0, 7.0, 9.0, 12.0]);
        assert_eq!(wests(put(&[]).changed_since(&stood)), [0.0, 5.0, 9.0]);
        // Two in one place are two.
        let twice = put(&[
            ramp_at(1, 0.0, 0.0),
            ramp_at(2, 5.0, 0.0),
            ramp_at(3, 9.0, 0.0),
            ramp_at(4, 9.0, 0.0),
        ]);
        assert_eq!(wests(twice.changed_since(&stood)), [9.0]);
    }

    #[test]
    fn a_rebase_moves_instances_without_rebaking_them() {
        let instance = |id, x| StaticMeshColliderInstance {
            id: StaticMeshInstanceId(id),
            asset: StaticMeshAssetId(7),
            transform: StaticMeshTransform {
                translation: [x, 0.0, 0.0],
                ..StaticMeshTransform::IDENTITY
            },
        };
        let mut projection = StaticMeshCollisionProjection::default();
        projection
            .replace_all([ramp()], [instance(1, 0.0), instance(2, 4.0)])
            .unwrap();
        let shape = projection.instances[&StaticMeshInstanceId(1)].shape.clone();
        let revision = projection.revision();
        projection.rebase(WorldVec::new(-100.0, 0.0, 0.0)).unwrap();
        assert!(Arc::ptr_eq(
            &shape.0,
            &projection.instances[&StaticMeshInstanceId(1)].shape.0
        ));
        assert_eq!(projection.revision(), revision);
        // Placed after the rebase, a third bakes into the same frame; the
        // two moved ones, given again where they now are, are unchanged.
        let receipt = projection
            .apply_residency(
                [],
                [instance(1, -100.0), instance(2, -96.0), instance(3, -92.0)],
                [],
                [],
            )
            .unwrap();
        assert!(Arc::ptr_eq(
            &shape.0,
            &projection.instances[&StaticMeshInstanceId(1)].shape.0
        ));
        // It answers as one built where they now are.
        let mut built = StaticMeshCollisionProjection::default();
        let direct = built
            .replace_all(
                [ramp()],
                [instance(1, -100.0), instance(2, -96.0), instance(3, -92.0)],
            )
            .unwrap();
        assert_eq!(receipt.projection_hash, direct.projection_hash);
        let down = |x| Ray::new(WorldPos::new(x, 3.0, 0.0), WorldVec::new(0.0, -1.0, 0.0));
        for x in [-99.0, -95.5, -91.0, -90.0, 1.0] {
            let found = |projection: &StaticMeshCollisionProjection| {
                projection
                    .raycast(down(x), 10.0)
                    .map(|hit| (hit.instance, hit.point, hit.distance))
            };
            assert_eq!(found(&projection), found(&built), "ray down at {x}");
        }
        assert_eq!(
            projection.footprints().changed_since(&built.footprints()),
            []
        );
        assert_eq!(
            projection.aabb_overlaps(
                WorldPos::new(-99.5, 0.0, -0.5),
                WorldPos::new(-99.0, 0.5, 0.5)
            ),
            built.aabb_overlaps(
                WorldPos::new(-99.5, 0.0, -0.5),
                WorldPos::new(-99.0, 0.5, 0.5)
            )
        );
        assert_eq!(
            projection.crossings(down(-95.5), 10.0),
            built.crossings(down(-95.5), 10.0)
        );
    }

    #[test]
    fn maintained_topology_identity_depends_only_on_the_resulting_set() {
        let asset = ramp();
        let instance = |id, x| StaticMeshColliderInstance {
            id: StaticMeshInstanceId(id),
            asset: StaticMeshAssetId(7),
            transform: StaticMeshTransform {
                translation: [x, 0.0, 0.0],
                ..StaticMeshTransform::IDENTITY
            },
        };
        let none = std::collections::BTreeSet::new();
        let mut empty = StaticMeshCollisionProjection::default();
        let default_identity = empty.topology_hash_excluding_pose(&none);
        empty.replace_all([], []).unwrap();
        assert_eq!(empty.topology_hash_excluding_pose(&none), default_identity);

        let mut whole = StaticMeshCollisionProjection::default();
        whole
            .replace_all([asset.clone()], [instance(11, 0.0), instance(12, 5.0)])
            .unwrap();
        let mut incremental = StaticMeshCollisionProjection::default();
        incremental
            .replace_all([asset], [instance(12, 1.0)])
            .unwrap();
        incremental
            .apply_residency([], [instance(11, 0.0), instance(12, 5.0)], [], [])
            .unwrap();
        assert_eq!(
            incremental.topology_hash_excluding_pose(&none),
            whole.topology_hash_excluding_pose(&none)
        );
        let moving = std::collections::BTreeSet::from([StaticMeshInstanceId(12)]);
        assert_ne!(
            whole.topology_hash_excluding_pose(&moving),
            whole.topology_hash_excluding_pose(&none)
        );
    }

    #[test]
    fn topology_identity_excludes_only_admitted_mesh_pose() {
        let asset = ramp();
        let mut projection = StaticMeshCollisionProjection::default();
        projection
            .replace_all(
                [asset],
                [
                    StaticMeshColliderInstance {
                        id: StaticMeshInstanceId(11),
                        asset: StaticMeshAssetId(7),
                        transform: StaticMeshTransform::IDENTITY,
                    },
                    StaticMeshColliderInstance {
                        id: StaticMeshInstanceId(12),
                        asset: StaticMeshAssetId(7),
                        transform: StaticMeshTransform {
                            translation: [5.0, 0.0, 0.0],
                            ..StaticMeshTransform::IDENTITY
                        },
                    },
                ],
            )
            .unwrap();
        let moving = std::collections::BTreeSet::from([StaticMeshInstanceId(11)]);
        let before = projection.topology_hash_excluding_pose(&moving);
        let none = BTreeSet::new();
        let full_before = projection.topology_hash_excluding_pose(&none);
        projection
            .apply_residency(
                [],
                [StaticMeshColliderInstance {
                    id: StaticMeshInstanceId(11),
                    asset: StaticMeshAssetId(7),
                    transform: StaticMeshTransform {
                        translation: [2.0, 0.0, 0.0],
                        ..StaticMeshTransform::IDENTITY
                    },
                }],
                [],
                [],
            )
            .unwrap();
        assert_eq!(projection.topology_hash_excluding_pose(&moving), before);
        assert_ne!(projection.topology_hash_excluding_pose(&none), full_before);

        projection
            .apply_residency(
                [],
                [StaticMeshColliderInstance {
                    id: StaticMeshInstanceId(12),
                    asset: StaticMeshAssetId(7),
                    transform: StaticMeshTransform {
                        translation: [6.0, 0.0, 0.0],
                        ..StaticMeshTransform::IDENTITY
                    },
                }],
                [],
                [],
            )
            .unwrap();
        assert_ne!(projection.topology_hash_excluding_pose(&moving), before);
    }

    #[test]
    fn admits_more_assets_and_instances_than_the_former_caps() {
        // 300 assets and 5,000 instances: past the former 256 and 4,096 caps.
        let assets: Vec<_> = (0..300_u64)
            .map(|id| {
                StaticMeshColliderAsset::new(
                    StaticMeshAssetId(id),
                    vec![
                        [0.0, 0.0, 0.0],
                        [1.0, 0.0, 0.0],
                        [0.0, 0.0, 1.0 + id as f64],
                    ],
                    vec![[0, 1, 2]],
                )
                .unwrap()
            })
            .collect();
        let instances: Vec<_> = (0..5_000_u64)
            .map(|id| {
                let asset = &assets[(id % 300) as usize];
                StaticMeshColliderInstance {
                    id: StaticMeshInstanceId(id),
                    asset: asset.id,
                    transform: StaticMeshTransform {
                        translation: [(id % 100) as f64 * 2.0, 0.0, (id / 100) as f64 * 2.0],
                        ..StaticMeshTransform::IDENTITY
                    },
                }
            })
            .collect();
        let mut projection = StaticMeshCollisionProjection::default();
        let receipt = projection.replace_all(assets, instances).unwrap();
        assert_eq!(receipt.asset_count, 300);
        assert_eq!(receipt.instance_count, 5_000);
        assert!(projection
            .raycast(
                Ray::new(
                    WorldPos::new(0.25, 1.0, 0.25),
                    WorldVec::new(0.0, -1.0, 0.0)
                ),
                2.0,
            )
            .is_some());
    }

    /// The queries as they were before bounds rejected instances: every
    /// instance's shape asked.
    fn unpruned_raycast(
        projection: &StaticMeshCollisionProjection,
        origin: WorldPos,
        direction: WorldVec,
        max_distance: f64,
    ) -> Option<(StaticMeshInstanceId, f64)> {
        let ray = ParryRay::new(
            world_to_point(origin),
            Vector::new(direction.x, direction.y, direction.z),
        );
        projection
            .instances
            .iter()
            .filter_map(|(id, instance)| {
                instance
                    .shape
                    .cast_ray_and_get_normal(&projection.shape_pose(), &ray, max_distance, false)
                    .map(|hit| (*id, hit.time_of_impact))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    #[test]
    fn rays_and_boxes_rejected_by_bounds_answer_as_asking_every_instance() {
        let mut projection = StaticMeshCollisionProjection::default();
        let at = |id, x: f64, y: f64| StaticMeshColliderInstance {
            id: StaticMeshInstanceId(id),
            asset: StaticMeshAssetId(7),
            transform: StaticMeshTransform {
                translation: [x, y, 0.0],
                ..StaticMeshTransform::IDENTITY
            },
        };
        projection
            .replace_all(
                [ramp()],
                [at(1, 0.0, 0.0), at(2, 4.0, 0.0), at(3, 8.0, 1.0)],
            )
            .unwrap();
        // Rays from every side, along the bounds' faces and edges, from
        // inside them, ending exactly on a surface or just short of it.
        let mut checked = 0;
        for ox in [-1.0, 0.0, 1.5, 3.0, 3.5, 7.0, 11.0, 12.0] {
            for oy in [-0.5, 0.0, 1.0, 3.0, 4.0] {
                for oz in [-1.0, 0.0, 1.0, 2.0] {
                    for (dx, dy, dz) in [
                        (1.0, 0.0, 0.0),
                        (-1.0, 0.0, 0.0),
                        (0.0, -1.0, 0.0),
                        (0.0, 1.0, 0.0),
                        (0.0, 0.0, -1.0),
                        (0.6, -0.8, 0.0),
                        (-0.6, -0.48, 0.64),
                    ] {
                        for max_distance in [0.5, 1.0, 2.0, 3.0, 12.0] {
                            let origin = WorldPos::new(ox, oy, oz);
                            let direction = WorldVec::new(dx, dy, dz);
                            let pruned = projection
                                .raycast(Ray::new(origin, direction), max_distance)
                                .map(|hit| (hit.instance, hit.distance));
                            assert_eq!(
                                pruned,
                                unpruned_raycast(&projection, origin, direction, max_distance),
                                "ray from {origin:?} along {direction:?} for {max_distance}"
                            );
                            checked += usize::from(pruned.is_some());
                        }
                    }
                }
            }
        }
        assert!(checked > 100, "the rays hit something often: {checked}");
        // Boxes and sweeps on every side, touching the bounds' faces, inside
        // them, reaching them only at the end of a sweep or a hair short.
        let (pose_of, mut met) = (identity(), 0);
        for x in [-1.0, 2.5, 3.0, 3.01, 7.0, 11.0, 11.5] {
            for y in [-0.6, 0.5, 2.9, 4.0] {
                for (tx, ty) in [(0.0, 0.0), (1.0, 0.0), (-1.0, 0.0), (0.0, -1.0), (0.5, 0.5)] {
                    let (min, max) = (
                        WorldPos::new(x, y, -0.25),
                        WorldPos::new(x + 0.5, y + 0.5, 0.25),
                    );
                    let translation = WorldVec::new(tx, ty, 0.0);
                    let (pose, cuboid) = query_cuboid(min, max);
                    let overlaps = projection.instances.values().any(|instance| {
                        intersection_test(&pose, &cuboid, &pose_of, instance.shape.as_ref())
                            .is_ok_and(|hit| hit.intersecting)
                    });
                    let swept = projection.instances.values().any(|instance| {
                        cast_shapes(
                            &pose,
                            Vector::new(tx, ty, 0.0),
                            &cuboid,
                            &pose_of,
                            Vector::ZERO,
                            instance.shape.as_ref(),
                            ShapeCastOptions::with_max_time_of_impact(1.0),
                        )
                        .map_or(true, |hit| hit.is_some())
                    });
                    assert_eq!(
                        projection.aabb_overlaps(min, max),
                        overlaps,
                        "box at {min:?}"
                    );
                    assert_eq!(
                        projection.swept_aabb_overlaps(min, max, translation),
                        swept,
                        "box at {min:?} by {translation:?}"
                    );
                    met += usize::from(swept);
                }
            }
        }
        assert!(met > 20, "the boxes met something often: {met}");
    }

    #[test]
    fn queries_meet_whom_a_walk_over_every_instance_meets_as_they_come_go_and_shift() {
        let mut projection = StaticMeshCollisionProjection::default();
        projection.apply_residency([ramp()], [], [], []).unwrap();
        // The same numbers every run, from 0 up to `most`.
        let mut state = 1_u64;
        let mut any = |most: f64| {
            state = state.wrapping_mul(6_364_136_223_846_793_005) + 1;
            (state >> 40) as f64 / (1_u64 << 24) as f64 * most
        };
        let mut met = [0; 2];
        for round in 0..200 {
            let placed: Vec<_> = (0..12)
                .map(|_| StaticMeshColliderInstance {
                    id: StaticMeshInstanceId(any(300.0) as u64),
                    asset: StaticMeshAssetId(7),
                    transform: StaticMeshTransform {
                        translation: [any(60.0), any(6.0), any(60.0)],
                        ..StaticMeshTransform::IDENTITY
                    },
                })
                .collect();
            let gone: Vec<_> = (0..12)
                .map(|_| StaticMeshInstanceId(any(300.0) as u64))
                .collect();
            projection.apply_residency([], placed, [], gone).unwrap();
            if round % 50 == 49 {
                projection
                    .rebase(WorldVec::new(any(9.0), -any(9.0), any(9.0)))
                    .unwrap();
            }
            let from = WorldPos::new(any(60.0), any(6.0), any(60.0));
            let to = from + WorldVec::new(any(9.0), any(3.0), any(9.0));
            let query = Some(WorldAabb { min: from, max: to });
            let near: Vec<_> = projection.near(query).map(|(id, _, _)| id).collect();
            let walked: Vec<_> = projection
                .instances
                .iter()
                .filter(|(_, instance)| may_meet(query, projection.frame_bounds(instance)))
                .map(|(id, _)| *id)
                .collect();
            assert_eq!(near, walked, "round {round}");
            let turn = any(std::f64::consts::TAU);
            let along = WorldVec::new(turn.cos(), 0.0, turn.sin());
            let hit = projection.raycast(Ray::new(from, along), 40.0);
            let walked = unpruned_raycast(&projection, from, along, 40.0);
            assert_eq!(
                hit.map(|hit| hit.instance),
                walked.map(|(id, _)| id),
                "round {round}"
            );
            if let (Some(hit), Some((_, distance))) = (hit, walked) {
                assert!((hit.distance - distance).abs() < 1.0e-9, "round {round}");
            }
            met[0] += near.len();
            met[1] += usize::from(hit.is_some());
        }
        assert!(projection.instance_count() > 100);
        assert!(met.iter().all(|&met| met > 50), "{met:?}");
        assert_eq!(projection.near(None).count(), projection.instance_count());
    }

    #[test]
    fn ramp_raycast_and_swept_aabb_use_exact_transformed_triangles() {
        let asset = ramp();
        let mut projection = StaticMeshCollisionProjection::default();
        projection
            .replace_all(
                [asset],
                [StaticMeshColliderInstance {
                    id: StaticMeshInstanceId(11),
                    asset: StaticMeshAssetId(7),
                    transform: StaticMeshTransform::IDENTITY,
                }],
            )
            .unwrap();

        let hit = projection
            .raycast(
                Ray::new(WorldPos::new(1.0, 3.0, 0.0), WorldVec::new(0.0, -1.0, 0.0)),
                10.0,
            )
            .unwrap();
        assert_eq!(hit.instance, StaticMeshInstanceId(11));
        assert!((hit.point.y - 1.0).abs() < 1.0e-9);
        assert!(projection.swept_aabb_overlaps(
            WorldPos::new(2.0, 0.5, -0.25),
            WorldPos::new(2.5, 1.5, 0.25),
            WorldVec::new(1.0, 0.0, 0.0),
        ));
        assert!(!projection.swept_aabb_overlaps(
            WorldPos::new(2.0, 4.0, -0.25),
            WorldPos::new(2.5, 5.0, 0.25),
            WorldVec::new(1.0, 0.0, 0.0),
        ));
    }

    #[test]
    fn repeated_ids_replace_and_a_replaced_asset_rebakes_only_its_instances() {
        let instance = |id, asset, x| StaticMeshColliderInstance {
            id: StaticMeshInstanceId(id),
            asset: StaticMeshAssetId(asset),
            transform: StaticMeshTransform {
                translation: [x, 0.0, 0.0],
                ..StaticMeshTransform::IDENTITY
            },
        };
        let mut other = ramp();
        other.id = StaticMeshAssetId(8);
        let mut projection = StaticMeshCollisionProjection::default();
        // The later asset and instance of a repeated id win.
        let receipt = projection
            .replace_all(
                [ramp(), ramp(), other],
                [
                    instance(11, 7, 0.0),
                    instance(11, 7, 10.0),
                    instance(12, 8, 20.0),
                ],
            )
            .unwrap();
        assert_eq!((receipt.asset_count, receipt.instance_count), (2, 2));
        assert_eq!(
            projection.instances[&StaticMeshInstanceId(11)]
                .transform
                .translation[0],
            10.0
        );
        let untouched = projection.instances[&StaticMeshInstanceId(12)]
            .shape
            .clone();

        // New geometry under asset 7 rebakes instance 11 and nothing else.
        let taller = StaticMeshColliderAsset::new(
            StaticMeshAssetId(7),
            vec![[0.0, 5.0, -1.0], [2.0, 5.0, -1.0], [0.0, 5.0, 1.0]],
            vec![[0, 2, 1]],
        )
        .unwrap();
        let receipt = projection
            .apply_residency([taller.clone()], [], [], [])
            .unwrap();
        assert!(std::ptr::eq(
            untouched.as_ref(),
            projection.instances[&StaticMeshInstanceId(12)]
                .shape
                .as_ref()
        ));
        let hit = projection
            .raycast(
                Ray::new(WorldPos::new(10.5, 9.0, 0.0), WorldVec::new(0.0, -1.0, 0.0)),
                10.0,
            )
            .unwrap();
        assert_eq!(hit.instance, StaticMeshInstanceId(11));
        assert!((hit.point.y - 5.0).abs() < 1.0e-9);

        // The same geometry re-sent is compared, not hashed: it keeps the
        // identity and rebakes nothing.
        let baked = Arc::as_ptr(&projection.instances[&StaticMeshInstanceId(11)].shape.0);
        let resent = projection.apply_residency([taller], [], [], []).unwrap();
        assert_eq!(resent.projection_hash, receipt.projection_hash);
        assert!(std::ptr::eq(
            baked,
            Arc::as_ptr(&projection.instances[&StaticMeshInstanceId(11)].shape.0)
        ));
    }

    #[test]
    fn invalid_replacement_is_fail_atomic() {
        let asset = ramp();
        let mut projection = StaticMeshCollisionProjection::default();
        projection
            .replace_all(
                [asset.clone()],
                [StaticMeshColliderInstance {
                    id: StaticMeshInstanceId(11),
                    asset: asset.id,
                    transform: StaticMeshTransform::IDENTITY,
                }],
            )
            .unwrap();
        let before = projection
            .raycast(
                Ray::new(WorldPos::new(1.0, 3.0, 0.0), WorldVec::new(0.0, -1.0, 0.0)),
                10.0,
            )
            .unwrap();

        let rejected = projection.replace_all(
            [asset.clone()],
            [StaticMeshColliderInstance {
                id: StaticMeshInstanceId(11),
                asset: StaticMeshAssetId(asset.id.0 + 1),
                transform: StaticMeshTransform::IDENTITY,
            }],
        );
        assert!(matches!(
            rejected,
            Err(StaticMeshCollisionError::MissingAsset { .. })
        ));
        assert_eq!(projection.revision(), 1);
        assert_eq!(
            projection
                .raycast(
                    Ray::new(WorldPos::new(1.0, 3.0, 0.0), WorldVec::new(0.0, -1.0, 0.0),),
                    10.0,
                )
                .unwrap(),
            before
        );
    }

    #[test]
    fn instance_translation_rotation_and_nonuniform_scale_are_baked_before_query() {
        let asset = StaticMeshColliderAsset::new(
            StaticMeshAssetId(31),
            vec![[-1.0, -1.0, 0.0], [1.0, -1.0, 0.0], [0.0, 1.0, 0.0]],
            vec![[0, 1, 2]],
        )
        .unwrap();
        let half_sqrt = std::f64::consts::FRAC_1_SQRT_2;
        let mut projection = StaticMeshCollisionProjection::default();
        projection
            .replace_all(
                [asset],
                [StaticMeshColliderInstance {
                    id: StaticMeshInstanceId(41),
                    asset: StaticMeshAssetId(31),
                    transform: StaticMeshTransform {
                        translation: [5.0, 0.0, 0.0],
                        rotation: [0.0, half_sqrt, 0.0, half_sqrt],
                        scale: [2.0, 1.0, 0.5],
                    },
                }],
            )
            .unwrap();

        let hit = projection
            .raycast(
                Ray::new(WorldPos::new(0.0, 0.0, 0.0), WorldVec::new(1.0, 0.0, 0.0)),
                10.0,
            )
            .unwrap();
        assert_eq!(hit.instance, StaticMeshInstanceId(41));
        assert!((hit.distance - 5.0).abs() < 1.0e-9);
    }
}
