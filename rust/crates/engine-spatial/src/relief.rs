//! The relief of a scene of cubes (`svc_mesh::mesh_relief_chunk`): meshes of
//! the chunks near the viewer, made on worker threads as they are asked for
//! and kept while they are.
//!
//! The scene's voxels and its own meshes know nothing of it. A chunk that
//! changes has none until the new one is made, which
//! [`VoxelCollisionScene::await_relief`] waits for a little. One near a change
//! keeps what it had meanwhile.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use core_space::{ChunkCoord, VoxelGridSpec};
use svc_mesh::{mesh_relief_chunk, Reliefs, SurfaceMeshOptions, VoxelMesh, RELIEF_REACH};
use svc_spatial::VoxelWorld;
use svc_volume::VoxelChunk;

use crate::relief_work::{Asked, ReliefWork};
use crate::{next_mesh_state, place_mesh, placed_in, VoxelCollisionScene, VoxelMeshChunk};

/// A chunk's mesh with relief, and its seams toward chunks drawn without
/// (`svc_mesh::ReliefMesh`).
#[derive(Debug)]
pub struct ReliefPiece {
    pub mesh: Option<Arc<VoxelMeshChunk>>,
    pub seams: [Option<Arc<VoxelMeshChunk>>; 6],
}

/// A chunk and the 26 about it.
type Read = Vec<Option<Arc<VoxelChunk>>>;

#[derive(Default)]
struct Entry {
    /// What it was made of; for a chunk without relief, no piece.
    made: Option<(Read, Option<Arc<ReliefPiece>>)>,
    /// What it is being made of now.
    making: Option<(Read, Asked)>,
    /// Neither changed since the scene had the mesh state last looked at.
    looked: bool,
    /// Its piece has the faces that show now, though perhaps not their relief.
    fits: bool,
}

#[derive(Default)]
struct Entries {
    of: BTreeMap<[i64; 3], Entry>,
    /// The scene's mesh state when they were last looked at.
    mesh_state: u64,
    work: ReliefWork<([i64; 3], Option<ReliefPiece>)>,
}

struct Kept {
    reliefs: Arc<Reliefs>,
    entries: Mutex<Entries>,
    /// Takes a new value with each piece that is ready.
    state: AtomicU64,
}

/// The relief of a scene's chunks near the viewer. Copies of the scene share
/// it: each is kept with the voxels it was made of.
#[derive(Clone)]
pub(crate) struct KeptRelief(Arc<Kept>);

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

fn around(coord: ChunkCoord) -> impl Iterator<Item = ChunkCoord> {
    (0..27).map(move |part: i64| {
        let [x, y, z] = [part % 3 - 1, part / 3 % 3 - 1, part / 9 - 1];
        ChunkCoord::new(coord.x + x, coord.y + y, coord.z + z)
    })
}

const MIDDLE: usize = 13;

fn same(one: &Read, other: &Read) -> bool {
    let mut pairs = one.iter().zip(other);
    pairs.all(|(one, other)| match (one, other) {
        (Some(one), Some(other)) => Arc::ptr_eq(one, other),
        (None, None) => true,
        _ => false,
    })
}

/// Whether nothing changed in the chunk, or within `reach` cells of it in
/// those about it: its relief is the same as far as [`RELIEF_REACH`], and the
/// faces that show are with the next cells.
fn alike(one: &Read, other: &Read, reach: usize) -> bool {
    (0..27).all(|part| match (&one[part], &other[part]) {
        (None, None) => true,
        (Some(one), Some(other)) if Arc::ptr_eq(one, other) => true,
        (Some(one), Some(other)) if part != MIDDLE => {
            let size = one.dims().to_array().map(|edge| edge as usize);
            let by = [part % 3, part / 3 % 3, part / 9];
            let [xs, ys, zs] = std::array::from_fn(|axis| match by[axis] {
                0 => size[axis].saturating_sub(reach)..size[axis],
                1 => 0..size[axis],
                _ => 0..reach.min(size[axis]),
            });
            zs.into_iter().all(|z| {
                ys.clone().all(|y| {
                    let row = |chunk: &VoxelChunk| {
                        let row = chunk.row(y as u32, z as u32).columns(xs.clone());
                        row.runs().collect::<Vec<_>>()
                    };
                    row(one) == row(other)
                })
            })
        }
        _ => false,
    })
}

