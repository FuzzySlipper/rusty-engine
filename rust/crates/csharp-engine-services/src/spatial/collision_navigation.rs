//! Collision-derived planar navigation. A column's supports depend only on
//! the collision inside its footprint and the requested vertical range, and a
//! directed edge only on the two columns it joins, so a publication keeps the
//! columns and edges of the previous one wherever neither the box nor the
//! scene changed there, and derives the rest.

use super::*;
use svc_pathfinding::NavComponents;

/// How far a scene change reaches: a support stands at most three eighths of
/// a cell from its column's centre and its placement looks no farther than
/// half a cell and the capsule's radius, and an edge sweep stays within the
/// two cells it joins and their sides. That is within a cell for a capsule no
/// wider than a cell, and a wider one reaches as much further as its radius
/// exceeds half a cell, so re-deriving the columns this near a change is exact.
fn dirty_margin(cell_size: f64, radius: f64) -> f64 {
    cell_size + (radius - cell_size * 0.5).max(0.0)
}
/// How far a downward probe stands aside of the point it asks about. A cell's
/// middle can lie in the plane of a voxel's side, where the ray would run down
/// the side and meet it again and again before the floor.
const PROBE_ASIDE: f64 = 1.0e-4;
/// How far under a level's height a support still counts as on it, in metres: a
/// floor at that height is measured a rounding error off, and under a bridge,
/// where the ray starts anew, another than beside it.
const LEVEL_ROUNDING: f64 = 1.0e-6;

/// A validated collision-navigation policy: everything besides the scene
/// and the vertical range that a derived column or edge depends on.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct CollisionNavigationPolicy {
    pub(super) grid_id: u64,
    pub(super) cell_size: f64,
    /// How high a level of cells is.
    pub(super) level_height: f64,
    pub(super) chunk_size: u32,
    pub(super) character: CharacterControllerConfig,
    pub(super) maximum_drop: f64,
    pub(super) vertical_search_cells: u8,
    pub(super) supports_per_column: u32,
    pub(super) diagonal: bool,
    pub(super) jump: JumpPolicy,
}

/// The most cells a drop or a ledge jump is looked for across.
const MOST_LEDGE_CELLS: i64 = 8;

/// Which jump edges a publication derives, from the character's own jump.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct JumpPolicy {
    pub(super) ledges: bool,
    pub(super) gap_cells: u8,
    pub(super) cost: u32,
}

/// One admitted edge's destination, and whether it is a jump.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct EdgeTarget {
    pub(super) to: VoxelCoord,
    pub(super) jump: bool,
}

/// How far a query point may be from a support and still stand on it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct SupportSnap {
    pub(super) above: f64,
    pub(super) below: f64,
    pub(super) across: f64,
}

impl CollisionNavigationPolicy {
    pub(super) fn from_native(
        config: &NativeCollisionNavigationConfig,
    ) -> Result<(Self, SupportSnap), CsharpEngineServicesError> {
        let invalid =
            |message| CsharpEngineServicesError::new("CSHARP_COLLISION_NAVIGATION_CONFIG", message);
        let character = character_config(config.character)?;
        character
            .validate()
            .map_err(|_| invalid("collision navigation character configuration is invalid"))?;
        let snap = SupportSnap {
            above: config.snap_above,
            below: config.snap_below,
            across: config.snap_across,
        };
        if !(config.cell_size.is_finite() && config.cell_size > 0.0)
            || character.surface.maximum_slope_radians > 89.0_f32.to_radians()
        {
            return Err(invalid(
                "collision navigation needs a positive cell and a slope of at most 89 degrees",
            ));
        }
        if ![config.maximum_drop, snap.above, snap.below, snap.across]
            .iter()
            .all(|value| value.is_finite())
        {
            return Err(invalid(
                "collision navigation drop and snap distances must be finite",
            ));
        }
        if !(config.level_height.is_finite() && config.level_height >= 0.0) {
            return Err(invalid(
                "collision navigation's level height must be positive, or zero for the cell size",
            ));
        }
        let vertical_search_cells = u8::try_from(config.vertical_search_cells)
            .map_err(|_| invalid("collision navigation searches at most 255 cell levels"))?;
        let gap_cells = u8::try_from(config.jump_gap_cells)
            .map_err(|_| invalid("collision navigation jumps gaps of at most 255 cells"))?;
        let policy = Self {
            grid_id: config.grid_id,
            cell_size: config.cell_size,
            level_height: if config.level_height == 0.0 {
                config.cell_size
            } else {
                config.level_height
            },
            chunk_size: config.chunk_size,
            character,
            maximum_drop: config.maximum_drop,
            vertical_search_cells,
            supports_per_column: config.supports_per_column,
            diagonal: config.diagonal_neighbors,
            jump: JumpPolicy {
                ledges: config.jump_ledges,
                gap_cells,
                cost: config.jump_cost,
            },
        };
        Ok((policy, snap))
    }

    /// How many cell levels up or down a neighbour is searched.
    pub(super) fn reach_cells(&self) -> u32 {
        u32::from(self.vertical_search_cells)
    }

    /// How many cells away a body lands that goes over a ledge down or jumps
    /// up one: it stands no nearer to the ledge's side than its radius, which
    /// may be several cells. 1 without drops and ledge jumps.
    fn ledge_cells(&self) -> i64 {
        let step = f64::from(self.character.surface.maximum_step_height);
        if self.maximum_drop <= step && !self.jump.ledges {
            return 1;
        }
        let shape = &self.character.shape;
        let beside = f64::from(shape.radius + shape.contact_skin) / self.cell_size;
        (beside.ceil() as i64 + 1).min(MOST_LEDGE_CELLS)
    }

    /// The most cells any edge reaches.
    pub(super) fn edge_cells(&self) -> i64 {
        self.ledge_cells().max(i64::from(self.jump.gap_cells) + 1)
    }

    pub(super) fn neighbor_policy(&self) -> PlanarNavNeighborPolicy {
        PlanarNavNeighborPolicy {
            max_step_cells: self.vertical_search_cells,
            diagonal: self.diagonal,
            long_diagonals: false,
        }
    }

    pub(super) fn grid(&self) -> Result<VoxelGridSpec, CsharpEngineServicesError> {
        navigation_grid(NativePlanarNavConfig {
            grid_id: self.grid_id,
            cell_size: self.cell_size,
            chunk_size: self.chunk_size,
            max_step_cells: self.reach_cells(),
            steps: NativeNavigationSteps::Straight,
        })
    }
}

/// Everything besides the scene that a derived column depends on.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct DerivationKey {
    pub(super) policy: CollisionNavigationPolicy,
    pub(super) world_min_y: f64,
    pub(super) world_max_y: f64,
}

impl DerivationKey {
    fn translated(self, shift_y: f64) -> Self {
        Self {
            world_min_y: self.world_min_y + shift_y,
            world_max_y: self.world_max_y + shift_y,
            ..self
        }
    }
}

/// Identity of the collision a cache describes. Every mutation of voxels,
/// static meshes or the origin advances one of the revisions; the collidable
/// material rule has no revision, so it is hashed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SceneRevisions {
    voxel: u64,
    static_mesh: u64,
    rebase: u64,
    noncollidable: u64,
    /// Surface modes decide whether collision follows cubes or drawn
    /// surfaces, and have no revision either.
    surface: u64,
}

impl SceneRevisions {
    pub(super) fn of(scene: &VoxelCollisionScene) -> Self {
        let mix = |hash: u64, value: u64| (hash ^ value).wrapping_mul(0x0100_0000_01b3);
        let noncollidable = scene
            .noncollidable_materials()
            .iter()
            .fold(0xcbf2_9ce4_8422_2325_u64, |hash, slot| {
                mix(hash, u64::from(*slot))
            });
        let options = scene.mesh_options();
        let surface = options.materials.entries().iter().fold(
            mix(0xcbf2_9ce4_8422_2325_u64, options.mode as u64),
            |hash, (slot, surface)| {
                let hash = mix(mix(hash, u64::from(*slot)), surface.mode as u64);
                let character = surface.character;
                let hash = mix(hash, character.placement as u64);
                let hash = mix(hash, u64::from(character.crease_angle_degrees.to_bits()));
                mix(hash, u64::from(character.roughness.to_bits()))
            },
        );
        let surface = options
            .non_occluding
            .iter()
            .fold(mix(surface, u64::MAX), |hash, slot| {
                mix(hash, u64::from(*slot))
            });
        Self {
            voxel: scene.source_revision().raw(),
            static_mesh: scene.static_mesh_collision_revision(),
            rebase: scene.rebase_revision(),
            noncollidable,
            surface,
        }
    }
}

/// One X/Z column of the navigation grid.
type Column = (i64, i64);

/// The columns a publication's box covers, inclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ColumnBounds {
    pub(super) min_x: i64,
    pub(super) max_x: i64,
    pub(super) min_z: i64,
    pub(super) max_z: i64,
}

impl ColumnBounds {
    fn contains(self, (x, z): Column) -> bool {
        (self.min_x..=self.max_x).contains(&x) && (self.min_z..=self.max_z).contains(&z)
    }

    fn columns(self) -> impl Iterator<Item = Column> {
        (self.min_x..=self.max_x).flat_map(move |x| (self.min_z..=self.max_z).map(move |z| (x, z)))
    }

    /// Which of [`Self::columns`] one is.
    fn index(self, (x, z): Column) -> usize {
        ((x - self.min_x) * (self.max_z - self.min_z + 1) + (z - self.min_z)) as usize
    }

    pub(super) fn len(self) -> u64 {
        (self.max_x - self.min_x + 1) as u64 * (self.max_z - self.min_z + 1) as u64
    }

    /// Those of [`Self::columns`] that `other` has not. This goes over no
    /// others.
    fn beyond(self, other: Self) -> impl Iterator<Item = Column> {
        let west = self.min_x..=self.max_x.min(other.min_x - 1);
        let both = self.min_x.max(other.min_x)..=self.max_x.min(other.max_x);
        let east = self.min_x.max(other.max_x + 1)..=self.max_x;
        let below = self.min_z..=self.max_z.min(other.min_z - 1);
        let above = self.min_z.max(other.max_z + 1)..=self.max_z;
        let strips = [
            (west, self.min_z..=self.max_z),
            (both.clone(), below),
            (both, above),
            (east, self.min_z..=self.max_z),
        ];
        let strips = strips.into_iter().filter(|(_, along)| !along.is_empty());
        strips.flat_map(|(across, along)| {
            across.flat_map(move |x| along.clone().map(move |z| (x, z)))
        })
    }
}

/// Some of a box's columns, a bit each in the order of
/// [`ColumnBounds::columns`].
#[derive(Debug, Clone)]
struct ColumnSet {
    words: Vec<u64>,
    /// The words with a column in them, so that a few in a large box are found
    /// without going over it.
    some: Vec<usize>,
}

impl ColumnSet {
    fn none_of(bounds: ColumnBounds) -> Self {
        Self {
            words: vec![0; bounds.len().div_ceil(64) as usize],
            some: Vec::new(),
        }
    }

    fn insert(&mut self, index: usize) {
        let at = index / 64;
        if self.words[at] == 0 {
            self.some.push(at);
        }
        self.words[at] |= 1 << (index % 64);
    }

    fn len(&self) -> u64 {
        let ones = |at: &usize| u64::from(self.words[*at].count_ones());
        self.some.iter().map(ones).sum()
    }

    /// Those in the set, which is one of `bounds`, in no order.
    fn of(&self, bounds: ColumnBounds) -> impl Iterator<Item = Column> + '_ {
        let deep = (bounds.max_z - bounds.min_z + 1) as usize;
        self.some.iter().flat_map(move |&at| {
            let set = (0..64).filter(move |bit| self.words[at] >> bit & 1 == 1);
            set.map(move |bit| {
                let index = at * 64 + bit;
                let (across, along) = (index / deep, index % deep);
                (bounds.min_x + across as i64, bounds.min_z + along as i64)
            })
        })
    }
}

/// What a collision-derived publication is derived from, and the columns that
/// the collision changed near since. Its columns and edges are those of the
/// navigation installed beside it.
#[derive(Debug, Clone)]
pub(super) struct CollisionNavigationCache {
    grid: VoxelGridSpec,
    key: DerivationKey,
    /// The scene the columns plus `dirty` describe. A publication against any
    /// other scene derives everything.
    scene: SceneRevisions,
    bounds: ColumnBounds,
    /// The columns of `bounds` near changes since.
    dirty: ColumnSet,
    /// How far the world's origin has moved the ground since the navigation
    /// beside it was numbered.
    moved: Moved,
}

/// A move by whole cells, and how far up that is.
#[derive(Debug, Clone, Copy)]
struct Moved {
    cells: VoxelCoord,
    up: f64,
}

impl Moved {
    const NOT: Self = Self {
        cells: VoxelCoord { x: 0, y: 0, z: 0 },
        up: 0.0,
    };

    fn is_none(self) -> bool {
        self.cells == Self::NOT.cells
    }

    fn cell(self, cell: VoxelCoord) -> VoxelCoord {
        let by = self.cells;
        VoxelCoord::new(cell.x + by.x, cell.y + by.y, cell.z + by.z)
    }
}

/// Where a derivation runs: in the call, or on a worker that a flag cancels.
#[derive(Clone, Copy)]
pub(super) enum Lane<'a> {
    Call,
    Worker(&'a std::sync::atomic::AtomicBool),
}

impl Lane<'_> {
    fn cancelled(self) -> bool {
        match self {
            Lane::Call => false,
            Lane::Worker(cancel) => cancel.load(std::sync::atomic::Ordering::Relaxed),
        }
    }
}

/// The parts of an installed collision-derived navigation a publication
/// updates in place.
#[derive(Clone)]
pub(super) struct CollisionNavigationGraph {
    pub(super) projection: NavProjection,
    pub(super) stands: ColumnTable<Stand>,
    pub(super) edge_admission: NavEdgeAdmission,
    /// The admitted edges that are jumps.
    pub(super) jumps: BTreeSet<(VoxelCoord, VoxelCoord)>,
}

impl CollisionNavigationGraph {
    fn new(
        grid: VoxelGridSpec,
        derived: &[(Column, Vec<Support>)],
        edges: Vec<(VoxelCoord, Vec<EdgeTarget>)>,
        jump_cost: u32,
    ) -> Self {
        let supports = || derived.iter().flat_map(|(_, supports)| supports);
        let mut graph = Self {
            projection: NavProjection::from_walkable_cells(
                grid,
                supports().map(|support| support.cell),
            ),
            stands: ColumnTable::new(supports().map(Support::stand)),
            edge_admission: NavEdgeAdmission::from_allowed_edges(std::iter::empty()),
            jumps: BTreeSet::new(),
        };
        graph.replace_edges(Vec::new(), edges, jump_cost);
        graph
    }

    fn translate(&mut self, by: Moved) {
        self.projection.translate(by.cells);
        self.stands.translate(by.cells);
        self.stands.for_each_value(|stand| stand.height += by.up);
        self.edge_admission.translate(by.cells);
        self.jumps = std::mem::take(&mut self.jumps)
            .into_iter()
            .map(|(from, to)| (by.cell(from), by.cell(to)))
            .collect();
    }

    /// Withdraws one set of edges and admits another, together.
    fn replace_edges(
        &mut self,
        withdrawn: Vec<(VoxelCoord, VoxelCoord)>,
        admitted: Vec<(VoxelCoord, Vec<EdgeTarget>)>,
        jump_cost: u32,
    ) {
        for edge in &withdrawn {
            self.jumps.remove(edge);
        }
        let admitted = || {
            let each = admitted.iter();
            each.flat_map(|(from, targets)| targets.iter().map(|&target| (*from, target)))
        };
        let withdrawn = withdrawn.iter().map(|&(from, to)| (from, to, false));
        let changes = withdrawn.chain(admitted().map(|(from, target)| (from, target.to, true)));
        self.edge_admission.set_allowed_edges(changes);
        for (from, target) in admitted().filter(|(_, target)| target.jump) {
            self.jumps.insert((from, target.to));
            self.edge_admission
                .set_cost(from, target.to, u64::from(jump_cost));
        }
    }
}

impl CollisionNavigationCache {
    pub(super) fn new(
        grid: VoxelGridSpec,
        key: DerivationKey,
        scene: SceneRevisions,
        bounds: ColumnBounds,
    ) -> Self {
        Self {
            grid,
            key,
            scene,
            bounds,
            dirty: ColumnSet::none_of(bounds),
            moved: Moved::NOT,
        }
    }

    /// Records a change from `before` to the scene now described by `after`,
    /// confined to the given world boxes. A change the cache did not see
    /// coming (its scene is not `before`) leaves it describing nothing.
    pub(super) fn record_change(
        &mut self,
        before: SceneRevisions,
        after: SceneRevisions,
        regions: &[([f64; 3], [f64; 3])],
    ) {
        if self.scene != before {
            return;
        }
        self.scene = after;
        let radius = f64::from(self.key.policy.character.shape.radius);
        for (min, max) in regions {
            let region = [min[0], min[2], max[0], max[2]];
            for column in columns_near(self.grid, self.bounds, region, radius) {
                self.dirty.insert(self.bounds.index(column));
            }
        }
    }

    /// Follows a world-origin rebase that moved local coordinates by
    /// `shift`. The grid is world-aligned, so a shift of whole cells moves
    /// every column and edge unchanged; any other shift leaves the cache
    /// describing nothing. The installed navigation keeps its cells until the
    /// next publication, which moves them.
    pub(super) fn rebase(
        &mut self,
        before: SceneRevisions,
        after: SceneRevisions,
        shift: [f64; 3],
    ) {
        if self.scene != before {
            return;
        }
        let policy = &self.key.policy;
        let cell = [policy.cell_size, policy.level_height, policy.cell_size];
        let cells = [0, 1, 2].map(|axis| shift[axis] / cell[axis]);
        if cells
            .iter()
            .any(|value| value.fract() != 0.0 || value.abs() > 1.0e15)
        {
            return;
        }
        let [dx, dy, dz] = cells.map(|value| value as i64);
        self.moved = Moved {
            cells: self.moved.cell(VoxelCoord::new(dx, dy, dz)),
            up: self.moved.up + shift[1],
        };
        self.bounds = ColumnBounds {
            min_x: self.bounds.min_x + dx,
            max_x: self.bounds.max_x + dx,
            min_z: self.bounds.min_z + dz,
            max_z: self.bounds.max_z + dz,
        };
        self.key = self.key.clone().translated(shift[1]);
        self.scene = after;
    }

    pub(super) fn scene(&self) -> SceneRevisions {
        self.scene
    }

    pub(super) fn bounds(&self) -> ColumnBounds {
        self.bounds
    }

    /// How many of its columns no longer hold in `scene`: all of them where
    /// it describes another.
    pub(super) fn changed_columns(&self, scene: SceneRevisions) -> u64 {
        if self.scene == scene {
            self.dirty.len()
        } else {
            self.bounds.len()
        }
    }

    pub(super) fn key(&self) -> &DerivationKey {
        &self.key
    }
}

/// A publication that another derives from: what it was derived from, and
/// the navigation it installed.
#[derive(Clone, Copy)]
pub(super) struct Previous<'a> {
    pub(super) cache: &'a CollisionNavigationCache,
    pub(super) navigation: &'a NavigationState,
}

/// The columns a collision-derived publication changed.
#[derive(Default)]
pub(super) struct GridChanges {
    /// The revision of the publication it replaced.
    pub(super) since: u64,
    /// `None` where any may be different.
    pub(super) columns: Option<Box<[NativeNavigationColumn]>>,
}

/// What of a box is to be derived.
pub(super) struct Stale {
    /// The columns to derive, in order.
    columns: Vec<Column>,
    /// The columns the previous box had and this one has not.
    removed: Vec<Column>,
}

impl Stale {
    /// All of a box.
    fn all(bounds: ColumnBounds) -> Self {
        Self {
            columns: bounds.columns().collect(),
            removed: Vec::new(),
        }
    }

    pub(super) fn is_nothing(&self) -> bool {
        self.columns.is_empty() && self.removed.is_empty()
    }

    pub(super) fn is_all(&self, bounds: ColumnBounds) -> bool {
        self.columns.len() as u64 == bounds.len()
    }
}

impl<'a> Previous<'a> {
    /// What a publication over `bounds` cannot keep.
    pub(super) fn stale(self, bounds: ColumnBounds) -> Stale {
        let Self { cache, .. } = self;
        let changed = cache.dirty.of(cache.bounds);
        let mut columns: Vec<_> = changed.filter(|&column| bounds.contains(column)).collect();
        columns.extend(bounds.beyond(cache.bounds));
        columns.sort_unstable();
        let removed = cache.bounds.beyond(bounds).collect();
        Stale { columns, removed }
    }

    /// Which columns a publication that cannot keep `stale` of it changes.
    pub(super) fn changes(self, stale: &Stale, bounds: ColumnBounds) -> GridChanges {
        let NavigationSource::CollisionDerived(receipt) = &self.navigation.source else {
            return GridChanges::default();
        };
        let known = self.cache.moved.is_none() && !stale.is_all(bounds);
        let columns = stale.columns.iter().chain(&stale.removed);
        GridChanges {
            since: receipt.navigation_revision,
            columns: known.then(|| {
                columns
                    .map(|&(x, z)| NativeNavigationColumn { x, z })
                    .collect()
            }),
        }
    }

    /// Whether it still holds for `key` but for the changes it recorded.
    pub(super) fn describes(&self, key: &DerivationKey, scene: SceneRevisions) -> bool {
        let Self { cache, .. } = self;
        cache.key == *key && cache.scene == scene
    }

    /// The supports a column has now.
    fn supports(self, (x, z): Column) -> impl Iterator<Item = Support> + 'a {
        let moved = self.cache.moved;
        let stands = self.navigation.vertical_mapping.as_ref();
        let column = stands.map(|vertical| {
            let (cells, stands) = vertical
                .stands
                .column_values(x - moved.cells.x, z - moved.cells.z);
            cells.iter().zip(stands)
        });
        column
            .into_iter()
            .flatten()
            .map(move |(&cell, stand)| Support {
                cell: moved.cell(cell),
                height: stand.height + moved.up,
                offset: stand.place,
            })
    }

    /// What the navigation calls a cell the origin has moved since.
    fn was(self, cell: VoxelCoord) -> VoxelCoord {
        let by = self.cache.moved.cells;
        VoxelCoord::new(cell.x - by.x, cell.y - by.y, cell.z - by.z)
    }

    fn admits(self, from: VoxelCoord, to: VoxelCoord) -> bool {
        let edges = self.navigation.edge_admission.as_ref();
        edges.is_some_and(|edges| edges.allows(self.was(from), self.was(to)))
    }

    /// Where a body has to stand aside of a solid area in a support's cell.
    fn aside(self, support: Support) -> Option<Support> {
        let stand = self.navigation.aside(self.was(support.cell))?;
        Some(Support {
            cell: support.cell,
            height: stand.height + self.cache.moved.up,
            ..stand
        })
    }

    /// The edge between two supports it still has, if it admitted one.
    fn edge(self, from: VoxelCoord, to: VoxelCoord) -> Option<EdgeTarget> {
        let kinds = self.navigation.edge_kinds.as_ref();
        self.admits(from, to).then(|| EdgeTarget {
            to,
            jump: kinds.is_some_and(|kinds| kinds.is_jump(self.was(from), self.was(to))),
        })
    }
}

