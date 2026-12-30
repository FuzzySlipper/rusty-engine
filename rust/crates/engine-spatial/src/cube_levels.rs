//! What a scene of cubes is drawn from far away (#12392): beside its own
//! voxels, worlds whose cubes are twice, four times and so on as wide, cut
//! into chunks of as many cubes. A section of level `n` is such a chunk: the
//! `2^n` chunks of the scene along each axis that it covers, in one mesh.
//!
//! The scene's voxels stay what collides, is picked and is edited; levels are
//! for drawing alone. They follow changes on a worker thread
//! ([`CubeLevelsRebuild`]), and until it is done they show what was there.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use core_space::{ChunkCoord, Direction6, VoxelGridSpec};
use svc_mesh::{chunks_around, SurfaceMeshOptions};
use svc_spatial::VoxelWorld;
use svc_volume::VoxelChunk;

use crate::surface_collision::in_parallel;
use crate::{
    next_mesh_state, place_mesh, placed_in, VoxelCollisionScene, VoxelMeshChunk, VoxelSurface,
};

/// How many levels a scene keeps beyond its own cubes. The last has cubes 128
/// times as wide, and is drawn from 64 times the distance the first is.
pub const CUBE_LEVELS: u32 = 7;

/// The levels of one scene, finest first.
#[derive(Clone)]
pub struct CubeLevels {
    levels: Vec<Level>,
    /// Which build of them this is: a rebuild of another is not installed.
    build: u64,
}

#[derive(Clone)]
struct Level {
    /// Its cubes. A section in which none stands has no chunk here.
    world: VoxelWorld,
    /// Every section over a chunk of the scene that holds a voxel, with its
    /// mesh where it has a face.
    sections: BTreeMap<ChunkCoord, Option<Arc<VoxelMeshChunk>>>,
}

/// What changed of each level, finest first.
struct Rebuilt(Vec<RebuiltLevel>);

struct RebuiltLevel {
    cells: Vec<(ChunkCoord, Option<Arc<VoxelChunk>>)>,
    /// `None` for a section over nothing now.
    sections: Vec<(ChunkCoord, Option<Option<Arc<VoxelMeshChunk>>>)>,
}

fn section_over(chunk: ChunkCoord) -> ChunkCoord {
    ChunkCoord::new(chunk.x >> 1, chunk.y >> 1, chunk.z >> 1)
}

fn sections_within(section: ChunkCoord) -> impl Iterator<Item = ChunkCoord> {
    (0..8).map(move |part| {
        ChunkCoord::new(
            section.x * 2 + (part & 1),
            section.y * 2 + (part >> 1 & 1),
            section.z * 2 + (part >> 2),
        )
    })
}

/// The grid whose cubes are `1 << level` as wide as `grid`'s.
fn level_grid(grid: VoxelGridSpec, level: u32) -> VoxelGridSpec {
    let width = grid.voxel_size() * f64::from(1 << level);
    VoxelGridSpec::new(grid.id(), width, grid.chunk_dims())
        .expect("a wider cell is a cell")
        .with_origin(grid.origin_world())
}

impl CubeLevels {
    /// Every level of `world`, built in parallel.
    fn build(world: &VoxelWorld, options: &SurfaceMeshOptions) -> Self {
        let levels = (1..=CUBE_LEVELS).map(|level| Level {
            world: VoxelWorld::new(level_grid(world.grid(), level)),
            sections: BTreeMap::new(),
        });
        let mut built = Self {
            levels: levels.collect(),
            build: next_mesh_state(),
        };
        let every = world.resident_chunks().map(|(chunk, _)| chunk).collect();
        let rebuilt = built.rebuild(world, every, options);
        built.install(rebuilt, world.grid());
        built
    }

