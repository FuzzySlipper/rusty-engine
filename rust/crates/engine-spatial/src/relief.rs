//! The relief of a scene's cubes (`svc_mesh::mesh_relief_chunk`): meshes of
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
use std::time::{Duration, Instant};

use core_space::{ChunkCoord, VoxelGridSpec};
use svc_mesh::{ReliefMesh, Reliefs, SurfaceMeshOptions, VoxelMesh, RELIEF_REACH};
use svc_spatial::VoxelWorld;
use svc_volume::VoxelChunk;

use crate::relief_work::{Asked, ReliefWork};
use crate::{next_mesh_state, place_mesh, placed_in, VoxelCollisionScene, VoxelMeshChunk};

/// Maximum non-urgent streaming relief jobs kept in flight per scene so fast
/// movement never builds an unbounded backlog of chunk snapshots.
const MAX_IN_FLIGHT: usize = 64;

/// A chunk's mesh with relief, and its seams toward chunks drawn without
/// (`svc_mesh::ReliefMesh`).
#[derive(Debug)]
pub struct ReliefPiece {
    pub mesh: Option<Arc<VoxelMeshChunk>>,
    pub seams: [Option<Arc<VoxelMeshChunk>>; 6],
}

/// Result of a single-lock batch relief query: currently usable relief pieces
/// plus chunks whose relief is still building or queued.
pub type ReliefBatch = (BTreeMap<[i64; 3], Arc<ReliefPiece>>, BTreeSet<[i64; 3]>);

/// A chunk and the 26 about it.
type Read = Vec<Option<Arc<VoxelChunk>>>;

#[derive(Default)]
struct Entry {
    /// What it was made of; for a chunk without relief, no piece.
    made: Option<(Read, Option<Arc<ReliefPiece>>)>,
    /// What it is being made of now, together with its queue priority
    /// (`0` for urgent edits, `>= 1` for distance-ranked streaming).
    making: Option<(Read, Asked, u64)>,
    /// Deferred streaming job waiting for an in-flight slot, with its priority.
    pending: Option<(Read, u64)>,
    /// Neither changed since the scene had the mesh state last looked at.
    looked: bool,
    /// Its piece has the faces that show now, though perhaps not their relief.
    fits: bool,
}

impl Entry {
    fn held(&self) -> Option<Arc<ReliefPiece>> {
        let (_, piece) = self.made.as_ref().filter(|_| self.fits)?;
        piece.clone()
    }

    fn is_awaited(&self) -> bool {
        self.making.is_some() || self.pending.is_some()
    }
}

#[derive(Default)]
struct Entries {
    of: BTreeMap<[i64; 3], Entry>,
    /// The scene's mesh state when they were last looked at.
    mesh_state: u64,
    work: ReliefWork<([i64; 3], Option<ReliefPiece>)>,
    /// Count of entries with `making.is_some()`.
    in_flight: usize,
    /// Deferred streaming chunks sorted by descending priority so `pop()`
    /// yields the closest chunk next.
    pending_order: Vec<(u64, [i64; 3])>,
}