/// What one publication derives: the columns new to the box or near a
/// recorded change, the columns that left the box, and the edges of every
/// cell in or beside either. Everything else is kept from the last
/// publication.
pub(super) struct CollisionNavigationDelta {
    key: DerivationKey,
    scene: SceneRevisions,
    bounds: ColumnBounds,
    /// Derived against the last publication rather than from nothing.
    incremental: bool,
    /// In the order of the columns.
    derived: Vec<(Column, Vec<Support>)>,
    removed: Vec<Column>,
    edge_columns: Vec<Column>,
    edges: Vec<(VoxelCoord, Vec<EdgeTarget>)>,
    edge_tests: u64,
}

impl CollisionNavigationDelta {
    pub(super) fn derived_columns(&self) -> u64 {
        self.derived.len() as u64
    }

    pub(super) fn edge_tests(&self) -> u64 {
        self.edge_tests
    }

    /// Whether it describes the grid whole.
    pub(super) fn is_whole(&self) -> bool {
        !self.incremental
    }

    pub(super) fn reused_columns(&self) -> u64 {
        self.bounds.len() - self.derived_columns()
    }

    /// The graph the delta describes and its components: `previous`, which it
    /// was derived from, changed in place, or laid whole. The cost of a change
    /// follows the derived columns and what
    /// [`svc_pathfinding::ChangingNavComponents::changed`] says; an origin moved
    /// since adds a pass over the box.
    pub(super) fn apply(
        self,
        grid: VoxelGridSpec,
        policy: PlanarNavNeighborPolicy,
        previous: Option<(
            CollisionNavigationCache,
            CollisionNavigationGraph,
            NavComponents,
        )>,
    ) -> (
        CollisionNavigationCache,
        CollisionNavigationGraph,
        NavComponents,
    ) {
        let jump_cost = self.key.policy.jump.cost;
        let cache = CollisionNavigationCache::new(grid, self.key, self.scene, self.bounds);
        let Some((previous, mut graph, mut components)) = previous.filter(|_| self.incremental)
        else {
            let graph = CollisionNavigationGraph::new(grid, &self.derived, self.edges, jump_cost);
            let components = NavComponents::label(&graph.projection, &graph.edge_admission, policy);
            return (cache, graph, components);
        };
        if !previous.moved.is_none() {
            graph.translate(previous.moved);
            components.translated(&graph.projection, &graph.edge_admission);
        }
        if self.derived.is_empty() && self.removed.is_empty() {
            return (cache, graph, components);
        }
        let components =
            components.changing(&graph.projection, &graph.edge_admission, &self.edge_columns);
        let mut withdrawn = Vec::new();
        for &(x, z) in &self.edge_columns {
            for &from in graph.stands.column(x, z).1 {
                withdrawn.extend(graph.edge_admission.from(from).map(|to| (from, to)));
            }
        }
        let mut walkable = Vec::new();
        let derived = self.derived.iter().map(|(column, _)| column);
        for &(x, z) in self.removed.iter().chain(derived) {
            let gone = walkable.len();
            walkable.extend(
                graph
                    .stands
                    .column(x, z)
                    .1
                    .iter()
                    .map(|&cell| (cell, false)),
            );
            for &(cell, _) in &walkable[gone..] {
                graph.stands.remove(cell);
            }
        }
        let supports = || self.derived.iter().flat_map(|(_, supports)| supports);
        walkable.extend(supports().map(|support| (support.cell, true)));
        graph
            .stands
            .insert_new(supports().map(Support::stand).collect());
        graph.projection.set_walkable_cells(walkable);
        graph.replace_edges(withdrawn, self.edges, jump_cost);
        let components = components.changed(&graph.projection, &graph.edge_admission, policy);
        (cache, graph, components)
    }
}

/// Derive a conservative, finite planar projection from the session's coherent
/// collision authority. A candidate owns no geometry: support, slope, and
/// headroom are all tested by the same voxel/static-mesh projection used by
/// ordinary spatial queries. Cells prove only that a capsule can stand on
/// their support; directed edges then use the character step solver to prove a
/// wall cannot be crossed and a bounded step can be climbed. Columns and edges
/// of `previous`, which describes the scene, are kept but for what is stale.
/// This reads only; [`CollisionNavigationDelta::apply`] installs the result. On a
/// worker lane it is `None` once cancelled.
pub(super) fn derive_collision_navigation(
    scene: &VoxelCollisionScene,
    grid: VoxelGridSpec,
    key: DerivationKey,
    bounds: ColumnBounds,
    previous: Option<(Previous<'_>, Stale)>,
    lane: Lane,
) -> Result<Option<CollisionNavigationDelta>, CharacterControllerError> {
    let DerivationKey { policy, .. } = &key;
    let world_y = [key.world_min_y, key.world_max_y];
    let revisions = SceneRevisions::of(scene);
    let (previous, stale) = match previous {
        Some((previous, stale)) => (Some(previous), stale),
        None => (None, Stale::all(bounds)),
    };
    let Stale {
        columns: to_derive,
        removed,
    } = stale;
    let Some(samples) = in_parallel(&to_derive, lane, |&(x, z)| {
        sample_column(scene.into(), grid, world_y, policy, x, z, None).map(|(supports, _)| supports)
    }) else {
        return Ok(None);
    };
    let mut derived = Vec::with_capacity(to_derive.len());
    for (column, supports) in to_derive.into_iter().zip(samples) {
        derived.push((column, supports?));
    }
    let all = derived.len() as u64 == bounds.len();
    let fresh_at = |column: Column| {
        if all {
            Ok(bounds.index(column))
        } else {
            derived.binary_search_by_key(&column, |&(column, _)| column)
        }
    };
    let supports_of = |column: Column| {
        let inside = bounds.contains(column);
        let at = fresh_at(column);
        let fresh = at.ok().filter(|_| inside);
        let kept = previous.filter(|_| inside && fresh.is_none());
        let fresh = fresh.map(|at| derived[at].1.iter().copied());
        let kept = kept.map(|previous| previous.supports(column));
        fresh
            .into_iter()
            .flatten()
            .chain(kept.into_iter().flatten())
    };
    // An edge depends on the columns it joins, and one that reaches further
    // also on the columns it crosses, so a changed column changes the edges of
    // every support that far from it.
    let mut edge_columns: Vec<Column> = Vec::new();
    if all && removed.is_empty() {
        edge_columns.extend(bounds.columns());
    } else {
        let changed = derived.iter().map(|&(column, _)| column);
        for (x, z) in changed.chain(removed.iter().copied()) {
            edge_columns.push((x, z));
            for reach in 1..=policy.edge_cells().max(1) {
                let offsets = planar_nav_offsets(policy.diagonal).iter();
                edge_columns.extend(offsets.map(|(dx, dz)| (x + dx * reach, z + dz * reach)));
            }
        }
        edge_columns.sort_unstable();
        edge_columns.dedup();
    }
    let sources: Vec<Support> = edge_columns
        .iter()
        .filter(|&&column| bounds.contains(column))
        .flat_map(|&column| supports_of(column))
        .collect();
    let kept =
        |column: Column| previous.filter(|_| bounds.contains(column) && fresh_at(column).is_err());
    let Some(targets) = in_parallel(&sources, lane, |&from| {
        derive_edges(scene.into(), grid, policy, &supports_of, &kept, from)
    }) else {
        return Ok(None);
    };
    let mut edges = Vec::with_capacity(sources.len());
    let mut edge_tests = 0;
    for (from, derived) in sources.into_iter().zip(targets) {
        let (targets, tested) = derived?;
        edge_tests += tested;
        edges.push((from.cell, targets));
    }
    Ok(Some(CollisionNavigationDelta {
        key,
        scene: revisions,
        bounds,
        incremental: previous.is_some(),
        derived,
        removed,
        edge_columns,
        edges,
        edge_tests,
    }))
}

/// Below this many items a derivation step runs on the calling thread.
const PARALLEL_MINIMUM: usize = 64;

/// A worker lane takes one thread for every this many cores the machine has.
/// Leaving the update one core was not enough: with simultaneous
/// multithreading the remaining threads share the update's, the renderer's
/// and the UI's cores, and every update slowed while a grid derived (#10952).
const WORKER_CORES_PER_THREAD: usize = 4;

/// How many threads a derivation step uses: every core in the call, and a
/// quarter of them, at least one, on a worker, so a deferred derivation takes
/// longer and the updates around it keep their pace.
fn lane_threads(lane: Lane, cores: usize) -> usize {
    match lane {
        Lane::Call => cores,
        Lane::Worker(_) => (cores / WORKER_CORES_PER_THREAD).max(1),
    }
}

/// `work` over every item, in order, by the calling thread with the help of
/// others (`core_threads::share`), [`lane_threads`] in all, in small runs taken
/// as each frees up (columns of rock cost less than columns of rough floor).
/// Each item reads the published scene only, so the result does not depend on
/// the split. A worker lane stops between runs once cancelled, returning
/// `None`.
pub(super) fn in_parallel<T: Sync, R: Send>(
    items: &[T],
    lane: Lane,
    work: impl Fn(&T) -> R + Sync,
) -> Option<Vec<R>> {
    // Asking for the cores takes longer than some of what is done with one.
    let cores = || std::thread::available_parallelism().map_or(1, usize::from);
    let threads = if items.len() < PARALLEL_MINIMUM {
        1
    } else {
        lane_threads(lane, cores())
    };
    let runs: Vec<&[T]> = items.chunks(PARALLEL_MINIMUM / 4).collect();
    let done = core_threads::share(threads - 1, &runs, |run| {
        (!lane.cancelled()).then(|| run.iter().map(&work).collect::<Vec<_>>())
    });
    let done: Vec<_> = done.into_iter().collect::<Option<_>>()?;
    Some(done.into_iter().flatten().collect())
}

/// The columns of `bounds` within one cell of a changed world region.
fn columns_near(
    grid: VoxelGridSpec,
    bounds: ColumnBounds,
    [min_x, min_z, max_x, max_z]: [f64; 4],
    radius: f64,
) -> impl Iterator<Item = Column> {
    let cell_size = grid.voxel_size();
    let margin = dirty_margin(cell_size, radius) + COLLISION_NAVIGATION_CLEARANCE_EPSILON;
    let low = grid.world_to_voxel(core_space::WorldPos::new(
        min_x - margin - cell_size,
        0.0,
        min_z - margin - cell_size,
    ));
    let high = grid.world_to_voxel(core_space::WorldPos::new(
        max_x + margin + cell_size,
        0.0,
        max_z + margin + cell_size,
    ));
    let candidates = ColumnBounds {
        min_x: low.x.max(bounds.min_x),
        max_x: high.x.min(bounds.max_x),
        min_z: low.z.max(bounds.min_z),
        max_z: high.z.min(bounds.max_z),
    };
    let empty = candidates.min_x > candidates.max_x || candidates.min_z > candidates.max_z;
    (!empty)
        .then(|| candidates.columns())
        .into_iter()
        .flatten()
        .filter(move |&(x, z)| {
            let min = grid.voxel_min_world(VoxelCoord::new(x, 0, z));
            min.x - margin <= max_x
                && min.x + cell_size + margin >= min_x
                && min.z - margin <= max_z
                && min.z + cell_size + margin >= min_z
        })
}

/// One surface a column's downward casts hit, and what became of it.
#[derive(Debug, Clone, Copy)]
pub(super) struct ColumnSample {
    pub(super) outcome: NativeCollisionNavigationSampleOutcome,
    pub(super) hit_kind: NativeSpatialHitKind,
    pub(super) surface_y: f64,
    pub(super) normal_y: f64,
    pub(super) standing_y: f64,
    /// How far across from the column's centre, for a support.
    pub(super) offset: [f64; 2],
    pub(super) cell: VoxelCoord,
    pub(super) overlap: Option<(CharacterCollisionSource, core_space::WorldPos)>,
}

/// One support of a column: its cell, the height a standing capsule's feet
/// rest at, and how far across from the column's centre it stands, along X
/// and Z.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Support {
    pub(super) cell: VoxelCoord,
    pub(super) height: f64,
    pub(super) offset: [f64; 2],
}

impl Support {
    fn stand(&self) -> (VoxelCoord, Stand) {
        let stand = Stand {
            height: self.height,
            place: self.offset,
        };
        (self.cell, stand)
    }

    /// Where a standing capsule's feet rest.
    pub(super) fn position(self, grid: VoxelGridSpec) -> core_space::WorldPos {
        let center = grid.voxel_center_world(VoxelCoord::new(self.cell.x, 0, self.cell.z));
        core_space::WorldPos::new(
            center.x + self.offset[0],
            self.height,
            center.z + self.offset[1],
        )
    }
}

/// A support may stand this many eighths of a cell across from its column's
/// centre, in steps of an eighth.
const PLACEMENT_EIGHTHS: i32 = 3;

/// The supports of one X/Z column, top down; and whether sampling stopped at
/// the per-column budget. With `record`, every surface hit is recorded with
/// what became of it, and the budget flag is set only when a surface remains.
pub(super) fn sample_column(
    ground: CharacterGround<'_>,
    grid: VoxelGridSpec,
    world_y: [f64; 2],
    policy: &CollisionNavigationPolicy,
    x: i64,
    z: i64,
    mut record: Option<&mut Vec<ColumnSample>>,
) -> Result<(Vec<Support>, bool), CharacterControllerError> {
    let standing = &policy.character;
    let minimum_upward_normal = f64::from(standing.surface.maximum_slope_radians).cos();
    let center = grid.voxel_center_world(VoxelCoord::new(x, 0, z));
    let cast = |origin_y: f64| floor_within(ground, center, origin_y, world_y[0]);
    let mut supports: Vec<Support> = Vec::new();
    let mut origin_y = world_y[1] + COLLISION_NAVIGATION_EPSILON;
    let mut exhausted = true;
    for _ in 0..policy.supports_per_column {
        let Some((support_y, normal_y, hit_kind)) = cast(origin_y) else {
            exhausted = false;
            break;
        };
        // Just under a voxel surface the ray is inside solid, where it would
        // hit again at once; continue from the air below the solid run.
        let below = support_y - COLLISION_NAVIGATION_EPSILON;
        origin_y = ground
            .scene
            .collidable_voxel_run_bottom(
                [center.x + PROBE_ASIDE, below, center.z + PROBE_ASIDE],
                world_y[0],
            )
            .map_or(below, |bottom| bottom - COLLISION_NAVIGATION_EPSILON);
        let standing_y = standing_on(standing, support_y, normal_y);
        let level = |height: f64| {
            let y = ((height + LEVEL_ROUNDING) / policy.level_height).floor();
            VoxelCoord::new(x, y as i64, z)
        };
        let mut sample = ColumnSample {
            outcome: NativeCollisionNavigationSampleOutcome::Support,
            hit_kind,
            surface_y: support_y,
            normal_y,
            standing_y,
            offset: [0.0; 2],
            cell: level(standing_y),
            overlap: None,
        };
        let placed = if normal_y >= minimum_upward_normal {
            place(
                ground,
                center,
                (support_y, normal_y),
                policy,
                grid.voxel_size(),
            )?
        } else {
            None
        };
        if let Some((offset, rest)) = placed {
            sample.standing_y = rest;
            sample.offset = offset;
            sample.cell = level(rest);
        }
        if normal_y < minimum_upward_normal {
            sample.outcome = NativeCollisionNavigationSampleOutcome::TooSteep;
        } else if placed.is_none() {
            sample.outcome = NativeCollisionNavigationSampleOutcome::CapsuleOverlap;
            // Only an explanation reports what the capsule overlaps.
            if record.is_some() {
                sample.overlap = ground
                    .scene
                    .character_capsule_overlap(collision_navigation_capsule(
                        center, standing_y, standing,
                    ))?
                    .map(|overlap| (overlap.source, overlap.point));
            }
        } else if supports.iter().any(|existing| existing.cell == sample.cell) {
            // The first support found for a cell wins, as the highest one.
            sample.outcome = NativeCollisionNavigationSampleOutcome::SameCell;
        } else if let Some((offset, rest)) = placed {
            supports.push(Support {
                cell: sample.cell,
                height: rest,
                offset,
            });
        }
        if let Some(record) = record.as_deref_mut() {
            record.push(sample);
        }
    }
    if exhausted && record.is_some() {
        exhausted = cast(origin_y).is_some();
    }
    Ok((supports, exhausted))
}

/// On a floor tilted by θ the capsule's sphere, kept its skin off the plane,
/// rests (r + skin)(1 / cos θ - 1) higher than on flat ground.
fn standing_on(config: &CharacterControllerConfig, support_y: f64, normal_y: f64) -> f64 {
    if normal_y > 0.0 {
        let radius_and_skin = f64::from(config.shape.radius + config.shape.contact_skin);
        support_y + radius_and_skin * (1.0 / normal_y - 1.0)
    } else {
        support_y
    }
}

/// Where across from its column's centre a body over a floor there stands
/// clear, and the height its feet rest at, if there is room for it.
fn place(
    ground: CharacterGround<'_>,
    center: core_space::WorldPos,
    (support_y, normal_y): (f64, f64),
    policy: &CollisionNavigationPolicy,
    cell_size: f64,
) -> Result<Option<([f64; 2], f64)>, CharacterControllerError> {
    let standing = &policy.character;
    let minimum_upward_normal = f64::from(standing.surface.maximum_slope_radians).cos();
    let step = f64::from(standing.surface.maximum_step_height);
    let standing_y = standing_on(standing, support_y, normal_y);
    // Nearly all that is asked is where a standing body may be in the cell.
    let near = standing_room(center, standing_y, cell_size * 0.5, standing);
    let ground = ground.knowing(&near);
    let overlaps = |at: core_space::WorldPos, standing_y: f64| {
        ground.intersects(collision_navigation_capsule(at, standing_y, standing))
    };
    // Where a capsule over the floor at `at` stands clear, if it does: a
    // curved or filleted floor (a reconstructed surface) can rise under the
    // capsule's rim, so it rests on it, as the character does, within one
    // step of the support.
    let clear_standing = |at: core_space::WorldPos, standing_y: f64| {
        if !overlaps(at, standing_y)? {
            return Ok(Some(standing_y));
        }
        // It comes to rest no more than a step up.
        let up = [0.0, step].map(|up| collision_navigation_capsule(at, standing_y + up, standing));
        if ground.box_fills(up.into_iter()) {
            return Ok(None);
        }
        match rest_height(ground, at, standing_y, standing)? {
            Some(rest) if !overlaps(at, rest)? => Ok(Some(rest)),
            _ => Ok::<_, CharacterControllerError>(None),
        }
    };
    let offset = placement(ground, center, standing_y, policy, cell_size)?;
    let candidates = [offset, [offset[0], 0.0], [0.0, offset[1]], [0.0, 0.0]];
    // Off the centre the floor may lie a little higher or lower.
    for (index, &offset) in candidates.iter().enumerate() {
        if index > 0 && candidates[index - 1] == offset {
            continue;
        }
        let at = core_space::WorldPos::new(center.x + offset[0], standing_y, center.z + offset[1]);
        let floor = if offset == [0.0, 0.0] {
            Some((support_y, normal_y))
        } else {
            floor_within(ground, at, standing_y + step, standing_y - step)
                .filter(|&(_, normal_y, _)| normal_y >= minimum_upward_normal)
                .map(|(support_y, normal_y, _)| (support_y, normal_y))
        };
        let Some((floor_y, floor_normal_y)) = floor else {
            continue;
        };
        if let Some(rest) = clear_standing(at, standing_on(standing, floor_y, floor_normal_y))? {
            return Ok(Some((offset, rest)));
        }
    }
    Ok(None)
}

/// Where a body standing at `standing_y` is, up to `across` from `center` along
/// X and Z, without the floor under it.
fn standing_room(
    center: core_space::WorldPos,
    standing_y: f64,
    across: f64,
    config: &CharacterControllerConfig,
) -> Surroundings {
    let slack = f64::from(config.shape.contact_skin) * 0.5;
    let across = across + f64::from(config.shape.radius) + slack;
    let feet = standing_y + slack;
    let height = f64::from(config.shape.standing_height.max(config.shape.radius * 2.0));
    let head = feet + height + 2.0 * slack;
    Surroundings::new(
        core_space::WorldPos::new(center.x - across, feet, center.z - across),
        core_space::WorldPos::new(center.x + across, head, center.z + across),
    )
}

/// Where a body that stands at `start` goes on a step or a slope of up to
/// `across`, from the lowest ground it could land on.
fn stepping_room(
    start: core_space::WorldPos,
    across: f64,
    config: &CharacterControllerConfig,
) -> Surroundings {
    let surface = &config.surface;
    let skin = f64::from(config.shape.contact_skin);
    let radius = f64::from(config.shape.radius);
    let slope = f64::from(surface.maximum_slope_radians);
    // As far as a slope goes, the body's skin over it twice, a segment of it
    // more at each end and what the landing is searched for.
    let climb = (across + 2.0 * radius) * slope.tan() + 2.0 * skin / slope.cos();
    let climb = climb.max(f64::from(surface.maximum_step_height)) + 2.0 * skin;
    let low = climb + f64::from(surface.floor_snap_distance);
    let height = f64::from(config.shape.standing_height).max(radius * 2.0);
    let across = across + 2.0 * radius + 2.0 * skin;
    let at = core_space::WorldPos::new;
    Surroundings::new(
        at(start.x - across, start.y - low, start.z - across),
        at(start.x + across, start.y + height + climb, start.z + across),
    )
}

/// Where the body of a support stands in the same cell once boxes stand in the
/// scene: on the floor it had, or on one of them no higher than a step.
pub(super) fn support_beside(
    ground: CharacterGround<'_>,
    grid: VoxelGridSpec,
    policy: &CollisionNavigationPolicy,
    own: Support,
) -> Result<Option<Support>, CharacterControllerError> {
    let VoxelCoord { x, z, .. } = own.cell;
    let step = f64::from(policy.character.surface.maximum_step_height);
    // What stands in its way wherever it could stand in the cell, on any floor
    // a step from its own, a step off its middle and a step up to rest there,
    // leaves no place in it.
    let center = grid.voxel_center_world(VoxelCoord::new(x, 0, z));
    let aside = f64::from(PLACEMENT_EIGHTHS) / 8.0 * grid.voxel_size();
    let radius = f64::from(policy.character.shape.radius);
    let heights = [own.height - 2.0 * step, own.height + 3.0 * step + radius];
    let ends = heights.into_iter().flat_map(|height| {
        [[-1.0, -1.0], [1.0, 1.0], [-1.0, 1.0], [1.0, -1.0]].map(|[x, z]| {
            let at = core_space::WorldPos::new(center.x + x * aside, height, center.z + z * aside);
            collision_navigation_capsule(at, height, &policy.character)
        })
    });
    if ground.box_fills(ends) {
        return Ok(None);
    }
    let within = [own.height - step, own.height + step];
    let (supports, _) = sample_column(ground, grid, within, policy, x, z, None)?;
    let off = |support: &Support| (support.height - own.height).abs();
    let nearest = supports
        .into_iter()
        .min_by(|one, other| off(one).total_cmp(&off(other)));
    let nearest = match nearest {
        Some(support) => Some((support.offset, support.height)),
        // The grid had a floor there, should its collision have left since.
        None => place(ground, center, (own.height, 1.0), policy, grid.voxel_size())?,
    };
    Ok(nearest.map(|(offset, height)| Support {
        cell: own.cell,
        height,
        offset,
    }))
}