    /// What the levels are once `changed` chunks of the scene are as `world`
    /// has them.
    fn rebuild<'a>(
        &'a self,
        world: &'a VoxelWorld,
        mut changed: BTreeSet<ChunkCoord>,
        options: &SurfaceMeshOptions,
    ) -> Rebuilt {
        let mut rebuilt = Vec::with_capacity(self.levels.len());
        // The sections of the level below that came, went or stayed.
        let mut there: BTreeMap<ChunkCoord, bool> = changed
            .iter()
            .map(|chunk| {
                (
                    *chunk,
                    world.get(*chunk).is_some_and(|held| !held.is_empty()),
                )
            })
            .collect();
        let mut finer: Cow<'a, VoxelWorld> = Cow::Borrowed(world);
        for (index, level) in self.levels.iter().enumerate() {
            if changed.is_empty() && there.is_empty() {
                break;
            }
            let is_there = |chunk: ChunkCoord| {
                there.get(&chunk).copied().unwrap_or_else(|| match index {
                    0 => world.get(chunk).is_some_and(|held| !held.is_empty()),
                    _ => self.levels[index - 1].sections.contains_key(&chunk),
                })
            };
            // A cube takes its look from what is around it too, so those near
            // a changed chunk may change theirs.
            let around = changed.iter().copied().flat_map(chunks_around);
            let reached: BTreeSet<_> = around.collect();
            let over: BTreeSet<_> = reached
                .iter()
                .chain(there.keys())
                .map(|chunk| section_over(*chunk))
                .collect();
            let over: Vec<_> = over.into_iter().collect();
            let made = in_parallel(&over, |section| {
                let stands = sections_within(section).any(is_there);
                let held = level.world.get(section);
                let child_reached = sections_within(section).any(|child| reached.contains(&child));
                if !child_reached {
                    return (stands, None, None);
                }
                let cells = svc_mesh::coarser_chunk(
                    &finer,
                    section,
                    held,
                    |chunk| changed.contains(&chunk),
                    options,
                );
                let differs = cells.as_ref() != held;
                let borders = differs.then(|| borders_changed(held, cells.as_ref()));
                (stands, cells.filter(|_| differs).map(Arc::new), borders)
            });
            let mut wide: Cow<'a, VoxelWorld> = Cow::Borrowed(&level.world);
            let mut cells = Vec::new();
            let mut meshed = BTreeSet::new();
            changed.clear();
            let mut now_there = BTreeMap::new();
            for (section, (stands, made, borders)) in over.into_iter().zip(made) {
                if stands != level.sections.contains_key(&section) {
                    now_there.insert(section, stands);
                }
                let Some(borders) = borders else { continue };
                match &made {
                    Some(chunk) => {
                        wide.to_mut().insert_shared(section, chunk.clone());
                    }
                    None => {
                        wide.to_mut().remove_shared(section);
                    }
                }
                cells.push((section, made));
                changed.insert(section);
                meshed.extend(sections_seeing(section, borders));
            }
            let meshed: Vec<_> = meshed.into_iter().collect();
            let meshes: BTreeMap<_, _> = in_parallel(&meshed, |section| {
                (
                    section,
                    section_mesh(&wide, section, index as u32 + 1, options),
                )
            })
            .into_iter()
            .collect();
            let sections = now_there
                .iter()
                .map(|(section, stands)| {
                    let mesh = meshes.get(section).cloned();
                    let held = || level.sections.get(section).cloned().flatten();
                    (*section, stands.then(|| mesh.unwrap_or_else(held)))
                })
                // Meshed for what stands beside them (or whose own cells changed
                // while presence stayed true).
                .chain(meshes.iter().filter_map(|(section, mesh)| {
                    let beside =
                        !now_there.contains_key(section) && level.sections.contains_key(section);
                    beside.then(|| (*section, Some(mesh.clone())))
                }))
                .collect();
            rebuilt.push(RebuiltLevel { cells, sections });
            there = now_there;
            if changed.is_empty() && there.is_empty() {
                break;
            }
            finer = wide;
        }
        Rebuilt(rebuilt)
    }

    /// Take in what a rebuild made, its meshes where `grid`, the scene's,
    /// places them. A mesh like the one a section has leaves that one.
    fn install(&mut self, rebuilt: Rebuilt, grid: VoxelGridSpec) {
        for (level, rebuilt) in self.levels.iter_mut().zip(rebuilt.0) {
            for (section, cells) in rebuilt.cells {
                match cells {
                    Some(cells) => level.world.insert_shared(section, cells),
                    None => level.world.remove_shared(section),
                };
            }
            for (section, mesh) in rebuilt.sections {
                let Some(mesh) = mesh else {
                    level.sections.remove(&section);
                    continue;
                };
                let mesh = mesh.map(|mesh| placed_in(grid, mesh));
                let held = level.sections.entry(section).or_default();
                let same = match (&*held, &mesh) {
                    (Some(held), Some(mesh)) => {
                        (held.content_hash, held.field_hash) == (mesh.content_hash, mesh.field_hash)
                            && held.translation == mesh.translation
                    }
                    _ => false,
                };
                if !same {
                    *held = mesh;
                }
            }
        }
    }

    fn rebased(&self, grid: VoxelGridSpec) -> Self {
        let levels = self.levels.iter().map(|level| Level {
            world: level.world.clone().with_world_origin(grid.origin_world()),
            sections: level
                .sections
                .iter()
                .map(|(section, mesh)| {
                    let mesh = mesh.as_ref();
                    (*section, mesh.map(|mesh| placed_in(grid, mesh.clone())))
                })
                .collect(),
        });
        Self {
            levels: levels.collect(),
            build: self.build,
        }
    }

    fn level(&self, level: u32) -> &Level {
        &self.levels[level as usize - 1]
    }

    /// The sections of `level`, 1 to [`CUBE_LEVELS`], over chunks that hold
    /// voxels.
    pub fn sections(&self, level: u32) -> impl Iterator<Item = [i64; 3]> + '_ {
        self.level(level)
            .sections
            .keys()
            .map(|section| section.to_array())
    }

    pub fn has_section(&self, level: u32, [x, y, z]: [i64; 3]) -> bool {
        let sections = &self.level(level).sections;
        sections.contains_key(&ChunkCoord::new(x, y, z))
    }

    /// A section's mesh: its `chunk` is the section, its groups' cells are
    /// wider, and all else is in the scene's voxels. `None` where it shows no
    /// face.
    pub fn section_mesh(&self, level: u32, [x, y, z]: [i64; 3]) -> Option<&Arc<VoxelMeshChunk>> {
        let sections = &self.level(level).sections;
        sections.get(&ChunkCoord::new(x, y, z))?.as_ref()
    }
}

