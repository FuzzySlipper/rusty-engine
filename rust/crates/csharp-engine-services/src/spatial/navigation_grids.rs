use super::*;
use core_space::{ChunkDims, GridId};
use std::ops::RangeInclusive;
use svc_pathfinding::{
    build_nav_projection, NavComponents, NavProjectionConfig, NavTraversalCell,
    VolumetricAgentVolume, VolumetricNavConfig, VolumetricNavTraversalCell, VolumetricNeighborSet,
    VolumetricTraversalRule, VolumetricVerticalPolicy,
};

pub(super) const COLLISION_NAVIGATION_EPSILON: f64 = 0.001;
pub(super) const COLLISION_NAVIGATION_CLEARANCE_EPSILON: f64 = 0.02;

/// A published grid.
pub(super) struct NavigationGrid {
    pub(super) navigation: NavigationState,
    /// A collision-derived grid's columns and edges, kept so the next
    /// derivation derives only what moved or changed.
    pub(super) cache: Option<CollisionNavigationCache>,
}

/// What turns a derivation's delta into a grid, besides the delta.
#[derive(Clone, Copy)]
struct GridFinish {
    grid: VoxelGridSpec,
    policy: PlanarNavNeighborPolicy,
    step_height: f64,
    cell_size: f64,
    snap: SupportSnap,
}

impl GridFinish {
    /// The grid `delta` describes, applied to the cache it was derived
    /// against and the graph installed from it (in place) when there are
    /// those, with its components labelled and hashed. Its receipt's time
    /// runs from `started`.
    fn build(
        self,
        delta: CollisionNavigationDelta,
        previous: Option<CollisionNavigationCache>,
        installed: Option<CollisionNavigationGraph>,
        started: Instant,
    ) -> DerivedGrid {
        let (derived_columns, reused_columns, edge_tests) = (
            delta.derived_columns(),
            delta.reused_columns(),
            delta.edge_tests(),
        );
        let (cache, graph) = delta.apply(self.grid, previous, installed);
        let CollisionNavigationGraph {
            projection,
            supports: support_heights,
            centers: cell_centers,
            edge_admission,
            jumps,
        } = graph;
        let components = NavComponents::label(&projection, &edge_admission, self.policy);
        let projection_hash = collision_navigation_projection_hash(&projection, &edge_admission);
        // Supports standing off their column's centre keep their cells:
        // positions still map to cells by column.
        let vertical_mapping = NavigationVerticalMapping::new(
            self.cell_size,
            support_heights,
            cell_centers,
            false,
            Some(self.snap),
            false,
            self.cell_size,
        );
        let receipt = NativeCollisionNavigationReplaceReceipt {
            walkable_cell_count: projection.walkable_len() as u64,
            projection_hash,
            navigation_revision: 0,
            derived_column_count: derived_columns,
            reused_column_count: reused_columns,
            edge_test_count: edge_tests,
            derivation_microseconds: u64::try_from(started.elapsed().as_micros())
                .unwrap_or(u64::MAX),
            component_count: components.len() as u64,
            pending: false,
        };
        DerivedGrid {
            cache,
            navigation: NavigationState {
                source: NavigationSource::CollisionDerived(receipt),
                projection,
                projection_hash,
                policy: self.policy,
                edge_admission: Some(edge_admission),
                components: Some(components),
                agent_height_voxels: 0,
                require_solid_floor: true,
                traversal: NavigationRules::default(),
                volumetric_traversal: VolumetricNavTraversalOverlay::empty(),
                vertical_mapping: Some(vertical_mapping),
                revision: 0,
                grid_origin: [0.0; 3],
                edge_kinds: Some(NavigationEdgeKinds {
                    jumps,
                    step_height: self.step_height,
                }),
            },
        }
    }
}

impl GridFinish {
    /// The grid installed from `cache`, published again with nothing of it
    /// changed: what a publication resets is reset, the rest stays.
    fn keep(
        self,
        mut cache: CollisionNavigationCache,
        mut navigation: NavigationState,
        started: Instant,
    ) -> DerivedGrid {
        cache.keep();
        navigation.traversal = NavigationRules::default();
        navigation.volumetric_traversal = VolumetricNavTraversalOverlay::empty();
        if let Some(vertical) = &mut navigation.vertical_mapping {
            vertical.snap = Some(self.snap);
        }
        if let NavigationSource::CollisionDerived(receipt) = &mut navigation.source {
            receipt.derived_column_count = 0;
            receipt.reused_column_count = cache.bounds().len();
            receipt.edge_test_count = 0;
            receipt.derivation_microseconds =
                u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
        }
        DerivedGrid { cache, navigation }
    }
}

/// A collision-derived grid built and ready to install; its revision is set
/// when it installs.
pub(super) struct DerivedGrid {
    cache: CollisionNavigationCache,
    navigation: NavigationState,
}

/// What installing a collision-derived grid replaced.
type ReplacedGrid = (Option<NavigationGrid>, SpatialContentComposition);

/// What a deferred derivation's worker hands back: the grid, `None` once
/// cancelled, or why it was refused.
type DerivationOutcome = Result<Option<DerivedGrid>, String>;

/// A collision-derived grid deriving on a worker from the scene as it was at
/// the call, and the collision changes made since.
pub(super) struct PendingDerivation {
    /// Held for its drop.
    pub(super) _cancel: CancelOnDrop,
    pub(super) worker: std::thread::JoinHandle<DerivationOutcome>,
    pub(super) changes: ChangesSince,
}