/// The floor [`floor_under`] finds from one height down to another.
fn floor_within(
    ground: CharacterGround<'_>,
    at: core_space::WorldPos,
    origin_y: f64,
    floor_y: f64,
) -> Option<(f64, f64, NativeSpatialHitKind)> {
    let distance = origin_y - floor_y + COLLISION_NAVIGATION_EPSILON;
    floor_under(ground, at, origin_y, distance)
        .filter(|&(support_y, _, _)| support_y >= floor_y - COLLISION_NAVIGATION_EPSILON)
}

/// The first floor a ray down over `at` meets, in the scene or on a box in it.
fn floor_under(
    ground: CharacterGround<'_>,
    at: core_space::WorldPos,
    origin_y: f64,
    distance: f64,
) -> Option<(f64, f64, NativeSpatialHitKind)> {
    let from = core_space::WorldPos::new(at.x + PROBE_ASIDE, origin_y, at.z + PROBE_ASIDE);
    let scene = ground
        .scene
        .raycast_world(from.to_array(), [0.0, -1.0, 0.0], distance)
        .map(collision_navigation_support);
    let boxes = ground.boxes.iter().filter_map(|solid| {
        let (height, up) = solid.under(from, distance)?;
        Some((height, up, NativeSpatialHitKind::StaticMesh))
    });
    boxes
        .chain(scene)
        .reduce(|high, other| if other.0 > high.0 { other } else { high })
}

/// How far across from its column's centre a support standing at
/// `standing_y` stands, along X and Z. At the centre, unless a crossing of
/// the cell along Z (for the X offset) or X (for the Z offset), swept above
/// the step height, is blocked there and clear beside it, as at a door jamb:
/// then it stands in the middle of the clear crossings nearest the centre.
/// The supports before, in and after an opening narrower than two cells so
/// line up through it, and straight edges join them.
fn placement(
    ground: CharacterGround<'_>,
    center: core_space::WorldPos,
    standing_y: f64,
    policy: &CollisionNavigationPolicy,
    cell_size: f64,
) -> Result<[f64; 2], CharacterControllerError> {
    let config = &policy.character;
    let radius = f64::from(config.shape.radius);
    // Crossings see what the step manoeuvre cannot climb: everything from
    // the step height to the top of the standing capsule.
    let low = standing_y
        + f64::from(config.surface.maximum_step_height)
        + f64::from(config.shape.contact_skin);
    let high = standing_y + f64::from(config.shape.standing_height);
    let probe = |x: f64, z: f64, radius: f64| {
        let half_height = ((high - low) * 0.5 - radius).max(0.0);
        CharacterCapsule {
            center: core_space::WorldPos::new(x, low + radius + half_height, z),
            half_height,
            radius,
        }
    };
    // Every crossing lies within half a cell of the centre: nothing near
    // means the centre.
    if !ground.intersects(probe(center.x, center.z, radius + cell_size * 0.5))? {
        return Ok([0.0, 0.0]);
    }
    // And each of them passes all round the middle: something in it blocks
    // them all, as inside a wall.
    let middle = CharacterCapsule {
        radius: radius - f64::from(PLACEMENT_EIGHTHS) / 8.0 * cell_size,
        ..probe(center.x, center.z, radius)
    };
    if middle.radius > 0.0 && ground.intersects(middle)? {
        return Ok([0.0, 0.0]);
    }
    let crossing = |along_x: bool, across: f64| {
        let half = cell_size * 0.5;
        let at = |along: f64| {
            if along_x {
                probe(center.x + along, center.z + across, radius)
            } else {
                probe(center.x + across, center.z + along, radius)
            }
        };
        let translation = if along_x {
            core_space::WorldVec::new(cell_size, 0.0, 0.0)
        } else {
            core_space::WorldVec::new(0.0, 0.0, cell_size)
        };
        ground.stops(at(-half), translation).map(|stops| !stops)
    };
    let mut offset = [0.0, 0.0];
    // A crossing along Z places the support across X, and one along X
    // across Z.
    for (axis, along_x) in [(0, false), (1, true)] {
        if crossing(along_x, 0.0)? {
            continue;
        }
        let mut clear = Vec::new();
        for eighth in -PLACEMENT_EIGHTHS..=PLACEMENT_EIGHTHS {
            let across = f64::from(eighth) * cell_size / 8.0;
            clear.push((eighth, eighth != 0 && crossing(along_x, across)?));
        }
        // The runs of clear crossings, by their middles; the nearest the
        // centre wins, the lower one of two as near.
        let mut best: Option<f64> = None;
        let mut run_start = None;
        for (index, &(eighth, open)) in clear.iter().enumerate() {
            if open && run_start.is_none() {
                run_start = Some(eighth);
            }
            let ends = !open || index + 1 == clear.len();
            if let (true, Some(first)) = (ends, run_start) {
                let last = if open { eighth } else { eighth - 1 };
                let middle = f64::from(first + last) * 0.5 * cell_size / 8.0;
                if best.is_none_or(|best| middle.abs() < best.abs()) {
                    best = Some(middle);
                }
                run_start = None;
            }
        }
        if let Some(middle) = best {
            offset[axis] = middle;
        }
    }
    Ok(offset)
}

/// The admitted edges from one support: walking edges to its neighbours,
/// and with jumps on, jumps up a ledge too high to step onto and straight
/// across a gap, along X or Z or with diagonal neighbours also diagonally,
/// whose columns have no support within the vertical reach of the start. Drops
/// and ledge jumps reach across such columns too, as far as the body has to
/// stand from the ledge's side. Between columns that `kept` has the last
/// publication for, and over no others, an edge is as it was there. Also how
/// many edges were tested.
fn derive_edges<'a, S: Iterator<Item = Support>>(
    ground: CharacterGround<'_>,
    grid: VoxelGridSpec,
    policy: &CollisionNavigationPolicy,
    supports_of: &(impl Fn(Column) -> S + Sync),
    kept: &(impl Fn(Column) -> Option<Previous<'a>> + Sync),
    from_support: Support,
) -> Result<(Vec<EdgeTarget>, u64), CharacterControllerError> {
    let from = from_support.cell;
    let start = from_support.position(grid);
    let near = standing_room(start, start.y, grid.voxel_size(), &policy.character);
    let around = stepping_room(start, grid.voxel_size(), &policy.character);
    let ground = ground.knowing(&near).amid(&around);
    let mut targets = Vec::new();
    let mut tested = 0;
    let jump = |to: Support, tested: &mut u64| {
        *tested += 1;
        jump_outcome(ground, grid, policy, from_support, to)
            .map(|outcome| outcome == CharacterJumpOutcome::Traversable)
    };
    // Column sampling admits a support only where the standing capsule is
    // clear, so an edge need not test either end again.
    let walk = |to: Support, tested: &mut u64| {
        *tested += 1;
        character_edge_outcome_between_clear_supports(
            ground,
            &policy.character,
            from_support.position(grid),
            to.position(grid),
            policy.maximum_drop,
        )
    };
    let reach = i64::from(policy.reach_cells());
    // Few supports lie over one another, so a column's are all looked at.
    let near = |column: Column| {
        let within = move |support: &Support| (support.cell.y - from.y).abs() <= reach;
        supports_of(column).filter(within)
    };
    let step = f64::from(policy.character.surface.maximum_step_height);
    let stays = kept((from.x, from.z));
    for (dx, dz) in planar_nav_offsets(policy.diagonal) {
        let beside = (from.x + dx, from.z + dz);
        let mut was = stays.and_then(|_| kept(beside));
        for to in near(beside) {
            if let Some(was) = was {
                targets.extend(was.edge(from, to.cell));
                continue;
            }
            let jumps = match walk(to, &mut tested)? {
                CharacterEdgeOutcome::Traversable => false,
                CharacterEdgeOutcome::RiseOverStep
                    if policy.jump.ledges && jump(to, &mut tested)? =>
                {
                    true
                }
                _ => continue,
            };
            targets.push(EdgeTarget {
                to: to.cell,
                jump: jumps,
            });
        }
        for distance in 2..=policy.edge_cells() {
            let crossed = (from.x + dx * (distance - 1), from.z + dz * (distance - 1));
            if near(crossed).next().is_some() {
                break;
            }
            let beyond = (from.x + dx * distance, from.z + dz * distance);
            was = was.and_then(|_| kept(beyond));
            for to in near(beyond) {
                if let Some(was) = was {
                    targets.extend(was.edge(from, to.cell));
                    continue;
                }
                let rise = to.height - from_support.height;
                let by_ledge = distance <= policy.ledge_cells();
                let across_gap = distance <= i64::from(policy.jump.gap_cells) + 1;
                let up_ledge = by_ledge && policy.jump.ledges && rise > step;
                let drops = by_ledge
                    && rise < -step
                    && walk(to, &mut tested)? == CharacterEdgeOutcome::Traversable;
                if drops || (across_gap || up_ledge) && jump(to, &mut tested)? {
                    targets.push(EdgeTarget {
                        to: to.cell,
                        jump: !drops,
                    });
                }
            }
        }
    }
    Ok((targets, tested))
}

/// A jump between two supports.
pub(super) fn jump_outcome(
    ground: CharacterGround<'_>,
    grid: VoxelGridSpec,
    policy: &CollisionNavigationPolicy,
    from: Support,
    to: Support,
) -> Result<CharacterJumpOutcome, CharacterControllerError> {
    jump_plan(ground, policy, from.position(grid), to.position(grid)).map(|plan| plan.outcome)
}

/// [`jump_outcome`] between two support positions, with when the mover
/// holds toward the landing.
pub(super) fn jump_plan(
    ground: CharacterGround<'_>,
    policy: &CollisionNavigationPolicy,
    from: core_space::WorldPos,
    to: core_space::WorldPos,
) -> Result<CharacterJumpPlan, CharacterControllerError> {
    character_jump_plan(ground, &policy.character, from, to, policy.maximum_drop)
}

pub(super) fn edge_outcome(
    ground: CharacterGround<'_>,
    grid: VoxelGridSpec,
    policy: &CollisionNavigationPolicy,
    from: Support,
    to: Support,
) -> Result<CharacterEdgeOutcome, CharacterControllerError> {
    character_edge_outcome(
        ground,
        &policy.character,
        from.position(grid),
        to.position(grid),
        policy.maximum_drop,
    )
}

/// Where a standing capsule above `standing_y` comes to rest when lowered
/// onto the surface, searching up to one step height above it or as high as
/// the ceiling lets it; `None` when it rests no higher than `standing_y`, on
/// something no walk leads up to, or something is in its way at every height.
fn rest_height(
    ground: CharacterGround<'_>,
    center: core_space::WorldPos,
    standing_y: f64,
    config: &CharacterControllerConfig,
) -> Result<Option<f64>, CharacterControllerError> {
    let Some(lift) = headroom(ground, center, standing_y, config)? else {
        return Ok(None);
    };
    let start = collision_navigation_capsule(center, standing_y + lift, config);
    if ground.intersects(start)? {
        return Ok(None);
    }
    let Some(hit) = ground.cast(
        start,
        core_space::WorldVec::new(0.0, -lift, 0.0),
        f64::from(config.shape.contact_skin),
    )?
    else {
        return Ok(None);
    };
    let rest = standing_y + lift * (1.0 - hit.time_of_impact);
    // Nothing leads up to what is higher than a step, or than a slope it could
    // stand on comes to there: the rim of a barrel would only hold it up.
    let mut up = f64::from(config.surface.maximum_step_height);
    let slope = f64::from(config.surface.maximum_slope_radians);
    if hit.normal.y >= slope.cos() {
        let across = (hit.point.x - center.x).hypot(hit.point.z - center.z);
        up = up.max(across * slope.tan());
    }
    let is_led_to = hit.point.y <= standing_y + up + COLLISION_NAVIGATION_EPSILON;
    Ok((rest > standing_y && is_led_to).then_some(rest))
}

/// How far up to one step height a capsule standing at `standing_y` rises
/// clear of the ceiling, or `None` when it stands against something it cannot
/// step over. Found by raising the part of it above the step height, which no
/// riser it could step onto touches.
fn headroom(
    ground: CharacterGround<'_>,
    center: core_space::WorldPos,
    standing_y: f64,
    config: &CharacterControllerConfig,
) -> Result<Option<f64>, CharacterControllerError> {
    let step = f64::from(config.surface.maximum_step_height);
    if step <= 0.0 {
        return Ok(None);
    }
    let skin = f64::from(config.shape.contact_skin);
    let radius = f64::from(config.shape.radius);
    let half_height = ((f64::from(config.shape.standing_height) - step) * 0.5 - radius).max(0.0);
    let top = standing_y + skin + f64::from(config.shape.standing_height);
    let upper = CharacterCapsule {
        center: core_space::WorldPos::new(center.x, top - radius - half_height, center.z),
        half_height,
        radius,
    };
    if ground.intersects(upper)? {
        return Ok(None);
    }
    let rise = ground
        .cast(upper, core_space::WorldVec::new(0.0, step, 0.0), skin)?
        .map_or(step, |hit| {
            step * hit.time_of_impact - f64::from(config.recovery.normal_nudge)
        });
    Ok((rise > 0.0).then_some(rise))
}

fn collision_navigation_capsule(
    center: core_space::WorldPos,
    standing_y: f64,
    config: &CharacterControllerConfig,
) -> CharacterCapsule {
    let radius = f64::from(config.shape.radius);
    let half_height =
        f64::from((config.shape.standing_height * 0.5 - config.shape.radius).max(0.0));
    CharacterCapsule {
        center: core_space::WorldPos::new(
            center.x,
            standing_y + half_height + radius + f64::from(config.shape.contact_skin),
            center.z,
        ),
        half_height,
        radius,
    }
}

pub(super) fn collision_navigation_neighbors(
    coord: VoxelCoord,
    policy: &CollisionNavigationPolicy,
) -> impl Iterator<Item = VoxelCoord> {
    let reach = i64::from(policy.reach_cells());
    planar_nav_offsets(policy.diagonal)
        .iter()
        .flat_map(move |&(dx, dz)| {
            std::iter::once(0)
                .chain((1..=reach).flat_map(|step| [step, -step]))
                .map(move |dy| VoxelCoord::new(coord.x + dx, coord.y + dy, coord.z + dz))
        })
}

fn collision_navigation_support(
    hit: engine_spatial::SpatialCollisionHit,
) -> (f64, f64, NativeSpatialHitKind) {
    match hit {
        // A cube face's normal is its axis; a reconstructed surface's is
        // its triangle's.
        engine_spatial::SpatialCollisionHit::Voxel(hit) => {
            (hit.point[1], hit.normal[1], NativeSpatialHitKind::Voxel)
        }
        engine_spatial::SpatialCollisionHit::StaticMesh(hit) => {
            (hit.point.y, hit.normal.y, NativeSpatialHitKind::StaticMesh)
        }
    }
}

/// A weighted path's extra cost for a jump edge by default: a jump is
/// preferred only over a detour of more than this many cells.
const DEFAULT_JUMP_COST: u32 = 4;

/// A query point may lie this far above or below a support: a tenth of a
/// metre, plus the derivation's own rounding allowance.
const DEFAULT_SNAP: f64 = 0.1 + COLLISION_NAVIGATION_EPSILON;

pub(super) unsafe extern "C" fn default_config(
    _context: *mut c_void,
    config: *mut NativeCollisionNavigationConfig,
) -> i32 {
    let character = CharacterControllerConfig::default();
    let value = NativeCollisionNavigationConfig {
        grid_id: 1,
        cell_size: 1.0,
        chunk_size: 16,
        maximum_cells: 65_536,
        maximum_drop: f64::from(character.surface.maximum_step_height),
        character: native_character_config(character),
        vertical_search_cells: 1,
        supports_per_column: 8,
        diagonal_neighbors: false,
        snap_above: DEFAULT_SNAP,
        snap_below: DEFAULT_SNAP,
        snap_across: 0.0,
        jump_ledges: false,
        jump_gap_cells: 0,
        jump_cost: DEFAULT_JUMP_COST,
        level_height: 0.0,
    };
    // SAFETY: the caller owns the output for this direct call.
    unsafe { *config = value };
    ABI_OK
}

fn unpublished() -> CsharpEngineServicesError {
    CsharpEngineServicesError::new(
        "CSHARP_COLLISION_NAVIGATION_UNAVAILABLE",
        "the session has no collision-derived navigation to explain",
    )
}

pub(super) fn projection_error(error: CharacterControllerError) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new("CSHARP_COLLISION_NAVIGATION_PROJECTION", error.code())
}

fn native_sample(sample: ColumnSample) -> NativeCollisionNavigationSample {
    let mut value = NativeCollisionNavigationSample {
        outcome: sample.outcome,
        hit_kind: sample.hit_kind,
        surface_y: sample.surface_y,
        normal_y: sample.normal_y,
        standing_y: sample.standing_y,
        cell: native_nav_cell(sample.cell),
        ..Default::default()
    };
    if let Some((source, point)) = sample.overlap {
        (
            value.overlap_kind,
            _,
            value.overlap_instance,
            value.overlap_asset,
            value.overlap_chunk_x,
            value.overlap_chunk_y,
            value.overlap_chunk_z,
        ) = native_character_source(source, &BTreeMap::new());
        value.overlap_point = NativeVec3 {
            x: point.x as f32,
            y: point.y as f32,
            z: point.z as f32,
        };
    }
    value
}

fn native_jump_outcome(outcome: CharacterJumpOutcome) -> NativeCollisionNavigationEdgeOutcome {
    match outcome {
        CharacterJumpOutcome::Traversable => NativeCollisionNavigationEdgeOutcome::JumpTraversable,
        CharacterJumpOutcome::RiseOverJump => NativeCollisionNavigationEdgeOutcome::RiseOverJump,
        CharacterJumpOutcome::DropOverMaximum => {
            NativeCollisionNavigationEdgeOutcome::DropOverMaximum
        }
        CharacterJumpOutcome::GapTooWide => NativeCollisionNavigationEdgeOutcome::GapTooWide,
        CharacterJumpOutcome::StartOverlap => NativeCollisionNavigationEdgeOutcome::StartOverlap,
        CharacterJumpOutcome::EndOverlap => NativeCollisionNavigationEdgeOutcome::EndOverlap,
        CharacterJumpOutcome::HeadroomBlocked => {
            NativeCollisionNavigationEdgeOutcome::JumpHeadroomBlocked
        }
        CharacterJumpOutcome::ArcBlocked => NativeCollisionNavigationEdgeOutcome::JumpArcBlocked,
    }
}

fn native_edge_outcome(outcome: CharacterEdgeOutcome) -> NativeCollisionNavigationEdgeOutcome {
    match outcome {
        CharacterEdgeOutcome::Traversable => NativeCollisionNavigationEdgeOutcome::Traversable,
        CharacterEdgeOutcome::NoHorizontalMove => NativeCollisionNavigationEdgeOutcome::NotNeighbor,
        CharacterEdgeOutcome::RiseOverStep => NativeCollisionNavigationEdgeOutcome::RiseOverStep,
        CharacterEdgeOutcome::DropOverMaximum => {
            NativeCollisionNavigationEdgeOutcome::DropOverMaximum
        }
        CharacterEdgeOutcome::StartOverlap => NativeCollisionNavigationEdgeOutcome::StartOverlap,
        CharacterEdgeOutcome::EndOverlap => NativeCollisionNavigationEdgeOutcome::EndOverlap,
        CharacterEdgeOutcome::HorizontalSweepBlocked => {
            NativeCollisionNavigationEdgeOutcome::HorizontalSweepBlocked
        }
        CharacterEdgeOutcome::DescentBlocked => {
            NativeCollisionNavigationEdgeOutcome::DescentBlocked
        }
        CharacterEdgeOutcome::StepManeuverFailed => {
            NativeCollisionNavigationEdgeOutcome::StepManeuverFailed
        }
    }
}

impl RuntimeSpatialBridge {
    fn explain_collision_navigation_column(
        &mut self,
        request: &NativeCollisionNavigationColumnRequest,
    ) -> Result<NativeCollisionNavigationColumnResult, CsharpEngineServicesError> {
        let session = self.planar_session(request.session, request.grid_id)?;
        let published = session.published(request.grid_id).ok_or_else(unpublished)?;
        let key = published.cache.key();
        let grid = key.policy.grid()?;
        let mut samples = Vec::new();
        let (_, budget_exhausted) = sample_column(
            (&*session.scene).into(),
            grid,
            [key.world_min_y, key.world_max_y],
            &key.policy,
            request.x,
            request.z,
            Some(&mut samples),
        )
        .map_err(projection_error)?;
        let navigation_revision = session.navigation_revision;
        let rules = published.navigation.traversal();
        let samples: Box<[_]> = (samples.into_iter())
            .map(|sample| {
                if sample.outcome != NativeCollisionNavigationSampleOutcome::Support {
                    return native_sample(sample);
                }
                let own = Support {
                    cell: sample.cell,
                    height: sample.standing_y,
                    offset: sample.offset,
                };
                let at = published.aside(own).unwrap_or(own).position(grid);
                let cell = published.was(sample.cell);
                NativeCollisionNavigationSample {
                    allowed: rules.is_allowed(cell),
                    traversal_cost: rules.cost_for(cell),
                    stand: native_vec3(Vec3::new(at.x as f32, at.y as f32, at.z as f32)),
                    ..native_sample(sample)
                }
            })
            .collect();
        let result = NativeCollisionNavigationColumnResult {
            samples: samples.as_ptr(),
            samples_len: samples.len(),
            budget_exhausted,
            navigation_revision,
        };
        self.borrowed.hold(samples);
        Ok(result)
    }