/// What [`CubeLevels::rebuild`] reads of `world` to take in `changed` chunks,
/// in a world of its own: the chunks of the sections it reaches, and those
/// around them. A change of much of the world shares all of it.
fn chunks_read(world: &VoxelWorld, changed: &BTreeSet<ChunkCoord>) -> VoxelWorld {
    if changed.len() * 64 > world.resident_len() {
        return world.clone();
    }
    let reached = changed.iter().copied().flat_map(chunks_around);
    let sections: BTreeSet<_> = reached.map(section_over).collect();
    let read: BTreeSet<_> = sections
        .into_iter()
        .flat_map(sections_within)
        .flat_map(chunks_around)
        .collect();
    let mut part = VoxelWorld::new(world.grid());
    for chunk in read {
        if let Some(held) = world.get_shared(chunk) {
            part.insert_shared(chunk, Arc::clone(held));
        }
    }
    part
}

/// Which of its sides, edges and corners a chunk's changed cells touch: for
/// each axis whether its first and its last cells are among them.
fn borders_changed(was: Option<&VoxelChunk>, is: Option<&VoxelChunk>) -> [[bool; 2]; 3] {
    let (Some(was), Some(is)) = (was, is) else {
        return [[true; 2]; 3];
    };
    let [_, height, depth] = is.dims().to_array();
    let [last_y, last_z] = [height - 1, depth - 1];
    let mut borders = [[false; 2]; 3];
    let rows_differ = |y: u32, z: u32| !is.row(y, z).runs().eq(was.row(y, z).runs());
    for z in 0..depth {
        if !borders[1][0] && rows_differ(0, z) {
            borders[1][0] = true;
        }
        if !borders[1][1] && rows_differ(last_y, z) {
            borders[1][1] = true;
        }
        if borders[1][0] && borders[1][1] {
            break;
        }
    }
    for y in 0..height {
        if !borders[2][0] && rows_differ(y, 0) {
            borders[2][0] = true;
        }
        if !borders[2][1] && rows_differ(y, last_z) {
            borders[2][1] = true;
        }
        if borders[2][0] && borders[2][1] {
            break;
        }
    }
    'x_faces: for z in 0..depth {
        for y in 0..height {
            if !borders[0][0]
                && is.row(y, z).runs().next().map(|(v, _)| v)
                    != was.row(y, z).runs().next().map(|(v, _)| v)
            {
                borders[0][0] = true;
            }
            if !borders[0][1]
                && is.row(y, z).runs().last().map(|(v, _)| v)
                    != was.row(y, z).runs().last().map(|(v, _)| v)
            {
                borders[0][1] = true;
            }
            if borders[0][0] && borders[0][1] {
                break 'x_faces;
            }
        }
    }
    borders
}