struct Kept {
    reliefs: Arc<Reliefs>,
    /// Immutable identity of this `KeptRelief` instance (changes on
    /// `set_reliefs` / `renewed` / `rebased`, never on chunk completions).
    epoch: u64,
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
                    one.row(y as u32, z as u32)
                        .columns(xs.clone())
                        .runs()
                        .eq(other.row(y as u32, z as u32).columns(xs.clone()).runs())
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
    let made = ReliefMesh::for_chunk_if_cut(world, coord, reliefs, options)?.ok()??;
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

/// Quantized squared distance priority (`>= 1`, reserving `0` for urgent edits)
/// from `focus` to `chunk`'s center in world space.
fn stream_priority(grid: VoxelGridSpec, chunk: [i64; 3], focus: [f64; 3]) -> u64 {
    let origin = grid.origin_world().to_array();
    let dims = grid.chunk_dims().to_array();
    let voxel = grid.voxel_size();
    let dist_sq: f64 = (0..3)
        .map(|axis| {
            let extent = f64::from(dims[axis]) * voxel;
            let center = origin[axis] + (chunk[axis] as f64 + 0.5) * extent;
            let delta = center - focus[axis];
            delta * delta
        })
        .sum();
    if !dist_sq.is_finite() {
        return u64::MAX / 2;
    }
    let quantized = (dist_sq * 16.0)
        .round()
        .clamp(0.0, (u64::MAX / 2 - 2) as f64) as u64;
    1 + quantized
}

impl KeptRelief {
    pub fn new(reliefs: Arc<Reliefs>) -> Self {
        let state = next_mesh_state();
        Self(Arc::new(Kept {
            reliefs,
            epoch: state,
            entries: Mutex::default(),
            state: AtomicU64::new(state),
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

    /// Identity of the active relief set; changes only when [`Self::set_reliefs`]
    /// installs a new set or clears relief, never when individual chunks finish.
    pub fn relief_epoch(&self) -> u64 {
        (self.relief.as_ref()).map_or(0, |kept| kept.0.epoch)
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

    fn submit_relief_job(
        &self,
        kept: &Kept,
        entries: &mut Entries,
        chunk: [i64; 3],
        read: Read,
        priority: u64,
    ) {
        let coord = ChunkCoord::new(chunk[0], chunk[1], chunk[2]);
        let mut world = VoxelWorld::new(self.voxel_world.grid());
        for (at, held) in around(coord).zip(&read) {
            if let Some(held) = held {
                world.insert_shared(at, Arc::clone(held));
            }
        }
        let options = self.mesh_options.clone();
        let reliefs = Arc::clone(&kept.reliefs);
        let asked = entries.work.ask_prioritized(priority, move || {
            (chunk, make(&world, coord, &reliefs, &options))
        });
        let entry = entries.of.entry(chunk).or_default();
        if entry.making.is_none() {
            entries.in_flight += 1;
        }
        entry.pending = None;
        entry.making = Some((read, asked, priority));
    }

    fn pump_pending_relief(&self, kept: &Kept, entries: &mut Entries) {
        while entries.in_flight < MAX_IN_FLIGHT {
            let Some((_, chunk)) = entries.pending_order.pop() else {
                break;
            };
            let Some((read, priority)) = entries
                .of
                .get_mut(&chunk)
                .filter(|entry| entry.making.is_none())
                .and_then(|entry| entry.pending.take())
            else {
                continue;
            };
            self.submit_relief_job(kept, entries, chunk, read, priority);
        }
    }

    /// Inspect `chunk` under an already-held `entries` lock. Returns its
    /// currently usable relief piece (if any) plus an optional `(read, urgent)`
    /// if a new relief build is needed.
    fn inspect_entry(
        &self,
        kept: &Kept,
        entries: &mut Entries,
        chunk: [i64; 3],
    ) -> (Option<Arc<ReliefPiece>>, Option<(Read, bool)>) {
        let entry = entries.of.entry(chunk).or_default();
        if std::mem::replace(&mut entry.looked, true) {
            return (entry.held(), None);
        }
        let coord = ChunkCoord::new(chunk[0], chunk[1], chunk[2]);
        let read: Read = around(coord)
            .map(|at| self.voxel_world.get_shared(at).cloned())
            .collect();
        let shows = (read[MIDDLE].as_ref())
            .is_some_and(|cells| kept.reliefs.may_show_in(cells, &self.mesh_options));
        if !shows {
            if entry.making.take().is_some() {
                entries.in_flight = entries.in_flight.saturating_sub(1);
            }
            entry.pending = None;
            entry.made = Some((read, None));
            return (None, None);
        }
        if let Some((of, _)) = &mut entry.made {
            if same(of, &read) || alike(of, &read, RELIEF_REACH) {
                *of = read;
                if entry.making.take().is_some() {
                    entries.in_flight = entries.in_flight.saturating_sub(1);
                }
                entry.pending = None;
                entry.fits = true;
                return (entry.held(), None);
            }
        }
        entry.fits = (entry.made.as_ref()).is_some_and(|(of, _)| alike(of, &read, 1));
        if (entry.making.as_ref()).is_some_and(|(of, _, _)| same(of, &read))
            || (entry.pending.as_ref()).is_some_and(|(of, _)| same(of, &read))
        {
            return (entry.held(), None);
        }
        // Input changed: supersede any obsolete pending or in-flight work for
        // this chunk so only the latest snapshot is scheduled or accepted.
        if entry.making.take().is_some() {
            entries.in_flight = entries.in_flight.saturating_sub(1);
        }
        entry.pending = None;
        let piece = entry.held();
        // It was seen with its relief, and is whole cubes until this is made.
        let urgent = !entry.fits && matches!(entry.made, Some((_, Some(_))));
        (piece, Some((read, urgent)))
    }

    /// A chunk with its relief; `None` for one without any. The first time, and
    /// after a change, it is made on a worker. Until it is taken in this is what
    /// it was before if that has the faces that show now, and `None` if not.
    pub fn relief(&self, chunk: [i64; 3]) -> Option<Arc<ReliefPiece>> {
        let kept = &self.relief.as_ref()?.0;
        let mut entries = lock(&kept.entries);
        self.look_at_relief(&mut entries);
        let (piece, need) = self.inspect_entry(kept, &mut entries, chunk);
        if let Some((read, urgent)) = need {
            let priority = if urgent { 0 } else { u64::MAX / 2 };
            self.submit_relief_job(kept, &mut entries, chunk, read, priority);
        }
        piece
    }

    /// Single-lock batch relief lookup, eviction of chunks outside `near`, and
    /// distance-prioritized bounded job scheduling around `focus`.
    /// Returns `(ready_pieces, awaited_chunks)` where `awaited_chunks` names
    /// every chunk in `near` whose relief is currently making or queued.
    pub fn relief_batch(&self, near: &BTreeSet<[i64; 3]>, focus: [f64; 3]) -> ReliefBatch {
        let Some(kept) = self.relief.as_ref().map(|kept| &kept.0) else {
            return (BTreeMap::new(), BTreeSet::new());
        };
        let grid = self.voxel_world.grid();
        let mut entries = lock(&kept.entries);
        self.look_at_relief(&mut entries);

        // Drop entries outside `near`, keeping `in_flight` accurate and
        // cancelling any abandoned `Asked` handles immediately.
        let mut removed_in_flight = 0_usize;
        entries.of.retain(|chunk, entry| {
            let keep = near.contains(chunk);
            if !keep && entry.making.is_some() {
                removed_in_flight += 1;
            }
            keep
        });
        entries.in_flight = entries.in_flight.saturating_sub(removed_in_flight);

        let mut ready = BTreeMap::new();
        let mut awaited = BTreeSet::new();
        let mut urgent_jobs: Vec<([i64; 3], Read)> = Vec::new();
        let mut stream_jobs: Vec<(u64, [i64; 3], Read)> = Vec::new();

        for &chunk in near {
            let (piece, need) = self.inspect_entry(kept, &mut entries, chunk);
            if let Some(piece) = piece {
                ready.insert(chunk, piece);
            }
            if let Some((read, urgent)) = need {
                awaited.insert(chunk);
                if urgent {
                    urgent_jobs.push((chunk, read));
                } else {
                    let priority = stream_priority(grid, chunk, focus);
                    stream_jobs.push((priority, chunk, read));
                }
            } else if entries.of.get(&chunk).is_some_and(Entry::is_awaited) {
                awaited.insert(chunk);
            }
        }

        // Urgent edit jobs always run immediately at priority 0.
        for (chunk, read) in urgent_jobs {
            self.submit_relief_job(kept, &mut entries, chunk, read, 0);
        }

        // Re-rank existing pending jobs for the current `focus` alongside new
        // streaming jobs so the closest chunks always enter workers first.
        for (&chunk, entry) in &mut entries.of {
            if let Some((read, _)) = entry.pending.take() {
                let priority = stream_priority(grid, chunk, focus);
                stream_jobs.push((priority, chunk, read));
            }
        }
        stream_jobs.sort_unstable_by_key(|(priority, chunk, _)| (*priority, *chunk));

        // If moving fast left distant streaming jobs in flight while much closer
        // chunks just entered `near`, evict the farthest in-flight non-urgent
        // jobs back to `pending` so closer work runs immediately.
        if !stream_jobs.is_empty() && entries.in_flight >= MAX_IN_FLIGHT {
            let mut active_stream: Vec<(u64, [i64; 3])> = entries
                .of
                .iter()
                .filter_map(|(&chunk, entry)| {
                    let (_, _, prio) = entry.making.as_ref()?;
                    (*prio > 0).then(|| (stream_priority(grid, chunk, focus), chunk))
                })
                .collect();
            // Farthest first.
            active_stream.sort_unstable_by_key(|a| std::cmp::Reverse(a.0));
            let mut demoted = Vec::new();
            let mut active_iter = active_stream.into_iter();
            for (new_prio, _, _) in &stream_jobs {
                let Some((far_prio, far_chunk)) = active_iter.next() else {
                    break;
                };
                if *new_prio >= far_prio {
                    break;
                }
                if let Some(entry) = entries.of.get_mut(&far_chunk) {
                    if let Some((read, _, _)) = entry.making.take() {
                        entries.in_flight = entries.in_flight.saturating_sub(1);
                        demoted.push((far_prio, far_chunk, read));
                    }
                }
            }
            if !demoted.is_empty() {
                stream_jobs.extend(demoted);
                stream_jobs.sort_unstable_by_key(|(priority, chunk, _)| (*priority, *chunk));
            }
        }

        entries.pending_order.clear();
        for (priority, chunk, read) in stream_jobs {
            if entries.in_flight < MAX_IN_FLIGHT {
                self.submit_relief_job(kept, &mut entries, chunk, read, priority);
            } else {
                entries.of.entry(chunk).or_default().pending = Some((read, priority));
                entries.pending_order.push((priority, chunk));
            }
        }
        // Reverse so `pop()` returns the lowest priority (closest chunk) first.
        entries.pending_order.reverse();

        (ready, awaited)
    }

    /// Single-lock poll of `chunks` that were previously awaited, returning
    /// every chunk in `chunks` that is no longer making/pending together with
    /// its resulting relief piece (`None` if no relief was produced).
    pub fn poll_ready_relief(
        &self,
        chunks: &BTreeSet<[i64; 3]>,
    ) -> Vec<([i64; 3], Option<Arc<ReliefPiece>>)> {
        if chunks.is_empty() {
            return Vec::new();
        }
        let Some(kept) = self.relief.as_ref().map(|kept| &kept.0) else {
            return chunks.iter().map(|&chunk| (chunk, None)).collect();
        };
        let entries = lock(&kept.entries);
        let mut finished = Vec::new();
        for &chunk in chunks {
            match entries.of.get(&chunk) {
                Some(entry) if !entry.is_awaited() => {
                    finished.push((chunk, entry.held()));
                }
                None => {
                    finished.push((chunk, None));
                }
                _ => {}
            }
        }
        finished
    }

    /// Whether a chunk's relief is being made or queued.
    pub fn is_relief_awaited(&self, chunk: [i64; 3]) -> bool {
        let entries = self.relief.as_ref().map(|kept| lock(&kept.0.entries));
        entries.is_some_and(|entries| entries.of.get(&chunk).is_some_and(Entry::is_awaited))
    }

    /// As [`Self::take_in_relief`], once every one of `chunks` that is being
    /// made is ready, or after `at_most`.
    pub fn await_relief(&self, chunks: &[[i64; 3]], at_most: Duration) {
        let Some(kept) = self.relief.as_ref().map(|kept| &kept.0) else {
            return;
        };
        let mut entries = lock(&kept.entries);
        // Promote any explicitly awaited pending chunks straight to workers at
        // urgent priority so `await_relief` never blocks waiting for slots.
        for &chunk in chunks {
            let pending = entries
                .of
                .get_mut(&chunk)
                .filter(|entry| entry.making.is_none())
                .and_then(|entry| entry.pending.take());
            if let Some((read, _)) = pending {
                self.submit_relief_job(kept, &mut entries, chunk, read, 0);
            }
        }

        let until = Instant::now() + at_most;
        loop {
            let taken = {
                let Entries { of, work, .. } = &mut *entries;
                let first = (chunks.iter().filter_map(|chunk| of.get(chunk)))
                    .filter_map(|entry| Some(&entry.making.as_ref()?.1));
                let left = until.saturating_duration_since(Instant::now());
                work.take_in(first, left)
            };
            let mut completed_any = false;
            for (job, (chunk, piece)) in taken {
                let entry = entries.of.get_mut(&chunk);
                // Asked for again of something newer, or no longer near.
                let Some(entry) = entry.filter(|entry| {
                    (entry.making.as_ref()).is_some_and(|(_, asked, _)| asked.is(job))
                }) else {
                    continue;
                };
                let (read, _, _) = entry.making.take().expect("it was asked for");
                entry.made = Some((read, piece.map(Arc::new)));
                entry.fits = true;
                entries.in_flight = entries.in_flight.saturating_sub(1);
                completed_any = true;
            }
            if completed_any {
                kept.state.store(next_mesh_state(), Relaxed);
            }
            self.pump_pending_relief(kept, &mut entries);
            let still_waiting = !at_most.is_zero()
                && Instant::now() < until
                && chunks
                    .iter()
                    .any(|chunk| entries.of.get(chunk).is_some_and(|e| e.making.is_some()));
            if !still_waiting {
                break;
            }
        }
    }

    /// Forget the relief of all chunks but these.
    pub fn keep_relief(&self, near: &BTreeSet<[i64; 3]>) {
        if let Some(kept) = &self.relief {
            let mut entries = lock(&kept.0.entries);
            let mut removed_in_flight = 0_usize;
            entries.of.retain(|chunk, entry| {
                let keep = near.contains(chunk);
                if !keep && entry.making.is_some() {
                    removed_in_flight += 1;
                }
                keep
            });
            entries.in_flight = entries.in_flight.saturating_sub(removed_in_flight);
            entries
                .pending_order
                .retain(|(_, chunk)| near.contains(chunk));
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

    #[test]
    fn relief_batch_keeps_epoch_stable_bounds_in_flight_and_polls_ready() {
        let mut scene = scene();
        let epoch0 = scene.relief_epoch();
        assert_ne!(epoch0, 0);

        let near = BTreeSet::from([[0, 0, 0], [1, 0, 0], [2, 0, 0], [1, 0, 1]]);
        let (ready_now, awaited) = scene.relief_batch(&near, [12.0, 4.0, 0.5]);
        assert!(ready_now.is_empty());
        // [1, 0, 1] is plain floor material 2 -> not awaited; the 3 wall chunks are.
        assert_eq!(awaited, BTreeSet::from([[0, 0, 0], [1, 0, 0], [2, 0, 0]]));
        let awaited_vec: Vec<_> = awaited.iter().copied().collect();
        scene.await_relief(&awaited_vec, LONG);
        // Completing chunks updates `relief_state`, NOT `relief_epoch`.
        assert_eq!(scene.relief_epoch(), epoch0);
        let finished = scene.poll_ready_relief(&awaited);
        assert_eq!(finished.len(), 3);
        assert!(finished.iter().all(|(_, piece)| piece.is_some()));

        // Replacing reliefs bumps `relief_epoch`.
        let other = Arc::new(CubeRelief::new(2, vec![true, true, false, false], 0, 0.0).unwrap());
        scene.set_reliefs(Arc::new(Reliefs::of([(1, other)])));
        assert_ne!(scene.relief_epoch(), epoch0);
    }

    #[test]
    fn edited_pending_and_making_relief_chunks_publish_post_edit_mesh_under_backlog() {
        // Build > MAX_IN_FLIGHT (72) chunks along +X, each containing a small
        // relief wall of material 1 so chunk 0..63 enter workers and 64..71 stay
        // pending.
        const TOTAL_CHUNKS: i64 = MAX_IN_FLIGHT as i64 + 8;
        let mut voxels = Vec::new();
        for cx in 0..TOTAL_CHUNKS {
            let bx = cx * i64::from(EDGE);
            for lx in 4..8 {
                for ly in 4..8 {
                    for lz in 4..6 {
                        voxels.push(MaterialVoxel {
                            state: 0,
                            address: [bx + lx, ly, lz],
                            material_slot: 1,
                        });
                    }
                }
            }
        }
        let mut scene = VoxelCollisionScene::from_material_voxels(0.5, EDGE, voxels).unwrap();
        let cut_pattern = vec![true, false, false, false];
        let relief = Arc::new(CubeRelief::new(2, cut_pattern, 0, 0.0).unwrap());
        scene.set_reliefs(Arc::new(Reliefs::of([(1, relief)])));

        let near: BTreeSet<[i64; 3]> = (0..TOTAL_CHUNKS).map(|cx| [cx, 0, 0]).collect();
        let focus = [0.0, 2.0, 2.0];
        let (_, awaited) = scene.relief_batch(&near, focus);
        assert_eq!(awaited.len(), TOTAL_CHUNKS as usize);

        // The farthest chunk must still be pending behind the 64 in-flight slots.
        let pending_chunk = [TOTAL_CHUNKS - 1, 0, 0];
        let making_chunk = [0, 0, 0];
        {
            let entries = lock(&scene.relief.as_ref().unwrap().0.entries);
            assert!(
                entries.of[&pending_chunk].pending.is_some()
                    && entries.of[&pending_chunk].making.is_none(),
                "expected farthest chunk to be pending under backlog"
            );
        }

        // Edit both a still-pending chunk and an in-flight chunk while keeping
        // relief material 1 in both.
        let pending_voxel = [pending_chunk[0] * i64::from(EDGE) + 5, 5, 4];
        let making_voxel = [5, 5, 4];
        cut(&mut scene, pending_voxel);
        cut(&mut scene, making_voxel);

        // Call `relief_batch` again with the EXACT same focus while slots are
        // still full: stale pending/making reads must be superseded, never
        // overwritten back to pre-edit reads.
        scene.relief_batch(&near, focus);
        {
            let entries = lock(&scene.relief.as_ref().unwrap().0.entries);
            let pending_entry = &entries.of[&pending_chunk];
            assert!(
                !(pending_entry.making.is_some() && pending_entry.pending.is_some()),
                "entry must never hold both making and pending snapshots"
            );
            let scheduled_middle = pending_entry
                .pending
                .as_ref()
                .map(|(read, _)| &read[MIDDLE])
                .or_else(|| {
                    pending_entry
                        .making
                        .as_ref()
                        .map(|(read, _, _)| &read[MIDDLE])
                })
                .expect("edited chunk must remain scheduled");
            let current_chunk = scene
                .voxel_world
                .get_shared(ChunkCoord::new(pending_chunk[0], 0, 0))
                .expect("chunk resident");
            assert!(
                scheduled_middle
                    .as_ref()
                    .is_some_and(|held| Arc::ptr_eq(held, current_chunk)),
                "scheduled snapshot for edited pending chunk must be the post-edit chunk"
            );
        }

        // Wait for both edited chunks to complete and verify their published
        // meshes match a freshly built relief mesh of the post-edit world.
        scene.await_relief(&[pending_chunk, making_chunk], LONG);
        let reliefs = Arc::clone(scene.reliefs().unwrap());
        for target in [pending_chunk, making_chunk] {
            let published = scene
                .relief(target)
                .expect("edited chunk retains relief material");
            let expected = make(
                &scene.voxel_world,
                ChunkCoord::new(target[0], target[1], target[2]),
                &reliefs,
                &scene.mesh_options,
            )
            .expect("post-edit chunk has relief");
            let pub_mesh = published.mesh.as_deref().unwrap();
            let exp_mesh = expected.mesh.as_deref().unwrap();
            assert_eq!(
                pub_mesh, exp_mesh,
                "published mesh for {target:?} must reflect the post-edit voxels"
            );
            assert!(!scene.is_relief_awaited(target));
        }
    }
}