    fn explain_collision_navigation_edge(
        &mut self,
        request: &NativeCollisionNavigationEdgeRequest,
    ) -> Result<NativeCollisionNavigationEdgeReadout, CsharpEngineServicesError> {
        let session = self.planar_session(request.session, request.grid_id)?;
        let published = session.published(request.grid_id).ok_or_else(unpublished)?;
        let key = published.cache.key();
        let grid = key.policy.grid()?;
        let world_y = [key.world_min_y, key.world_max_y];
        let support = |cell: VoxelCoord| {
            sample_column(
                (&*session.scene).into(),
                grid,
                world_y,
                &key.policy,
                cell.x,
                cell.z,
                None,
            )
            .map(|(supports, _)| supports.into_iter().find(|support| support.cell == cell))
        };
        let (from, to) = (nav_cell(request.from), nav_cell(request.to));
        let from_y = support(from).map_err(projection_error)?;
        let to_y = support(to).map_err(projection_error)?;
        let jump = |from_support, to_support| {
            jump_outcome(
                (&*session.scene).into(),
                grid,
                &key.policy,
                from_support,
                to_support,
            )
            .map(native_jump_outcome)
            .map_err(projection_error)
        };
        let outcome = match (from_y, to_y) {
            (None, _) => NativeCollisionNavigationEdgeOutcome::FromNotSupport,
            (_, None) => NativeCollisionNavigationEdgeOutcome::ToNotSupport,
            (Some(from_y), Some(to_y))
                if collision_navigation_neighbors(from, &key.policy).any(|cell| cell == to) =>
            {
                match edge_outcome((&*session.scene).into(), grid, &key.policy, from_y, to_y)
                    .map_err(projection_error)?
                {
                    CharacterEdgeOutcome::RiseOverStep if key.policy.jump.ledges => {
                        jump(from_y, to_y)?
                    }
                    walk => native_edge_outcome(walk),
                }
            }
            (Some(from_y), Some(to_y)) => {
                // A gap jump, and a drop or ledge jump of a body wider than a
                // cell, goes straight along X or Z, or diagonally with
                // diagonal neighbours, over columns with no support within
                // reach of the start's level.
                let (dx, dz) = (to.x - from.x, to.z - from.z);
                let distance = dx.abs().max(dz.abs());
                let reach = i64::from(key.policy.reach_cells());
                let straight = ((dx == 0) != (dz == 0)
                    || (key.policy.diagonal && dx.abs() == dz.abs()))
                    && (2..=key.policy.edge_cells()).contains(&distance)
                    && (to.y - from.y).abs() <= reach;
                let mut open = straight;
                for step in 1..distance {
                    if !open {
                        break;
                    }
                    let crossed = VoxelCoord::new(
                        from.x + dx.signum() * step,
                        from.y,
                        from.z + dz.signum() * step,
                    );
                    let (supports, _) = sample_column(
                        (&*session.scene).into(),
                        grid,
                        world_y,
                        &key.policy,
                        crossed.x,
                        crossed.z,
                        None,
                    )
                    .map_err(projection_error)?;
                    open = !supports
                        .iter()
                        .any(|support| (support.cell.y - from.y).abs() <= reach);
                }
                let step = f64::from(key.policy.character.surface.maximum_step_height);
                let rise = to_y.height - from_y.height;
                let by_ledge = distance <= key.policy.ledge_cells();
                let drop = if open && by_ledge && rise < -step {
                    Some(
                        edge_outcome((&*session.scene).into(), grid, &key.policy, from_y, to_y)
                            .map_err(projection_error)?,
                    )
                } else {
                    None
                };
                let across_gap = distance <= i64::from(key.policy.jump.gap_cells) + 1;
                let up_ledge = by_ledge && key.policy.jump.ledges && rise > step;
                if drop == Some(CharacterEdgeOutcome::Traversable) {
                    NativeCollisionNavigationEdgeOutcome::Traversable
                } else if open && (across_gap || up_ledge) {
                    jump(from_y, to_y)?
                } else if let Some(drop) = drop {
                    native_edge_outcome(drop)
                } else {
                    NativeCollisionNavigationEdgeOutcome::NotNeighbor
                }
            }
        };
        Ok(NativeCollisionNavigationEdgeReadout {
            outcome,
            admitted: published.admits(from, to),
            allowed: (published.navigation.traversal())
                .allows_step(published.was(from), published.was(to)),
            from_y: from_y.map_or(0.0, |support| support.height),
            to_y: to_y.map_or(0.0, |support| support.height),
            navigation_revision: session.navigation_revision,
        })
    }
}

pub(super) unsafe extern "C" fn explain_column(
    context: *mut c_void,
    request: *const NativeCollisionNavigationColumnRequest,
    result: *mut NativeCollisionNavigationColumnResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.explain_collision_navigation_column(&*request),
    )
}

pub(super) unsafe extern "C" fn explain_edge(
    context: *mut c_void,
    request: *const NativeCollisionNavigationEdgeRequest,
    readout: *mut NativeCollisionNavigationEdgeReadout,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        readout,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.explain_collision_navigation_edge(&*request),
    )
}