/// The section and those beside it whose meshes read cells at the `borders`
/// of it that changed: a face looks one cell out, and its corners' shade at
/// the cells about them.
fn sections_seeing(
    section: ChunkCoord,
    borders: [[bool; 2]; 3],
) -> impl Iterator<Item = ChunkCoord> {
    let steps = borders.map(|[first, last]| {
        [-1, 0, 1]
            .into_iter()
            .filter(move |step| [first, true, last][(step + 1) as usize])
    });
    let [xs, ys, zs] = steps;
    xs.flat_map(move |x| {
        let zs = zs.clone();
        ys.clone().flat_map(move |y| {
            zs.clone()
                .map(move |z| ChunkCoord::new(section.x + x, section.y + y, section.z + z))
        })
    })
}

/// The mesh of a section of `world`, which is of `level`; `None` without a
/// face, or when it fails to build.
fn section_mesh(
    world: &VoxelWorld,
    section: ChunkCoord,
    level: u32,
    options: &SurfaceMeshOptions,
) -> Option<Arc<VoxelMeshChunk>> {
    let mesh = svc_mesh::mesh_voxel_chunk(world, section, options)?.ok()?;
    if mesh.groups().is_empty() {
        return None;
    }
    let mesh = place_mesh(world.grid(), section, mesh);
    Some(Arc::new(in_scene_voxels(mesh, level)))
}

/// A mesh of `level`'s cubes with its place, size and pictures counted in
/// the scene's voxels, so a wall's picture is as large at every level.
fn in_scene_voxels(mut mesh: VoxelMeshChunk, level: u32) -> VoxelMeshChunk {
    let wide = 1_u32 << level;
    mesh.origin_voxel = mesh.origin_voxel.map(|cell| cell * i64::from(wide));
    mesh.voxel_size /= wide as f32;
    mesh.size = mesh.size.map(|edge| edge * wide);
    match &mut mesh.surface {
        VoxelSurface::Cubes { shape, .. } => shape.tile_scale = f64::from(wide),
        VoxelSurface::Triangles(triangles) => {
            for tile in Arc::make_mut(&mut triangles.tile_coordinates) {
                *tile *= wide as f32;
            }
        }
    }
    mesh
}

/// The levels of a scene that keeps them, and what they lag behind.
#[derive(Clone)]
pub(crate) struct KeptLevels {
    levels: Arc<CubeLevels>,
    /// Takes a new value with every change to them.
    state: u64,
    /// The scene's chunks that changed since they were built, and those a
    /// worker is taking in.
    stale: BTreeSet<ChunkCoord>,
    building: BTreeSet<ChunkCoord>,
}