fn make(
    world: &VoxelWorld,
    coord: ChunkCoord,
    reliefs: &Reliefs,
    options: &SurfaceMeshOptions,
) -> Option<ReliefPiece> {
    let made = mesh_relief_chunk(world, coord, reliefs, options)?.ok()?;
    let place = |mesh| {
        Arc::new(place_mesh(
            world.grid(),
            coord,
            VoxelMesh::Cubes(Box::new(mesh)),
        ))
    };
    Some(ReliefPiece {
        mesh: made.mesh.map(place),
        seams: made.seams.map(|seam| seam.map(place)),
    })
}

impl KeptRelief {
    pub fn new(reliefs: Arc<Reliefs>) -> Self {
        Self(Arc::new(Kept {
            reliefs,
            entries: Mutex::default(),
            state: AtomicU64::new(next_mesh_state()),
        }))
    }

    /// None of it is right any more.
    pub fn renewed(&self) -> Self {
        Self::new(Arc::clone(&self.0.reliefs))
    }

    /// What is made, where `grid` places it.
    pub fn rebased(&self, grid: VoxelGridSpec) -> Self {
        let moved = self.renewed();
        let place = |mesh: &Option<Arc<VoxelMeshChunk>>| {
            (mesh.as_ref()).map(|mesh| placed_in(grid, Arc::clone(mesh)))
        };
        let held = lock(&self.0.entries);
        let entries = held.of.iter().filter_map(|(chunk, entry)| {
            let (read, piece) = entry.made.as_ref()?;
            let piece = piece.as_ref().map(|piece| {
                Arc::new(ReliefPiece {
                    mesh: place(&piece.mesh),
                    seams: std::array::from_fn(|side| place(&piece.seams[side])),
                })
            });
            let made = Some((read.clone(), piece));
            let entry = Entry {
                made,
                ..Entry::default()
            };
            Some((*chunk, entry))
        });
        lock(&moved.0.entries).of = entries.collect();
        moved
    }
}

impl VoxelCollisionScene {
    /// The relief of its materials, for [`Self::relief`]: a drawing of its
    /// chunks, of which nothing else in it knows.
    pub fn set_reliefs(&mut self, reliefs: Arc<Reliefs>) {
        if self.relief.as_ref().map(|kept| &*kept.0.reliefs) != Some(&*reliefs) {
            self.relief = (!reliefs.is_empty()).then(|| KeptRelief::new(reliefs));
        }
    }

    /// The relief of its materials; `None` where none has any.
    pub fn reliefs(&self) -> Option<&Arc<Reliefs>> {
        self.relief.as_ref().map(|kept| &kept.0.reliefs)
    }

    /// Identity of the relief that is taken in, as [`Self::mesh_state`] is of
    /// its meshes; 0 without any.
    pub fn relief_state(&self) -> u64 {
        (self.relief.as_ref()).map_or(0, |kept| kept.0.state.load(Relaxed))
    }

    /// Take in the relief that is made since the last call.
    pub fn take_in_relief(&self) {
        self.await_relief(&[], Duration::ZERO);
    }

    /// Look at what changed since the entries were last looked at.
    fn look_at_relief(&self, entries: &mut Entries) {
        if entries.mesh_state == self.mesh_state {
            return;
        }
        match self.dirty_chunks_since(entries.mesh_state) {
            Some(chunks) => {
                let coords = chunks.iter().map(|[x, y, z]| ChunkCoord::new(*x, *y, *z));
                for chunk in coords.flat_map(around).collect::<BTreeSet<_>>() {
                    if let Some(entry) = entries.of.get_mut(&chunk.to_array()) {
                        entry.looked = false;
                    }
                }
            }
            None => (entries.of.values_mut()).for_each(|entry| entry.looked = false),
        }
        entries.mesh_state = self.mesh_state;
    }