/// The configuration that reproduces the navigation the flat parameters
/// (cell size, step cells, agent radius and height, slope) used to describe,
/// on grid 7 with 16-cell chunks and a 4096-column budget.
#[cfg(test)]
pub(super) fn flat_config(
    cell_size: f64,
    max_step_cells: u32,
    agent_radius: f64,
    agent_height: f64,
    maximum_slope_degrees: f64,
) -> NativeCollisionNavigationConfig {
    let mut character = CharacterControllerConfig::default();
    character.shape.radius = agent_radius as f32;
    character.shape.standing_height = agent_height as f32;
    character.shape.crouched_height = ((agent_radius * 2.0 + agent_height) * 0.5) as f32;
    character.shape.contact_skin = COLLISION_NAVIGATION_CLEARANCE_EPSILON as f32;
    character.surface.maximum_step_height = (cell_size * f64::from(max_step_cells)) as f32;
    character.surface.maximum_slope_radians = maximum_slope_degrees.to_radians() as f32;
    let snap = (cell_size * 0.25).min(0.1) + COLLISION_NAVIGATION_EPSILON;
    NativeCollisionNavigationConfig {
        grid_id: 7,
        cell_size,
        chunk_size: 16,
        maximum_cells: 4096,
        maximum_drop: f64::from(character.surface.maximum_step_height),
        character: native_character_config(character),
        vertical_search_cells: max_step_cells,
        supports_per_column: 8,
        diagonal_neighbors: false,
        snap_above: snap,
        snap_below: snap,
        snap_across: 0.0,
        jump_ledges: false,
        jump_gap_cells: 0,
        jump_cost: 0,
        level_height: 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDTH: i64 = 32;

    /// Stepped terrain with a wall, around the boxes the tests publish.
    fn terrain() -> VoxelCollisionScene {
        let mut voxels = Vec::new();
        for x in -12..WIDTH + 24 {
            for z in -4..WIDTH + 4 {
                let height = 2 + ((x * 3 + z * 5).rem_euclid(11) / 3);
                let wall = (10..14).contains(&x) && (4..20).contains(&z);
                for y in 0..height + if wall { 4 } else { 0 } {
                    voxels.push([x, y, z]);
                }
            }
        }
        VoxelCollisionScene::from_solid_voxels(1.0, 16, voxels).unwrap()
    }

    fn request(
        session: NativeSpatialSessionHandle,
        min_x: f32,
    ) -> NativeCollisionNavigationReplaceRequest {
        NativeCollisionNavigationReplaceRequest {
            session,
            world_min: NativeVec3 {
                x: min_x,
                y: 0.0,
                z: 0.0,
            },
            world_max: NativeVec3 {
                x: min_x + WIDTH as f32,
                y: 12.0,
                z: WIDTH as f32,
            },
            config: flat_config(1.0, 1, 0.3, 1.6, 45.0),
            deferred: false,
        }
    }

    fn bridge_with(
        scene: Arc<VoxelCollisionScene>,
    ) -> (RuntimeSpatialBridge, NativeSpatialSessionHandle) {
        let mut bridge = RuntimeSpatialBridge::new();
        let session = bridge
            .create(NativeSpatialSessionConfig {
                collision_voxel_size: 1.0,
                collision_chunk_size: 16,
                voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
            })
            .unwrap();
        bridge.sessions.get_mut(&session.value).unwrap().scene = scene;
        (bridge, session)
    }

    /// What a publication installed, beyond revision numbers.
    fn published(
        bridge: &RuntimeSpatialBridge,
        session: NativeSpatialSessionHandle,
    ) -> (u64, usize, Vec<(VoxelCoord, u64)>) {
        let state = &bridge.sessions[&session.value];
        let navigation = state.grid(0).unwrap();
        let heights = navigation
            .vertical_mapping
            .as_ref()
            .unwrap()
            .stood_on()
            .map(|(cell, height, _)| (cell, height.to_bits()))
            .collect();
        (
            navigation.projection_hash(),
            navigation.projection.walkable_len(),
            heights,
        )
    }

    /// The same publication derived from scratch on a copy of the scene.
    fn from_scratch(
        bridge: &RuntimeSpatialBridge,
        session: NativeSpatialSessionHandle,
        request: NativeCollisionNavigationReplaceRequest,
    ) -> (u64, usize, Vec<(VoxelCoord, u64)>) {
        let scene = Arc::clone(&bridge.sessions[&session.value].scene);
        let (mut fresh, fresh_session) = bridge_with(scene);
        let receipt = fresh
            .replace_collision_navigation(&NativeCollisionNavigationReplaceRequest {
                session: fresh_session,
                ..request
            })
            .unwrap();
        assert_eq!(receipt.reused_column_count, 0);
        published(&fresh, fresh_session)
    }

    #[test]
    fn a_worker_derives_on_a_quarter_of_the_cores_and_a_call_on_all_of_them() {
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let worker = Lane::Worker(&cancel);
        assert_eq!(lane_threads(worker, 20), 5);
        assert_eq!(lane_threads(worker, 2), 1);
        assert_eq!(lane_threads(Lane::Call, 20), 20);

        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        let items: Vec<u32> = (0..4096).collect();
        let working = std::sync::atomic::AtomicUsize::new(0);
        let at_once = in_parallel(&items, worker, |_| {
            let others = working.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            std::thread::sleep(std::time::Duration::from_micros(20));
            working.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
            others + 1
        })
        .unwrap();
        let most = at_once.into_iter().max().unwrap();
        assert!(
            most <= lane_threads(worker, cores),
            "{most} threads on {cores} cores"
        );
    }

    #[test]
    fn what_one_box_has_beyond_another_is_each_column_once() {
        let of = |[min_x, max_x, min_z, max_z]: [i64; 4]| ColumnBounds {
            min_x,
            max_x,
            min_z,
            max_z,
        };
        let one = of([-3, 4, -2, 5]);
        for other in [
            [-3, 4, -2, 5],
            [-1, 6, -2, 5],
            [-5, 2, -4, 3],
            [-1, 1, 0, 1],
            [-9, 9, -9, 9],
            [-3, 4, 1, 9],
            [5, 8, -2, 5],
            [-9, -6, -2, 5],
            [-3, 4, 8, 9],
        ] {
            let other = of(other);
            let mut beyond: Vec<_> = one.beyond(other).collect();
            beyond.sort_unstable();
            let has_not = |column: &Column| !other.contains(*column);
            let expected: Vec<_> = one.columns().filter(has_not).collect();
            assert_eq!(beyond, expected, "{other:?}");
        }
    }

    #[test]
    fn a_shifted_box_derives_only_its_new_columns_and_matches_a_full_derivation() {
        let (mut bridge, session) = bridge_with(Arc::new(terrain()));
        let first = bridge
            .replace_collision_navigation(&request(session, 0.0))
            .unwrap();
        assert_eq!(
            (first.derived_column_count, first.reused_column_count),
            ((WIDTH * WIDTH) as u64, 0)
        );
        let shifted = request(session, 6.0);
        let receipt = bridge.replace_collision_navigation(&shifted).unwrap();
        assert_eq!(
            (receipt.derived_column_count, receipt.reused_column_count),
            ((6 * WIDTH) as u64, ((WIDTH - 6) * WIDTH) as u64)
        );
        assert_eq!(
            published(&bridge, session),
            from_scratch(&bridge, session, shifted)
        );

        // Another policy or vertical range derives everything again.
        let mut taller = shifted;
        taller.world_max.y = 13.0;
        let receipt = bridge.replace_collision_navigation(&taller).unwrap();
        assert_eq!(receipt.reused_column_count, 0);
    }

    #[test]
    fn a_region_reads_its_corners_in_either_order_and_policy_signs_are_not_refused() {
        let (mut bridge, session) = bridge_with(Arc::new(terrain()));
        let ordered = request(session, 0.0);
        bridge.replace_collision_navigation(&ordered).unwrap();
        let installed = published(&bridge, session);
        assert!(installed.1 > 0);
        let reversed = NativeCollisionNavigationReplaceRequest {
            world_min: ordered.world_max,
            world_max: ordered.world_min,
            ..ordered
        };
        assert_eq!(from_scratch(&bridge, session, reversed), installed);
        // The same box under the same policy reuses every column.
        let receipt = bridge.replace_collision_navigation(&reversed).unwrap();
        assert_eq!(receipt.derived_column_count, 0);

        // A zero budget is refused by the budget itself.
        let mut no_budget = ordered;
        no_budget.config.maximum_cells = 0;
        let error = bridge.replace_collision_navigation(&no_budget).unwrap_err();
        assert_eq!(error.code(), "CSHARP_COLLISION_NAVIGATION_BUDGET");

        // No supports per column samples nothing.
        let mut no_supports = ordered;
        no_supports.config.supports_per_column = 0;
        let receipt = bridge.replace_collision_navigation(&no_supports).unwrap();
        assert_eq!(receipt.walkable_cell_count, 0);

        // A negative drop or snap allows no drop or snap; non-finite stays refused.
        let mut negative = ordered;
        negative.config.maximum_drop = -1.0;
        negative.config.snap_above = -1.0;
        negative.config.snap_below = -1.0;
        negative.config.snap_across = -1.0;
        let receipt = bridge.replace_collision_navigation(&negative).unwrap();
        assert_eq!(receipt.walkable_cell_count as usize, installed.1);
        negative.config.snap_across = f64::NAN;
        let error = bridge.replace_collision_navigation(&negative).unwrap_err();
        assert_eq!(error.code(), "CSHARP_COLLISION_NAVIGATION_CONFIG");

        // Nothing across: not even the cell a point lies in.
        let mut own = ordered;
        for (across, held) in [(0.0, true), (-1.0, false)] {
            own.config.snap_across = across;
            bridge.replace_collision_navigation(&own).unwrap();
            let grid = bridge.sessions[&session.value].grid(0).unwrap();
            let cell = grid.projection.walkable_cells().next().unwrap();
            let found = grid.world_cell(grid.cell_center(cell));
            assert_eq!(found == cell, held, "{across}");
        }
    }

    #[test]
    fn a_voxel_edit_rederives_only_the_columns_near_it() {
        let (mut bridge, session) = bridge_with(Arc::new(terrain()));
        let publish = request(session, 0.0);
        bridge.replace_collision_navigation(&publish).unwrap();
        let edits = [NativeVoxelEdit {
            state: 1,
            kind: NativeVoxelEditKind::Set,
            address: NativeVoxelAddress { x: 20, y: 9, z: 20 },
            material_slot: 1,
        }];
        let voxel = crate::voxel::api(&mut bridge);
        let mut edited = NativeVoxelEditReceipt::default();
        let mut refusal = crate::operation_diagnostics::empty_receipt();
        let status = unsafe {
            (voxel.apply_edits)(
                voxel.context,
                &NativeVoxelEditTransaction {
                    session,
                    edits: edits.as_ptr(),
                    edits_len: edits.len(),
                    ..Default::default()
                },
                &mut edited,
                &mut refusal,
            )
        };
        assert_eq!(
            status,
            ABI_OK,
            "{:?}",
            crate::operation_diagnostics::receipt_codes(&refusal)
        );
        let receipt = bridge.replace_collision_navigation(&publish).unwrap();
        assert!(
            (1..=25).contains(&receipt.derived_column_count),
            "derived {} columns",
            receipt.derived_column_count
        );
        assert_eq!(
            published(&bridge, session),
            from_scratch(&bridge, session, publish)
        );
    }

    fn clear_voxel(
        bridge: &mut RuntimeSpatialBridge,
        session: NativeSpatialSessionHandle,
        at: [i64; 3],
    ) {
        let edits = [NativeVoxelEdit {
            state: 0,
            kind: NativeVoxelEditKind::Clear,
            address: NativeVoxelAddress {
                x: at[0],
                y: at[1],
                z: at[2],
            },
            material_slot: 0,
        }];
        let voxel = crate::voxel::api(bridge);
        let mut edited = NativeVoxelEditReceipt::default();
        let mut refusal = crate::operation_diagnostics::empty_receipt();
        let status = unsafe {
            (voxel.apply_edits)(
                voxel.context,
                &NativeVoxelEditTransaction {
                    session,
                    edits: edits.as_ptr(),
                    edits_len: edits.len(),
                    ..Default::default()
                },
                &mut edited,
                &mut refusal,
            )
        };
        assert_eq!(status, ABI_OK);
    }

    #[test]
    fn successive_publications_update_the_installed_navigation_in_place() {
        let (mut bridge, session) = bridge_with(Arc::new(terrain()));
        let all = (WIDTH * WIDTH) as u64;
        let at = |min_x| request(session, min_x);
        bridge.replace_collision_navigation(&at(0.0)).unwrap();
        // Nothing changed: nothing is derived.
        let receipt = bridge.replace_collision_navigation(&at(0.0)).unwrap();
        assert_eq!(
            (receipt.derived_column_count, receipt.reused_column_count),
            (0, all)
        );
        assert_eq!(
            published(&bridge, session),
            from_scratch(&bridge, session, at(0.0))
        );
        bridge.replace_collision_navigation(&at(4.0)).unwrap();
        assert_eq!(
            published(&bridge, session),
            from_scratch(&bridge, session, at(4.0))
        );
        clear_voxel(&mut bridge, session, [12, 4, 10]);
        clear_voxel(&mut bridge, session, [25, 3, 25]);
        let receipt = bridge.replace_collision_navigation(&at(4.0)).unwrap();
        assert!((1..=50).contains(&receipt.derived_column_count));
        assert_eq!(
            published(&bridge, session),
            from_scratch(&bridge, session, at(4.0))
        );
        let receipt = bridge.replace_collision_navigation(&at(0.0)).unwrap();
        assert_eq!(receipt.derived_column_count, (4 * WIDTH) as u64);
        assert_eq!(
            published(&bridge, session),
            from_scratch(&bridge, session, at(0.0))
        );
    }

    #[test]
    fn a_whole_cell_rebase_keeps_every_column() {
        let (mut bridge, session) = bridge_with(Arc::new(terrain()));
        let mut beside = request(session, 0.0);
        beside.config.grid_id = 8;
        bridge.replace_collision_navigation(&beside).unwrap();
        bridge
            .replace_collision_navigation(&request(session, 0.0))
            .unwrap();
        let world_origin = crate::world_origin::api(&mut bridge);
        let mut prepared = NativeWorldOriginPreparedHandle::default();
        let prepare = NativeWorldOriginPrepareRequest {
            session,
            target_cell_x: 8,
            target_cell_y: 0,
            target_cell_z: 0,
            entities: std::ptr::null(),
            entities_len: 0,
            exclude_outside_envelope: false,
        };
        assert_eq!(
            unsafe {
                (world_origin.prepare)(
                    world_origin.context,
                    &prepare,
                    &mut prepared,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        let mut committed = NativeWorldOriginCommitReceipt::default();
        assert_eq!(
            unsafe {
                (world_origin.commit)(
                    world_origin.context,
                    NativeWorldOriginCommitRequest { prepared },
                    &mut committed,
                    std::ptr::null_mut(),
                )
            },
            ABI_OK
        );
        // The same world box, now 8 units lower in local coordinates.
        let moved = request(session, -8.0);
        let receipt = bridge.replace_collision_navigation(&moved).unwrap();
        assert_eq!(
            (receipt.derived_column_count, receipt.reused_column_count),
            (0, (WIDTH * WIDTH) as u64)
        );
        assert_eq!(
            published(&bridge, session),
            from_scratch(&bridge, session, moved)
        );
        // The grid beside it moved with it.
        beside.world_min.x -= 8.0;
        beside.world_max.x -= 8.0;
        let receipt = bridge.replace_collision_navigation(&beside).unwrap();
        assert_eq!(receipt.derived_column_count, 0);
    }

    #[test]
    fn a_change_the_cache_did_not_record_derives_everything() {
        let (mut bridge, session) = bridge_with(Arc::new(terrain()));
        let publish = request(session, 0.0);
        bridge.replace_collision_navigation(&publish).unwrap();
        Arc::make_mut(&mut bridge.sessions.get_mut(&session.value).unwrap().scene)
            .set_noncollidable_materials(BTreeSet::from([1]));
        let receipt = bridge.replace_collision_navigation(&publish).unwrap();
        assert_eq!(receipt.reused_column_count, 0);
        assert_eq!(
            published(&bridge, session),
            from_scratch(&bridge, session, publish)
        );
    }

    /// Solid rock with two rooms carved one above the other and a stair
    /// between them: every floor lies below solid, not below air (#9024).
    #[test]
    fn an_enclosed_volume_finds_every_floor_beneath_its_rock() {
        let air = |x: i64, y: i64, z: i64| {
            let room = (1..15).contains(&x) && (1..7).contains(&z);
            let lower = room && z >= 3 && (3..6).contains(&y);
            let upper = room && (9..12).contains(&y);
            // One cell down per column from the upper floor at x = 7 to the
            // lower floor's height at x = 13, beside the lower room.
            let stair = (8..14).contains(&x) && (1..3).contains(&z) && (16 - x..12).contains(&y);
            lower || upper || stair
        };
        let mut voxels = Vec::new();
        for x in 0..16 {
            for y in 0..20 {
                for z in 0..8 {
                    if !air(x, y, z) {
                        voxels.push([x, y, z]);
                    }
                }
            }
        }
        let (mut bridge, session) = bridge_with(Arc::new(
            VoxelCollisionScene::from_solid_voxels(1.0, 16, voxels).unwrap(),
        ));
        let mut publish = request(session, 0.0);
        publish.world_max = NativeVec3 {
            x: 16.0,
            y: 20.0,
            z: 8.0,
        };
        bridge.replace_collision_navigation(&publish).unwrap();
        let (_, _, heights) = published(&bridge, session);
        let column = |x, z| {
            heights
                .iter()
                .filter(|(cell, _)| (cell.x, cell.z) == (x, z))
                .map(|(_, height)| f64::from_bits(*height))
                .collect::<Vec<_>>()
        };
        // The rock cap and both floors; a stair column has its own step.
        assert_eq!(column(4, 4), [3.0, 9.0, 20.0]);
        assert_eq!(column(10, 1), [6.0, 20.0]);
        let state = &bridge.sessions[&session.value];
        let navigation = state.grid(0).unwrap();
        let (step, path) = evaluate_navigation_step_facts(
            state,
            navigation,
            NativeNavigationStepRequest {
                session,
                from: NativeVec3 {
                    x: 3.5,
                    y: 9.0,
                    z: 4.5,
                },
                target: NativeVec3 {
                    x: 3.5,
                    y: 3.0,
                    z: 4.5,
                },
                max_step_units: 1.0,
                max_visited: 4096,
                grid_id: 0,
                ..Default::default()
            },
        );
        assert_eq!(step.outcome, NativeNavigationPathOutcome::Reached);
        // Down the stair, not through the rock between the rooms.
        assert!(path.iter().any(|cell| cell.z < 3), "{path:?}");
    }

    /// Publishes `config` over `[min, max]` on a fresh session of `scene`.
    fn publish_over(
        scene: VoxelCollisionScene,
        config: NativeCollisionNavigationConfig,
        min: [f32; 3],
        max: [f32; 3],
    ) -> (RuntimeSpatialBridge, NativeSpatialSessionHandle) {
        let (mut bridge, session) = bridge_with(Arc::new(scene));
        let vec = |[x, y, z]: [f32; 3]| NativeVec3 { x, y, z };
        bridge
            .replace_collision_navigation(&NativeCollisionNavigationReplaceRequest {
                session,
                world_min: vec(min),
                world_max: vec(max),
                config,
                deferred: false,
            })
            .unwrap();
        (bridge, session)
    }

    fn edge(
        bridge: &mut RuntimeSpatialBridge,
        session: NativeSpatialSessionHandle,
        from: [i64; 3],
        to: [i64; 3],
    ) -> (NativeCollisionNavigationEdgeOutcome, bool) {
        let cell = |[x, y, z]: [i64; 3]| NativePlanarNavCell { x, y, z };
        let readout = bridge
            .explain_collision_navigation_edge(&NativeCollisionNavigationEdgeRequest {
                session,
                from: cell(from),
                to: cell(to),
                grid_id: 0,
            })
            .unwrap();
        (readout.outcome, readout.admitted)
    }

    fn column(
        bridge: &mut RuntimeSpatialBridge,
        session: NativeSpatialSessionHandle,
        x: i64,
        z: i64,
    ) -> (Vec<NativeCollisionNavigationSample>, bool) {
        let result = bridge
            .explain_collision_navigation_column(&NativeCollisionNavigationColumnRequest {
                session,
                x,
                z,
                grid_id: 0,
            })
            .unwrap();
        let samples =
            unsafe { std::slice::from_raw_parts(result.samples, result.samples_len) }.to_vec();
        (samples, result.budget_exhausted)
    }

    /// A floor 0.1 m thick and 26 by 13 m across, under a wall across it at
    /// z = 6 with gaps between the X ranges given, in tenths of a metre.
    fn gapped_wall(gaps: &[(i64, i64)]) -> VoxelCollisionScene {
        let mut voxels = Vec::new();
        for x in 0..260 {
            for z in 0..130 {
                voxels.push([x, 0, z]);
            }
            if gaps.iter().any(|&(from, to)| (from..to).contains(&x)) {
                continue;
            }
            for z in 60..64 {
                for y in 1..40 {
                    voxels.push([x, y, z]);
                }
            }
        }
        VoxelCollisionScene::from_solid_voxels(0.1, 16, voxels).unwrap()
    }

    /// Publishes an agent on 1 m cells over the gapped wall.
    fn publish_agent(
        bridge: &mut RuntimeSpatialBridge,
        session: NativeSpatialSessionHandle,
        grid_id: u64,
        radius: f64,
        height: f64,
    ) -> NativeCollisionNavigationReplaceReceipt {
        let vec = |x, y, z| NativeVec3 { x, y, z };
        let mut config = flat_config(1.0, 1, radius, height, 45.0);
        config.grid_id = grid_id;
        bridge
            .replace_collision_navigation(&NativeCollisionNavigationReplaceRequest {
                session,
                world_min: vec(0.0, 0.0, 0.0),
                world_max: vec(26.0, 5.0, 13.0),
                config,
                deferred: false,
            })
            .unwrap()
    }

    /// The columns a step from one side of the wall to the other crosses it
    /// at, on `grid_id`.
    fn crossing(
        bridge: &mut RuntimeSpatialBridge,
        session: NativeSpatialSessionHandle,
        grid_id: u64,
        x: f32,
    ) -> Option<Vec<i64>> {
        let at = |z| NativeVec3 { x, y: 0.1, z };
        let result = bridge
            .evaluate_navigation(NativeNavigationStepRequest {
                session,
                from: at(2.5),
                target: at(10.5),
                max_step_units: 1000.0,
                max_visited: 4096,
                grid_id,
                ..Default::default()
            })
            .unwrap();
        if result.outcome != NativeNavigationPathOutcome::Reached {
            return None;
        }
        let path = unsafe { std::slice::from_raw_parts(result.path, result.path_len) };
        Some(
            path.iter()
                .filter(|cell| cell.z == 6)
                .map(|cell| cell.x)
                .collect(),
        )
    }

    /// Gaps of 0.8, 1.4 and 2.5 m, each centred near a column.
    const GAPS: [(i64, i64); 3] = [(31, 39), (98, 112), (173, 198)];
    /// Agents that fit the first, second and third of them, on grids 1 to 3.
    const AGENTS: [(u64, f64, f64); 3] = [(1, 0.3, 1.6), (2, 0.6, 2.4), (3, 1.0, 3.2)];

    fn three_agents() -> (RuntimeSpatialBridge, NativeSpatialSessionHandle) {
        let (mut bridge, session) = bridge_with(Arc::new(gapped_wall(&GAPS)));
        for (grid, radius, height) in AGENTS {
            publish_agent(&mut bridge, session, grid, radius, height);
        }
        (bridge, session)
    }

    fn grids(
        bridge: &mut RuntimeSpatialBridge,
        session: NativeSpatialSessionHandle,
    ) -> Vec<NativeNavigationGridInfo> {
        let result = bridge
            .read_navigation_grids(NativeNavigationGridsRequest { session })
            .unwrap();
        unsafe { std::slice::from_raw_parts(result.grids, result.grids_len) }.to_vec()
    }

    #[test]
    fn each_agent_routes_through_only_the_gaps_it_fits() {
        let (mut bridge, session) = three_agents();
        // From in front of the narrowest gap, each agent crosses at the
        // nearest one it fits.
        for (grid, column) in [(1, 3), (2, 10), (3, 18)] {
            assert_eq!(
                crossing(&mut bridge, session, grid, 3.5),
                Some(vec![column]),
                "grid {grid}"
            );
        }
        // Nothing is wide enough for the widest agent anywhere else.
        assert_eq!(crossing(&mut bridge, session, 3, 10.5), Some(vec![18]));
    }

    /// A wide body on coarse cells beside a narrow one on fine cells, as a
    /// large creature beside a player-sized one: through a passage only the
    /// narrow one fits, it routes, and the wide one, published last, has no
    /// route instead of coarsening the narrow one's.
    #[test]
    fn a_wide_grid_beside_a_narrow_one_leaves_its_passage_open() {
        let (mut bridge, session) = bridge_with(Arc::new(gapped_wall(&[GAPS[0]])));
        publish_agent(&mut bridge, session, 1, 0.3, 1.6);
        let mut wide = flat_config(2.0, 1, 1.0, 3.2, 45.0);
        wide.grid_id = 2;
        let vec = |x, y, z| NativeVec3 { x, y, z };
        bridge
            .replace_collision_navigation(&NativeCollisionNavigationReplaceRequest {
                session,
                world_min: vec(0.0, 0.0, 0.0),
                world_max: vec(26.0, 5.0, 13.0),
                config: wide,
                deferred: false,
            })
            .unwrap();
        let held: Vec<_> = grids(&mut bridge, session)
            .iter()
            .map(|info| (info.grid_id, info.cell_size, info.agent_radius))
            .collect();
        assert_eq!(held, [(1, 1.0, 0.3), (2, 2.0, 1.0)]);

        assert_eq!(crossing(&mut bridge, session, 1, 3.5), Some(vec![3]));
        let at = |z| NativeVec3 { x: 3.5, y: 0.1, z };
        let wide_step = bridge
            .evaluate_navigation(NativeNavigationStepRequest {
                session,
                from: at(2.5),
                target: at(10.5),
                max_step_units: 1000.0,
                max_visited: 4096,
                grid_id: 2,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(wide_step.outcome, NativeNavigationPathOutcome::NoPath);
    }

    #[test]
    fn replacing_or_clearing_one_grid_leaves_the_others_answering() {
        let (mut bridge, session) = three_agents();
        let hashes = |infos: &[NativeNavigationGridInfo]| {
            infos
                .iter()
                .map(|info| info.projection_hash)
                .collect::<Vec<_>>()
        };
        let before = grids(&mut bridge, session);
        assert_eq!(
            before
                .iter()
                .map(|info| (info.grid_id, info.latest))
                .collect::<Vec<_>>(),
            [(1, false), (2, false), (3, true)]
        );
        assert_eq!(before[2].agent_radius, 1.0);
        assert_eq!(before[2].agent_height, 3.2);
        assert_eq!(before[2].cell_size, 1.0);
        assert_eq!((before[2].max_x, before[2].max_z), (25, 12));

        // Publishing a grid again replaces that grid alone, from its own
        // columns, and makes it the one a request naming no grid reads.
        let receipt = publish_agent(&mut bridge, session, 2, 0.6, 2.4);
        assert_eq!(receipt.derived_column_count, 0);
        let after = grids(&mut bridge, session);
        assert_eq!(hashes(&after), hashes(&before));
        assert!(after[1].latest);
        assert_eq!(crossing(&mut bridge, session, 0, 3.5), Some(vec![10]));
        assert_eq!(crossing(&mut bridge, session, 1, 3.5), Some(vec![3]));
        assert_eq!(crossing(&mut bridge, session, 3, 3.5), Some(vec![18]));

        // A grid the session does not hold answers as no navigation does.
        assert_eq!(crossing(&mut bridge, session, 9, 3.5), None);

        let clear = |bridge: &mut RuntimeSpatialBridge, grid_id| {
            bridge
                .clear_navigation(NativeNavigationClearRequest { session, grid_id })
                .unwrap()
        };
        clear(&mut bridge, 1);
        assert_eq!(crossing(&mut bridge, session, 1, 3.5), None);
        assert_eq!(crossing(&mut bridge, session, 3, 3.5), Some(vec![18]));
        assert_eq!(crossing(&mut bridge, session, 0, 3.5), Some(vec![10]));

        // Clearing the latest leaves the highest grid in its place.
        clear(&mut bridge, 2);
        assert_eq!(crossing(&mut bridge, session, 0, 3.5), Some(vec![18]));
        let left = grids(&mut bridge, session);
        assert_eq!(left.len(), 1);
        assert!(left[0].latest);

        // Clearing the only grid leaves nothing that answers, and nothing the
        // next publication derives from.
        clear(&mut bridge, 3);
        assert_eq!(crossing(&mut bridge, session, 0, 3.5), None);
        assert!(grids(&mut bridge, session).is_empty());
        let anew = publish_agent(&mut bridge, session, 3, 1.0, 3.2);
        assert!(anew.derived_column_count > 0);

        publish_agent(&mut bridge, session, 1, 0.3, 1.6);
        clear(&mut bridge, 0);
        assert!(grids(&mut bridge, session).is_empty());
    }

    /// Grids of a product's own cells stand beside the others, each replaced
    /// by the next under its own id.
    #[test]
    fn host_navigation_replaces_only_its_own_grid() {
        let (mut bridge, session) = three_agents();
        let lay = |bridge: &mut RuntimeSpatialBridge, grid_id, length| {
            let cells: Vec<_> = (0..length)
                .map(|x| NativePlanarNavCell { x, y: 0, z: 0 })
                .collect();
            bridge
                .replace_navigation(&NativeNavigationReplaceRequest {
                    session,
                    config: NativePlanarNavConfig {
                        grid_id,
                        cell_size: 16.0,
                        chunk_size: 16,
                        max_step_cells: 1,
                        steps: NativeNavigationSteps::Straight,
                    },
                    cells: cells.as_ptr(),
                    cells_len: cells.len(),
                    edges: std::ptr::null(),
                    edges_len: 0,
                })
                .unwrap()
        };
        let held = |bridge: &mut RuntimeSpatialBridge| {
            let held = grids(bridge, session).into_iter();
            held.map(|grid| {
                (
                    grid.grid_id,
                    grid.kind,
                    grid.walkable_cell_count,
                    grid.latest,
                )
            })
            .collect::<Vec<_>>()
        };
        let agents = held(&mut bridge);
        lay(&mut bridge, 5, 3);
        lay(&mut bridge, 6, 4);
        lay(&mut bridge, 5, 2);
        let host = NativeNavigationProjectionKind::HostWalkableCells;
        let stands = held(&mut bridge);
        assert_eq!(
            stands[..3],
            agents
                .iter()
                .map(|&(id, kind, cells, _)| (id, kind, cells, false))
                .collect::<Vec<_>>()
        );
        assert_eq!(stands[3..], [(5, host, 2, true), (6, host, 4, false)]);
        for (grid, column) in [(1, 3), (2, 10), (3, 18)] {
            assert_eq!(
                crossing(&mut bridge, session, grid, 3.5),
                Some(vec![column])
            );
        }

        // Over a collision-derived grid's id, it takes that one's place, and
        // the other way about.
        lay(&mut bridge, 1, 1);
        assert_eq!(held(&mut bridge)[0], (1, host, 1, true));
        publish_agent(&mut bridge, session, 5, 0.3, 1.6);
        let stands = held(&mut bridge);
        assert_eq!(stands.len(), 5);
        assert_eq!(
            stands[3].1,
            NativeNavigationProjectionKind::CollisionDerived
        );
    }

    /// Cells twice as wide as a bridge is high keep the floor under it on
    /// levels lower than they are wide, and lose it on cubic ones.
    #[test]
    fn a_wide_cell_keeps_the_floor_under_a_bridge_on_low_levels() {
        // Ground at 0 m, and a deck from 4 to 5 m over all of it but one row
        // of cells.
        let ground = (0..32).flat_map(|x| (0..24).map(move |z| [x, -1, z]));
        let deck = (0..32).flat_map(|x| (0..16).map(move |z| [x, 4, z]));
        let scene = VoxelCollisionScene::from_solid_voxels(1.0, 16, ground.chain(deck)).unwrap();
        let (mut bridge, session) = bridge_with(Arc::new(scene));
        for (level_height, floors) in [(0.0, 12), (2.0, 20)] {
            let mut config = flat_config(8.0, 1, 0.3, 1.6, 45.0);
            config.character.surface.maximum_step_height = 0.5;
            config.maximum_drop = 0.5;
            config.level_height = level_height;
            let receipt = bridge
                .replace_collision_navigation(&NativeCollisionNavigationReplaceRequest {
                    session,
                    world_min: NativeVec3::default(),
                    world_max: NativeVec3 {
                        x: 32.0,
                        y: 20.0,
                        z: 24.0,
                    },
                    config,
                    deferred: false,
                })
                .unwrap();
            assert_eq!(receipt.walkable_cell_count, floors, "{level_height}");
        }
        // The deck is level 2, the floor under it level 0, and no step leads
        // between them.
        let mut route = |from: [f32; 3], target: [f32; 3]| {
            let at = |[x, y, z]: [f32; 3]| NativeVec3 { x, y, z };
            let result = bridge
                .evaluate_navigation(NativeNavigationStepRequest {
                    session,
                    from: at(from),
                    target: at(target),
                    max_step_units: 1000.0,
                    max_visited: 100,
                    ..Default::default()
                })
                .unwrap();
            let path = unsafe { std::slice::from_raw_parts(result.path, result.path_len) };
            (
                result.outcome,
                path.iter().map(|cell| cell.y).collect::<Vec<_>>(),
            )
        };
        let reached = NativeNavigationPathOutcome::Reached;
        assert_eq!(
            route([4.0, 0.0, 4.0], [4.0, 0.0, 20.0]),
            (reached, vec![0; 3])
        );
        assert_eq!(
            route([4.0, 5.0, 4.0], [28.0, 5.0, 4.0]),
            (reached, vec![2; 4])
        );
        assert_eq!(
            route([4.0, 5.0, 4.0], [4.0, 0.0, 4.0]).0,
            NativeNavigationPathOutcome::NoPath
        );
    }

    /// Every grid a change reaches derives it, the ones standing beside the
    /// latest included, and a wide agent's reach is its own.
    #[test]
    fn a_change_reaches_every_grid_as_far_as_its_agent_does() {
        let (mut bridge, session) = three_agents();
        // Wide enough that one cell around a change would not reach it.
        let widest = (4, 2.0, 4.4);
        publish_agent(&mut bridge, session, widest.0, widest.1, widest.2);
        // At the widest agent's waist, where its capsule reaches furthest.
        let edits = [NativeVoxelEdit {
            state: 1,
            kind: NativeVoxelEditKind::Set,
            address: NativeVoxelAddress {
                x: 105,
                y: 22,
                z: 30,
            },
            material_slot: 1,
        }];
        let voxel = crate::voxel::api(&mut bridge);
        let mut edited = NativeVoxelEditReceipt::default();
        let mut refusal = crate::operation_diagnostics::empty_receipt();
        assert_eq!(
            unsafe {
                (voxel.apply_edits)(
                    voxel.context,
                    &NativeVoxelEditTransaction {
                        session,
                        edits: edits.as_ptr(),
                        edits_len: edits.len(),
                        ..Default::default()
                    },
                    &mut edited,
                    &mut refusal,
                )
            },
            ABI_OK
        );
        for (grid, radius, height) in AGENTS.into_iter().chain([widest]) {
            let receipt = publish_agent(&mut bridge, session, grid, radius, height);
            assert!(
                receipt.derived_column_count > 0 && receipt.reused_column_count > 0,
                "grid {grid} derived {} and reused {}",
                receipt.derived_column_count,
                receipt.reused_column_count
            );
            let (mut fresh, fresh_session) =
                bridge_with(Arc::clone(&bridge.sessions[&session.value].scene));
            publish_agent(&mut fresh, fresh_session, grid, radius, height);
            assert_eq!(
                published(&bridge, session),
                published(&fresh, fresh_session),
                "grid {grid}"
            );
        }
    }

    /// What several agents cost against one, over the box #10597 measured.
    /// `cargo test --release -p csharp-engine-services --lib measure_ -- --ignored --nocapture`.
    #[test]
    #[ignore = "timing measurement"]
    fn measure_several_agent_grids() {
        let mut voxels = Vec::new();
        for x in -8..96 {
            for z in -8..72 {
                let wave = ((x as f64 * 0.21).sin() + (z as f64 * 0.17).cos()) * 7.5;
                for y in 0..(16.0 + wave).round() as i64 {
                    voxels.push([x, y, z]);
                }
            }
        }
        let scene = Arc::new(VoxelCollisionScene::from_solid_voxels(1.0, 16, voxels).unwrap());
        let publish = |bridge: &mut RuntimeSpatialBridge,
                       session,
                       (grid, radius, height): (u64, f64, f64),
                       min_x: f32| {
            let vec = |x, y, z| NativeVec3 { x, y, z };
            let mut config = flat_config(1.0, 1, radius, height, 45.0);
            config.grid_id = grid;
            let started = Instant::now();
            let receipt = bridge
                .replace_collision_navigation(&NativeCollisionNavigationReplaceRequest {
                    session,
                    world_min: vec(min_x, 0.0, 0.0),
                    world_max: vec(min_x + 64.0, 48.0, 64.0),
                    config,
                    deferred: false,
                })
                .unwrap();
            (started.elapsed(), receipt)
        };
        for agent in AGENTS {
            let (mut bridge, session) = bridge_with(Arc::clone(&scene));
            let (first, receipt) = publish(&mut bridge, session, agent, 0.0);
            println!(
                "one grid r={}: {first:?}, {} cells",
                agent.1, receipt.walkable_cell_count
            );
        }
        let (mut bridge, session) = bridge_with(Arc::clone(&scene));
        for (label, min_x) in [
            ("all three", 0.0),
            ("again, unmoved", 0.0),
            ("moved 12 m", 12.0),
        ] {
            let started = Instant::now();
            let mut derived = 0;
            let mut reused = 0;
            for agent in AGENTS {
                let (_, receipt) = publish(&mut bridge, session, agent, min_x);
                derived += receipt.derived_column_count;
                reused += receipt.reused_column_count;
            }
            println!(
                "{label}: {:?}, derived {derived}, reused {reused}",
                started.elapsed()
            );
        }
    }

    /// A floor of 1 m voxels at height 1 rising by one block at x = 4, under a
    /// ceiling at height 4: three cells of headroom below the riser.
    fn riser() -> VoxelCollisionScene {
        let mut voxels = Vec::new();
        for x in 0..8 {
            for z in 0..4 {
                for y in 0..if x >= 4 { 2 } else { 1 } {
                    voxels.push([x, y, z]);
                }
                voxels.push([x, 4, z]);
            }
        }
        VoxelCollisionScene::from_solid_voxels(1.0, 16, voxels).unwrap()
    }

    #[test]
    fn a_riser_of_exactly_the_step_height_is_an_edge_both_ways() {
        // A 1 m step, and steps whose full lift would reach the ceiling.
        for (step_cells, radius, height) in [(1, 0.3, 1.6), (2, 0.3, 1.6), (3, 0.2, 1.5)] {
            let config = flat_config(1.0, step_cells, radius, height, 45.0);
            let (mut bridge, session) =
                publish_over(riser(), config, [0.0, 0.0, 0.0], [8.0, 4.0, 4.0]);
            let traversable = (NativeCollisionNavigationEdgeOutcome::Traversable, true);
            assert_eq!(
                edge(&mut bridge, session, [3, 1, 2], [4, 2, 2]),
                traversable
            );
            assert_eq!(
                edge(&mut bridge, session, [4, 2, 2], [3, 1, 2]),
                traversable
            );
        }
        // A deeper search finds more candidates but climbs no higher.
        let mut config = flat_config(1.0, 1, 0.3, 1.6, 45.0);
        config.vertical_search_cells = 3;
        let (mut bridge, session) = publish_over(riser(), config, [0.0, 0.0, 0.0], [8.0, 4.0, 4.0]);
        assert_eq!(
            edge(&mut bridge, session, [3, 1, 2], [4, 2, 2]),
            (NativeCollisionNavigationEdgeOutcome::Traversable, true)
        );
        // Higher than the step is refused, and says why: beyond the search it
        // is no neighbour; within it, the rise is over the step.
        let mut config = flat_config(0.5, 1, 0.2, 1.5, 45.0);
        let (mut bridge, session) = publish_over(riser(), config, [0.0, 0.0, 0.0], [8.0, 4.0, 4.0]);
        assert_eq!(
            edge(&mut bridge, session, [7, 2, 4], [8, 4, 4]),
            (NativeCollisionNavigationEdgeOutcome::NotNeighbor, false)
        );
        config.vertical_search_cells = 2;
        let (mut bridge, session) = publish_over(riser(), config, [0.0, 0.0, 0.0], [8.0, 4.0, 4.0]);
        assert_eq!(
            edge(&mut bridge, session, [7, 2, 4], [8, 4, 4]),
            (NativeCollisionNavigationEdgeOutcome::RiseOverStep, false)
        );
    }

    #[test]
    fn a_drop_is_a_one_way_edge_within_the_maximum_drop() {
        // A ledge three blocks above the floor beside it.
        let mut voxels = Vec::new();
        for x in 0..8 {
            for z in 0..4 {
                for y in 0..if x < 4 { 4 } else { 1 } {
                    voxels.push([x, y, z]);
                }
            }
        }
        let scene = || VoxelCollisionScene::from_solid_voxels(1.0, 16, voxels.clone()).unwrap();
        let mut config = flat_config(1.0, 1, 0.3, 1.6, 45.0);
        let (mut bridge, session) = publish_over(scene(), config, [0.0, 0.0, 0.0], [8.0, 8.0, 4.0]);
        assert_eq!(
            edge(&mut bridge, session, [3, 4, 2], [4, 1, 2]),
            (NativeCollisionNavigationEdgeOutcome::NotNeighbor, false)
        );
        // The drop alone does not widen the search, and the search alone
        // does not lengthen the drop.
        config.maximum_drop = 3.0;
        let (mut bridge, session) = publish_over(scene(), config, [0.0, 0.0, 0.0], [8.0, 8.0, 4.0]);
        assert_eq!(
            edge(&mut bridge, session, [3, 4, 2], [4, 1, 2]),
            (NativeCollisionNavigationEdgeOutcome::NotNeighbor, false)
        );
        config.maximum_drop = 1.0;
        config.vertical_search_cells = 3;
        let (mut bridge, session) = publish_over(scene(), config, [0.0, 0.0, 0.0], [8.0, 8.0, 4.0]);
        assert_eq!(
            edge(&mut bridge, session, [3, 4, 2], [4, 1, 2]),
            (NativeCollisionNavigationEdgeOutcome::DropOverMaximum, false)
        );
        config.maximum_drop = 3.0;
        let (mut bridge, session) = publish_over(scene(), config, [0.0, 0.0, 0.0], [8.0, 8.0, 4.0]);
        assert_eq!(
            edge(&mut bridge, session, [3, 4, 2], [4, 1, 2]),
            (NativeCollisionNavigationEdgeOutcome::Traversable, true)
        );
        assert_eq!(
            edge(&mut bridge, session, [4, 1, 2], [3, 4, 2]),
            (NativeCollisionNavigationEdgeOutcome::RiseOverStep, false)
        );
        config.maximum_drop = 2.5;
        let (mut bridge, session) = publish_over(scene(), config, [0.0, 0.0, 0.0], [8.0, 8.0, 4.0]);
        assert_eq!(
            edge(&mut bridge, session, [3, 4, 2], [4, 1, 2]),
            (NativeCollisionNavigationEdgeOutcome::DropOverMaximum, false)
        );
    }

    #[test]
    fn a_body_wider_than_a_cell_drops_past_the_cells_beside_the_ledge() {
        // Floor 1 m high, 2 m up to x = 2; a body of 0.3 m on cells of 0.25 m
        // cannot stand in the first cell below.
        let mut voxels = Vec::new();
        for x in 0..16 {
            for z in 0..8 {
                voxels.extend((0..if x < 8 { 8 } else { 4 }).map(|y| [x, y, z]));
            }
        }
        let scene = VoxelCollisionScene::from_solid_voxels(0.25, 16, voxels).unwrap();
        let mut config = flat_config(0.25, 6, 0.3, 1.6, 45.0);
        let mut character = character_config(config.character).unwrap();
        character.surface.maximum_step_height = 0.25;
        config.character = native_character_config(character);
        config.maximum_drop = 1.2;
        let (mut bridge, session) = publish_over(scene, config, [0.0, 0.0, 0.0], [4.0, 4.0, 2.0]);
        let admitted: Vec<i64> = (8..13)
            .filter(|x| edge(&mut bridge, session, [7, 8, 4], [*x, 4, 4]).1)
            .collect();
        assert_eq!(admitted.len(), 1, "{admitted:?}");
        let to = [admitted[0], 4, 4];
        assert!(to[0] > 8, "{to:?}");
        assert_eq!(
            edge(&mut bridge, session, [7, 8, 4], to),
            (NativeCollisionNavigationEdgeOutcome::Traversable, true)
        );
        assert!(!edge(&mut bridge, session, to, [7, 8, 4]).1);
    }

    /// A static-mesh plane through the origin rising along +X at `degrees`.
    fn slope(degrees: f64) -> VoxelCollisionScene {
        let mut scene = VoxelCollisionScene::from_solid_voxels(1.0, 16, Vec::new()).unwrap();
        let rise = 8.0 * degrees.to_radians().tan();
        let asset = StaticMeshColliderAsset::new(
            StaticMeshAssetId(1),
            vec![
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 4.0],
                [8.0, rise, 0.0],
                [8.0, rise, 4.0],
            ],
            vec![[0, 1, 2], [2, 1, 3]],
        )
        .unwrap();
        scene
            .replace_static_mesh_colliders(
                [asset],
                [StaticMeshColliderInstance {
                    id: StaticMeshInstanceId(1),
                    asset: StaticMeshAssetId(1),
                    transform: StaticMeshTransform::IDENTITY,
                }],
            )
            .unwrap();
        scene
    }

    /// A static-mesh surface along +X through `profile`'s (x, height)
    /// points, 4 units deep in Z.
    fn surface(profile: &[(f64, f64)]) -> VoxelCollisionScene {
        let mut scene = VoxelCollisionScene::from_solid_voxels(1.0, 16, Vec::new()).unwrap();
        let positions = profile
            .iter()
            .flat_map(|&(x, y)| [[x, y, 0.0], [x, y, 4.0]])
            .collect();
        let triangles = (0..profile.len() as u32 - 1)
            .flat_map(|i| {
                [
                    [2 * i, 2 * i + 1, 2 * i + 2],
                    [2 * i + 2, 2 * i + 1, 2 * i + 3],
                ]
            })
            .collect();
        let asset =
            StaticMeshColliderAsset::new(StaticMeshAssetId(1), positions, triangles).unwrap();
        scene
            .replace_static_mesh_colliders(
                [asset],
                [StaticMeshColliderInstance {
                    id: StaticMeshInstanceId(1),
                    asset: StaticMeshAssetId(1),
                    transform: StaticMeshTransform::IDENTITY,
                }],
            )
            .unwrap();
        scene
    }

    /// A floor of 1 m voxels, its top at 1, across which runs a static-mesh
    /// wall a quarter metre thick and 2.5 m high, its near face at
    /// `wall_z`, with a doorway `width` wide from `door_x` and 2 m high: the
    /// built pieces of a product on a quarter-metre grid.
    fn doorway(door_x: f64, width: f64, wall_z: f64) -> VoxelCollisionScene {
        const FLOOR: f64 = 1.0;
        const THICKNESS: f64 = 0.25;
        const HEIGHT: f64 = 2.5;
        const HEADROOM: f64 = 2.0;
        let floor = (-2..10).flat_map(|x| (-2..12).map(move |z| [x, 0, z]));
        let mut scene = VoxelCollisionScene::from_solid_voxels(1.0, 16, floor).unwrap();
        let mut positions = Vec::new();
        let mut triangles = Vec::new();
        let mut add_box = |min: [f64; 3], max: [f64; 3]| {
            let first = positions.len() as u32;
            for corner in 0..8 {
                positions.push([
                    if corner & 1 == 0 { min[0] } else { max[0] },
                    if corner & 2 == 0 { min[1] } else { max[1] },
                    if corner & 4 == 0 { min[2] } else { max[2] },
                ]);
            }
            for [a, b, c, d] in [
                [0, 2, 3, 1],
                [4, 5, 7, 6],
                [0, 1, 5, 4],
                [2, 6, 7, 3],
                [0, 4, 6, 2],
                [1, 3, 7, 5],
            ] {
                triangles.push([first + a, first + b, first + c]);
                triangles.push([first + a, first + c, first + d]);
            }
        };
        let (near, far) = (wall_z, wall_z + THICKNESS);
        add_box([-2.0, FLOOR, near], [door_x, FLOOR + HEIGHT, far]);
        add_box([door_x + width, FLOOR, near], [10.0, FLOOR + HEIGHT, far]);
        add_box(
            [door_x, FLOOR + HEADROOM, near],
            [door_x + width, FLOOR + HEIGHT, far],
        );
        let asset =
            StaticMeshColliderAsset::new(StaticMeshAssetId(1), positions, triangles).unwrap();
        scene
            .replace_static_mesh_colliders(
                [asset],
                [StaticMeshColliderInstance {
                    id: StaticMeshInstanceId(1),
                    asset: StaticMeshAssetId(1),
                    transform: StaticMeshTransform::IDENTITY,
                }],
            )
            .unwrap();
        scene
    }

    /// The outcome of a route from one side of [`doorway`]'s wall to the
    /// other, away from the door along X.
    fn through_doorway(door_x: f64, width: f64, wall_z: f64) -> NativeNavigationPathOutcome {
        // #9735: a body of radius 0.3 and height 1.8 with its contact skin,
        // on 1 m cells.
        let mut config = flat_config(1.0, 1, 0.3, 1.8, 45.0);
        let mut character = character_config(config.character).unwrap();
        character.shape.contact_skin = 0.015;
        character.surface.maximum_step_height = 0.5;
        config.character = native_character_config(character);
        config.maximum_drop = 0.5;
        let (bridge, session) = publish_over(
            doorway(door_x, width, wall_z),
            config,
            [0.0, -2.0, 0.0],
            [8.0, 12.0, 10.0],
        );
        let state = &bridge.sessions[&session.value];
        let navigation = state.grid(0).unwrap();
        let at = |x: f32, z: f32| NativeVec3 { x, y: 1.0, z };
        evaluate_navigation_step_facts(
            state,
            navigation,
            NativeNavigationStepRequest {
                session,
                from: at(0.5, 1.5),
                target: at(7.5, 8.5),
                max_step_units: 1.0,
                max_visited: 4096,
                grid_id: 0,
                ..Default::default()
            },
        )
        .0
        .outcome
    }

    #[test]
    fn a_one_metre_doorway_routes_at_every_quarter_metre_alignment() {
        for door_x in [3.0, 3.25, 3.5, 3.75] {
            for wall_z in [4.0, 4.25, 4.5, 4.75] {
                assert_eq!(
                    through_doorway(door_x, 1.0, wall_z),
                    NativeNavigationPathOutcome::Reached,
                    "door from x {door_x}, wall from z {wall_z}"
                );
            }
        }
        // An opening the body does not fit stays shut.
        assert_eq!(
            through_doorway(3.25, 0.6, 4.25),
            NativeNavigationPathOutcome::NoPath
        );
    }

    /// The body #9035 reported (r 0.3, height 1.75, 50 degree slopes) with a
    /// step of `step` metres, on 1 m cells.
    fn walker(step: f32) -> NativeCollisionNavigationConfig {
        let mut config = flat_config(1.0, 2, 0.3, 1.75, 50.0);
        let mut character = character_config(config.character).unwrap();
        character.surface.maximum_step_height = step;
        config.character = native_character_config(character);
        config.maximum_drop = f64::from(step);
        config
    }

    /// The downstream body: a 1.05 m step, a jump of 8.5 m/s under 24 m/s²
    /// (a 1.5 m peak), 7 m/s on the ground and through the air, where it
    /// gains 70 m/s each second, and a 2 m drop.
    fn jumper(ledges: bool, gap_cells: u32) -> NativeCollisionNavigationConfig {
        let mut config = walker(1.05);
        let mut character = character_config(config.character).unwrap();
        character.vertical.jump_speed = 8.5;
        character.vertical.gravity = 24.0;
        character.ground.forward_speed = 7.0;
        character.air.maximum_speed = 7.0;
        character.air.wish_speed_cap = 7.0;
        character.air.acceleration = 10.0;
        config.character = native_character_config(character);
        config.maximum_drop = 2.0;
        config.jump_ledges = ledges;
        config.jump_gap_cells = gap_cells;
        config
    }

    /// Floor 1 m high in 0.1 m voxels, 2.2 m from x = 4, optionally under a
    /// ceiling 2.5 m over the low floor.
    fn ledge(ceiling: bool) -> VoxelCollisionScene {
        let mut voxels = Vec::new();
        for x in 0..80 {
            for z in 0..40 {
                let top = if x >= 40 { 22 } else { 10 };
                voxels.extend((0..top).map(|y| [x, y, z]));
                if ceiling && x < 40 {
                    voxels.extend((35..40).map(|y| [x, y, z]));
                }
            }
        }
        VoxelCollisionScene::from_solid_voxels(0.1, 16, voxels).unwrap()
    }

    /// Floor 1 m high in 1 m voxels along x = 0..12, with `gap` columns
    /// missing from x = 3.
    fn gap(gap: i64) -> VoxelCollisionScene {
        let voxels = (0..12)
            .filter(|x| !(3..3 + gap).contains(x))
            .flat_map(|x| (0..4).map(move |z| [x, 0, z]));
        VoxelCollisionScene::from_solid_voxels(1.0, 16, voxels).unwrap()
    }

    fn path_kinds(
        bridge: &mut RuntimeSpatialBridge,
        session: NativeSpatialSessionHandle,
        start: [i64; 3],
        goal: [i64; 3],
    ) -> (NativeNavigationPathOutcome, Vec<NativeNavigationEdgeKind>) {
        let cell = |[x, y, z]: [i64; 3]| NativePlanarNavCell { x, y, z };
        let result = bridge
            .request_navigation_path(NativeNavigationPathRequest {
                session,
                start: cell(start),
                goal: cell(goal),
                max_visited: 256,
                grid_id: 0,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(result.edges_len, result.path_len);
        let kinds = if result.edges_len == 0 {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(result.edges, result.edges_len) }
                .iter()
                .map(|edge| edge.kind)
                .collect()
        };
        (result.outcome, kinds)
    }

    #[test]
    fn a_jump_capped_by_the_terminal_rise_speed_does_not_reach_the_ledge() {
        let mut config = jumper(true, 0);
        let mut character = character_config(config.character).unwrap();
        character.vertical.terminal_rise_speed = 1.0;
        character.surface.maximum_step_height = 0.1;
        character.validate().unwrap();
        config.character = native_character_config(character);
        let (mut bridge, session) =
            publish_over(ledge(false), config, [0.0, -2.0, 0.0], [8.0, 12.0, 4.0]);
        let result = edge(&mut bridge, session, [3, 1, 2], [4, 2, 2]);
        assert!(!result.1, "{result:?}");
    }

    #[test]
    fn a_ledge_over_the_step_height_is_a_jump_up_and_a_drop_down() {
        let (low, high) = ([3, 1, 2], [4, 2, 2]);
        let (mut bridge, session) = publish_over(
            ledge(false),
            jumper(false, 0),
            [0.0, -2.0, 0.0],
            [8.0, 12.0, 4.0],
        );
        assert_eq!(
            edge(&mut bridge, session, low, high),
            (NativeCollisionNavigationEdgeOutcome::RiseOverStep, false),
            "with jumps off a 1.2 m ledge is no edge"
        );

        let (mut bridge, session) = publish_over(
            ledge(false),
            jumper(true, 0),
            [0.0, -2.0, 0.0],
            [8.0, 12.0, 4.0],
        );
        assert_eq!(
            edge(&mut bridge, session, low, high),
            (NativeCollisionNavigationEdgeOutcome::JumpTraversable, true)
        );
        assert_eq!(
            edge(&mut bridge, session, high, low),
            (NativeCollisionNavigationEdgeOutcome::Traversable, true)
        );
        let (outcome, up) = path_kinds(&mut bridge, session, [0, 1, 2], [7, 2, 2]);
        assert_eq!(outcome, NativeNavigationPathOutcome::Reached);
        assert_eq!(
            up.iter()
                .filter(|kind| **kind == NativeNavigationEdgeKind::Jump)
                .count(),
            1,
            "{up:?}"
        );
        let (_, down) = path_kinds(&mut bridge, session, [7, 2, 2], [0, 1, 2]);
        assert!(down.contains(&NativeNavigationEdgeKind::Drop), "{down:?}");
        assert!(!down.contains(&NativeNavigationEdgeKind::Jump), "{down:?}");
        // The jump is the same one after the origin moved along.
        let [x, y, z] = low.map(|at| at as f32);
        let mut jump = NativeNavigationStepRequest {
            session,
            from: native_vec3(Vec3::new(x + 0.5, y, z + 0.5)),
            target: native_vec3(Vec3::new(7.5, 2.2, z + 0.5)),
            max_step_units: 1.0,
            max_visited: 256,
            grid_id: 0,
            ..Default::default()
        };
        let before = bridge.evaluate_navigation(jump).unwrap();
        assert_eq!(before.next_edge_kind, NativeNavigationEdgeKind::Jump);
        assert!(before.next_jump_departure > 0.0);
        let by = super::super::tests::commit_world_origin(&mut bridge, session, [3, 0, 0]);
        jump.from.x += by[0];
        jump.target.x += by[0];
        let after = bridge.evaluate_navigation(jump).unwrap();
        assert_eq!(after.next_edge_kind, NativeNavigationEdgeKind::Jump);
        assert_eq!(after.next_jump_departure, before.next_jump_departure);

        // A ceiling 2.5 m over the low floor leaves no room to jump.
        let (mut bridge, session) = publish_over(
            ledge(true),
            jumper(true, 0),
            [0.0, -2.0, 0.0],
            [8.0, 12.0, 4.0],
        );
        assert_eq!(
            edge(&mut bridge, session, low, high),
            (
                NativeCollisionNavigationEdgeOutcome::JumpHeadroomBlocked,
                false
            )
        );
    }

    #[test]
    fn a_gap_is_jumped_only_with_gap_jumps_on_and_within_the_jump() {
        let (from, to) = ([2, 1, 2], [6, 1, 2]);
        let (mut bridge, session) =
            publish_over(gap(3), jumper(true, 0), [0.0, -2.0, 0.0], [12.0, 12.0, 4.0]);
        assert_eq!(
            edge(&mut bridge, session, from, to),
            (NativeCollisionNavigationEdgeOutcome::NotNeighbor, false)
        );
        assert_eq!(
            path_kinds(&mut bridge, session, [0, 1, 2], [9, 1, 2]).0,
            NativeNavigationPathOutcome::NoPath
        );

        let (mut bridge, session) = publish_over(
            gap(3),
            jumper(false, 3),
            [0.0, -2.0, 0.0],
            [12.0, 12.0, 4.0],
        );
        assert_eq!(
            edge(&mut bridge, session, from, to),
            (NativeCollisionNavigationEdgeOutcome::JumpTraversable, true)
        );
        let (outcome, kinds) = path_kinds(&mut bridge, session, [0, 1, 2], [9, 1, 2]);
        assert_eq!(outcome, NativeNavigationPathOutcome::Reached);
        assert_eq!(
            kinds
                .iter()
                .filter(|kind| **kind == NativeNavigationEdgeKind::Jump)
                .count(),
            1,
            "{kinds:?}"
        );
        // A step from the gap's edge jumps now, and holds toward the landing
        // 4 m on from when the jump still carries it there: 8.5 m/s under
        // 24 m/s² falls back to the floor snap's 0.25 m in (8.5 + √60.25) / 24
        // s, and gaining 70 m/s each second up to 7 m/s it covers 4 m in
        // (4 / 7 + 0.05) s.
        let request = NativeNavigationStepRequest {
            session,
            from: NativeVec3 {
                x: 2.5,
                y: 1.0,
                z: 2.5,
            },
            target: NativeVec3 {
                x: 9.5,
                y: 1.0,
                z: 2.5,
            },
            max_step_units: 1.0,
            max_visited: 256,
            grid_id: 0,
            ..Default::default()
        };
        let step = bridge.evaluate_navigation(request).unwrap();
        assert_eq!(step.next_edge_kind, NativeNavigationEdgeKind::Jump);
        super::super::tests::assert_waypoint_matches_step(&mut bridge, request);
        let departure = (8.5 + 60.25f64.sqrt()) / 24.0 - (4.0 / 7.0 + 0.05);
        assert!(
            (f64::from(step.next_jump_departure) - departure).abs() < 1e-4,
            "{} s, not {departure} s",
            step.next_jump_departure
        );

        // Six metres is beyond the jump's 4.6 m reach from a standstill.
        let (mut bridge, session) = publish_over(
            gap(5),
            jumper(false, 6),
            [0.0, -2.0, 0.0],
            [12.0, 12.0, 4.0],
        );
        assert_eq!(
            edge(&mut bridge, session, [2, 1, 2], [8, 1, 2]),
            (NativeCollisionNavigationEdgeOutcome::GapTooWide, false)
        );
    }

    /// Two 3 × 3 floors 1 m high in 1 m voxels, corner to corner across
    /// `gap` empty columns on the diagonal.
    fn diagonal_gap(gap: i64) -> VoxelCollisionScene {
        let far = 3 + gap;
        let voxels = (0..far + 3)
            .flat_map(|x| (0..far + 3).map(move |z| [x, 0, z]))
            .filter(|&[x, _, z]| (x < 3 && z < 3) || (x >= far && z >= far));
        VoxelCollisionScene::from_solid_voxels(1.0, 16, voxels).unwrap()
    }

    #[test]
    fn a_diagonal_gap_is_jumped_only_with_diagonal_neighbours() {
        let (from, to) = ([2, 1, 2], [5, 1, 5]);
        let (mut bridge, session) = publish_over(
            diagonal_gap(2),
            jumper(false, 2),
            [0.0, -2.0, 0.0],
            [8.0, 12.0, 8.0],
        );
        assert_eq!(
            edge(&mut bridge, session, from, to),
            (NativeCollisionNavigationEdgeOutcome::NotNeighbor, false)
        );
        assert_eq!(
            path_kinds(&mut bridge, session, [0, 1, 0], [7, 1, 7]).0,
            NativeNavigationPathOutcome::NoPath
        );

        let mut config = jumper(false, 2);
        config.diagonal_neighbors = true;
        let (mut bridge, session) = bridge_with(Arc::new(diagonal_gap(2)));
        let publish = NativeCollisionNavigationReplaceRequest {
            session,
            world_min: NativeVec3 {
                x: 0.0,
                y: -2.0,
                z: 0.0,
            },
            world_max: NativeVec3 {
                x: 8.0,
                y: 12.0,
                z: 8.0,
            },
            config,
            deferred: false,
        };
        bridge.replace_collision_navigation(&publish).unwrap();
        assert_eq!(
            edge(&mut bridge, session, from, to),
            (NativeCollisionNavigationEdgeOutcome::JumpTraversable, true)
        );
        let (outcome, kinds) = path_kinds(&mut bridge, session, [0, 1, 0], [7, 1, 7]);
        assert_eq!(outcome, NativeNavigationPathOutcome::Reached);
        assert!(kinds.contains(&NativeNavigationEdgeKind::Jump), "{kinds:?}");

        // A block raising the landing column re-derives the jump from the
        // corner three columns away, as a fresh derivation does.
        let edits = [NativeVoxelEdit {
            state: 1,
            kind: NativeVoxelEditKind::Set,
            address: NativeVoxelAddress { x: 5, y: 1, z: 5 },
            material_slot: 1,
        }];
        let voxel = crate::voxel::api(&mut bridge);
        let mut edited = NativeVoxelEditReceipt::default();
        let mut refusal = crate::operation_diagnostics::empty_receipt();
        let status = unsafe {
            (voxel.apply_edits)(
                voxel.context,
                &NativeVoxelEditTransaction {
                    session,
                    edits: edits.as_ptr(),
                    edits_len: edits.len(),
                    ..Default::default()
                },
                &mut edited,
                &mut refusal,
            )
        };
        assert_eq!(status, ABI_OK);
        let receipt = bridge.replace_collision_navigation(&publish).unwrap();
        assert!(
            receipt.reused_column_count > 0,
            "the republish was incremental"
        );
        assert_eq!(
            edge(&mut bridge, session, from, [5, 2, 5]),
            (NativeCollisionNavigationEdgeOutcome::GapTooWide, false),
            "a metre up, the jump lands before it carries across"
        );
        assert_eq!(
            published(&bridge, session),
            from_scratch(&bridge, session, publish)
        );
    }

    /// A block hung over the middle of a gap blocks the jumps across it; the
    /// republish re-derives the edges of supports up to the gap away and
    /// matches a fresh derivation.
    #[test]
    fn an_edit_over_a_gap_rederives_the_jumps_across_it() {
        let (mut bridge, session) = bridge_with(Arc::new(gap(3)));
        let publish = NativeCollisionNavigationReplaceRequest {
            session,
            world_min: NativeVec3 {
                x: 0.0,
                y: -2.0,
                z: 0.0,
            },
            world_max: NativeVec3 {
                x: 12.0,
                y: 12.0,
                z: 4.0,
            },
            config: jumper(false, 3),
            deferred: false,
        };
        bridge.replace_collision_navigation(&publish).unwrap();
        assert!(edge(&mut bridge, session, [2, 1, 2], [6, 1, 2]).1);
        let edits = [NativeVoxelEdit {
            state: 1,
            kind: NativeVoxelEditKind::Set,
            address: NativeVoxelAddress { x: 4, y: 3, z: 2 },
            material_slot: 1,
        }];
        let voxel = crate::voxel::api(&mut bridge);
        let mut edited = NativeVoxelEditReceipt::default();
        let mut refusal = crate::operation_diagnostics::empty_receipt();
        let status = unsafe {
            (voxel.apply_edits)(
                voxel.context,
                &NativeVoxelEditTransaction {
                    session,
                    edits: edits.as_ptr(),
                    edits_len: edits.len(),
                    ..Default::default()
                },
                &mut edited,
                &mut refusal,
            )
        };
        assert_eq!(status, ABI_OK);
        let receipt = bridge.replace_collision_navigation(&publish).unwrap();
        assert!(
            receipt.reused_column_count > 0,
            "the republish was incremental"
        );
        assert_eq!(
            edge(&mut bridge, session, [2, 1, 2], [6, 1, 2]),
            (NativeCollisionNavigationEdgeOutcome::JumpArcBlocked, false)
        );
        assert_eq!(
            published(&bridge, session),
            from_scratch(&bridge, session, publish)
        );
    }

    /// Routes from the first to the last column of row z = 2 and back, over a
    /// grid that lets nobody drop further than they step.
    fn route_both_ways(
        scene: VoxelCollisionScene,
        config: NativeCollisionNavigationConfig,
    ) -> [NativeNavigationPathOutcome; 2] {
        let (mut bridge, session) = publish_over(scene, config, [0.0, -2.0, 0.0], [8.0, 12.0, 4.0]);
        let feet = |bridge: &mut RuntimeSpatialBridge, x: i64| {
            let (samples, _) = column(bridge, session, x, 2);
            NativeVec3 {
                x: x as f32 + 0.5,
                y: samples[0].standing_y as f32,
                z: 2.5,
            }
        };
        let (low, high) = (feet(&mut bridge, 0), feet(&mut bridge, 7));
        let state = &bridge.sessions[&session.value];
        let navigation = state.grid(0).unwrap();
        let edges = navigation.edge_admission.as_ref().unwrap();
        let height = |cell| {
            let vertical = navigation.vertical_mapping.as_ref().unwrap();
            vertical.height(cell).unwrap()
        };
        for from in navigation.projection.walkable_cells() {
            for to in edges.from(from) {
                let rise = height(to) - height(from);
                let kind = navigation.edge_kind(from, to, rise);
                assert_eq!(
                    kind,
                    NativeNavigationEdgeKind::Walk,
                    "{from:?} to {to:?}, {rise} m"
                );
            }
        }
        [(low, high), (high, low)].map(|(from, target)| {
            evaluate_navigation_step_facts(
                state,
                navigation,
                NativeNavigationStepRequest {
                    session,
                    from,
                    target,
                    max_step_units: 1.0,
                    max_visited: 4096,
                    grid_id: 0,
                    ..Default::default()
                },
            )
            .0
            .outcome
        })
    }

    #[test]
    fn a_route_climbs_and_descends_a_slope_within_the_maximum() {
        // #9035: past about 35 degrees every upward edge failed the step
        // manoeuvre. A slope is walked, so it needs no step height either.
        let reached = [NativeNavigationPathOutcome::Reached; 2];
        for degrees in [30.0, 40.0, 45.0, 49.0] {
            for step in [1.05, 0.4] {
                assert_eq!(
                    route_both_ways(slope(degrees), walker(step)),
                    reached,
                    "{degrees} degrees, step {step}"
                );
            }
        }
        // A smoothed stair: treads and 45 degree noses averaging about 31
        // degrees, so each 1 m cell rises more than a 0.4 m step.
        let profile: Vec<_> = (0..=16)
            .map(|i| {
                let x = f64::from(i) * 0.5;
                (
                    x,
                    f64::from(i / 2) * 0.6 + if i % 2 == 1 { 0.1 } else { 0.0 },
                )
            })
            .collect();
        assert_eq!(route_both_ways(surface(&profile), walker(0.4)), reached);
    }

    #[test]
    fn a_route_crosses_a_crater_dug_in_a_dual_contoured_floor() {
        use engine_spatial::{
            MaterialSurface, SurfaceCharacter, SurfaceMaterials, SurfaceMeshOptions, SurfaceMode,
            VertexPlacement, VoxelDensityEdit, VoxelDensityEditService, VoxelDensityOperation,
            VoxelDensityShape,
        };
        // A floor three voxels deep, wider than the published box so its
        // rounded edges stay outside it.
        let mut voxels = Vec::new();
        for x in -4..12 {
            for z in -4..8 {
                for y in 0..3 {
                    voxels.push([x, y, z]);
                }
            }
        }
        let options = SurfaceMeshOptions {
            mode: SurfaceMode::DualContouring,
            materials: SurfaceMaterials::new([(
                1,
                MaterialSurface {
                    mode: SurfaceMode::DualContouring,
                    character: SurfaceCharacter {
                        placement: VertexPlacement::Smooth,
                        crease_angle_degrees: 180.0,
                        roughness: 0.0,
                    },
                },
            )])
            .unwrap(),
            ..SurfaceMeshOptions::default()
        };
        let mut scene =
            VoxelCollisionScene::from_solid_voxels_with_mesh_options(1.0, 16, voxels, options)
                .unwrap();
        // A crater 0.6 m deep whose rim slopes about 40 degrees.
        VoxelDensityEditService::apply(
            &mut scene,
            &[VoxelDensityEdit::Brush {
                shape: VoxelDensityShape::Sphere {
                    center: [4.0, 5.0, 2.5],
                    radius: 2.6,
                },
                operation: VoxelDensityOperation::Subtract,
                material_slot: 1,
            }],
        )
        .unwrap();
        let floor = scene
            .raycast([4.0, 8.0, 2.5], [0.0, -1.0, 0.0], 10.0)
            .unwrap();
        assert!(floor.point[1] < 2.6, "crater floor {:?}", floor.point);
        assert_eq!(
            route_both_ways(scene, walker(0.4)),
            [NativeNavigationPathOutcome::Reached; 2]
        );
    }

    /// Bumps on a rough floor block a level edge's straight sweep at the start
    /// height, yet the floor is walked as a slope: every support of a rough
    /// floor's interior keeps its edge to each of its four neighbours.
    #[test]
    fn a_rough_dual_contoured_floor_keeps_every_level_edge() {
        use engine_spatial::{
            MaterialSurface, SurfaceCharacter, SurfaceMaterials, SurfaceMeshOptions, SurfaceMode,
            VertexPlacement,
        };
        let mut voxels = Vec::new();
        for x in -4..20 {
            for z in -4..20 {
                for y in 0..3 {
                    voxels.push([x, y, z]);
                }
            }
        }
        let options = SurfaceMeshOptions {
            mode: SurfaceMode::DualContouring,
            materials: SurfaceMaterials::new([(
                1,
                MaterialSurface {
                    mode: SurfaceMode::DualContouring,
                    character: SurfaceCharacter {
                        placement: VertexPlacement::Sharp,
                        crease_angle_degrees: 40.0,
                        roughness: 0.15,
                    },
                },
            )])
            .unwrap(),
            ..SurfaceMeshOptions::default()
        };
        let scene =
            VoxelCollisionScene::from_solid_voxels_with_mesh_options(1.0, 16, voxels, options)
                .unwrap();
        let (bridge, session) = publish_over(
            scene,
            flat_config(1.0, 3, 0.3, 1.6, 45.0),
            [0.0, -2.0, 0.0],
            [16.0, 12.0, 16.0],
        );
        let grid = bridge.sessions[&session.value].grid(0).unwrap();
        let edges = grid.edge_admission.as_ref().unwrap();
        let mut interior = 0;
        for from in grid.projection.walkable_cells() {
            if !(1..15).contains(&from.x) || !(1..15).contains(&from.z) {
                continue;
            }
            interior += 1;
            for (x, z) in [(1, 0), (0, 1), (-1, 0), (0, -1)].map(|(x, z)| (from.x + x, from.z + z))
            {
                assert!(
                    edges.from(from).any(|to| (to.x, to.z) == (x, z)),
                    "{from:?} has no edge toward ({x}, {z})"
                );
            }
        }
        assert!(interior > 150, "{interior} interior supports");
    }

    #[test]
    fn a_route_crosses_from_dual_contoured_stone_onto_cube_brick_and_back() {
        use engine_spatial::{
            MaterialSurface, MaterialVoxel, SurfaceCharacter, SurfaceMaterials, SurfaceMeshOptions,
            SurfaceMode,
        };
        const STONE: u16 = 1;
        const BRICK: u16 = 2;
        // Stone ground three voxels deep; a brick platform one voxel higher
        // from x = 4 to 5, then stone at the platform's height.
        let mut voxels = Vec::new();
        for x in -4..12_i64 {
            for z in -4..8_i64 {
                let top = if x < 4 { 3 } else { 4 };
                for y in 0..top {
                    let brick = (4..6).contains(&x) && y == 3;
                    voxels.push(MaterialVoxel {
                        state: 0,
                        address: [x, y, z],
                        material_slot: if brick { BRICK } else { STONE },
                    });
                }
            }
        }
        let options = SurfaceMeshOptions {
            mode: SurfaceMode::DualContouring,
            materials: SurfaceMaterials::new([(
                BRICK,
                MaterialSurface {
                    mode: SurfaceMode::GreedyCubes,
                    character: SurfaceCharacter::default(),
                },
            )])
            .unwrap(),
            ..SurfaceMeshOptions::default()
        };
        let scene =
            VoxelCollisionScene::from_material_voxels_with_mesh_options(1.0, 16, voxels, options)
                .unwrap();
        // The brick top is an exact cube face.
        let top = scene
            .raycast([4.5, 8.0, 2.5], [0.0, -1.0, 0.0], 10.0)
            .unwrap();
        assert_eq!(top.point[1], 4.0);
        assert_eq!(top.voxel, [4, 3, 2]);
        assert_eq!(
            route_both_ways(scene, walker(1.05)),
            [NativeNavigationPathOutcome::Reached; 2]
        );
    }

    #[test]
    fn a_route_climbs_and_descends_a_dual_contoured_voxel_stair() {
        use engine_spatial::{SurfaceMeshOptions, SurfaceMode};
        // One-voxel treads and risers along +X. Dual contouring fills each
        // riser's foot with a fillet that the standing capsule rests on.
        let mut voxels = Vec::new();
        for x in -4..12 {
            for z in -4..8 {
                let height = (x.clamp(0, 7) / 2) + 1;
                for y in 0..height {
                    voxels.push([x, y, z]);
                }
            }
        }
        let scene = VoxelCollisionScene::from_solid_voxels_with_mesh_options(
            1.0,
            16,
            voxels,
            SurfaceMeshOptions::with_mode(SurfaceMode::DualContouring),
        )
        .unwrap();
        assert_eq!(
            route_both_ways(scene, walker(1.05)),
            [NativeNavigationPathOutcome::Reached; 2]
        );
    }

    #[test]
    fn a_riser_or_cliff_within_the_slope_grade_is_still_no_slope() {
        // A 1 m riser and a 1 m cliff rise and fall no steeper than 50
        // degrees between 1 m cells, but neither is a slope.
        let mut voxels = Vec::new();
        for x in 0..8 {
            for z in 0..4 {
                for y in 0..if x >= 4 { 2 } else { 1 } {
                    voxels.push([x, y, z]);
                }
            }
        }
        let (mut bridge, session) = publish_over(
            VoxelCollisionScene::from_solid_voxels(1.0, 16, voxels).unwrap(),
            walker(0.4),
            [0.0, 0.0, 0.0],
            [8.0, 6.0, 4.0],
        );
        assert_eq!(
            edge(&mut bridge, session, [3, 1, 2], [4, 2, 2]),
            (NativeCollisionNavigationEdgeOutcome::RiseOverStep, false)
        );
        assert_eq!(
            edge(&mut bridge, session, [4, 2, 2], [3, 1, 2]),
            (NativeCollisionNavigationEdgeOutcome::DropOverMaximum, false)
        );
    }

    #[test]
    fn a_slope_up_to_the_maximum_is_a_support_with_its_feet_lifted() {
        // #9032 finding A: r = 0.3 and skin 0.02 refused anything steeper than
        // about 20 degrees although the maximum slope is 50.
        let config = flat_config(1.0, 1, 0.3, 1.6, 50.0);
        for degrees in [25.0_f64, 45.0, 10.0] {
            let (mut bridge, session) =
                publish_over(slope(degrees), config, [0.0, -1.0, 0.0], [8.0, 9.0, 4.0]);
            let (samples, exhausted) = column(&mut bridge, session, 3, 2);
            assert!(!exhausted);
            let [sample] = samples[..] else {
                panic!("{samples:?}")
            };
            assert_eq!(
                sample.outcome,
                NativeCollisionNavigationSampleOutcome::Support,
                "{degrees} degrees"
            );
            assert_eq!(sample.hit_kind, NativeSpatialHitKind::StaticMesh);
            let lift = 0.32 * (1.0 / degrees.to_radians().cos() - 1.0);
            assert!((sample.standing_y - sample.surface_y - lift).abs() < 1.0e-4);
            // Every column of the plane is a support, and they connect.
            let receipt =
                bridge.replace_collision_navigation(&NativeCollisionNavigationReplaceRequest {
                    session,
                    world_min: NativeVec3 {
                        x: 0.0,
                        y: -1.0,
                        z: 0.0,
                    },
                    world_max: NativeVec3 {
                        x: 8.0,
                        y: 9.0,
                        z: 4.0,
                    },
                    config,
                    deferred: false,
                });
            assert_eq!(
                receipt.unwrap().walkable_cell_count,
                32,
                "{degrees} degrees"
            );
        }
        let (mut bridge, session) =
            publish_over(slope(60.0), config, [0.0, -1.0, 0.0], [8.0, 15.0, 4.0]);
        let (samples, _) = column(&mut bridge, session, 3, 2);
        assert_eq!(
            samples[0].outcome,
            NativeCollisionNavigationSampleOutcome::TooSteep
        );
    }

    #[test]
    fn a_column_explains_overlap_and_the_layer_budget() {
        // A floor at 1, a slab at 2 leaving no headroom, and floors below.
        let mut voxels = Vec::new();
        for x in 0..4 {
            for z in 0..4 {
                for y in [0, 2, 5, 8, 11] {
                    voxels.push([x, y, z]);
                }
            }
        }
        let mut config = flat_config(1.0, 1, 0.3, 1.6, 45.0);
        config.supports_per_column = 2;
        let (mut bridge, session) = publish_over(
            VoxelCollisionScene::from_solid_voxels(1.0, 16, voxels).unwrap(),
            config,
            [0.0, 0.0, 0.0],
            [4.0, 12.0, 4.0],
        );
        let (samples, exhausted) = column(&mut bridge, session, 1, 1);
        assert!(exhausted);
        let outcomes: Vec<_> = samples.iter().map(|sample| sample.outcome).collect();
        assert_eq!(
            outcomes,
            [
                NativeCollisionNavigationSampleOutcome::Support,
                NativeCollisionNavigationSampleOutcome::Support
            ]
        );
        config.supports_per_column = 8;
        let (mut bridge, session) = {
            let scene = Arc::clone(&bridge.sessions[&session.value].scene);
            let (mut bridge, session) = bridge_with(scene);
            let mut request = request(session, 0.0);
            request.world_max = NativeVec3 {
                x: 4.0,
                y: 12.0,
                z: 4.0,
            };
            request.config = config;
            bridge.replace_collision_navigation(&request).unwrap();
            (bridge, session)
        };
        let (samples, exhausted) = column(&mut bridge, session, 1, 1);
        assert!(!exhausted);
        let last = samples.last().unwrap();
        assert_eq!(last.surface_y, 1.0);
        assert_eq!(
            last.outcome,
            NativeCollisionNavigationSampleOutcome::CapsuleOverlap
        );
        assert!(matches!(
            last.overlap_kind,
            NativeCharacterCollisionSourceKind::VoxelChunk
        ));
        // Against the slab above, at the capsule's top.
        assert!((last.overlap_point.y - 2.0).abs() < 0.05, "{last:?}");
    }

    #[test]
    fn diagonal_neighbours_connect_corners_but_not_through_a_wall() {
        let mut voxels = Vec::new();
        for x in 0..6 {
            for z in 0..6 {
                voxels.push([x, 0, z]);
                // A wall corner at (3, 3): cutting it is not an edge.
                if (x, z) == (3, 3) {
                    voxels.extend([[x, 1, z], [x, 2, z]]);
                }
            }
        }
        let scene = || VoxelCollisionScene::from_solid_voxels(1.0, 16, voxels.clone()).unwrap();
        let mut config = flat_config(1.0, 1, 0.3, 1.6, 45.0);
        let (mut bridge, session) = publish_over(scene(), config, [0.0, 0.0, 0.0], [6.0, 4.0, 6.0]);
        assert_eq!(
            edge(&mut bridge, session, [1, 1, 1], [2, 1, 2]),
            (NativeCollisionNavigationEdgeOutcome::NotNeighbor, false)
        );
        config.diagonal_neighbors = true;
        let (mut bridge, session) = publish_over(scene(), config, [0.0, 0.0, 0.0], [6.0, 4.0, 6.0]);
        assert_eq!(
            edge(&mut bridge, session, [1, 1, 1], [2, 1, 2]),
            (NativeCollisionNavigationEdgeOutcome::Traversable, true)
        );
        assert!(
            !edge(&mut bridge, session, [2, 1, 3], [3, 1, 4]).1,
            "the capsule sweeps through the wall corner"
        );
        // A diagonal route is shorter, and republishing after an edit beside
        // a diagonal edge matches a full derivation.
        let state = &bridge.sessions[&session.value];
        let navigation = state.grid(0).unwrap();
        let (step, path) = evaluate_navigation_step_facts(
            state,
            navigation,
            NativeNavigationStepRequest {
                session,
                from: NativeVec3 {
                    x: 0.5,
                    y: 1.0,
                    z: 0.5,
                },
                target: NativeVec3 {
                    x: 2.5,
                    y: 1.0,
                    z: 2.5,
                },
                max_step_units: 1.0,
                max_visited: 4096,
                grid_id: 0,
                ..Default::default()
            },
        );
        assert_eq!(step.outcome, NativeNavigationPathOutcome::Reached);
        assert_eq!(path.len(), 3);
        let publish = NativeCollisionNavigationReplaceRequest {
            session,
            world_min: NativeVec3 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            world_max: NativeVec3 {
                x: 6.0,
                y: 4.0,
                z: 6.0,
            },
            config,
            deferred: false,
        };
        clear_voxel(&mut bridge, session, [3, 2, 3]);
        clear_voxel(&mut bridge, session, [3, 1, 3]);
        bridge.replace_collision_navigation(&publish).unwrap();
        assert_eq!(
            published(&bridge, session),
            from_scratch(&bridge, session, publish)
        );
        assert_eq!(
            edge(&mut bridge, session, [2, 1, 3], [3, 1, 4]),
            (NativeCollisionNavigationEdgeOutcome::Traversable, true)
        );
    }

    #[test]
    fn a_query_snaps_to_a_support_within_the_configured_distances() {
        // A floor at 1, and one at 1.5 from x = 4.
        let mut voxels = Vec::new();
        for x in 0..8 {
            for z in 0..2 {
                voxels.push([x, 0, z]);
            }
        }
        let mut config = flat_config(1.0, 1, 0.3, 1.6, 45.0);
        let at = |x: f32, y: f32| NativeVec3 { x, y, z: 0.5 };
        let step = |bridge: &RuntimeSpatialBridge, from: NativeVec3, to: NativeVec3| {
            let state = &bridge.sessions[&session_of(bridge)];
            let navigation = state.grid(0).unwrap();
            evaluate_navigation_step_facts(
                state,
                navigation,
                NativeNavigationStepRequest {
                    session: NativeSpatialSessionHandle {
                        value: session_of(bridge),
                    },
                    from,
                    target: to,
                    max_step_units: 1.0,
                    max_visited: 4096,
                    grid_id: 0,
                    ..Default::default()
                },
            )
            .0
            .outcome
        };
        let scene = || VoxelCollisionScene::from_solid_voxels(1.0, 16, voxels.clone()).unwrap();
        let (bridge, _) = publish_over(scene(), config, [0.0, 0.0, 0.0], [8.0, 4.0, 2.0]);
        // Within the default tenth of a metre, but not a quarter above.
        assert_eq!(
            step(&bridge, at(0.5, 1.05), at(7.5, 1.0)),
            NativeNavigationPathOutcome::Reached
        );
        assert_eq!(
            step(&bridge, at(0.5, 1.25), at(7.5, 1.0)),
            NativeNavigationPathOutcome::StartNotWalkable
        );
        assert_eq!(
            step(&bridge, at(0.5, 1.0), at(7.5, 0.8)),
            NativeNavigationPathOutcome::GoalNotWalkable
        );
        // Off the floor's edge, across, it lands on no cell.
        assert_eq!(
            step(&bridge, at(0.5, 1.0), at(8.2, 1.0)),
            NativeNavigationPathOutcome::GoalNotWalkable
        );
        config.snap_above = 0.3;
        config.snap_below = 0.3;
        config.snap_across = 0.25;
        let (bridge, _) = publish_over(scene(), config, [0.0, 0.0, 0.0], [8.0, 4.0, 2.0]);
        assert_eq!(
            step(&bridge, at(0.5, 1.25), at(7.5, 0.8)),
            NativeNavigationPathOutcome::Reached
        );
        assert_eq!(
            step(&bridge, at(0.5, 1.0), at(8.2, 1.0)),
            NativeNavigationPathOutcome::Reached
        );
    }

    /// How many voxels of the small-voxel scenes make one unit.
    const SMALL: i64 = 16;

    /// A person of 1.65 by 0.34 stepping about 0.85 high, over cells some
    /// voxels of 1/16 across.
    fn person(cell_voxels: i64) -> NativeCollisionNavigationConfig {
        let cell_size = cell_voxels as f64 / SMALL as f64;
        let mut config = flat_config(cell_size, (0.85 / cell_size) as u32, 0.34, 1.65, 45.0);
        config.character.surface.maximum_step_height = 0.85;
        config.maximum_cells = 65_536;
        config
    }

    /// A room four units by two of voxels 1/16 across: a floor at 0.125 that
    /// `solid` raises, and a ceiling as many voxels over it as given.
    fn small_room(headroom: i64, solid: impl Fn(i64, i64, i64) -> bool) -> VoxelCollisionScene {
        let mut voxels = Vec::new();
        for x in 0..4 * SMALL {
            for z in 0..2 * SMALL {
                for y in 0..2 + headroom {
                    if y < 2 || solid(x, y - 2, z) {
                        voxels.push([x, y, z]);
                    }
                }
                voxels.push([x, 2 + headroom, z]);
            }
        }
        VoxelCollisionScene::from_solid_voxels(1.0 / SMALL as f64, 16, voxels).unwrap()
    }

    fn crosses_small_room(scene: VoxelCollisionScene, cell_voxels: i64, target_y: f32) -> bool {
        let (bridge, session) =
            publish_over(scene, person(cell_voxels), [0.0, 0.0, 0.0], [4.0, 4.0, 2.0]);
        let at = |x, y| NativeVec3 { x, y, z: 1.0 };
        let state = &bridge.sessions[&session.value];
        let (step, _) = evaluate_navigation_step_facts(
            state,
            state.grid(0).unwrap(),
            NativeNavigationStepRequest {
                session,
                from: at(0.6, 0.125),
                target: at(3.4, target_y),
                max_step_units: 1.0,
                max_visited: 4096,
                grid_id: 0,
                ..Default::default()
            },
        );
        step.outcome == NativeNavigationPathOutcome::Reached
    }

    /// Whether the controller itself, walking for two seconds, gets across the
    /// room.
    fn walks_small_room(scene: &VoxelCollisionScene) -> bool {
        use engine_spatial::{
            CharacterControllerCommand, CharacterMotion, CharacterStepSubject,
            CharacterSurroundings,
        };
        let config = CollisionNavigationPolicy::from_native(&person(5))
            .unwrap()
            .0
            .character;
        let mut service = CharacterControllerService::default();
        let mut subject = CharacterStepSubject {
            position: Vec3::new(0.6, 0.125 + config.shape.standing_height * 0.5 + 0.02, 1.0),
            motion: CharacterMotion::at_rest(0.97),
        };
        for sequence in 1..=120 {
            let mut command = CharacterControllerCommand::idle(1.0 / 60.0, sequence);
            command.planar_intent = core_math::Vec2::new(1.0, 0.0);
            let Ok(receipt) = service.step(
                scene,
                &config,
                subject,
                command,
                CharacterSurroundings::default(),
            ) else {
                return false;
            };
            subject.position = receipt.position_after;
            subject.motion = receipt.motion_after;
        }
        subject.position.x > 2.6
    }

    /// Cells narrower than the body have no place to stand flat beside a
    /// riser: the body rests on its edge, under a ceiling that leaves no room
    /// for the whole step height.
    #[test]
    fn a_low_riser_is_crossed_with_headroom_for_it_and_not_for_the_whole_step() {
        for cell_voxels in [4, 5, 6] {
            for riser in [1, 2, 4, 6] {
                let scene = |headroom| small_room(headroom, |x, y, _| x >= 2 * SMALL && y < riser);
                let tread = 0.125 + riser as f32 / SMALL as f32;
                // A body of 26.4 voxels, and one more for its skin, up to past
                // one whole step higher, where it just touches the ceiling.
                for headroom in 28 + riser..=43 {
                    assert!(
                        crosses_small_room(scene(headroom), cell_voxels, tread),
                        "a riser of {riser} voxels under {headroom}, cells of {cell_voxels}"
                    );
                }
                // A lintel that begins at the riser: the body rises beside its
                // edge. The route is there wherever the controller walks.
                for headroom in 28 + riser..=43 {
                    let lintel =
                        || small_room(48, |x, y, _| x >= 2 * SMALL && (y < riser || y >= headroom));
                    assert!(
                        walks_small_room(&lintel())
                            && crosses_small_room(lintel(), cell_voxels, tread),
                        "a riser of {riser} voxels, a lintel at {headroom}, cells of {cell_voxels}"
                    );
                }
                assert!(
                    !crosses_small_room(scene(25 + riser), cell_voxels, tread),
                    "no headroom over a riser of {riser} voxels, cells of {cell_voxels}"
                );
            }
        }
    }

    /// A wall with a doorway over a sill a voxel high: the floor is level on
    /// both sides, and the route goes over the sill under any lintel that the
    /// controller gets under.
    #[test]
    fn a_low_sill_is_crossed_under_an_ordinary_lintel() {
        for cell_voxels in [4, 5, 6] {
            for (thick, lintel) in [2, 5]
                .into_iter()
                .flat_map(|thick| [26, 29, 31, 34, 40].map(|lintel| (thick, lintel)))
            {
                let scene = || {
                    small_room(48, |x, y, _| {
                        (30..30 + thick).contains(&x) && (y < 1 || y >= lintel)
                    })
                };
                let walks = walks_small_room(&scene());
                assert_eq!(walks, lintel > 26, "{lintel}");
                assert_eq!(
                    crosses_small_room(scene(), cell_voxels, 0.125),
                    walks,
                    "a wall {thick} thick, a lintel at {lintel}, cells of {cell_voxels}"
                );
            }
        }
    }

    /// A wall with a hole through it. Where a cell's middle lies in the
    /// plane of the wall's side, the probe finds the floor in the hole and
    /// not the side over it.
    #[test]
    fn a_hole_is_crossed_wherever_its_wall_stands_between_cells() {
        for cell_voxels in [4, 5, 6] {
            for wall in 28..28 + cell_voxels {
                let scene = small_room(48, |x, y, _| (wall..wall + 4).contains(&x) && y >= 32);
                assert!(
                    crosses_small_room(scene, cell_voxels, 0.125),
                    "a wall from voxel {wall}, cells of {cell_voxels}"
                );
            }
        }
    }

    /// A mesh collider that arrives, moves or goes re-derives only the
    /// columns near where it stood and stands.
    #[test]
    fn a_changed_mesh_collider_rederives_only_nearby_columns() {
        mesh_changes_stay_local(
            1.0,
            flat_config(1.0, 1, 0.3, 1.6, 45.0),
            [1.0, 2.0],
            4.8,
            50,
        );
        // Voxels of 1/16, and cells so much narrower than the body that a place
        // changes with a block more than a cell from it.
        mesh_changes_stay_local(1.0 / SMALL as f64, person(3), [0.5, 0.5], 4.1875, 160);
    }

    /// A floor `WIDTH` cells square, and on it a block as wide and high as
    /// `size` that arrives `at` cells along, moves and goes: each derives at
    /// most `most` columns and leaves what a fresh build makes.
    fn mesh_changes_stay_local(
        voxel_size: f64,
        config: NativeCollisionNavigationConfig,
        [size, height]: [f32; 2],
        at: f32,
        most: u64,
    ) {
        let cell = config.cell_size as f32;
        let across = (WIDTH as f64 * config.cell_size / voxel_size) as i64;
        let voxels = (0..across).flat_map(|x| (0..across).map(move |z| [x, 0, z]));
        let (mut bridge, session) = bridge_with(Arc::new(
            VoxelCollisionScene::from_solid_voxels(voxel_size, 16, voxels).unwrap(),
        ));
        let mut publish = request(session, 0.0);
        publish.world_max.x *= cell;
        publish.world_max.z *= cell;
        publish.config = config;
        let first = bridge.replace_collision_navigation(&publish).unwrap();
        assert_eq!(first.derived_column_count, (WIDTH * WIDTH) as u64);
        let block = |x: f32| {
            let corner = |i: u32| NativeVec3 {
                x: if i & 1 == 0 { 0.0 } else { size },
                y: if i & 2 == 0 { 0.0 } else { height },
                z: if i & 4 == 0 { 0.0 } else { size },
            };
            let positions: Vec<NativeVec3> = (0..8).map(corner).collect();
            let indices: Vec<u32> = vec![
                0, 2, 1, 1, 2, 3, 4, 5, 6, 5, 7, 6, 0, 1, 4, 1, 5, 4, 2, 6, 3, 3, 6, 7, 0, 4, 2, 2,
                4, 6, 1, 3, 5, 3, 7, 5,
            ];
            (positions, indices, x)
        };
        let change = |bridge: &mut RuntimeSpatialBridge, at: Option<f32>| {
            let scene = bridge.sessions.get_mut(&session.value).unwrap();
            let id = engine_spatial::StaticMeshInstanceId(9);
            let asset = engine_spatial::StaticMeshAssetId(9);
            let (positions, indices, x) = block(at.unwrap_or(0.0));
            let mesh = engine_spatial::StaticMeshColliderAsset::new(
                asset,
                positions
                    .iter()
                    .map(|at| [f64::from(at.x), f64::from(at.y), f64::from(at.z)])
                    .collect(),
                indices.chunks(3).map(|t| [t[0], t[1], t[2]]).collect(),
            )
            .unwrap();
            let stands = at.is_some();
            scene
                .change_static_meshes(|session| {
                    Arc::make_mut(&mut session.scene).apply_static_mesh_residency(
                        stands.then_some(mesh),
                        stands.then(|| engine_spatial::StaticMeshColliderInstance {
                            id,
                            asset,
                            transform: engine_spatial::StaticMeshTransform {
                                translation: [f64::from(x), voxel_size, f64::from(8.0 * cell)],
                                ..Default::default()
                            },
                        }),
                        (!stands).then_some(asset),
                        (!stands).then_some(id),
                    )
                })
                .unwrap();
            let edited = bridge.replace_collision_navigation(&publish).unwrap();
            assert!(
                (1..=most).contains(&edited.derived_column_count),
                "{at:?} re-derived {} of {} columns",
                edited.derived_column_count,
                WIDTH * WIDTH
            );
            assert_eq!(
                published(bridge, session),
                from_scratch(bridge, session, publish)
            );
        };
        change(&mut bridge, Some(at * cell));
        change(&mut bridge, Some((at + 8.0) * cell));
        change(&mut bridge, None);
    }

    fn session_of(bridge: &RuntimeSpatialBridge) -> u64 {
        *bridge.sessions.keys().next().unwrap()
    }

    /// A goal on a floor no edge joins to the start's is answered from the
    /// publication's component labels, without a search: nothing visited,
    /// and the nearest cell is the start's floor's nearest the goal.
    #[test]
    fn no_path_across_components_reports_the_nearest_cell_without_a_search() {
        // Two floors separated by a wall the agent cannot step over.
        let mut voxels = Vec::new();
        for x in 0..8 {
            for z in 0..3 {
                voxels.push([x, 0, z]);
                if x == 4 {
                    voxels.extend([[x, 1, z], [x, 2, z], [x, 3, z]]);
                }
            }
        }
        let (mut bridge, session) = bridge_with(Arc::new(
            VoxelCollisionScene::from_solid_voxels(1.0, 16, voxels).unwrap(),
        ));
        let vec = |[x, y, z]: [f32; 3]| NativeVec3 { x, y, z };
        let receipt = bridge
            .replace_collision_navigation(&NativeCollisionNavigationReplaceRequest {
                session,
                world_min: vec([0.0, 0.0, 0.0]),
                world_max: vec([8.0, 3.0, 3.0]),
                config: flat_config(1.0, 1, 0.3, 1.6, 45.0),
                deferred: false,
            })
            .unwrap();
        assert_eq!(receipt.walkable_cell_count, 21);
        assert_eq!(receipt.component_count, 2);
        let state = &bridge.sessions[&session.value];
        let navigation = state.grid(0).unwrap();
        let (step, _) = evaluate_navigation_step_facts(
            state,
            navigation,
            NativeNavigationStepRequest {
                session,
                from: NativeVec3 {
                    x: 0.5,
                    y: 1.0,
                    z: 1.5,
                },
                target: NativeVec3 {
                    x: 7.5,
                    y: 1.0,
                    z: 1.5,
                },
                max_step_units: 1.0,
                max_visited: 4096,
                grid_id: 0,
                ..Default::default()
            },
        );
        assert_eq!(step.outcome, NativeNavigationPathOutcome::NoPath);
        assert_eq!(step.visited, 0);
        assert!(step.nearest_present);
        assert_eq!(
            (
                step.nearest_cell.x,
                step.nearest_cell.y,
                step.nearest_cell.z
            ),
            (3, 1, 1)
        );
        assert_eq!(
            (step.nearest.x, step.nearest.y, step.nearest.z),
            (3.5, 1.0, 1.5)
        );
    }

    /// A density edit on a reconstructed surface re-derives only the columns
    /// near it, and the result is what a fresh derivation gives.
    #[test]
    fn a_density_edit_on_a_reconstructed_floor_rederives_only_nearby_columns() {
        use engine_spatial::{
            MaterialSurface, SurfaceCharacter, SurfaceMaterials, SurfaceMeshOptions, SurfaceMode,
            VertexPlacement, VoxelDensityEdit, VoxelDensityEditService, VoxelDensityOperation,
            VoxelDensityShape,
        };
        let mut voxels = Vec::new();
        for x in -8..WIDTH + 8 {
            for z in -8..WIDTH + 8 {
                for y in 0..3 {
                    voxels.push([x, y, z]);
                }
            }
        }
        let options = SurfaceMeshOptions {
            mode: SurfaceMode::DualContouring,
            materials: SurfaceMaterials::new([(
                1,
                MaterialSurface {
                    mode: SurfaceMode::DualContouring,
                    character: SurfaceCharacter {
                        placement: VertexPlacement::Sharp,
                        crease_angle_degrees: 40.0,
                        roughness: 0.1,
                    },
                },
            )])
            .unwrap(),
            ..SurfaceMeshOptions::default()
        };
        let (mut bridge, session) = bridge_with(Arc::new(
            VoxelCollisionScene::from_solid_voxels_with_mesh_options(1.0, 16, voxels, options)
                .unwrap(),
        ));
        let publish = request(session, 0.0);
        let first = bridge.replace_collision_navigation(&publish).unwrap();
        assert_eq!(first.derived_column_count, (WIDTH * WIDTH) as u64);
        let scene = &mut bridge.sessions.get_mut(&session.value).unwrap();
        scene.change_collision(|scene| {
            let receipt = VoxelDensityEditService::apply(
                scene,
                &[VoxelDensityEdit::Brush {
                    shape: VoxelDensityShape::Sphere {
                        center: [16.0, 3.0, 16.0],
                        radius: 1.5,
                    },
                    operation: VoxelDensityOperation::Subtract,
                    material_slot: 1,
                }],
            )
            .unwrap();
            let changed = crate::voxel::collision_reach(
                scene,
                crate::voxel::voxel_box(scene, receipt.changed_min, receipt.changed_max_inclusive),
            );
            ((), vec![changed])
        });
        let edited = bridge.replace_collision_navigation(&publish).unwrap();
        assert!(
            edited.derived_column_count < (WIDTH * WIDTH / 4) as u64,
            "an edit near one column re-derived {} of {} columns",
            edited.derived_column_count,
            WIDTH * WIDTH
        );
        assert_eq!(
            published(&bridge, session),
            from_scratch(&bridge, session, publish)
        );
    }

    /// The downstream shape (#8999): a 64 x 64 x 32 box over relief of about
    /// ±16 cells, then a 12 m shift and an edit inside one chunk. Run with
    /// `cargo test --release -p csharp-engine-services --lib measure_ -- --ignored --nocapture`.
    #[test]
    #[ignore = "timing measurement"]
    fn measure_incremental_collision_navigation() {
        let mut voxels = Vec::new();
        for x in -8..96 {
            for z in -8..72 {
                let wave = ((x as f64 * 0.21).sin() + (z as f64 * 0.17).cos()) * 7.5;
                for y in 0..(16.0 + wave).round() as i64 {
                    voxels.push([x, y, z]);
                }
            }
        }
        let (mut bridge, session) = bridge_with(Arc::new(
            VoxelCollisionScene::from_solid_voxels(1.0, 16, voxels).unwrap(),
        ));
        let publish = |bridge: &mut RuntimeSpatialBridge, min_x: f32| {
            let mut request = request(session, min_x);
            request.world_max.x = min_x + 64.0;
            request.world_max.z = 64.0;
            request.world_max.y = 32.0;
            let started = Instant::now();
            let receipt = bridge.replace_collision_navigation(&request).unwrap();
            (started.elapsed(), receipt)
        };
        let (full, receipt) = publish(&mut bridge, 0.0);
        println!(
            "full: {full:?} derived {} cells {}",
            receipt.derived_column_count, receipt.walkable_cell_count
        );
        let (shift, receipt) = publish(&mut bridge, 12.0);
        println!(
            "12 m shift: {shift:?} derived {} reused {}",
            receipt.derived_column_count, receipt.reused_column_count
        );
        let (same, receipt) = publish(&mut bridge, 12.0);
        println!(
            "nothing changed: {same:?} derived {} reused {}",
            receipt.derived_column_count, receipt.reused_column_count
        );
        let edits: Vec<_> = (0..4)
            .flat_map(|dx| (0..4).map(move |dz| (dx, dz)))
            .map(|(dx, dz)| NativeVoxelEdit {
                state: 0,
                kind: NativeVoxelEditKind::Clear,
                address: NativeVoxelAddress {
                    x: 36 + dx,
                    y: 15,
                    z: 36 + dz,
                },
                material_slot: 0,
            })
            .collect();
        let voxel = crate::voxel::api(&mut bridge);
        let mut edited = NativeVoxelEditReceipt::default();
        let mut refusal = crate::operation_diagnostics::empty_receipt();
        let status = unsafe {
            (voxel.apply_edits)(
                voxel.context,
                &NativeVoxelEditTransaction {
                    session,
                    edits: edits.as_ptr(),
                    edits_len: edits.len(),
                    ..Default::default()
                },
                &mut edited,
                &mut refusal,
            )
        };
        assert_eq!(status, ABI_OK);
        let (edit, receipt) = publish(&mut bridge, 12.0);
        println!(
            "one-chunk edit: {edit:?} derived {} reused {}",
            receipt.derived_column_count, receipt.reused_column_count
        );
    }
}

/// Publication cost over a carved dungeon, as cubes and as reconstructed
/// surfaces. Run with
/// `cargo test --release -p csharp-engine-services --lib measure_dungeon -- --ignored --nocapture`.
#[cfg(test)]
mod cost {
    use super::*;
    use engine_spatial::{
        MaterialSurface, SurfaceCharacter, SurfaceMaterials, SurfaceMeshOptions, SurfaceMode,
        VertexPlacement,
    };

    const SIZE: i64 = 96;
    const HEIGHT: i64 = 40;

    /// Solid rock with a 4 × 4 grid of rooms at different floor heights,
    /// joined by corridors, in `scale` voxels per metre.
    fn dungeon(scale: i64) -> Vec<[i64; 3]> {
        let room = |x: i64, z: i64| -> Option<i64> {
            let (cx, cz) = (x / 24, z / 24);
            let (lx, lz) = (x % 24, z % 24);
            let floor = 8 + (cx * 3 + cz * 5) % 7;
            let in_room = (4..20).contains(&lx) && (4..20).contains(&lz);
            let corridor_x = (10..13).contains(&lz) && !(4..20).contains(&lx);
            let corridor_z = (10..13).contains(&lx) && !(4..20).contains(&lz);
            if in_room {
                Some(floor)
            } else if corridor_x || corridor_z {
                Some(8)
            } else {
                None
            }
        };
        let mut voxels = Vec::new();
        for x in 0..SIZE * scale {
            for z in 0..SIZE * scale {
                let open = room(x / scale, z / scale);
                for y in 0..HEIGHT * scale {
                    let metres = y / scale;
                    let carved = open.is_some_and(|floor| metres >= floor && metres < floor + 5);
                    if !carved {
                        voxels.push([x, y, z]);
                    }
                }
            }
        }
        voxels
    }

    fn scene(mode: SurfaceMode, roughness: f32, scale: i64) -> VoxelCollisionScene {
        let options = SurfaceMeshOptions {
            mode,
            materials: SurfaceMaterials::new([(
                1,
                MaterialSurface {
                    mode,
                    character: SurfaceCharacter {
                        placement: VertexPlacement::Sharp,
                        crease_angle_degrees: 40.0,
                        roughness,
                    },
                },
            )])
            .unwrap(),
            ..SurfaceMeshOptions::default()
        };
        VoxelCollisionScene::from_solid_voxels_with_mesh_options(
            1.0 / scale as f64,
            16,
            dungeon(scale),
            options,
        )
        .unwrap()
    }

    fn publish(scene: VoxelCollisionScene) -> (f64, NativeCollisionNavigationReplaceReceipt) {
        let mut bridge = RuntimeSpatialBridge::new();
        let session = bridge
            .create(NativeSpatialSessionConfig {
                collision_voxel_size: 1.0,
                collision_chunk_size: 16,
                voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
            })
            .unwrap();
        bridge.sessions.get_mut(&session.value).unwrap().scene = Arc::new(scene);
        let mut config = flat_config(1.0, 1, 0.3, 1.6, 45.0);
        config.maximum_cells = 1 << 20;
        config.vertical_search_cells = 3;
        let request = NativeCollisionNavigationReplaceRequest {
            session,
            world_min: NativeVec3 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            world_max: NativeVec3 {
                x: SIZE as f32,
                y: HEIGHT as f32,
                z: SIZE as f32,
            },
            config,
            deferred: false,
        };
        let started = std::time::Instant::now();
        let receipt = bridge.replace_collision_navigation(&request).unwrap();
        (started.elapsed().as_secs_f64() * 1000.0, receipt)
    }

    #[test]
    #[ignore = "a measurement, not a check"]
    fn measure_dungeon_publication_cost() {
        let only =
            std::env::args().find_map(|argument| argument.strip_prefix("case=").map(str::to_owned));
        for (name, mode, roughness, scale) in [
            ("cubes", SurfaceMode::GreedyCubes, 0.0, 1),
            ("faceted", SurfaceMode::DualContouring, 0.0, 1),
            ("faceted-rough", SurfaceMode::DualContouring, 0.1, 1),
            ("faceted-half-metre", SurfaceMode::DualContouring, 0.0, 2),
        ] {
            if only.as_deref().is_some_and(|only| only != name) {
                continue;
            }
            let built = std::time::Instant::now();
            let scene = scene(mode, roughness, scale);
            let build_ms = built.elapsed().as_secs_f64() * 1000.0;
            let (ms, receipt) = publish(scene);
            println!(
                "{name}: build {build_ms:.0} ms, publish {ms:.0} ms ({} us in the receipt), {} walkable, {} derived, {} edge tests, hash {:016x}",
                receipt.derivation_microseconds,
                receipt.walkable_cell_count,
                receipt.derived_column_count,
                receipt.edge_test_count,
                receipt.projection_hash
            );
        }
    }
}