impl KeptLevels {
    pub fn build(world: &VoxelWorld, options: &SurfaceMeshOptions) -> Self {
        Self {
            levels: Arc::new(CubeLevels::build(world, options)),
            state: next_mesh_state(),
            stale: BTreeSet::new(),
            building: BTreeSet::new(),
        }
    }

    pub fn rebased(&self, grid: VoxelGridSpec) -> Self {
        Self {
            levels: Arc::new(self.levels.rebased(grid)),
            state: next_mesh_state(),
            ..self.clone()
        }
    }

    /// The levels no longer show these chunks as they are.
    pub fn changed(&mut self, chunks: impl IntoIterator<Item = ChunkCoord>) {
        self.stale.extend(chunks);
    }
}

impl VoxelCollisionScene {
    /// The levels it is drawn from far away, while it keeps them
    /// ([`Self::set_coarse_meshes`]) and its materials are all cubes.
    pub fn cube_levels(&self) -> Option<&CubeLevels> {
        self.cube_levels.as_ref().map(|kept| kept.levels.as_ref())
    }

    /// Identity of its levels, as [`Self::mesh_state`] is of its meshes; 0
    /// without any.
    pub fn cube_levels_state(&self) -> u64 {
        self.cube_levels.as_ref().map_or(0, |kept| kept.state)
    }

    /// The chunks whose latest change its levels do not show yet.
    pub fn chunks_ahead_of_levels(&self) -> impl Iterator<Item = [i64; 3]> + '_ {
        self.cube_levels
            .iter()
            .flat_map(|kept| kept.building.union(&kept.stale))
            .map(|chunk| chunk.to_array())
    }

    /// The faces missing on one `side` of a drawn piece, a section of
    /// `level` or, at 0, a chunk of the scene, where what is drawn beside it
    /// is of the wider level `beside` (`svc_mesh::mesh_level_seam`): a mesh
    /// placed as the piece's is. `None` when none is missing.
    pub fn level_seam(
        &self,
        (level, [x, y, z]): (u32, [i64; 3]),
        side: Direction6,
        beside: u32,
    ) -> Option<VoxelMeshChunk> {
        let levels = self.cube_levels()?;
        let world = |level| match level {
            0 => &self.voxel_world,
            level => &levels.level(level).world,
        };
        let coord = ChunkCoord::new(x, y, z);
        let mesh = svc_mesh::mesh_level_seam(
            (world(level), coord),
            side,
            (world(beside), beside - level),
            &self.mesh_options,
        )?
        .ok()?;
        let mesh = place_mesh(world(level).grid(), coord, mesh);
        Some(in_scene_voxels(mesh, level))
    }

    /// Take in, on a worker thread, the changes its levels do not show, to be
    /// installed once built ([`CubeLevelsRebuild::install`]); `None` when they
    /// show them all, or a rebuild is still to be installed.
    pub fn rebuild_cube_levels(&mut self) -> Option<CubeLevelsRebuild> {
        let kept = self.cube_levels.as_mut()?;
        if kept.stale.is_empty() || !kept.building.is_empty() {
            return None;
        }
        kept.building = std::mem::take(&mut kept.stale);
        let changed = kept.building.clone();
        let levels = Arc::clone(&kept.levels);
        let build = levels.build;
        let world = chunks_read(&self.voxel_world, &changed);
        let options = self.mesh_options.clone();
        let worker = std::thread::Builder::new()
            .name("rusty-cube-levels".to_owned())
            .spawn(move || levels.rebuild(&world, changed, &options));
        match worker {
            Ok(worker) => Some(CubeLevelsRebuild { build, worker }),
            // No thread to spare: another change asks again.
            Err(_) => {
                kept.stale = std::mem::take(&mut kept.building);
                None
            }
        }
    }
}