/// Cancels a deferred derivation when its pending entry is dropped: the
/// worker stops between runs of columns and its result is dropped.
pub(super) struct CancelOnDrop(pub(super) Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl SpatialSession {
    /// Publishes a grid under its id as the latest, over the one there.
    pub(super) fn publish(
        &mut self,
        mut navigation: NavigationState,
        cache: Option<CollisionNavigationCache>,
    ) -> Option<NavigationGrid> {
        self.lay_areas(&mut navigation, cache.as_ref());
        let grid_id = navigation.grid_id();
        self.latest_grid = Some(grid_id);
        self.grids
            .insert(grid_id, NavigationGrid { navigation, cache })
    }

    /// Publishes a grid the session holds alone, ending the composition.
    fn publish_alone(&mut self, navigation: NavigationState) {
        self.grids.clear();
        self.derivations.clear();
        self.content = SpatialContentComposition::default();
        self.publish(navigation, None);
    }

    /// Install the deferred residency changes built so far, oldest first,
    /// stopping at the first still building. Returns whether any installed.
    pub(crate) fn install_built(&mut self) -> bool {
        let mut installed = false;
        while self
            .deferred
            .front()
            .is_some_and(|rebuild| rebuild.is_built())
        {
            let rebuild = self.deferred.pop_front().expect("checked above");
            self.install(rebuild);
            installed = true;
        }
        installed
    }

    pub(super) fn install(&mut self, rebuild: engine_spatial::DeferredChunkRebuild) {
        let changed: Vec<_> = rebuild.changed_chunks().collect();
        let installed = self.change_collision(|scene| {
            let installed = rebuild.install(scene);
            let regions = changed
                .iter()
                .map(|chunk| {
                    crate::voxel::collision_reach(scene, crate::voxel::chunk_box(scene, *chunk))
                })
                .collect();
            (installed, regions)
        });
        if let Err(error) = installed {
            // Nobody is waiting on a receipt: the change's chunks are back as
            // they were, as a synchronous change that fails leaves them, or
            // keep their meshes until a later change rebuilds them.
            self.report_deferred_refusal("CSHARP_VOXEL_RESIDENCY_DEFERRED", error.to_string());
        }
    }

    /// The id a request names; 0 is the grid published last.
    pub(super) fn named(&self, grid_id: u64) -> u64 {
        match (grid_id, self.latest_grid) {
            (0, Some(latest)) => latest,
            _ => grid_id,
        }
    }

    pub(super) fn grid(&self, grid_id: u64) -> Option<&NavigationState> {
        let grid = self.grids.get(&self.named(grid_id))?;
        Some(&grid.navigation)
    }

    pub(super) fn grid_mut(&mut self, grid_id: u64) -> Option<&mut NavigationState> {
        let grid = self.grids.get_mut(&self.named(grid_id))?;
        Some(&mut grid.navigation)
    }

    /// The columns and edges of the grid a request names.
    pub(super) fn grid_cache(&self, grid_id: u64) -> Option<&CollisionNavigationCache> {
        self.grids.get(&self.named(grid_id))?.cache.as_ref()
    }

    /// Takes a collision-derived grid out, for the publication that updates
    /// it.
    fn take_collision_grid(
        &mut self,
        grid_id: u64,
    ) -> Option<(CollisionNavigationCache, NavigationState)> {
        self.grids.get(&grid_id)?.cache.as_ref()?;
        let grid = self.grids.remove(&grid_id)?;
        Some((grid.cache?, grid.navigation))
    }

    /// Installs a built collision-derived grid as the latest under a new
    /// navigation revision. Returns its receipt and what it replaced.
    fn install_collision_grid(
        &mut self,
        grid_id: u64,
        derived: DerivedGrid,
    ) -> (NativeCollisionNavigationReplaceReceipt, ReplacedGrid) {
        let DerivedGrid {
            mut cache,
            mut navigation,
        } = derived;
        self.navigation_revision += 1;
        let revision = self.navigation_revision;
        let NavigationSource::CollisionDerived(receipt) = &mut navigation.source else {
            unreachable!("a derived grid is collision-derived");
        };
        receipt.navigation_revision = revision;
        let receipt = *receipt;
        navigation.revision = revision;
        cache.set_installed();
        self.refused_derivations.remove(&grid_id);
        // Replacing the composition's own grid ends the composition.
        let content = match self.grids.get(&grid_id) {
            Some(grid) if self.is_content_grid(&grid.navigation) => {
                std::mem::take(&mut self.content)
            }
            _ => SpatialContentComposition::default(),
        };
        let replaced = (self.publish(navigation, Some(cache)), content);
        if !self.content.active {
            // A grid of another kind held the session alone.
            self.grids
                .retain(|_, grid| grid.navigation.is_collision_derived());
        }
        (receipt, replaced)
    }

    /// Installs the grids whose deferred derivations are done, without
    /// waiting for any still deriving. What they replace is freed on a
    /// thread of its own.
    pub(crate) fn install_derived_navigation(&mut self) {
        let finished: Vec<u64> = self
            .derivations
            .iter()
            .filter(|(_, pending)| runtime_replay::ready("grid", || pending.worker.is_finished()))
            .map(|(grid_id, _)| *grid_id)
            .collect();
        for grid_id in finished {
            // The cancel is held past the join: a replay may still wait for
            // the worker here.
            let PendingDerivation {
                _cancel,
                worker,
                changes,
            } = self.derivations.remove(&grid_id).expect("listed above");
            let outcome = worker
                .join()
                .unwrap_or_else(|_| Err("the worker panicked".to_owned()));
            match outcome {
                Ok(Some(mut derived)) => {
                    derived.cache.follow(changes);
                    let (_, replaced) = self.install_collision_grid(grid_id, derived);
                    // Freeing a large grid takes an update milliseconds; when
                    // no thread can be spawned, it drops here.
                    let _ = std::thread::Builder::new()
                        .name("rusty-navigation-release".to_owned())
                        .spawn(move || drop(replaced));
                }
                // Only a dropped entry is cancelled, and this one was not.
                Ok(None) => {}
                Err(reason) => {
                    self.report_deferred_refusal(
                        "CSHARP_COLLISION_NAVIGATION_DEFERRED",
                        format!("grid {grid_id}: {reason}"),
                    );
                    self.refused_derivations.insert(grid_id);
                }
            }
        }
    }

    /// Clears one grid and everything made from it. When it was the latest,
    /// the highest grid left takes its place.
    fn clear_grid(&mut self, grid_id: u64) {
        self.clear_surface_grid(grid_id);
        self.derivations.remove(&grid_id);
        self.refused_derivations.remove(&grid_id);
        if self
            .content_grid()
            .is_some_and(|grid| grid.grid_id() == grid_id)
        {
            self.content = SpatialContentComposition::default();
        }
        self.grids.remove(&grid_id);
        self.navigation_areas.remove(&grid_id);
        if self.latest_grid == Some(grid_id) {
            self.latest_grid = self.grids.last_key_value().map(|(id, _)| *id);
        }
    }

    fn grid_info(&self, grid: &NavigationGrid, latest: bool) -> NativeNavigationGridInfo {
        let NavigationGrid { navigation, cache } = grid;
        let cache = cache.as_ref();
        let bounds = cache.map(CollisionNavigationCache::bounds);
        let shape = cache.map(|cache| cache.key().policy.character.shape);
        NativeNavigationGridInfo {
            grid_id: navigation.grid_id(),
            kind: navigation.kind(),
            latest,
            walkable_cell_count: navigation.projection.walkable_len() as u64,
            projection_hash: navigation.projection_hash(),
            navigation_revision: navigation.revision,
            cell_size: navigation.projection.grid().voxel_size(),
            agent_radius: shape.map_or(0.0, |shape| shape.radius),
            agent_height: shape.map_or(0.0, |shape| shape.standing_height),
            min_x: bounds.map_or(0, |bounds| bounds.min_x),
            max_x: bounds.map_or(0, |bounds| bounds.max_x),
            min_z: bounds.map_or(0, |bounds| bounds.min_z),
            max_z: bounds.map_or(0, |bounds| bounds.max_z),
        }
    }
}

/// A retained navigation source is Engine-owned state. C# only borrows typed
/// cells for replacement calls and observes bounded query facts; it never owns
/// a pathfinding graph or a voxel world.
#[allow(
    clippy::large_enum_variant,
    reason = "navigation source retains the live voxel scene inline so source replacement has no extra allocation boundary"
)]
pub(super) enum NavigationSource {
    HostWalkableCells,
    VoxelDerived(VoxelCollisionScene),
    /// With the receipt of the publication that installed it.
    CollisionDerived(NativeCollisionNavigationReplaceReceipt),
}