    /// A chunk with its relief; `None` for one without any. The first time, and
    /// after a change, it is made on a worker. Until it is taken in this is what
    /// it was before if that has the faces that show now, and `None` if not.
    pub fn relief(&self, chunk: [i64; 3]) -> Option<Arc<ReliefPiece>> {
        let kept = &self.relief.as_ref()?.0;
        let mut entries = lock(&kept.entries);
        self.look_at_relief(&mut entries);
        let entry = entries.of.entry(chunk).or_default();
        let held = |entry: &Entry| {
            let (_, piece) = entry.made.as_ref().filter(|_| entry.fits)?;
            piece.clone()
        };
        if std::mem::replace(&mut entry.looked, true) {
            return held(entry);
        }
        let coord = ChunkCoord::new(chunk[0], chunk[1], chunk[2]);
        let read: Read = around(coord)
            .map(|at| self.voxel_world.get_shared(at).cloned())
            .collect();
        let shows = (read[MIDDLE].as_ref()).is_some_and(|cells| kept.reliefs.may_show_on(cells));
        if !shows {
            entry.made = Some((read, None));
            entry.making = None;
            return None;
        }
        if let (Some((of, Some(_))), None) = (&mut entry.made, &entry.making) {
            if same(of, &read) || alike(of, &read, RELIEF_REACH) {
                *of = read;
                entry.fits = true;
                return held(entry);
            }
        }
        entry.fits = (entry.made.as_ref()).is_some_and(|(of, _)| alike(of, &read, 1));
        if (entry.making.as_ref()).is_some_and(|(of, _)| same(of, &read)) {
            return held(entry);
        }
        let piece = held(entry);
        let mut world = VoxelWorld::new(self.voxel_world.grid());
        for (at, held) in around(coord).zip(&read) {
            if let Some(held) = held {
                world.insert_shared(at, Arc::clone(held));
            }
        }
        let options = self.mesh_options.clone();
        let reliefs = Arc::clone(&kept.reliefs);
        // It was seen with its relief, and is whole cubes until this is made.
        let urgent = !entry.fits && matches!(entry.made, Some((_, Some(_))));
        let asked = (entries.work).ask(urgent, move || {
            (chunk, make(&world, coord, &reliefs, &options))
        });
        entries.of.entry(chunk).or_default().making = Some((read, asked));
        piece
    }

    /// Whether a chunk's relief is being made.
    pub fn is_relief_awaited(&self, chunk: [i64; 3]) -> bool {
        let entries = self.relief.as_ref().map(|kept| lock(&kept.0.entries));
        entries.is_some_and(|entries| {
            let entry = entries.of.get(&chunk);
            entry.is_some_and(|entry| entry.making.is_some())
        })
    }

    /// As [`Self::take_in_relief`], once every one of `chunks` that is being
    /// made is ready, or after `at_most`.
    pub fn await_relief(&self, chunks: &[[i64; 3]], at_most: Duration) {
        let Some(kept) = self.relief.as_ref().map(|kept| &kept.0) else {
            return;
        };
        let mut entries = lock(&kept.entries);
        let Entries { of, work, .. } = &mut *entries;
        let first = (chunks.iter().filter_map(|chunk| of.get(chunk)))
            .filter_map(|entry| Some(&entry.making.as_ref()?.1));
        for (job, (chunk, piece)) in work.take_in(first, at_most) {
            let entry = of.get_mut(&chunk);
            // Asked for again of something newer, or no longer near.
            let Some(entry) = entry
                .filter(|entry| (entry.making.as_ref()).is_some_and(|(_, asked)| asked.is(job)))
            else {
                continue;
            };
            let (read, _) = entry.making.take().expect("it was asked for");
            entry.made = Some((read, piece.map(Arc::new)));
            entry.fits = true;
            kept.state.store(next_mesh_state(), Relaxed);
        }
    }

    /// Forget the relief of all chunks but these.
    pub fn keep_relief(&self, near: &BTreeSet<[i64; 3]>) {
        if let Some(kept) = &self.relief {
            lock(&kept.0.entries)
                .of
                .retain(|chunk, _| near.contains(chunk));
        }
    }
}

#[cfg(test)]
mod tests {
    use svc_mesh::CubeRelief;

    use super::*;
    use crate::{MaterialVoxel, VoxelEdit, VoxelEditService};

    const EDGE: u32 = 16;
    const LONG: Duration = Duration::from_secs(30);

    /// A wall of 1 two thick, before a floor of 2.
    fn scene() -> VoxelCollisionScene {
        let wall = (0..48).flat_map(|x| (0..32).flat_map(move |y| (0..2).map(move |z| [x, y, z])));
        let floor = (0..48).flat_map(|x| (2..32).map(move |z| [x, 0, z]));
        let voxels = wall.map(|at| (at, 1)).chain(floor.map(|at| (at, 2)));
        let voxels = voxels.map(|(address, material_slot)| MaterialVoxel {
            state: 0,
            address,
            material_slot,
        });
        let mut scene = VoxelCollisionScene::from_material_voxels(0.5, EDGE, voxels).unwrap();
        let cut = vec![true, false, false, false];
        let relief = Arc::new(CubeRelief::new(2, cut, 0, 0.0).unwrap());
        scene.set_reliefs(Arc::new(Reliefs::of([(1, relief)])));
        scene
    }