/// A scene's levels taking in its changes on a worker thread
/// ([`VoxelCollisionScene::rebuild_cube_levels`]).
pub struct CubeLevelsRebuild {
    build: u64,
    worker: std::thread::JoinHandle<Rebuilt>,
}

impl CubeLevelsRebuild {
    /// Whether it is built, so [`Self::install`] will not wait.
    pub fn is_built(&self) -> bool {
        self.worker.is_finished()
    }

    /// Wait for it and install it, whatever changed since: the levels show
    /// the scene as it was when this began. Levels built anew since then stay
    /// as they are.
    pub fn install(self, scene: &mut VoxelCollisionScene) {
        let rebuilt = self.worker.join().expect("meshing levels does not panic");
        let grid = scene.voxel_world.grid();
        let Some(kept) = &mut scene.cube_levels else {
            return;
        };
        if kept.levels.build != self.build {
            return;
        }
        Arc::make_mut(&mut kept.levels).install(rebuilt, grid);
        kept.building.clear();
        kept.state = next_mesh_state();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        MaterialVoxel, VoxelChunkIdentity, VoxelChunkPayload, VoxelChunkResidencyOperation,
        VoxelChunkResidencyService, VoxelEdit, VoxelEditService,
    };

    const EDGE: u32 = 8;

    fn height(x: i64, z: i64) -> i64 {
        9 + (x / 5 + z / 7).rem_euclid(6)
    }

    fn payload(chunk: [i64; 3]) -> VoxelChunkPayload {
        let edge = i64::from(EDGE);
        let voxels = (0..edge.pow(3)).map(|index| {
            let local = [index % edge, index / edge % edge, index / edge / edge];
            let [x, y, z]: [i64; 3] = std::array::from_fn(|axis| chunk[axis] * edge + local[axis]);
            match height(x, z) - y {
                i64::MIN..=0 => 0,
                1 => 1,
                _ => 2,
            }
        });
        VoxelChunkPayload::new([EDGE; 3], voxels.collect())
    }

    fn admit(chunks: impl IntoIterator<Item = [i64; 3]>) -> Vec<VoxelChunkResidencyOperation> {
        chunks
            .into_iter()
            .map(|chunk| VoxelChunkResidencyOperation::Admit {
                chunk: VoxelChunkIdentity::from(ChunkCoord::new(chunk[0], chunk[1], chunk[2])),
                payload: payload(chunk),
            })
            .collect()
    }

    fn land(x: std::ops::Range<i64>) -> impl Iterator<Item = [i64; 3]> {
        x.flat_map(|x| (0..2).flat_map(move |y| (-3..3).map(move |z| [x, y, z])))
    }

    fn scene() -> VoxelCollisionScene {
        let mut scene = VoxelCollisionScene::from_material_voxels(0.5, EDGE, []).unwrap();
        VoxelChunkResidencyService::apply(&mut scene, &admit(land(-4..4))).unwrap();
        scene.set_coarse_meshes(true);
        scene
    }

    fn settle(scene: &mut VoxelCollisionScene) {
        while let Some(rebuild) = scene.rebuild_cube_levels() {
            rebuild.install(scene);
        }
        assert_eq!(scene.chunks_ahead_of_levels().count(), 0);
    }

    /// Whether the scene's levels are those built from its voxels at once.
    fn assert_current(scene: &VoxelCollisionScene) {
        let kept = scene.cube_levels().unwrap();
        let built = CubeLevels::build(&scene.voxel_world, &scene.mesh_options);
        for (kept, built) in kept.levels.iter().zip(&built.levels) {
            let cells = |level: &Level| {
                let chunks = level.world.resident_chunks();
                chunks
                    .map(|(at, chunk)| (at, chunk.clone()))
                    .collect::<Vec<_>>()
            };
            assert!(cells(kept) == cells(built));
            assert_eq!(kept.sections, built.sections);
        }
    }