pub(super) struct NavigationState {
    pub(super) source: NavigationSource,
    pub(super) projection: NavProjection,
    pub(super) projection_hash: u64,
    pub(super) policy: PlanarNavNeighborPolicy,
    pub(super) edge_admission: Option<NavEdgeAdmission>,
    /// The components of the projection over the edge admission, labelled
    /// at publication; collision-derived navigation only.
    pub(super) components: Option<NavComponents>,
    pub(super) agent_height_voxels: u32,
    pub(super) require_solid_floor: bool,
    /// Read through [`NavigationState::traversal`].
    pub(super) traversal: NavigationRules,
    pub(super) volumetric_traversal: VolumetricNavTraversalOverlay,
    pub(super) vertical_mapping: Option<NavigationVerticalMapping>,
    pub(super) revision: u64,
    /// Where the grid's zero corner lies in the session's current local
    /// frame. A publication's cells, supports and overlays keep their grid;
    /// each world-origin commit moves the grid with the world instead.
    pub(super) grid_origin: [f64; 3],
    /// What tells a path's jumps and drops from its walks; collision-derived
    /// navigation only.
    pub(super) edge_kinds: Option<NavigationEdgeKinds>,
}

pub(super) struct NavigationEdgeKinds {
    jumps: BTreeSet<(VoxelCoord, VoxelCoord)>,
    /// A support lower than this below the one before is a drop.
    pub(super) step_height: f64,
}

impl NavigationEdgeKinds {
    pub(super) fn is_jump(&self, from: VoxelCoord, to: VoxelCoord) -> bool {
        self.jumps.contains(&(from, to))
    }
}

pub(super) struct NavigationVerticalMapping {
    pub(super) level_quantum: f64,
    pub(super) support_heights: BTreeMap<VoxelCoord, f64>,
    /// Continuous X/Z centers for composed authored cells. The integer
    /// projection remains the topology; these centers keep path waypoints and
    /// position admission on the same transform as collision.
    pub(super) cell_centers: BTreeMap<VoxelCoord, [f64; 2]>,
    /// Whether any authored cell moved off the integer navigation grid in X/Z.
    /// The position lookup can stay column-indexed for the common aligned case.
    pub(super) has_continuous_horizontal_translation: bool,
    /// How far from a support a point may lie and still map to it:
    /// collision-derived navigation's configured snap, or for admitted
    /// artifacts (`None`) a step of the session's policy and one cell
    /// across; see [`NavigationState::world_cell`].
    snap: Option<SupportSnap>,
    /// Whether [`Self::columns`] keys a cell by the grid column its centre
    /// lies in (composed artifact cells) rather than its own column
    /// (collision-derived supports, which stand off their column's centre).
    columns_by_centre: bool,
    /// Every supported cell, ordered by the X/Z column a position looks it
    /// up in. A composed cell's centre lies in its own column until an
    /// artifact is translated, so one keying serves both lookups and a
    /// translation arriving or leaving changes only its own cells' keys. A
    /// position reads only the columns near it, whatever the session's cell
    /// count.
    pub(super) columns: BTreeSet<([i64; 2], VoxelCoord)>,
}

/// The X/Z column a position looks `cell` up in; see
/// [`NavigationVerticalMapping::columns`].
fn lookup_column(
    cell: VoxelCoord,
    center: Option<&[f64; 2]>,
    by_centre: bool,
    cell_size: f64,
) -> [i64; 2] {
    match center {
        Some(center) if by_centre => center.map(|at| (at / cell_size).floor() as i64),
        _ => [cell.x, cell.z],
    }
}

impl NavigationVerticalMapping {
    pub(super) fn new(
        level_quantum: f64,
        support_heights: BTreeMap<VoxelCoord, f64>,
        cell_centers: BTreeMap<VoxelCoord, [f64; 2]>,
        has_continuous_horizontal_translation: bool,
        snap: Option<SupportSnap>,
        columns_by_centre: bool,
        cell_size: f64,
    ) -> Self {
        let columns = support_heights
            .keys()
            .map(|&cell| {
                let key =
                    lookup_column(cell, cell_centers.get(&cell), columns_by_centre, cell_size);
                (key, cell)
            })
            .collect();
        Self {
            level_quantum,
            support_heights,
            cell_centers,
            has_continuous_horizontal_translation,
            snap,
            columns_by_centre,
            columns,
        }
    }

    /// The cells looked up in a box of columns, and the heights they are
    /// stood on at.
    pub(super) fn supports_in(
        &self,
        low: [i64; 2],
        high: [i64; 2],
    ) -> impl Iterator<Item = (VoxelCoord, f64)> + '_ {
        let ends = [self.columns.first(), self.columns.last()];
        let ends = ends.map(|end| end.map_or(0, |(column, _)| column[0]));
        (low[0].max(ends[0])..=high[0].min(ends[1])).flat_map(move |x| {
            let cells = self.column_cells(x, low[1]..=high[1]);
            cells.filter_map(|cell| Some((cell, *self.support_heights.get(&cell)?)))
        })
    }

    /// The cells looked up in column `x` at rows `z`.
    fn column_cells(
        &self,
        x: i64,
        z: RangeInclusive<i64>,
    ) -> impl Iterator<Item = VoxelCoord> + '_ {
        let low = VoxelCoord::new(i64::MIN, i64::MIN, i64::MIN);
        let high = VoxelCoord::new(i64::MAX, i64::MAX, i64::MAX);
        self.columns
            .range(([x, *z.start()], low)..=([x, *z.end()], high))
            .map(|&(_, cell)| cell)
    }
}

impl NavigationState {
    pub(super) fn is_collision_derived(&self) -> bool {
        matches!(self.source, NavigationSource::CollisionDerived(_))
    }

    /// Brings a composed navigation's `touched` cells to what `composed`
    /// puts in them; every other cell keeps its support and lookup.
    pub(super) fn recompose(
        &mut self,
        composed: &ComposedCells,
        touched: &[VoxelCoord],
        level_quantum: f64,
    ) {
        let cell_size = self.projection.grid().voxel_size();
        let Some(vertical) = self.vertical_mapping.as_mut() else {
            return;
        };
        let by_centre = vertical.columns_by_centre;
        let mut walkable = Vec::new();
        for &cell in touched {
            let was = vertical.support_heights.contains_key(&cell);
            if was {
                let key =
                    lookup_column(cell, vertical.cell_centers.get(&cell), by_centre, cell_size);
                vertical.columns.remove(&(key, cell));
            }
            match composed.composed(cell) {
                Some((support, center)) => {
                    vertical.support_heights.insert(cell, support);
                    vertical.cell_centers.insert(cell, center);
                    let key = lookup_column(cell, Some(&center), by_centre, cell_size);
                    vertical.columns.insert((key, cell));
                    if !was {
                        walkable.push((cell, true));
                    }
                }
                None => {
                    vertical.support_heights.remove(&cell);
                    vertical.cell_centers.remove(&cell);
                    if was {
                        walkable.push((cell, false));
                    }
                }
            }
        }
        vertical.has_continuous_horizontal_translation = !composed.translated.is_empty();
        vertical.level_quantum = level_quantum;
        self.projection.set_walkable_cells(walkable);
        self.projection_hash = self.projection.projection_hash();
    }

