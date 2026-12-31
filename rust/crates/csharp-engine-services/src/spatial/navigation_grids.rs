use super::*;
use core_space::{ChunkDims, GridId};
use svc_pathfinding::{
    build_nav_projection, NavComponents, NavEdgeAdmission, NavLinks, NavProjectionConfig,
    NavTraversalCell, VolumetricAgentVolume, VolumetricNavConfig, VolumetricNavTraversalCell,
    VolumetricNeighborSet, VolumetricTraversalRule, VolumetricVerticalPolicy,
};

pub(super) const COLLISION_NAVIGATION_EPSILON: f64 = 0.001;
pub(super) const COLLISION_NAVIGATION_CLEARANCE_EPSILON: f64 = 0.02;

/// A published grid.
pub(super) struct NavigationGrid {
    pub(super) navigation: NavigationState,
    /// What a collision-derived grid was derived from, kept so the next
    /// derivation derives only what moved or changed.
    pub(super) cache: Option<CollisionNavigationCache>,
    /// What a collision-derived grid changed of the one before it.
    changes: GridChanges,
}

impl NavigationGrid {
    pub(super) fn new(
        navigation: NavigationState,
        cache: Option<CollisionNavigationCache>,
    ) -> Self {
        Self {
            navigation,
            cache,
            changes: GridChanges::default(),
        }
    }
}

/// What a publication took, as its receipt says.
struct DerivationWork {
    derived_columns: u64,
    reused_columns: u64,
    edge_tests: u64,
}

/// What turns a derivation's delta into a grid, besides the delta.
#[derive(Clone, Copy)]
struct GridFinish {
    grid: VoxelGridSpec,
    policy: PlanarNavNeighborPolicy,
    step_height: f64,
    level_height: f64,
    snap: SupportSnap,
}

impl GridFinish {
    /// The grid `delta` describes: `installed`, which it was derived from,
    /// changed in place, or one laid whole. Its receipt's time runs from
    /// `started`.
    fn build(
        self,
        delta: CollisionNavigationDelta,
        installed: Option<(CollisionNavigationCache, NavigationState)>,
        shared: Option<(&SharedNavigationGrids, &Arc<VoxelCollisionScene>)>,
        started: Instant,
    ) -> DerivedGrid {
        let work = DerivationWork {
            derived_columns: delta.derived_columns(),
            reused_columns: delta.reused_columns(),
            edge_tests: delta.edge_tests(),
        };
        let whole = delta.is_whole();
        let previous = installed.and_then(|(cache, navigation)| {
            let (graph, components) = navigation.into_graph()?;
            Some((cache, graph, components))
        });
        let (cache, graph, components) = delta.apply(self.grid, self.policy, previous);
        if let Some((shared, scene)) = shared.filter(|_| whole) {
            shared.keep(&cache, Arc::clone(scene), &graph, &components);
        }
        self.put_together(cache, graph, components, work, started)
    }