    #[test]
    fn levels_follow_edits_admissions_evictions_and_a_rebase() {
        let mut scene = scene();
        assert!(scene.keeps_coarse_meshes() && scene.coarse_mesh([0, 0, 0]).is_none());
        assert_current(&scene);

        // A hole across a corner of eight chunks, and two more changes while
        // a worker has the first.
        let hole = |x: i64| {
            let cells = (-3..3).flat_map(move |dx| (4..12).map(move |y| [x + dx, y, dx / 2]));
            cells
                .map(|address| VoxelEdit::Clear { address })
                .collect::<Vec<_>>()
        };
        let before = scene.cube_levels_state();
        VoxelEditService::apply(&mut scene, &hole(0)).unwrap();
        assert_eq!(scene.cube_levels_state(), before);
        assert!(scene.chunks_ahead_of_levels().count() > 0);
        let first = scene.rebuild_cube_levels().unwrap();
        assert!(scene.rebuild_cube_levels().is_none());
        VoxelEditService::apply(&mut scene, &hole(-17)).unwrap();
        let grid = scene.voxel_world.grid();
        first.install(&mut scene);
        assert_ne!(scene.cube_levels_state(), before);
        settle(&mut scene);
        assert_current(&scene);

        // The land goes on at one end and ends sooner at the other.
        let evicted = land(-4..-2).map(|[x, y, z]| VoxelChunkResidencyOperation::Evict {
            chunk: VoxelChunkIdentity::from(ChunkCoord::new(x, y, z)),
        });
        let operations: Vec<_> = evicted.chain(admit(land(4..7))).collect();
        let (_, meshes) =
            VoxelChunkResidencyService::apply_deferred(&mut scene, &operations).unwrap();
        meshes.install(&mut scene).unwrap();
        settle(&mut scene);
        assert_current(&scene);
        let levels = scene.cube_levels().unwrap();
        assert!(!levels.has_section(1, [-2, 0, 0]) && levels.has_section(1, [3, 0, 0]));

        // A section stands where the chunks it covers do, also once the world
        // moved about it.
        let mut scene = scene
            .rebased_candidate(core_space::WorldOrigin::new([16, 0, -8]), 1)
            .unwrap();
        settle(&mut scene);
        let chunk = scene.mesh_chunk([2, 0, -2]).unwrap();
        let section = scene.cube_levels().unwrap().section_mesh(1, [1, 0, -1]);
        assert_eq!(section.unwrap().translation, chunk.translation);
        assert_ne!(scene.voxel_world.grid().origin_world(), grid.origin_world());
        scene.set_coarse_meshes(false);
        assert!(scene.cube_levels().is_none() && !scene.keeps_coarse_meshes());
    }

    #[test]
    fn levels_take_in_a_material_that_begins_and_ends_to_glow() {
        // A line of 2 one cube wide in a wall of 1.
        let cells = (0..16).flat_map(|x| (0..16).map(move |y| [x, y, 0]));
        let wall = cells.map(|address| MaterialVoxel {
            state: 0,
            address,
            material_slot: if address[0] == 4 { 2 } else { 1 },
        });
        let mut scene = VoxelCollisionScene::from_material_voxels(0.5, EDGE, wall).unwrap();
        scene.set_coarse_meshes(true);
        let shown = |scene: &VoxelCollisionScene| {
            let section = scene.cube_levels().unwrap().section_mesh(1, [0, 0, 0]);
            let groups = section.unwrap().groups.iter();
            groups
                .map(|group| group.material_slot)
                .collect::<BTreeSet<_>>()
        };
        assert_eq!(shown(&scene), [1].into());
        let dark = scene
            .cube_levels()
            .unwrap()
            .section_mesh(1, [0, 0, 0])
            .cloned();
        scene.set_glowing_materials([2, 7].into());
        // The chunks that show it, and none for a slot nothing is made of.
        assert_eq!(scene.chunks_ahead_of_levels().count(), 2);
        settle(&mut scene);
        assert_eq!(shown(&scene), [1, 2].into());
        assert_current(&scene);
        scene.set_glowing_materials([2].into());
        assert_eq!(scene.chunks_ahead_of_levels().count(), 0);
        // Out again, it looks as it did before.
        scene.set_glowing_materials(BTreeSet::new());
        settle(&mut scene);
        let levels = scene.cube_levels().unwrap();
        assert_eq!(levels.section_mesh(1, [0, 0, 0]), dark.as_ref());
        assert_current(&scene);
    }