    pub(super) fn projection_hash(&self) -> u64 {
        self.projection_hash
    }

    pub(super) fn grid_id(&self) -> u64 {
        u64::from(self.projection.grid().id().raw())
    }

    pub(super) fn kind(&self) -> NativeNavigationProjectionKind {
        match &self.source {
            NavigationSource::HostWalkableCells => {
                NativeNavigationProjectionKind::HostWalkableCells
            }
            NavigationSource::VoxelDerived(_) => NativeNavigationProjectionKind::VoxelDerived,
            NavigationSource::CollisionDerived(_) => {
                NativeNavigationProjectionKind::CollisionDerived
            }
        }
    }

    pub(super) fn voxel_world(&self) -> Option<&svc_spatial::VoxelWorld> {
        match &self.source {
            // A collision-derived surface includes meshes; its voxel subset
            // cannot describe free 3D space for volumetric navigation.
            NavigationSource::HostWalkableCells | NavigationSource::CollisionDerived(_) => None,
            NavigationSource::VoxelDerived(scene) => Some(scene.voxel_world()),
        }
    }

    /// The identity of the voxels volumetric navigation reads: the scene's
    /// source revision with its mesh state, which every scene build takes
    /// anew, so two scenes at one revision differ.
    pub(super) fn volumetric_source_hash(&self) -> Option<u64> {
        match &self.source {
            NavigationSource::VoxelDerived(scene) => {
                Some(scene.source_revision().raw() ^ scene.mesh_state().rotate_left(32))
            }
            NavigationSource::HostWalkableCells | NavigationSource::CollisionDerived(_) => None,
        }
    }

    /// A local position in the grid's own frame.
    pub(super) fn grid_position(&self, local: [f64; 3]) -> [f64; 3] {
        [0, 1, 2].map(|axis| local[axis] - self.grid_origin[axis])
    }

    pub(super) fn world_cell(&self, position: Vec3) -> VoxelCoord {
        let [px, y, pz] = self.grid_position([position.x, position.y, position.z].map(f64::from));
        let base = self
            .projection
            .grid()
            .world_to_voxel(core_space::WorldPos::new(px, y, pz));
        let Some(vertical) = &self.vertical_mapping else {
            return base;
        };
        let grid = self.projection.grid();
        let cell_size = grid.voxel_size();
        let snap = vertical.snap.unwrap_or_else(|| {
            // An admitted artifact's walker steps up or down max_step_cells
            // levels between neighbouring cells, so a point stands on a
            // support within one such step (at least a level) of its height,
            // in its own cell or a neighbour's.
            let step = f64::from(self.policy.max_step_cells.max(1)) * vertical.level_quantum;
            SupportSnap {
                above: step,
                below: step,
                across: cell_size,
            }
        });
        // The nearest support across, then up or down, within the snap: the
        // containing cell's own supports are across zero. A translated
        // artifact's cell covers the cell around its translated centre, which
        // is looked up in the column that centre lies in, so its footprint
        // reaches up to one column further.
        let translated = vertical.has_continuous_horizontal_translation;
        let half_cell = cell_size * 0.5;
        let ring = (snap.across / cell_size).ceil().min(1024.0) as i64 + i64::from(translated);
        let [x, z] = if translated {
            [px, pz].map(|at| (at / cell_size).floor() as i64)
        } else {
            [base.x, base.z]
        };
        let mut best: Option<(f64, f64, VoxelCoord)> = None;
        for cx in x.saturating_sub(ring)..=x.saturating_add(ring) {
            for cell in vertical.column_cells(cx, z.saturating_sub(ring)..=z.saturating_add(ring)) {
                let Some(&support) = vertical.support_heights.get(&cell) else {
                    continue;
                };
                let low = if translated {
                    let Some(&[center_x, center_z]) = vertical.cell_centers.get(&cell) else {
                        continue;
                    };
                    [center_x - half_cell, center_z - half_cell]
                } else {
                    let min = grid.voxel_min_world(VoxelCoord::new(cell.x, 0, cell.z));
                    [min.x, min.z]
                };
                let across = [(px, low[0]), (pz, low[1])]
                    .map(|(at, low)| (low - at).max(at - (low + cell_size)).max(0.0));
                let across = across[0].hypot(across[1]);
                let rise = y - support;
                if across > snap.across || rise > snap.above || -rise > snap.below {
                    continue;
                }
                let key = (across, rise.abs());
                if best.is_none_or(|(a, r, _)| key < (a, r)) {
                    best = Some((key.0, key.1, cell));
                }
            }
        }
        // No support within the snap: a cell no navigation holds, so the
        // query answers not walkable. A translated artifact owns only its
        // translated cells, so the integer cell is not a fallback either.
        best.map_or(VoxelCoord::new(base.x, i64::MIN, base.z), |(_, _, cell)| {
            cell
        })
    }

    /// How each cell of `path` is reached from the one before.
    pub(super) fn path_edge_kinds(&self, path: &[VoxelCoord]) -> Box<[NativeNavigationPathEdge]> {
        let Some(kinds) = &self.edge_kinds else {
            return vec![NativeNavigationPathEdge::default(); path.len()].into_boxed_slice();
        };
        let height = |cell: &VoxelCoord| {
            self.vertical_mapping
                .as_ref()
                .and_then(|vertical| vertical.support_heights.get(cell))
                .copied()
        };
        std::iter::once(NativeNavigationEdgeKind::Walk)
            .chain(path.windows(2).map(|pair| {
                if kinds.is_jump(pair[0], pair[1]) {
                    NativeNavigationEdgeKind::Jump
                } else if height(&pair[0])
                    .zip(height(&pair[1]))
                    .is_some_and(|(from, to)| from - to > kinds.step_height)
                {
                    NativeNavigationEdgeKind::Drop
                } else {
                    NativeNavigationEdgeKind::Walk
                }
            }))
            .take(path.len())
            .map(|kind| NativeNavigationPathEdge { kind })
            .collect()
    }

    pub(super) fn cell_center(&self, cell: VoxelCoord) -> Vec3 {
        let center = self.projection.grid().voxel_center_world(cell);
        let [ox, oy, oz] = self.grid_origin;
        // A solid area makes who passes it stand aside.
        let solids = self.traversal.solids();
        if let Some(stand) = solids.and_then(|solids| solids.stand(cell)) {
            let [x, z] = stand.offset;
            return Vec3::new(
                (center.x + x + ox) as f32,
                (stand.height + oy) as f32,
                (center.z + z + oz) as f32,
            );
        }
        let y = self
            .vertical_mapping
            .as_ref()
            .and_then(|vertical| vertical.support_heights.get(&cell))
            .copied()
            .unwrap_or(center.y);
        let [x, z] = self
            .vertical_mapping
            .as_ref()
            .and_then(|vertical| vertical.cell_centers.get(&cell).copied())
            .unwrap_or([center.x, center.z]);
        Vec3::new((x + ox) as f32, (y + oy) as f32, (z + oz) as f32)
    }
}