    fn cut(scene: &mut VoxelCollisionScene, address: [i64; 3]) {
        VoxelEditService::apply(scene, &[VoxelEdit::Clear { address }]).unwrap();
    }

    fn ready(scene: &VoxelCollisionScene, chunk: [i64; 3]) -> Option<Arc<ReliefPiece>> {
        scene.relief(chunk);
        scene.await_relief(&[chunk], LONG);
        scene.relief(chunk)
    }

    #[test]
    fn relief_is_made_as_it_is_asked_for_and_only_where_there_is_any() {
        let scene = scene();
        let state = scene.relief_state();
        assert!(scene.relief([1, 0, 0]).is_none(), "not made yet");
        let piece = ready(&scene, [1, 0, 0]).unwrap();
        assert_ne!(scene.relief_state(), state);
        let plain = scene.mesh_chunk([1, 0, 0]).unwrap();
        let mesh = piece.mesh.as_ref().unwrap();
        assert_eq!(mesh.translation, plain.translation);
        assert!(mesh.index_count() > plain.index_count());
        // A cut at the chunk's border shows a side of what is beside it.
        assert!(piece.seams[0].is_some());
        // The floor before it has no picture.
        let state = scene.relief_state();
        assert!(ready(&scene, [1, 0, 1]).is_none());
        assert_eq!(scene.relief_state(), state);
        // Forgotten, it is made anew.
        scene.keep_relief(&BTreeSet::new());
        assert!(scene.relief([1, 0, 0]).is_none());
    }

    #[test]
    fn a_change_makes_again_what_it_reaches_and_its_old_faces_are_gone_at_once() {
        let mut scene = scene();
        let chunks = [[0, 0, 0], [1, 0, 0], [2, 0, 0]];
        let now = |scene: &VoxelCollisionScene| chunks.map(|chunk| scene.relief(chunk));
        let is =
            |one: &Option<Arc<ReliefPiece>>, other: &Option<Arc<ReliefPiece>>| match (one, other) {
                (Some(one), Some(other)) => Arc::ptr_eq(one, other),
                _ => false,
            };
        let before = chunks.map(|chunk| ready(&scene, chunk));
        // Two cells within the third: the second shows what it did.
        cut(&mut scene, [34, 8, 1]);
        let at_once = now(&scene);
        assert!(is(&at_once[0], &before[0]) && is(&at_once[1], &before[1]));
        assert!(at_once[2].is_none(), "the hole is not in it");
        assert!(scene.is_relief_awaited(chunks[2]));
        let then = chunks.map(|chunk| ready(&scene, chunk));
        assert!(then[2].is_some() && !is(&then[2], &before[2]));
        // At the border of the two: a side of the second shows that did not.
        cut(&mut scene, [32, 8, 1]);
        let at_once = now(&scene);
        assert!(is(&at_once[0], &before[0]), "far from it");
        assert!(at_once[1].is_none() && at_once[2].is_none());
        let after = chunks.map(|chunk| ready(&scene, chunk));
        assert!(is(&after[0], &before[0]) && !scene.is_relief_awaited(chunks[0]));
        assert!(after[1].is_some() && !is(&after[1], &then[1]));
        assert!(after[2].is_some() && !is(&after[2], &then[2]));
    }

    #[test]
    fn a_rebase_moves_relief_and_other_pictures_make_it_again() {
        let mut scene = scene();
        let before = ready(&scene, [1, 0, 0]).unwrap();
        let grid = scene.voxel_world.grid();
        let origin = core_space::WorldPos::new(8.0, 0.0, 0.0);
        let moved = scene
            .relief
            .as_ref()
            .unwrap()
            .rebased(grid.with_origin(origin));
        scene.relief = Some(moved);
        let after = scene.relief([1, 0, 0]).unwrap();
        let place = |piece: &ReliefPiece| piece.mesh.as_ref().unwrap().translation[0];
        assert_eq!(place(&after), place(&before) + 8.0);

        let same = Arc::new(Reliefs::clone(scene.reliefs().unwrap()));
        scene.set_reliefs(same);
        assert!(scene.relief([1, 0, 0]).is_some());
        scene.set_reliefs(Arc::default());
        assert!(scene.relief([1, 0, 0]).is_none() && scene.reliefs().is_none());
    }
}