    #[test]
    fn a_section_is_as_large_as_what_it_covers_and_so_are_its_pictures() {
        let scene = scene();
        let levels = scene.cube_levels().unwrap();
        for level in 1..=CUBE_LEVELS {
            let Some(mesh) = levels.section_mesh(level, [0, 0, 0]) else {
                // Past level 5 this 8×2×6 test slab is thinner than a coarse cube.
                assert!(level > 5, "level {level} missing mesh");
                continue;
            };
            assert_eq!(mesh.origin_voxel, [0; 3]);
            assert_eq!(mesh.voxel_size, 0.5);
            assert_eq!(mesh.size, [EDGE << level; 3]);
            let drawn = mesh.triangles();
            let points = drawn.positions.as_chunks::<3>().0;
            let tiles = drawn.tile_coordinates.as_chunks::<2>().0;
            let normals = drawn.normals.as_chunks::<3>().0;
            for ((point, tile), normal) in points.iter().zip(tiles).zip(normals) {
                if normal[1] == 1.0 {
                    let place = [point[0] / 0.5, point[2] / 0.5].map(f32::abs);
                    let mut tile = tile.map(f32::abs);
                    if tile != place {
                        tile.reverse();
                    }
                    assert_eq!(tile, place);
                }
            }
        }
    }

    #[test]
    fn single_voxel_edit_that_vanishes_at_level_1_stops_cascading_higher_levels() {
        let mut scene = scene();
        assert_current(&scene);

        // Place a single isolated voxel inside an already-resident non-empty
        // chunk (y = 14 in chunk [0, 1, 0]): fewer than STANDS_FROM (4) voxels
        // in its 2×2×2 coarse block, so level 1's coarser chunk does not change
        // and presence does not flip.
        VoxelEditService::apply(
            &mut scene,
            &[VoxelEdit::Set {
                address: [4, 14, 4],
                material_slot: 1,
            }],
        )
        .unwrap();
        let levels = scene.cube_levels().unwrap();
        let changed: BTreeSet<ChunkCoord> = scene
            .chunks_ahead_of_levels()
            .map(|[x, y, z]| ChunkCoord::new(x, y, z))
            .collect();
        let rebuilt = levels.rebuild(&scene.voxel_world, changed, scene.mesh_options());
        assert_eq!(
            rebuilt.0.len(),
            1,
            "unchanged level 1 should short-circuit instead of cascading all {CUBE_LEVELS} levels"
        );
        assert!(rebuilt.0[0].cells.is_empty());
        assert!(rebuilt.0[0].sections.is_empty());
        settle(&mut scene);
        assert_current(&scene);

        // Verify `borders_changed` detects interior-only vs individual faces.
        let grid = scene.voxel_world.grid();
        let empty = VoxelChunk::new(grid.id(), grid.chunk_dims());
        let mut interior = empty.clone();
        interior
            .set(
                core_space::LocalVoxelCoord::new(2, 2, 2),
                core_voxel::VoxelValue::solid(core_voxel::VoxelMaterialId::new(1)),
            )
            .unwrap();
        assert_eq!(
            borders_changed(Some(&empty), Some(&interior)),
            [[false; 2]; 3]
        );

        let last = EDGE - 1;
        let mut corner = empty.clone();
        corner
            .set(
                core_space::LocalVoxelCoord::new(0, last, 0),
                core_voxel::VoxelValue::solid(core_voxel::VoxelMaterialId::new(1)),
            )
            .unwrap();
        assert_eq!(
            borders_changed(Some(&empty), Some(&corner)),
            [[true, false], [false, true], [true, false]]
        );
    }
}