impl RuntimeSpatialBridge {
    pub(super) fn replace_navigation(
        &mut self,
        request: &NativeNavigationReplaceRequest,
    ) -> Result<NativeNavigationReplaceReceipt, CsharpEngineServicesError> {
        self.settle_deferred(request.session)?;
        self.session_mut(request.session)?
            .refuse_surface_grid(request.config.grid_id)?;
        let cells =
            unsafe { borrowed_slice(request.cells, request.cells_len, "navigation cells") }?;
        let dimensions = ChunkDims::cubic(request.config.chunk_size).ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_NAVIGATION_CONFIG",
                "navigation chunk size was zero",
            )
        })?;
        let grid_id = u32::try_from(request.config.grid_id).map_err(|_| {
            CsharpEngineServicesError::new(
                "CSHARP_NAVIGATION_CONFIG",
                "navigation grid id exceeded u32",
            )
        })?;
        let grid = VoxelGridSpec::new(GridId::new(grid_id), request.config.cell_size, dimensions)
            .ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_NAVIGATION_CONFIG",
                "navigation cell size was invalid",
            )
        })?;
        let projection = NavProjection::from_walkable_cells(
            grid,
            cells
                .iter()
                .map(|cell| VoxelCoord::new(cell.x, cell.y, cell.z)),
        );
        let policy = PlanarNavNeighborPolicy {
            max_step_cells: u8::try_from(request.config.max_step_cells).map_err(|_| {
                CsharpEngineServicesError::new(
                    "CSHARP_NAVIGATION_CONFIG",
                    "maximum navigation step exceeded u8",
                )
            })?,
            diagonal: false,
        };
        let session = self.session_mut(request.session)?;
        session.navigation_revision += 1;
        let navigation_revision = session.navigation_revision;
        let receipt = NativeNavigationReplaceReceipt {
            walkable_cell_count: projection.walkable_len() as u64,
            projection_hash: projection.projection_hash(),
            navigation_revision,
        };
        session.publish_alone(NavigationState {
            source: NavigationSource::HostWalkableCells,
            projection,
            projection_hash: receipt.projection_hash,
            policy,
            edge_admission: None,
            components: None,
            agent_height_voxels: 0,
            require_solid_floor: false,
            traversal: NavigationRules::default(),
            volumetric_traversal: VolumetricNavTraversalOverlay::empty(),
            vertical_mapping: None,
            revision: navigation_revision,
            grid_origin: [0.0; 3],
            edge_kinds: None,
        });
        Ok(receipt)
    }

    fn replace_voxel_navigation(
        &mut self,
        request: &NativeNavigationVoxelReplaceRequest,
    ) -> Result<NativeNavigationReplaceReceipt, CsharpEngineServicesError> {
        self.settle_deferred(request.session)?;
        self.session_mut(request.session)?
            .refuse_surface_grid(request.config.grid_id)?;
        let solids = unsafe {
            borrowed_slice(
                request.solid_cells,
                request.solid_cells_len,
                "navigation solid cells",
            )
        }?;
        navigation_grid(request.config)?;
        let max_step_cells = u8::try_from(request.config.max_step_cells).map_err(|_| {
            CsharpEngineServicesError::new(
                "CSHARP_NAVIGATION_CONFIG",
                "maximum navigation step exceeded u8",
            )
        })?;
        let scene = VoxelCollisionScene::from_solid_voxels(
            request.config.cell_size,
            request.config.chunk_size,
            solids.iter().map(|cell| [cell.x, cell.y, cell.z]),
        )
        .map_err(|error| {
            CsharpEngineServicesError::new("CSHARP_NAVIGATION_VOXELS", error.to_string())
        })?;
        let projection = build_nav_projection(
            scene.voxel_world(),
            NavProjectionConfig {
                agent_height_voxels: request.agent_height_voxels,
                require_solid_floor: request.require_solid_floor,
            },
        )
        .map_err(|error| {
            CsharpEngineServicesError::new("CSHARP_NAVIGATION_CONFIG", error.label())
        })?;
        let session = self.session_mut(request.session)?;
        session.navigation_revision += 1;
        let navigation_revision = session.navigation_revision;
        let receipt = NativeNavigationReplaceReceipt {
            walkable_cell_count: projection.walkable_len() as u64,
            projection_hash: projection.projection_hash(),
            navigation_revision,
        };
        session.publish_alone(NavigationState {
            source: NavigationSource::VoxelDerived(scene),
            projection,
            projection_hash: receipt.projection_hash,
            policy: PlanarNavNeighborPolicy {
                max_step_cells,
                diagonal: false,
            },
            edge_admission: None,
            components: None,
            agent_height_voxels: request.agent_height_voxels,
            require_solid_floor: request.require_solid_floor,
            traversal: NavigationRules::default(),
            volumetric_traversal: VolumetricNavTraversalOverlay::empty(),
            vertical_mapping: None,
            revision: navigation_revision,
            grid_origin: [0.0; 3],
            edge_kinds: None,
        });
        Ok(receipt)
    }

    pub(super) fn replace_collision_navigation(
        &mut self,
        request: &NativeCollisionNavigationReplaceRequest,
    ) -> Result<NativeCollisionNavigationReplaceReceipt, CsharpEngineServicesError> {
        // Checking the request reads no session state; only a synchronous
        // derivation installs the deferred batches first (below).
        self.session_mut(request.session)?
            .refuse_surface_grid(request.config.grid_id)?;
        let (world_min, world_max) = (
            native_vec3_value(request.world_min),
            native_vec3_value(request.world_max),
        );
        if !finite_vec3(world_min) || !finite_vec3(world_max) {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_COLLISION_NAVIGATION_REGION",
                "collision navigation region must be finite",
            ));
        }
        // The region lies between the two corners in either order.
        let (world_min, world_max) = (
            Vec3::new(
                world_min.x.min(world_max.x),
                world_min.y.min(world_max.y),
                world_min.z.min(world_max.z),
            ),
            Vec3::new(
                world_min.x.max(world_max.x),
                world_min.y.max(world_max.y),
                world_min.z.max(world_max.z),
            ),
        );
        let (navigation_policy, snap) = CollisionNavigationPolicy::from_native(&request.config)?;
        let grid = navigation_policy.grid()?;
        let policy = navigation_policy.neighbor_policy();
        let step_height = f64::from(navigation_policy.character.surface.maximum_step_height);
        let max_cells = request.config.maximum_cells;
        let min_cell = grid.world_to_voxel(core_space::WorldPos::new(
            f64::from(world_min.x),
            0.0,
            f64::from(world_min.z),
        ));
        let max_cell = grid.world_to_voxel(core_space::WorldPos::new(
            f64::from(world_max.x) - COLLISION_NAVIGATION_EPSILON,
            0.0,
            f64::from(world_max.z) - COLLISION_NAVIGATION_EPSILON,
        ));
        // Conversion saturates outside the integer lattice. Leave one cell of
        // headroom for footprint corners and neighbour arithmetic.
        if min_cell.x <= i64::MIN + 1
            || min_cell.z <= i64::MIN + 1
            || max_cell.x >= i64::MAX - 1
            || max_cell.z >= i64::MAX - 1
        {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_COLLISION_NAVIGATION_BUDGET",
                "collision navigation bounds exceed the representable grid",
            ));
        }
        let columns = max_cell
            .x
            .checked_sub(min_cell.x)
            .and_then(|value| value.checked_add(1))
            .and_then(|value| u64::try_from(value).ok())
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_COLLISION_NAVIGATION_BUDGET",
                    "collision navigation region cannot be represented by the requested grid",
                )
            })?;
        let rows = max_cell
            .z
            .checked_sub(min_cell.z)
            .and_then(|value| value.checked_add(1))
            .and_then(|value| u64::try_from(value).ok())
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_COLLISION_NAVIGATION_BUDGET",
                    "collision navigation region cannot be represented by the requested grid",
                )
            })?;
        if columns == 0 || rows == 0 || columns.saturating_mul(rows) > u64::from(max_cells) {
            return Err(CsharpEngineServicesError::new(
                "CSHARP_COLLISION_NAVIGATION_BUDGET",
                "collision navigation region exceeds its maximum cell budget",
            ));
        }
        let bounds = ColumnBounds {
            min_x: min_cell.x,
            max_x: max_cell.x,
            min_z: min_cell.z,
            max_z: max_cell.z,
        };
        let world_y = [f64::from(world_min.y), f64::from(world_max.y)];
        let grid_id = request.config.grid_id;
        let finish = GridFinish {
            grid,
            policy,
            step_height,
            cell_size: request.config.cell_size,
            snap,
        };
        if request.deferred {
            return self.derive_collision_navigation_deferred(
                request.session,
                world_y,
                navigation_policy,
                bounds,
                finish,
            );
        }
        self.settle_deferred(request.session)?;
        let session = self.session_mut(request.session)?;
        session.derivations.remove(&grid_id);
        let started = std::time::Instant::now();
        let previous = session
            .grids
            .get(&grid_id)
            .and_then(|grid| grid.cache.as_ref());
        let delta = derive_collision_navigation(
            &session.scene,
            grid,
            world_y,
            navigation_policy,
            bounds,
            previous,
            Lane::Call,
        )
        .map_err(|error| {
            CsharpEngineServicesError::new("CSHARP_COLLISION_NAVIGATION_PROJECTION", error.code())
        })?
        .expect("a derivation in the call is never cancelled");
        // The installed navigation is updated in place when it is the one the
        // cache describes; nothing below can fail.
        let (previous, installed) = match session.take_collision_grid(grid_id) {
            Some((cache, navigation)) if cache.is_installed() => {
                if delta.changes_nothing(&cache) {
                    let derived = finish.keep(cache, navigation, started);
                    return Ok(session.install_collision_grid(grid_id, derived).0);
                }
                (Some(cache), Some(navigation))
            }
            Some((cache, _)) => (Some(cache), None),
            None => (None, None),
        };
        let installed = installed.and_then(|navigation| {
            let vertical = navigation.vertical_mapping?;
            Some(CollisionNavigationGraph {
                projection: navigation.projection,
                supports: vertical.support_heights,
                centers: vertical.cell_centers,
                edge_admission: navigation.edge_admission?,
                jumps: navigation
                    .edge_kinds
                    .map(|kinds| kinds.jumps)
                    .unwrap_or_default(),
            })
        });
        let derived = finish.build(delta, previous, installed, started);
        let (receipt, _) = session.install_collision_grid(grid_id, derived);
        Ok(receipt)
    }

    /// Start deriving a collision-derived grid on a worker from the scene as
    /// it is now; it installs at the start of a later call
    /// ([`SpatialSession::install_derived_navigation`]).
    fn derive_collision_navigation_deferred(
        &mut self,
        handle: NativeSpatialSessionHandle,
        world_y: [f64; 2],
        policy: CollisionNavigationPolicy,
        bounds: ColumnBounds,
        finish: GridFinish,
    ) -> Result<NativeCollisionNavigationReplaceReceipt, CsharpEngineServicesError> {
        let session = self.session_mut(handle)?;
        let grid_id = policy.grid_id;
        // A derivation of the grid already running is cancelled.
        session.derivations.remove(&grid_id);
        session.refused_derivations.remove(&grid_id);
        let scene = Arc::clone(&session.scene);
        let areas = session.areas_of(grid_id);
        let solid = areas.iter().any(NavigationArea::is_solid);
        let changes = ChangesSince::new(SceneRevisions::of(&scene));
        let cancel = Arc::new(AtomicBool::new(false));
        let worker = {
            let cancel = Arc::clone(&cancel);
            std::thread::Builder::new()
                .name("rusty-collision-navigation".to_owned())
                .spawn(move || -> DerivationOutcome {
                    crate::worker_priority::below_normal();
                    let started = std::time::Instant::now();
                    let delta = derive_collision_navigation(
                        &scene,
                        finish.grid,
                        world_y,
                        policy,
                        bounds,
                        None,
                        Lane::Worker(&cancel),
                    )
                    .map_err(|error| error.code().to_owned())?;
                    // Collision edits stop copying the scene once it is let go.
                    let scene = solid.then_some(scene);
                    Ok(delta.map(|delta| {
                        let mut derived = finish.build(delta, None, None, started);
                        if let Some(scene) = scene {
                            let DerivedGrid { cache, navigation } = &mut derived;
                            navigation.traversal.set_areas(areas);
                            let policy = Some(&cache.key().policy);
                            navigation.lay_solids(policy, &scene, Lane::Worker(&cancel));
                        }
                        derived
                    }))
                })
                .map_err(|error| {
                    CsharpEngineServicesError::new(
                        "CSHARP_COLLISION_NAVIGATION_WORKER",
                        format!("no worker thread to derive the navigation: {error}"),
                    )
                })?
        };
        session.derivations.insert(
            grid_id,
            PendingDerivation {
                _cancel: CancelOnDrop(cancel),
                worker,
                changes,
            },
        );
        Ok(NativeCollisionNavigationReplaceReceipt {
            pending: true,
            ..Default::default()
        })
    }

    /// A collision-derived grid's deferred derivation and installed receipt.
    pub(super) fn read_collision_navigation(
        &mut self,
        request: NativeCollisionNavigationReadRequest,
    ) -> Result<NativeCollisionNavigationReadout, CsharpEngineServicesError> {
        let session = self.planar_session(request.session, request.grid_id)?;
        let grid = session.grids.get(&request.grid_id);
        let installed = match grid.map(|grid| &grid.navigation.source) {
            Some(NavigationSource::CollisionDerived(receipt)) => *receipt,
            _ => NativeCollisionNavigationReplaceReceipt::default(),
        };
        Ok(NativeCollisionNavigationReadout {
            pending: session.derivations.contains_key(&request.grid_id),
            refused: session.refused_derivations.contains(&request.grid_id),
            installed,
        })
    }

    pub(super) fn replace_navigation_traversal(
        &mut self,
        request: &NativeNavigationTraversalReplaceRequest,
    ) -> Result<NativeNavigationTraversalReplaceReceipt, CsharpEngineServicesError> {
        self.settle_deferred(request.session)?;
        let cells = unsafe {
            borrowed_slice(
                request.cells,
                request.cells_len,
                "navigation traversal cells",
            )
        }?;
        let traversal =
            NavTraversalOverlay::from_cells(cells.iter().map(|cell| NavTraversalCell {
                coord: nav_cell(cell.cell),
                allowed: cell.allowed,
                cost: cell.traversal_cost,
            }))
            .map_err(|error| {
                CsharpEngineServicesError::new("CSHARP_NAVIGATION_TRAVERSAL", error.label())
            })?;
        let session = self.planar_session(request.session, request.grid_id)?;
        let navigation_revision = session.navigation_revision + 1;
        let navigation = session.grid_mut(request.grid_id).ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_NAVIGATION_TRAVERSAL",
                "navigation projection is unavailable",
            )
        })?;
        navigation.traversal.set_rows(traversal);
        navigation.revision = navigation_revision;
        let receipt = NativeNavigationTraversalReplaceReceipt {
            traversal_cell_count: navigation.traversal.rows().len() as u64,
            navigation_revision,
        };
        session.navigation_revision = navigation_revision;
        Ok(receipt)
    }

    fn clear_navigation_traversal(
        &mut self,
        request: NativeNavigationTraversalClearRequest,
    ) -> Result<NativeNavigationTraversalReplaceReceipt, CsharpEngineServicesError> {
        self.settle_deferred(request.session)?;
        let session = self.planar_session(request.session, request.grid_id)?;
        let navigation_revision = session.navigation_revision + 1;
        let navigation = session.grid_mut(request.grid_id).ok_or_else(|| {
            CsharpEngineServicesError::new(
                "CSHARP_NAVIGATION_TRAVERSAL",
                "navigation projection is unavailable",
            )
        })?;
        navigation.traversal.set_rows(NavTraversalOverlay::empty());
        navigation.revision = navigation_revision;
        let receipt = NativeNavigationTraversalReplaceReceipt {
            traversal_cell_count: 0,
            navigation_revision,
        };
        session.navigation_revision = navigation_revision;
        Ok(receipt)
    }

    fn replace_volumetric_navigation_traversal(
        &mut self,
        request: &NativeNavigationVolumetricTraversalReplaceRequest,
    ) -> Result<NativeNavigationVolumetricTraversalReplaceReceipt, CsharpEngineServicesError> {
        self.settle_deferred(request.session)?;
        let cells = unsafe {
            borrowed_slice(
                request.cells,
                request.cells_len,
                "volumetric navigation traversal cells",
            )
        }?;
        let traversal = VolumetricNavTraversalOverlay::from_cells(cells.iter().map(|cell| {
            VolumetricNavTraversalCell {
                coord: nav_cell(cell.cell),
                allowed: cell.allowed,
                cost: cell.traversal_cost,
            }
        }));
        let session = self.planar_session(request.session, request.grid_id)?;
        let source_hash = session
            .grid(request.grid_id)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_NAVIGATION_VOLUMETRIC_TRAVERSAL",
                    "navigation projection is unavailable",
                )
            })?
            .volumetric_source_hash()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_NAVIGATION_VOLUMETRIC_TRAVERSAL",
                    "voxel-derived navigation is unavailable",
                )
            })?;
        let navigation_revision = session.navigation_revision + 1;
        let navigation = session
            .grid_mut(request.grid_id)
            .expect("navigation checked above");
        navigation.volumetric_traversal = traversal;
        navigation.revision = navigation_revision;
        let receipt = NativeNavigationVolumetricTraversalReplaceReceipt {
            traversal_cell_count: navigation.volumetric_traversal.len() as u64,
            volumetric_source_hash: source_hash,
            navigation_revision,
        };
        session.navigation_revision = navigation_revision;
        Ok(receipt)
    }

    fn clear_volumetric_navigation_traversal(
        &mut self,
        request: NativeNavigationVolumetricTraversalClearRequest,
    ) -> Result<NativeNavigationVolumetricTraversalReplaceReceipt, CsharpEngineServicesError> {
        self.settle_deferred(request.session)?;
        let session = self.planar_session(request.session, request.grid_id)?;
        let source_hash = session
            .grid(request.grid_id)
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_NAVIGATION_VOLUMETRIC_TRAVERSAL",
                    "navigation projection is unavailable",
                )
            })?
            .volumetric_source_hash()
            .ok_or_else(|| {
                CsharpEngineServicesError::new(
                    "CSHARP_NAVIGATION_VOLUMETRIC_TRAVERSAL",
                    "voxel-derived navigation is unavailable",
                )
            })?;
        let navigation_revision = session.navigation_revision + 1;
        let navigation = session
            .grid_mut(request.grid_id)
            .expect("navigation checked above");
        navigation.volumetric_traversal = VolumetricNavTraversalOverlay::empty();
        navigation.revision = navigation_revision;
        let receipt = NativeNavigationVolumetricTraversalReplaceReceipt {
            traversal_cell_count: 0,
            volumetric_source_hash: source_hash,
            navigation_revision,
        };
        session.navigation_revision = navigation_revision;
        Ok(receipt)
    }

    pub(super) fn read_navigation_grids(
        &mut self,
        request: NativeNavigationGridsRequest,
    ) -> Result<NativeNavigationGridsResult, CsharpEngineServicesError> {
        let session = self.session_mut(request.session)?;
        let mut grids: Vec<_> = session
            .grids
            .iter()
            .map(|(id, grid)| session.grid_info(grid, session.latest_grid == Some(*id)))
            .chain(session.surface_grid_infos())
            .collect();
        grids.sort_unstable_by_key(|grid| grid.grid_id);
        let grids = grids.into_boxed_slice();
        let result = NativeNavigationGridsResult {
            grids: grids.as_ptr(),
            grids_len: grids.len(),
        };
        self.borrowed.hold(grids);
        Ok(result)
    }

    pub(super) fn read_navigation_projection(
        &mut self,
        request: NativeNavigationProjectionReadRequest,
    ) -> Result<NativeNavigationProjectionReadout, CsharpEngineServicesError> {
        let session = self.planar_session(request.session, request.grid_id)?;
        let Some(navigation) = session.grid(request.grid_id) else {
            return Ok(NativeNavigationProjectionReadout {
                navigation_revision: session.navigation_revision,
                ..Default::default()
            });
        };
        Ok(NativeNavigationProjectionReadout {
            present: true,
            kind: navigation.kind(),
            walkable_cell_count: navigation.projection.walkable_len() as u64,
            projection_hash: navigation.projection_hash(),
            navigation_revision: navigation.revision,
            agent_height_voxels: navigation.agent_height_voxels,
            require_solid_floor: navigation.require_solid_floor,
            max_step_cells: u32::from(navigation.policy.max_step_cells),
            traversal_cell_count: navigation.traversal.rows().len() as u64,
        })
    }

    pub(super) fn clear_navigation(
        &mut self,
        request: NativeNavigationClearRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        self.settle_deferred(request.session)?;
        let session = self.session_mut(request.session)?;
        session.navigation_revision += 1;
        if request.grid_id != 0 {
            session.clear_grid(request.grid_id);
            return Ok(());
        }
        session.grids.clear();
        session.navigation_areas.clear();
        session.latest_grid = None;
        session.derivations.clear();
        session.refused_derivations.clear();
        session.clear_surface_grids();
        session.content = SpatialContentComposition::default();
        Ok(())
    }
}