    /// The grid of a graph and its components.
    fn put_together(
        self,
        cache: CollisionNavigationCache,
        graph: CollisionNavigationGraph,
        components: NavComponents,
        work: DerivationWork,
        started: Instant,
    ) -> DerivedGrid {
        let CollisionNavigationGraph {
            projection,
            stands,
            edge_admission,
            jumps,
        } = graph;
        let projection_hash = edged_projection_hash(&projection, &edge_admission);
        // Supports standing off their column's centre keep their cells:
        // positions still map to cells by column.
        let vertical_mapping = NavigationVerticalMapping::new(
            self.level_height,
            stands,
            false,
            Some(self.snap),
            false,
            self.grid,
        );
        let receipt = NativeCollisionNavigationReplaceReceipt {
            walkable_cell_count: projection.walkable_len() as u64,
            projection_hash,
            navigation_revision: 0,
            derived_column_count: work.derived_columns,
            reused_column_count: work.reused_columns,
            edge_test_count: work.edge_tests,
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

/// A whole grid to derive over a scene.
struct WholeGrid {
    key: DerivationKey,
    bounds: ColumnBounds,
    finish: GridFinish,
    shared: Option<Arc<SharedNavigationGrids>>,
}

impl WholeGrid {
    /// The grid as another session derived it.
    fn find(&self, scene: &Arc<VoxelCollisionScene>, started: Instant) -> Option<DerivedGrid> {
        let shared = self.shared.as_ref()?;
        let (graph, components) = shared.find(&self.key, self.bounds, scene)?;
        let work = DerivationWork {
            derived_columns: 0,
            reused_columns: self.bounds.len(),
            edge_tests: 0,
        };
        let (key, scene) = (self.key.clone(), SceneRevisions::of(scene));
        let cache = CollisionNavigationCache::new(self.finish.grid, key, scene, self.bounds);
        let finish = self.finish;
        Some(finish.put_together(cache, graph, components, work, started))
    }

    /// Derives the grid and leaves it for other sessions. `None` once its
    /// lane is cancelled.
    fn derive(
        self,
        scene: &Arc<VoxelCollisionScene>,
        lane: Lane,
        started: Instant,
    ) -> Result<Option<DerivedGrid>, CharacterControllerError> {
        let (finish, bounds) = (self.finish, self.bounds);
        let delta = derive_collision_navigation(scene, finish.grid, self.key, bounds, None, lane)?;
        let shared = self.shared.as_deref().map(|shared| (shared, scene));
        Ok(delta.map(|delta| finish.build(delta, None, shared, started)))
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
/// the call.
pub(super) struct PendingDerivation {
    /// Held for its drop.
    pub(super) _cancel: CancelOnDrop,
    pub(super) worker: crate::job::Job<DerivationOutcome>,
    /// What it is derived from, and the collision changes made since.
    pub(super) cache: CollisionNavigationCache,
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
            .insert(grid_id, NavigationGrid::new(navigation, cache))
    }

    /// Publishes a grid of the product's own cells beside those under other
    /// ids. Over the composition's own grid, it ends the composition.
    fn publish_beside(&mut self, navigation: NavigationState) {
        let grid_id = navigation.grid_id();
        self.derivations.remove(&grid_id);
        self.refused_derivations.remove(&grid_id);
        if self.is_content_grid_id(grid_id) {
            self.content = SpatialContentComposition::default();
        }
        self.drop_lone_grid();
        self.publish(navigation, None);
    }

    /// Drops a grid that holds the session alone, for one that stands beside
    /// others.
    pub(super) fn drop_lone_grid(&mut self) {
        self.grids
            .retain(|_, grid| !matches!(grid.navigation.source, NavigationSource::VoxelDerived(_)));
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

    /// What the grid a request names was derived from.
    pub(super) fn grid_cache(&self, grid_id: u64) -> Option<&CollisionNavigationCache> {
        self.grids.get(&self.named(grid_id))?.cache.as_ref()
    }

    /// The collision-derived grid a request names.
    pub(super) fn published(&self, grid_id: u64) -> Option<Previous<'_>> {
        self.collision_grid(self.named(grid_id))
    }

    /// The collision-derived grid of an id.
    fn collision_grid(&self, grid_id: u64) -> Option<Previous<'_>> {
        let NavigationGrid {
            navigation, cache, ..
        } = self.grids.get(&grid_id)?;
        let cache = cache.as_ref()?;
        Some(Previous { cache, navigation })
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
        changes: GridChanges,
    ) -> (NativeCollisionNavigationReplaceReceipt, ReplacedGrid) {
        let DerivedGrid {
            cache,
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
        self.refused_derivations.remove(&grid_id);
        // Replacing the composition's own grid ends the composition.
        let content = match self.grids.get(&grid_id) {
            Some(grid) if self.is_content_grid(&grid.navigation) => {
                std::mem::take(&mut self.content)
            }
            _ => SpatialContentComposition::default(),
        };
        let replaced = (self.publish(navigation, Some(cache)), content);
        let grid = self.grids.get_mut(&grid_id).expect("just published");
        grid.changes = changes;
        self.drop_lone_grid();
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
                cache,
            } = self.derivations.remove(&grid_id).expect("listed above");
            let outcome = worker
                .join()
                .unwrap_or_else(|_| Err("the worker panicked".to_owned()));
            match outcome {
                Ok(Some(mut derived)) => {
                    derived.cache = cache;
                    // The grid there recorded what changed near it up to now,
                    // so also what the new one has not seen.
                    let (cache, bounds) = (&derived.cache, derived.cache.bounds());
                    let changes = (self.collision_grid(grid_id))
                        .filter(|previous| previous.describes(cache.key(), cache.scene()))
                        .map(|previous| previous.changes(&previous.stale(bounds), bounds));
                    let changes = changes.unwrap_or_default();
                    let (_, replaced) = self.install_collision_grid(grid_id, derived, changes);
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
        if self.is_content_grid_id(grid_id) {
            self.content = SpatialContentComposition::default();
        }
        self.grids.remove(&grid_id);
        self.navigation_areas.remove(&grid_id);
        if self.latest_grid == Some(grid_id) {
            self.latest_grid = self.grids.last_key_value().map(|(id, _)| *id);
        }
    }

    fn grid_info(&self, grid: &NavigationGrid, latest: bool) -> NativeNavigationGridInfo {
        let NavigationGrid {
            navigation, cache, ..
        } = grid;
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
    /// The cells of the session's placed artifacts.
    Content,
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
    /// The components of the projection over the edge admission or the steps
    /// to neighbours, labelled at publication; `None` for placed artifacts.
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
    /// A support further than this below the one before is a drop, or down a
    /// slope.
    step_height: f64,
}

impl NavigationEdgeKinds {
    pub(super) fn is_jump(&self, from: VoxelCoord, to: VoxelCoord) -> bool {
        self.jumps.contains(&(from, to))
    }

    /// Whether a support is no further up or down than a step leads.
    pub(super) fn is_step(&self, rise: f64) -> bool {
        rise.abs() <= self.step_height + STEP_SLACK
    }
}

/// What a step may lead further than the step height, m: an admitted one does
/// by the controller's own nudge.
const STEP_SLACK: f64 = 0.01;

pub(super) struct NavigationVerticalMapping {
    pub(super) level_quantum: f64,
    grid: VoxelGridSpec,
    /// How each supported cell is stood in.
    pub(super) stands: ColumnTable<Stand>,
    /// Whether any authored cell moved off the integer navigation grid in X/Z.
    /// The position lookup can stay column-indexed for the common aligned case.
    pub(super) has_continuous_horizontal_translation: bool,
    /// How far from a support a point may lie and still map to it:
    /// collision-derived navigation's configured snap, or for admitted
    /// artifacts (`None`) a step of the session's policy and one cell
    /// across; see [`NavigationState::world_cell`].
    snap: Option<SupportSnap>,
    /// Composed artifact cells by the grid column their centre lies in, which
    /// is where a position looks them up; collision-derived supports, which
    /// stand off their column's centre, are looked up in their own column.
    pub(super) centred: Option<BTreeSet<([i64; 2], VoxelCoord)>>,
}

/// How a cell is stood in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Stand {
    pub(super) height: f64,
    /// Where across X and Z: of a composed authored cell the continuous
    /// centre, which keeps path waypoints and position admission on the same
    /// transform as collision; of a collision-derived support how far from its
    /// column's centre.
    pub(super) place: [f64; 2],
}

impl NavigationVerticalMapping {
    /// Over `stands`; `centred` if they are composed artifact cells.
    pub(super) fn new(
        level_quantum: f64,
        stands: ColumnTable<Stand>,
        has_continuous_horizontal_translation: bool,
        snap: Option<SupportSnap>,
        centred: bool,
        grid: VoxelGridSpec,
    ) -> Self {
        let mut mapping = Self {
            level_quantum,
            grid,
            stands,
            has_continuous_horizontal_translation,
            snap,
            centred: None,
        };
        mapping.centred = centred.then(|| {
            let cells = mapping.stands.iter();
            cells
                .map(|(cell, stand)| (mapping.column_of(stand.place), cell))
                .collect()
        });
        mapping
    }

    /// The grid column a point lies in.
    fn column_of(&self, at: [f64; 2]) -> [i64; 2] {
        at.map(|at| (at / self.grid.voxel_size()).floor() as i64)
    }

    pub(super) fn height(&self, cell: VoxelCoord) -> Option<f64> {
        self.stands.get(cell).map(|stand| stand.height)
    }

    /// Where across X and Z a supported cell is stood in, in the grid's frame.
    pub(super) fn center(&self, cell: VoxelCoord) -> Option<[f64; 2]> {
        let stand = self.stands.get(cell)?;
        if self.centred.is_some() {
            return Some(stand.place);
        }
        let middle = self.grid.voxel_center_world(cell);
        Some([middle.x + stand.place[0], middle.z + stand.place[1]])
    }

    /// Every supported cell in coordinate order, with the height and centre
    /// it is stood on at.
    #[cfg(test)]
    pub(super) fn stood_on(&self) -> impl Iterator<Item = (VoxelCoord, f64, [f64; 2])> + '_ {
        let mut cells: Vec<_> = self.stands.iter().map(|(cell, _)| cell).collect();
        cells.sort_unstable();
        cells
            .into_iter()
            .map(|cell| (cell, self.height(cell).unwrap(), self.center(cell).unwrap()))
    }

    /// The cells looked up in a box of columns, and the heights they are
    /// stood on at.
    pub(super) fn supports_in(
        &self,
        low: [i64; 2],
        high: [i64; 2],
    ) -> impl Iterator<Item = (VoxelCoord, f64)> + '_ {
        let own = self.centred.is_none();
        let own = own.then(|| self.stands.columns_in(low.into(), high.into()));
        let own = own.into_iter().flatten().flat_map(|(cells, stands)| {
            let heights = stands.iter().map(|stand| stand.height);
            cells.iter().copied().zip(heights)
        });
        let centred = self.centred.iter().flat_map(move |cells| {
            let ends = [cells.first(), cells.last()].map(|end| end.map_or(0, |(at, _)| at[0]));
            (low[0].max(ends[0])..=high[0].min(ends[1])).flat_map(move |x| {
                let least = VoxelCoord::new(i64::MIN, i64::MIN, i64::MIN);
                let most = VoxelCoord::new(i64::MAX, i64::MAX, i64::MAX);
                cells
                    .range(([x, low[1]], least)..=([x, high[1]], most))
                    .filter_map(|&(_, cell)| Some((cell, self.height(cell)?)))
            })
        });
        own.chain(centred)
    }
}

impl NavigationState {
    /// What a publication updates of a collision-derived navigation.
    fn into_graph(self) -> Option<(CollisionNavigationGraph, NavComponents)> {
        let graph = CollisionNavigationGraph {
            projection: self.projection,
            stands: self.vertical_mapping?.stands,
            edge_admission: self.edge_admission?,
            jumps: self.edge_kinds?.jumps,
        };
        Some((graph, self.components?))
    }

    /// Brings a composed navigation's `touched` cells to what `composed`
    /// puts in them; every other cell keeps its support and lookup.
    pub(super) fn recompose(
        &mut self,
        composed: &ComposedCells,
        touched: &[VoxelCoord],
        level_quantum: f64,
    ) {
        let Some(vertical) = self.vertical_mapping.as_mut() else {
            return;
        };
        let mut centred = vertical.centred.take().unwrap_or_default();
        let mut walkable = Vec::new();
        let mut added = Vec::new();
        for &cell in touched {
            let was = vertical.stands.get(cell).map(|stand| stand.place);
            if let Some(place) = was {
                centred.remove(&(vertical.column_of(place), cell));
            }
            match composed.composed(cell) {
                Some((height, place)) => {
                    centred.insert((vertical.column_of(place), cell));
                    let stand = Stand { height, place };
                    match vertical.stands.get_mut(cell) {
                        Some(held) => *held = stand,
                        None => {
                            added.push((cell, stand));
                            walkable.push((cell, true));
                        }
                    }
                }
                None => {
                    if vertical.stands.remove(cell).is_some() {
                        walkable.push((cell, false));
                    }
                }
            }
        }
        vertical.stands.insert_new(added);
        vertical.centred = Some(centred);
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

    fn replace_receipt(&self) -> NativeNavigationReplaceReceipt {
        NativeNavigationReplaceReceipt {
            walkable_cell_count: self.projection.walkable_len() as u64,
            projection_hash: self.projection_hash,
            navigation_revision: self.revision,
        }
    }

    pub(super) fn kind(&self) -> NativeNavigationProjectionKind {
        match &self.source {
            NavigationSource::HostWalkableCells | NavigationSource::Content => {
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
            NavigationSource::HostWalkableCells
            | NavigationSource::Content
            | NavigationSource::CollisionDerived(_) => None,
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
            NavigationSource::HostWalkableCells
            | NavigationSource::Content
            | NavigationSource::CollisionDerived(_) => None,
        }
    }

    /// How its cells are joined.
    pub(super) fn links(&self) -> NavLinks<'_> {
        NavLinks {
            edges: self.edge_admission.as_ref(),
            components: self.components.as_ref(),
        }
    }

    /// A local position in the grid's own frame.
    pub(super) fn grid_position(&self, local: [f64; 3]) -> [f64; 3] {
        [0, 1, 2].map(|axis| local[axis] - self.grid_origin[axis])
    }

    pub(super) fn world_cell(&self, position: Vec3) -> VoxelCoord {
        self.nearest_support(position, None, |_| true)
    }

    /// The nearest support to `position` that `admits` takes, within the snap
    /// or, if that is less, `across` metres across.
    pub(super) fn nearest_support(
        &self,
        position: Vec3,
        across: Option<f64>,
        admits: impl Fn(VoxelCoord) -> bool,
    ) -> VoxelCoord {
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
        let mut snap = vertical.snap.unwrap_or_else(|| {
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
        snap.across = across.map_or(snap.across, |across| snap.across.max(across));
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
        let low = [x, z].map(|at| at.saturating_sub(ring));
        let high = [x, z].map(|at| at.saturating_add(ring));
        for (cell, support) in vertical.supports_in(low, high) {
            let low = if translated {
                let Some([center_x, center_z]) = vertical.center(cell) else {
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
            if best.is_none_or(|(a, r, _)| key < (a, r)) && admits(cell) {
                best = Some((key.0, key.1, cell));
            }
        }
        // No support within the snap: a cell no navigation holds, so the
        // query answers not walkable. A translated artifact owns only its
        // translated cells, so the integer cell is not a fallback either.
        best.map_or(VoxelCoord::new(base.x, i64::MIN, base.z), |(_, _, cell)| {
            cell
        })
    }

    /// How an admitted edge is taken that leads `rise` metres up.
    pub(super) fn edge_kind(
        &self,
        from: VoxelCoord,
        to: VoxelCoord,
        rise: f64,
    ) -> NativeNavigationEdgeKind {
        let (Some(kinds), Some(admission)) = (&self.edge_kinds, &self.edge_admission) else {
            return NativeNavigationEdgeKind::Walk;
        };
        // Further up than a step a body walks only over a slope, so what it
        // could walk up again it walks down.
        let is_walked_up = || admission.allows(to, from) && !kinds.is_jump(to, from);
        if kinds.is_jump(from, to) {
            NativeNavigationEdgeKind::Jump
        } else if rise >= 0.0 || kinds.is_step(rise) || is_walked_up() {
            NativeNavigationEdgeKind::Walk
        } else {
            NativeNavigationEdgeKind::Drop
        }
    }

    /// How each cell of `path` is reached from the one before.
    pub(super) fn path_edge_kinds(&self, path: &[VoxelCoord]) -> Box<[NativeNavigationPathEdge]> {
        let height = |cell: VoxelCoord| {
            let vertical = self.vertical_mapping.as_ref();
            vertical.and_then(|vertical| vertical.height(cell))
        };
        std::iter::once(NativeNavigationEdgeKind::Walk)
            .chain(path.windows(2).map(|pair| {
                let (from, to) = (pair[0], pair[1]);
                let rise = height(from).zip(height(to)).map(|(from, to)| to - from);
                self.edge_kind(from, to, rise.unwrap_or(0.0))
            }))
            .take(path.len())
            .map(|kind| NativeNavigationPathEdge { kind })
            .collect()
    }

    /// Whether a body may be in a cell.
    #[cfg(test)]
    pub(super) fn is_open(&self, cell: VoxelCoord) -> bool {
        self.is_open_under(cell, self.traversal())
    }

    /// Whether a body may be in a cell under `overlay`.
    pub(super) fn is_open_under(&self, cell: VoxelCoord, overlay: &NavTraversalOverlay) -> bool {
        self.projection.is_walkable(cell) && overlay.is_allowed(cell)
    }

    pub(super) fn cell_center(&self, cell: VoxelCoord) -> Vec3 {
        let at = self.standing_place(cell);
        Vec3::new(at.x as f32, at.y as f32, at.z as f32)
    }

    /// Where a solid area makes who passes it stand aside in a cell.
    pub(super) fn aside(&self, cell: VoxelCoord) -> Option<collision_navigation::Support> {
        self.traversal.solids()?.stand(cell)
    }

    /// Where a cell is stood in, in the session's local frame.
    pub(super) fn standing_place(&self, cell: VoxelCoord) -> core_space::WorldPos {
        let center = self.projection.grid().voxel_center_world(cell);
        let vertical = self.vertical_mapping.as_ref();
        let ([x, z], y) = match self.aside(cell) {
            Some(stand) => {
                let [x, z] = stand.offset;
                ([center.x + x, center.z + z], stand.height)
            }
            None => (
                vertical
                    .and_then(|vertical| vertical.center(cell))
                    .unwrap_or([center.x, center.z]),
                vertical
                    .and_then(|vertical| vertical.height(cell))
                    .unwrap_or(center.y),
            ),
        };
        let [ox, oy, oz] = self.grid_origin;
        core_space::WorldPos::new(x + ox, y + oy, z + oz)
    }
}

/// The steps a grid that is not derived from collision is laid with.
struct Steps {
    policy: PlanarNavNeighborPolicy,
    edges: Option<NavEdgeAdmission>,
}

impl Steps {
    fn new(
        config: NativePlanarNavConfig,
        edges: &[NativeNavigationEdge],
    ) -> Result<Self, CsharpEngineServicesError> {
        let by_edges = config.steps == NativeNavigationSteps::Edges;
        let max_step_cells = if by_edges {
            u8::MAX
        } else {
            u8::try_from(config.max_step_cells).map_err(|_| {
                CsharpEngineServicesError::new(
                    "CSHARP_NAVIGATION_CONFIG",
                    "maximum navigation step exceeded u8",
                )
            })?
        };
        let edges = by_edges.then(|| {
            let ends = |edge: &NativeNavigationEdge| (nav_cell(edge.from), nav_cell(edge.to));
            let mut admission = NavEdgeAdmission::from_allowed_edges(edges.iter().map(ends));
            for edge in edges.iter().filter(|edge| edge.extra_cost > 0) {
                let (from, to) = ends(edge);
                admission.set_cost(from, to, edge.extra_cost);
            }
            admission
        });
        Ok(Self {
            policy: PlanarNavNeighborPolicy {
                max_step_cells,
                diagonal: config.steps != NativeNavigationSteps::Straight,
                long_diagonals: true,
            },
            edges,
        })
    }

    /// The grid they make of `projection`.
    fn over(
        self,
        source: NavigationSource,
        projection: NavProjection,
        revision: u64,
    ) -> NavigationState {
        let Self { policy, edges } = self;
        let (components, projection_hash) = match &edges {
            Some(edges) => (
                NavComponents::label(&projection, edges, policy),
                edged_projection_hash(&projection, edges),
            ),
            None => (
                NavComponents::label_neighbours(&projection, policy),
                projection.projection_hash(),
            ),
        };
        NavigationState {
            source,
            projection,
            projection_hash,
            policy,
            edge_admission: edges,
            components: Some(components),
            agent_height_voxels: 0,
            require_solid_floor: false,
            traversal: NavigationRules::default(),
            volumetric_traversal: VolumetricNavTraversalOverlay::empty(),
            vertical_mapping: None,
            revision,
            grid_origin: [0.0; 3],
            edge_kinds: None,
        }
    }
}

impl RuntimeSpatialBridge {
    pub(super) fn replace_navigation(
        &mut self,
        request: &NativeNavigationReplaceRequest,
    ) -> Result<NativeNavigationReplaceReceipt, CsharpEngineServicesError> {
        let config = request.config;
        let session = self.session_mut(request.session)?;
        session.refuse_surface_grid(config.grid_id)?;
        // A content batch made before this has the composition's cells, and
        // would publish over what is laid here.
        if session.is_content_grid_id(config.grid_id)
            || session.static_deferred.publishes(config.grid_id)
        {
            self.settle_deferred(request.session)?;
        }
        let cells =
            unsafe { borrowed_slice(request.cells, request.cells_len, "navigation cells") }?;
        let edges =
            unsafe { borrowed_slice(request.edges, request.edges_len, "navigation edges") }?;
        let projection = NavProjection::from_walkable_cells(
            navigation_grid(config)?,
            cells.iter().copied().map(nav_cell),
        );
        let steps = Steps::new(config, edges)?;
        if !edges.is_empty() && steps.edges.is_none() {
            self.request_warnings
                .warn("CSHARP_NAVIGATION_EDGES_UNREAD", || {
                    format!(
                        "grid {} was laid with {} edges, which only NavigationSteps.Edges reads",
                        config.grid_id,
                        edges.len()
                    )
                });
        }
        let session = self.session_mut(request.session)?;
        session.navigation_revision += 1;
        let navigation = steps.over(
            NavigationSource::HostWalkableCells,
            projection,
            session.navigation_revision,
        );
        let receipt = navigation.replace_receipt();
        session.publish_beside(navigation);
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
        let steps = Steps::new(request.config, &[])?;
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
        let navigation = NavigationState {
            agent_height_voxels: request.agent_height_voxels,
            require_solid_floor: request.require_solid_floor,
            ..steps.over(
                NavigationSource::VoxelDerived(scene),
                projection,
                session.navigation_revision,
            )
        };
        let receipt = navigation.replace_receipt();
        session.publish_alone(navigation);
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
        let level_height = navigation_policy.level_height;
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
        let key = DerivationKey {
            policy: navigation_policy,
            world_min_y: f64::from(world_min.y),
            world_max_y: f64::from(world_max.y),
        };
        let grid_id = request.config.grid_id;
        let finish = GridFinish {
            grid,
            policy,
            step_height,
            level_height,
            snap,
        };
        let whole = WholeGrid {
            key,
            bounds,
            finish,
            shared: self.shared_grids.clone(),
        };
        if request.deferred {
            return self.derive_collision_navigation_deferred(request.session, whole);
        }
        self.settle_deferred(request.session)?;
        let session = self.session_mut(request.session)?;
        session.derivations.remove(&grid_id);
        let started = std::time::Instant::now();
        let scene = Arc::clone(&session.scene);
        let revisions = SceneRevisions::of(&scene);
        let previous = session.collision_grid(grid_id);
        let previous = previous
            .filter(|previous| previous.describes(&whole.key, revisions))
            .map(|previous| (previous, previous.stale(bounds)));
        let unchanged = (previous.as_ref()).is_some_and(|(_, stale)| stale.is_nothing());
        let changes = (previous.as_ref()).map(|(previous, stale)| previous.changes(stale, bounds));
        let found = (!unchanged).then(|| whole.find(&scene, started)).flatten();
        let derived = if let Some(found) = found {
            Ok(Some(found))
        } else if let Some(previous) = previous.filter(|(_, stale)| !stale.is_all(bounds)) {
            let (key, previous) = (whole.key, Some(previous));
            derive_collision_navigation(&scene, grid, key, bounds, previous, Lane::Call).map(
                |delta| {
                    // The installed navigation is updated in place.
                    let installed = session.take_collision_grid(grid_id);
                    delta.map(|delta| finish.build(delta, installed, None, started))
                },
            )
        } else {
            whole.derive(&scene, Lane::Call, started)
        };
        let derived = derived
            .map_err(|error| {
                CsharpEngineServicesError::new(
                    "CSHARP_COLLISION_NAVIGATION_PROJECTION",
                    error.code(),
                )
            })?
            .expect("a derivation in the call is never cancelled");
        let (receipt, _) =
            session.install_collision_grid(grid_id, derived, changes.unwrap_or_default());
        Ok(receipt)
    }

    /// Start deriving a collision-derived grid on a worker from the scene as
    /// it is now; it installs at the start of a later call
    /// ([`SpatialSession::install_derived_navigation`]).
    fn derive_collision_navigation_deferred(
        &mut self,
        handle: NativeSpatialSessionHandle,
        whole: WholeGrid,
    ) -> Result<NativeCollisionNavigationReplaceReceipt, CsharpEngineServicesError> {
        let session = self.session_mut(handle)?;
        let grid_id = whole.key.policy.grid_id;
        // A derivation of the grid already running is cancelled.
        session.derivations.remove(&grid_id);
        session.refused_derivations.remove(&grid_id);
        let scene = Arc::clone(&session.scene);
        let areas = session.areas_of(grid_id);
        let solid = areas.iter().any(NavigationArea::is_solid);
        let cache = CollisionNavigationCache::new(
            whole.finish.grid,
            whole.key.clone(),
            SceneRevisions::of(&scene),
            whole.bounds,
        );
        let cancel = Arc::new(AtomicBool::new(false));
        let worker = {
            let cancel = Arc::clone(&cancel);
            crate::job::Job::start(
                "rusty-collision-navigation",
                move || -> DerivationOutcome {
                    let started = std::time::Instant::now();
                    let derived = match whole.find(&scene, started) {
                        Some(found) => Some(found),
                        None => whole
                            .derive(&scene, Lane::Worker(&cancel), started)
                            .map_err(|error| error.code().to_owned())?,
                    };
                    // Collision edits stop copying the scene once it is let go.
                    let scene = solid.then_some(scene);
                    Ok(derived.map(|mut derived| {
                        if let Some(scene) = scene {
                            let DerivedGrid { cache, navigation } = &mut derived;
                            navigation.traversal.set_areas(areas);
                            let policy = Some(&cache.key().policy);
                            navigation.lay_solids(policy, &scene, Lane::Worker(&cancel));
                        }
                        derived
                    }))
                },
            )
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
                cache,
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
        let pending = session.derivations.get(&request.grid_id);
        let derived_from = match pending {
            Some(pending) => Some(&pending.cache),
            None => grid.and_then(|grid| grid.cache.as_ref()),
        };
        Ok(NativeCollisionNavigationReadout {
            pending: pending.is_some(),
            refused: session.refused_derivations.contains(&request.grid_id),
            installed,
            changed_column_count: derived_from.map_or(0, |cache| {
                cache.changed_columns(SceneRevisions::of(&session.scene))
            }),
        })
    }

    /// The columns to ask for again, for a caller who knows those of another
    /// publication.
    pub(super) fn read_collision_navigation_changes(
        &mut self,
        request: NativeCollisionNavigationChangesRequest,
    ) -> Result<NativeCollisionNavigationChangesResult, CsharpEngineServicesError> {
        let session = self.planar_session(request.session, request.grid_id)?;
        let grid = session.grids.get(&session.named(request.grid_id));
        let Some((grid, receipt)) = grid.and_then(|grid| match &grid.navigation.source {
            NavigationSource::CollisionDerived(receipt) => Some((grid, receipt)),
            _ => None,
        }) else {
            return Ok(NativeCollisionNavigationChangesResult {
                everything: true,
                ..Default::default()
            });
        };
        let navigation_revision = receipt.navigation_revision;
        let columns = if request.since_revision == navigation_revision {
            Some(Default::default())
        } else {
            let changes = &grid.changes;
            let known = changes.since == request.since_revision;
            changes.columns.clone().filter(|_| known)
        };
        let everything = columns.is_none();
        let columns = columns.unwrap_or_default();
        let result = NativeCollisionNavigationChangesResult {
            columns: columns.as_ptr(),
            columns_len: columns.len(),
            everything,
            navigation_revision,
        };
        self.borrowed.hold(columns);
        Ok(result)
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

pub(super) unsafe extern "C" fn read_spatial_collision_navigation_changes(
    context: *mut c_void,
    request: NativeCollisionNavigationChangesRequest,
    result: *mut NativeCollisionNavigationChangesResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.read_collision_navigation_changes(request),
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

fn edged_projection_hash(projection: &NavProjection, edges: &NavEdgeAdmission) -> u64 {
    // The generated surface handle exposes one projection identity. The same
    // walkable cells can be joined otherwise, as where collision has a new
    // separating wall or a climbable lip, so fold the retained edges into that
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