pub(super) unsafe extern "C" fn replace_spatial_navigation(
    context: *mut c_void,
    request: *const NativeNavigationReplaceRequest,
    receipt: *mut NativeNavigationReplaceReceipt,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        receipt,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.replace_navigation(&*request),
    )
}

pub(super) unsafe extern "C" fn replace_spatial_voxel_navigation(
    context: *mut c_void,
    request: *const NativeNavigationVoxelReplaceRequest,
    receipt: *mut NativeNavigationReplaceReceipt,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        receipt,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.replace_voxel_navigation(&*request),
    )
}

pub(super) unsafe extern "C" fn replace_spatial_collision_navigation(
    context: *mut c_void,
    request: *const NativeCollisionNavigationReplaceRequest,
    receipt: *mut NativeCollisionNavigationReplaceReceipt,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        receipt,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.replace_collision_navigation(&*request),
    )
}

pub(super) unsafe extern "C" fn read_spatial_collision_navigation(
    context: *mut c_void,
    request: NativeCollisionNavigationReadRequest,
    output: *mut NativeCollisionNavigationReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        output,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.read_collision_navigation(request),
    )
}

pub(super) unsafe extern "C" fn replace_spatial_navigation_traversal(
    context: *mut c_void,
    request: *const NativeNavigationTraversalReplaceRequest,
    receipt: *mut NativeNavigationTraversalReplaceReceipt,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        receipt,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.replace_navigation_traversal(&*request),
    )
}

pub(super) unsafe extern "C" fn clear_spatial_navigation_traversal(
    context: *mut c_void,
    request: NativeNavigationTraversalClearRequest,
    receipt: *mut NativeNavigationTraversalReplaceReceipt,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        receipt,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.clear_navigation_traversal(request),
    )
}

pub(super) unsafe extern "C" fn replace_spatial_volumetric_navigation_traversal(
    context: *mut c_void,
    request: *const NativeNavigationVolumetricTraversalReplaceRequest,
    receipt: *mut NativeNavigationVolumetricTraversalReplaceReceipt,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        receipt,
        error,
        |bridge: &mut RuntimeSpatialBridge| {
            bridge.replace_volumetric_navigation_traversal(&*request)
        },
    )
}

pub(super) unsafe extern "C" fn clear_spatial_volumetric_navigation_traversal(
    context: *mut c_void,
    request: NativeNavigationVolumetricTraversalClearRequest,
    receipt: *mut NativeNavigationVolumetricTraversalReplaceReceipt,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        receipt,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.clear_volumetric_navigation_traversal(request),
    )
}

pub(super) unsafe extern "C" fn read_navigation_grids(
    context: *mut c_void,
    request: NativeNavigationGridsRequest,
    result: *mut NativeNavigationGridsResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.read_navigation_grids(request),
    )
}

pub(super) unsafe extern "C" fn read_navigation_projection(
    context: *mut c_void,
    request: NativeNavigationProjectionReadRequest,
    readout: *mut NativeNavigationProjectionReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        readout,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.read_navigation_projection(request),
    )
}

pub(super) unsafe extern "C" fn clear_navigation(
    context: *mut c_void,
    request: NativeNavigationClearRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.clear_navigation(request),
    )
}

pub(super) fn navigation_grid(
    config: NativePlanarNavConfig,
) -> Result<VoxelGridSpec, CsharpEngineServicesError> {
    let dimensions = ChunkDims::cubic(config.chunk_size).ok_or_else(|| {
        CsharpEngineServicesError::new("CSHARP_NAVIGATION_CONFIG", "navigation chunk size was zero")
    })?;
    let grid_id = u32::try_from(config.grid_id).map_err(|_| {
        CsharpEngineServicesError::new(
            "CSHARP_NAVIGATION_CONFIG",
            "navigation grid id exceeded u32",
        )
    })?;
    VoxelGridSpec::new(GridId::new(grid_id), config.cell_size, dimensions).ok_or_else(|| {
        CsharpEngineServicesError::new(
            "CSHARP_NAVIGATION_CONFIG",
            "navigation cell size was invalid",
        )
    })
}

fn collision_navigation_projection_hash(
    projection: &NavProjection,
    edges: &NavEdgeAdmission,
) -> u64 {
    // The generated surface handle exposes one projection identity. Collision
    // geometry can preserve every walkable column while changing a separating
    // wall or a climbable lip, so fold the retained edge policy into that
    // identity rather than reporting a stale cell-only hash.
    projection.projection_hash().rotate_left(17) ^ edges.admission_hash().rotate_right(11)
}

pub(super) fn nav_cell(value: NativePlanarNavCell) -> VoxelCoord {
    VoxelCoord::new(value.x, value.y, value.z)
}

pub(super) fn native_nav_cell(value: VoxelCoord) -> NativePlanarNavCell {
    let [x, y, z] = value.to_array();
    NativePlanarNavCell { x, y, z }
}

pub(super) fn volumetric_config(value: NativeNavigationVolumetricConfig) -> VolumetricNavConfig {
    VolumetricNavConfig {
        agent_volume: VolumetricAgentVolume {
            size_x: value.size_x,
            size_y: value.size_y,
            size_z: value.size_z,
        },
        neighbor_set: match value.neighbor_set {
            NativeNavigationVolumetricNeighborSet::Planar4 => VolumetricNeighborSet::Planar4,
            NativeNavigationVolumetricNeighborSet::Faces6 => VolumetricNeighborSet::Faces6,
        },
        vertical_policy: match value.vertical_policy {
            NativeNavigationVolumetricVerticalPolicy::DisallowVertical => {
                VolumetricVerticalPolicy::DisallowVertical
            }
            NativeNavigationVolumetricVerticalPolicy::AllowVertical => {
                VolumetricVerticalPolicy::AllowVertical
            }
        },
        traversal_rule: match value.traversal_rule {
            NativeNavigationVolumetricTraversalRule::EmptyCells => {
                VolumetricTraversalRule::EmptyCells
            }
            NativeNavigationVolumetricTraversalRule::SolidCells => {
                VolumetricTraversalRule::SolidCells
            }
        },
    }
}
