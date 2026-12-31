//! Meshes of cubes drawn from their faces (#12391): eight bytes a face where
//! its vertices and indices are 216. A mesh's faces go to the GPU as they are
//! kept (`svc_cube_faces`), into a dedicated growable storage buffer up to
//! the adapter's binding limit (2 GiB / 268M faces on RADV & RTX 3080, vs the
//! 512 MiB shared `TerrainPages` texture pool), and `rusty::cubes` makes each
//! vertex of the face its index names. Every such mesh draws one index buffer,
//! so those of a material are one multi-draw.
//!
//! Each allocation is aligned to `BLOCK_TEXELS` (4 `vec4<u32>` = 64 bytes), so
//! the existing 25-bit `CUBE_FIRST` field in `Part.palette.x` addresses the
//! full 2 GiB range without altering `Part.palette` layout or flags.
//!
//! A ray reads what it hit from the face too (`rusty::cubes_ray`), and the ray
//! scene is built of corners made for the build alone (`cube_corners.rs`).
//!
//! A mesh draws as streams of its own instead where the buffer has no room
//! for it (counted in `overflowed` and reported once), where it carries what a
//! face does not, where its cells are not once, twice, four times and so on as
//! wide as its pictures', or under `RendererOptions::cube_triangles`. The mesh
//! an impostor is baked of becomes streams for the length of the bake.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use render_model::{CubeFaceRun, CubeFacesPayload};
use svc_cube_faces::FACE_INDICES;

use crate::arena::{BufferRange, Place, Streams};
use crate::gpu::Writes;
use crate::ids::IdSet;
use crate::terrain_pages::TerrainPages;
use crate::texel_runs::{TexelRunsReadout, TEXEL_BYTES};
use crate::volumes::Ranges;
use crate::Gpu;

/// `rusty::cubes`: the texels before the faces, and a part's flags.
const HEADER: usize = 2;
const WIDER_AT: u32 = 25;
const SHADED: u32 = 1 << 30;
const BRIGHTER: u32 = 1 << 31;
/// Allocation granularity: 4 `vec4<u32>` texels = 64 bytes. Lets the 25-bit
/// `CUBE_FIRST` field address `2^25 * 64 B = 2 GiB` (`268M` faces).
pub(crate) const BLOCK_TEXELS: u32 = 4;
const BLOCK_BYTES: u64 = BLOCK_TEXELS as u64 * TEXEL_BYTES;
/// Initial buffer size (4 MiB), doubling threshold (32 MiB), and max growth
/// step (256 MiB).
const FIRST_BLOCKS: u32 = 1 << 16;
const LARGE_BLOCKS: u32 = 1 << 19;
const MAX_GROW_BLOCKS: u32 = 1 << 22;
/// So many bytes of meshes are held back to be written together.
const MOST_WAITING: usize = 4 << 20;
/// How long capacity may sit spare before compacting and shrinking.
const ROOMY: Duration = Duration::from_secs(5);
/// Per-frame compaction cap: runs and blocks (4 MiB).
const STEP_RUNS: usize = 64;
const STEP_BLOCKS: u32 = 1 << 16;
/// The faces the index buffer has room for at first, and at most: a mesh of
/// more draws as streams.
const FIRST_FACES: u32 = 1 << 14;
const MOST_FACES: u32 = 1 << 21;
/// Faces of a single cube (used for tiny standalone draws like debris that keep
/// their own small index reference without pinning the growing shared `quads`
/// buffer).
const UNIT_FACES: u32 = 6;
/// `Place::chunk` of the shared cube index buffer, past any of the mesh
/// arena's.
const PLACES: u32 = 1 << 31;

/// Runs of blocks allocated inside `CubePages::data`, freed on drop.
#[derive(Default)]
struct Room {
    free: Ranges,
    /// By first block: (block count, shared live block index).
    runs: BTreeMap<u32, (u32, Arc<AtomicU32>)>,
    taken: u32,
    /// Block indices runs moved away from, for `frame.rs` `follow_pages`.
    left: IdSet<u32>,
}

#[derive(Clone, Copy)]
struct Move {
    from: u32,
    to: u32,
    count: u32,
}

impl Room {
    fn reaches(&mut self, was: u32, blocks: u32) {
        if blocks > was {
            self.free.give(was, blocks - was);
        }
    }

    fn end(&self) -> u32 {
        (self.runs.last_key_value()).map_or(0, |(first, (count, _))| first + count)
    }

    /// Plan compaction moves against a cloned free list without mutating
    /// live runs, slot pointers, `left`, or `free`.
    fn plan_moves(&self, end: u32) -> (Vec<Move>, Vec<Move>) {
        let mut free = self.free.clone();
        let before = self.runs.range(..end).next_back();
        let from = before.map_or(end, |(&first, _)| first);
        let past: Vec<(u32, u32)> = (self.runs.range(from..))
            .map(|(&first, &(count, _))| (first, count))
            .filter(|(first, count)| first + count > end)
            .collect();
        let mut applied: Vec<Move> = Vec::new();
        let mut copies: Vec<Move> = Vec::new();
        let (mut runs, mut blocks) = (0, 0);
        for (from, count) in past {
            if runs == STEP_RUNS || (runs > 0 && blocks + count > STEP_BLOCKS) {
                break;
            }
            let Some(to) = free.take(count) else {
                continue;
            };
            if to > from {
                free.give(to, count);
                continue;
            }
            applied.push(Move { from, to, count });
            (runs, blocks) = (runs + 1, blocks + count);
            match copies.last_mut() {
                Some(last) if last.from + last.count == from && last.to + last.count == to => {
                    last.count += count;
                }
                _ => copies.push(Move { from, to, count }),
            }
        }
        (applied, copies)
    }

    /// Commit moves planned by [`Self::plan_moves`] after staging buffer
    /// allocation has already succeeded.
    fn apply_moves(&mut self, applied: &[Move]) {
        for &m in applied {
            let Some(to) = self.free.take(m.count) else {
                unreachable!("free range was reserved in plan_moves");
            };
            debug_assert_eq!(to, m.to);
            let run = self.runs.remove(&m.from).expect("listed in plan_moves");
            run.1.store(m.to, Ordering::Relaxed);
            self.left.insert(m.from);
            self.runs.insert(m.to, run);
        }
        for m in applied {
            self.free.give(m.from, m.count);
        }
    }

    /// Plan left-sliding in-place moves starting at the lowest free hole, so
    /// runs larger than every individual hole still coalesce free space into a
    /// contiguous tail using a bounded staging buffer.
    fn plan_slide(&self, step_blocks: u32) -> (Vec<Move>, Vec<Move>) {
        let mut cursor = 0u32;
        let mut applied: Vec<Move> = Vec::new();
        let mut copies: Vec<Move> = Vec::new();
        let mut moved_blocks = 0u32;
        for (&from, &(count, _)) in &self.runs {
            if applied.is_empty() && from == cursor {
                cursor += count;
                continue;
            }
            if applied.len() == STEP_RUNS
                || (!applied.is_empty() && moved_blocks.saturating_add(count) > step_blocks)
            {
                break;
            }
            let to = cursor;
            cursor += count;
            if to < from {
                applied.push(Move { from, to, count });
                moved_blocks += count;
                match copies.last_mut() {
                    Some(last) if last.from + last.count == from && last.to + last.count == to => {
                        last.count += count;
                    }
                    _ => copies.push(Move { from, to, count }),
                }
            }
        }
        (applied, copies)
    }

    /// Commit overlapping left-sliding moves planned by [`Self::plan_slide`]
    /// after staging buffer allocation has succeeded.
    fn apply_slide(&mut self, applied: &[Move], total_blocks: u32) {
        let mut moved = Vec::with_capacity(applied.len());
        for &m in applied {
            let run = self.runs.remove(&m.from).expect("listed in plan_slide");
            run.1.store(m.to, Ordering::Relaxed);
            self.left.insert(m.from);
            moved.push((m.to, run));
        }
        for (to, run) in moved {
            self.runs.insert(to, run);
        }
        self.rebuild_free(total_blocks);
    }

    fn rebuild_free(&mut self, total_blocks: u32) {
        let mut free = Ranges::default();
        let mut cursor = 0u32;
        for (&first, &(count, _)) in &self.runs {
            if first > cursor {
                free.give(cursor, first - cursor);
            }
            cursor = first + count;
        }
        if total_blocks > cursor {
            free.give(cursor, total_blocks - cursor);
        }
        self.free = free;
    }
}

fn lock(room: &Mutex<Room>) -> MutexGuard<'_, Room> {
    room.lock().unwrap_or_else(PoisonError::into_inner)
}

/// An allocated run of 64-byte blocks inside `CubePages::data`.
struct CubeSlot {
    place: Arc<AtomicU32>,
    count: u32,
    room: Arc<Mutex<Room>>,
}

impl CubeSlot {
    fn first(&self) -> u32 {
        self.place.load(Ordering::Relaxed)
    }
}

impl Drop for CubeSlot {
    fn drop(&mut self) {
        let mut room = lock(&self.room);
        let first = self.first();
        room.runs.remove(&first);
        room.taken -= self.count;
        room.free.give(first, self.count);
    }
}

/// Where a mesh's faces are.
pub(crate) struct CubePage {
    slot: CubeSlot,
    pub faces: u32,
    flags: u32,
    runs: Vec<CubeFaceRun>,
}

impl CubePage {
    /// The mesh's first 64-byte block (fits in 25-bit `CUBE_FIRST` up to 2 GiB).
    pub fn first(&self) -> u32 {
        self.slot.first()
    }

    pub fn bytes(&self) -> u64 {
        u64::from(self.slot.count) * BLOCK_BYTES
    }

    /// `Part.palette` of a part whose indices start at `first`: the mesh's
    /// first block with its flags, and where its pictures' places count from.
    pub fn palette(&self, first: u32) -> [u32; 4] {
        let mut left = first / FACE_INDICES as u32;
        let run = self.runs.iter().find(|run| {
            let within = left < run.faces;
            left = left.saturating_sub(run.faces);
            within
        });
        let [x, y, z] = run
            .map_or([0.0; 3], |run| run.tile_origin)
            .map(|at| (at as f32).to_bits());
        [self.first() | self.flags, x, y, z]
    }

    /// The mesh's first block, as `palette` says it.
    pub fn first_of(palette: [u32; 4]) -> u32 {
        palette[0] & ((1 << WIDER_AT) - 1)
    }
}

/// The shared index buffer and dedicated face storage buffer for cube meshes.
pub(crate) struct CubePages {
    quads: Option<wgpu::Buffer>,
    /// Tiny 6-face index buffer for standalone unit-cube draws (e.g. debris) so
    /// they never pin historical grown `quads` buffers in VRAM.
    unit_quads: Option<wgpu::Buffer>,
    faces: u32,
    data: wgpu::Buffer,
    blocks: u32,
    max_blocks: u32,
    room: Arc<Mutex<Room>>,
    renewed: bool,
    roomy: Option<crate::Instant>,
    grown: u64,
    shrunk: u64,
    moved_blocks: u64,
    overflowed: u64,
    reported_overflow: bool,
    /// Meshes' texels that are not in `data` yet.
    writes: Writes,
}

/// What draws a mesh from its faces.
pub(crate) struct CubeRanges {
    pub vertices: BufferRange,
    pub indices: BufferRange,
    pub place: Place,
    pub page: CubePage,
}

impl CubePages {
    pub fn new(gpu: &Gpu) -> Self {
        let max_blocks = ((gpu.storage_binding_bytes() / BLOCK_BYTES).min(1 << WIDER_AT)) as u32;
        let initial_blocks = FIRST_BLOCKS.min(max_blocks).max(1);
        let data = allocate_buffer(gpu, initial_blocks).unwrap_or_else(|| {
            gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("render-wgpu cube pages"),
                size: BLOCK_BYTES,
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_SRC
                    | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        let blocks = (data.size() / BLOCK_BYTES) as u32;
        let room = Arc::new(Mutex::new(Room::default()));
        lock(&room).reaches(0, blocks);
        Self {
            quads: None,
            unit_quads: None,
            faces: 0,
            data,
            blocks,
            max_blocks,
            room,
            renewed: false,
            roomy: None,
            grown: 0,
            shrunk: 0,
            moved_blocks: 0,
            overflowed: 0,
            reported_overflow: false,
            writes: Writes::default(),
        }
    }

    /// Whether any mesh was ever drawn so.
    pub fn any(&self) -> bool {
        self.quads.is_some()
    }

    /// The current shared index buffer covering every uploaded cube mesh.
    pub fn indices(&self) -> Option<&wgpu::Buffer> {
        self.quads.as_ref()
    }

    /// The storage buffer holding every uploaded cube mesh's header and faces.
    pub fn buffer(&self) -> &wgpu::Buffer {
        &self.data
    }

    /// Whether `data` was replaced since this was last asked (bind groups stale).
    pub fn renewed(&mut self) -> bool {
        std::mem::take(&mut self.renewed)
    }

    /// Block indices that runs moved away from since this was last asked.
    pub fn moved(&mut self) -> IdSet<u32> {
        std::mem::take(&mut lock(&self.room).left)
    }

    /// Write what came since the last frame. Compact in-place when fragmented
    /// or spare, and shrink when capacity has been spare for `ROOMY`.
    pub fn prepare(&mut self, gpu: &Gpu) {
        self.writes.flush(gpu, &self.data);
        let now = crate::Instant::now();
        let held = self.room.clone();
        let mut room = lock(&held);
        let enough = enough_blocks(room.taken).min(self.max_blocks);
        let roomy = enough + (enough / 2).min(LARGE_BLOCKS) <= self.blocks;
        let waste = room.end().saturating_sub(room.taken);
        let fragmented = waste >= STEP_BLOCKS.min(self.blocks / 8).max(1)
            && room.end() >= self.blocks - self.blocks / 4;
        if fragmented {
            let (planned, copies) = room.plan_moves(room.taken);
            if !planned.is_empty() {
                if let Some((between, count)) = alloc_staging(gpu, &copies) {
                    room.apply_moves(&planned);
                    drop(room);
                    self.moved_blocks += u64::from(count);
                    self.carry(gpu, &between, &copies);
                    return;
                }
            } else {
                let (planned, copies) = room.plan_slide(STEP_BLOCKS);
                if !planned.is_empty() {
                    if let Some((between, count)) = alloc_staging(gpu, &copies) {
                        room.apply_slide(&planned, self.blocks);
                        drop(room);
                        self.moved_blocks += u64::from(count);
                        self.carry(gpu, &between, &copies);
                        return;
                    }
                }
            }
        }
        if !roomy {
            self.roomy = None;
            return;
        }
        if now.duration_since(*self.roomy.get_or_insert(now)) < ROOMY {
            return;
        }
        let (planned, copies) = room.plan_moves(enough);
        if !planned.is_empty() {
            // Keep `room` locked across staging allocation so no concurrent
            // slot drop races with the plan; only mutate `room` once `between`
            // is allocated.
            let Some((between, count)) = alloc_staging(gpu, &copies) else {
                return;
            };
            room.apply_moves(&planned);
            drop(room);
            self.moved_blocks += u64::from(count);
            self.carry(gpu, &between, &copies);
            return;
        }
        if room.end() > enough && waste > 0 {
            let (planned, copies) = room.plan_slide(STEP_BLOCKS);
            if !planned.is_empty() {
                let Some((between, count)) = alloc_staging(gpu, &copies) else {
                    return;
                };
                room.apply_slide(&planned, self.blocks);
                drop(room);
                self.moved_blocks += u64::from(count);
                self.carry(gpu, &between, &copies);
                return;
            }
        }
        let end = room
            .end()
            .max(enough)
            .max(FIRST_BLOCKS.min(self.max_blocks));
        self.roomy = Some(now);
        if end + (end / 4).min(LARGE_BLOCKS) <= self.blocks && end < self.blocks {
            drop(room);
            let _ = self.resize(gpu, end);
        }
    }

    /// Compact live runs in-place using bounded staging buffers until `blocks`
    /// contiguous blocks are free or no holes remain.
    fn compact_take(&mut self, gpu: &Gpu, blocks: u32) -> Option<u32> {
        let target = self.blocks.saturating_sub(blocks);
        loop {
            let held = self.room.clone();
            let mut room = lock(&held);
            if let Some(first) = room.free.take(blocks) {
                return Some(first);
            }
            let (planned, copies) = room.plan_moves(target);
            if planned.is_empty() {
                break;
            }
            let (between, count) = alloc_staging(gpu, &copies)?;
            room.apply_moves(&planned);
            drop(room);
            self.moved_blocks += u64::from(count);
            self.carry(gpu, &between, &copies);
        }
        loop {
            let held = self.room.clone();
            let mut room = lock(&held);
            if let Some(first) = room.free.take(blocks) {
                return Some(first);
            }
            let (planned, copies) = room.plan_slide(STEP_BLOCKS);
            if planned.is_empty() {
                break;
            }
            let (between, count) = alloc_staging(gpu, &copies)?;
            room.apply_slide(&planned, self.blocks);
            drop(room);
            self.moved_blocks += u64::from(count);
            self.carry(gpu, &between, &copies);
        }
        lock(&self.room).free.take(blocks)
    }

    fn carry(&mut self, gpu: &Gpu, between: &wgpu::Buffer, moves: &[Move]) {
        self.writes.flush(gpu, &self.data);
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("render-wgpu cube pages move"),
            });
        for out in [true, false] {
            let mut offset = 0;
            for run in moves {
                let bytes = u64::from(run.count) * BLOCK_BYTES;
                let data_offset = u64::from(if out { run.from } else { run.to }) * BLOCK_BYTES;
                if out {
                    encoder.copy_buffer_to_buffer(&self.data, data_offset, between, offset, bytes);
                } else {
                    encoder.copy_buffer_to_buffer(between, offset, &self.data, data_offset, bytes);
                }
                offset += bytes;
            }
        }
        gpu.queue.submit([encoder.finish()]);
    }

    fn take(&mut self, gpu: &Gpu, blocks: u32) -> Option<CubeSlot> {
        let taken = lock(&self.room).free.take(blocks);
        let first = match taken {
            Some(first) => first,
            None => {
                let spare = self.blocks.saturating_sub(lock(&self.room).taken);
                let prefer_compact = spare >= blocks
                    && (self.blocks >= self.max_blocks
                        || self.blocks >= LARGE_BLOCKS
                        || self.larger(blocks).is_none());
                if prefer_compact {
                    self.compact_take(gpu, blocks)?
                } else if let Some(grow) = self.larger(blocks) {
                    if self.resize(gpu, grow) {
                        lock(&self.room).free.take(blocks)?
                    } else if spare >= blocks {
                        self.compact_take(gpu, blocks)?
                    } else {
                        return None;
                    }
                } else if spare >= blocks {
                    self.compact_take(gpu, blocks)?
                } else {
                    return None;
                }
            }
        };
        let place = Arc::new(AtomicU32::new(first));
        let mut room = lock(&self.room);
        room.runs.insert(first, (blocks, place.clone()));
        room.taken += blocks;
        drop(room);
        Some(CubeSlot {
            place,
            count: blocks,
            room: self.room.clone(),
        })
    }

    fn larger(&self, needed_blocks: u32) -> Option<u32> {
        let min_blocks = self.blocks.checked_add(needed_blocks)?;
        if min_blocks > self.max_blocks {
            // Try fitting right against `max_blocks` if a tail free range helps.
            if self.blocks < self.max_blocks {
                return Some(self.max_blocks);
            }
            return None;
        }
        let step = if self.blocks < LARGE_BLOCKS {
            self.blocks.max(FIRST_BLOCKS)
        } else {
            (self.blocks / 4).clamp(LARGE_BLOCKS, MAX_GROW_BLOCKS)
        };
        Some(
            min_blocks
                .max(self.blocks.saturating_add(step))
                .min(self.max_blocks),
        )
    }

    fn resize(&mut self, gpu: &Gpu, new_blocks: u32) -> bool {
        let Some(next) = allocate_buffer(gpu, new_blocks) else {
            return false;
        };
        self.writes.flush(gpu, &self.data);
        let copy_bytes = self.data.size().min(next.size());
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("render-wgpu cube pages resize"),
            });
        encoder.copy_buffer_to_buffer(&self.data, 0, &next, 0, copy_bytes);
        gpu.queue.submit([encoder.finish()]);
        let was = self.blocks;
        self.data = next;
        self.blocks = new_blocks;
        self.renewed = true;
        self.roomy = None;
        let mut room = lock(&self.room);
        if new_blocks > was {
            room.reaches(was, new_blocks);
            self.grown += 1;
        } else {
            room.free.end_at(new_blocks);
            self.shrunk += 1;
        }
        true
    }

    fn note_overflow(&mut self, faces: u32) {
        self.overflowed += 1;
        if !self.reported_overflow {
            self.reported_overflow = true;
            crate::gpu::report(&format!(
                "render-wgpu: cube pages storage buffer overflowed ({} / {} MiB, {} faces); falling back to vertex/index streams",
                u64::from(lock(&self.room).taken) * BLOCK_BYTES / (1024 * 1024),
                u64::from(self.max_blocks) * BLOCK_BYTES / (1024 * 1024),
                faces,
            ));
        }
    }

    /// Put a mesh's faces in the dedicated storage buffer; none where it has no
    /// room for it (counted in `overflowed` and logged once).
    pub fn mesh(
        &mut self,
        gpu: &Gpu,
        pages: &TerrainPages,
        cubes: &CubeFacesPayload,
    ) -> Option<CubeRanges> {
        let faces = u32::try_from(cubes.faces.len()).ok()?;
        if faces == 0 {
            return None;
        }
        if faces > MOST_FACES {
            self.note_overflow(faces);
            return None;
        }
        let shape = &cubes.shape;
        let halves = (shape.tile_scale * 2.0) as u32;
        if !halves.is_power_of_two() {
            return None;
        }
        self.ensure_quads(gpu, faces)?;
        let indices = if faces <= UNIT_FACES {
            BufferRange::own(self.unit_quads(gpu)?)
        } else {
            pages.no_vertices()
        };
        let [x, y, z] = shape.base.map(|cell| cell as u32);
        let light = shape.corner_light.unwrap_or([1.0; 4]);
        let count = HEADER + cubes.faces.len().div_ceil(2);
        let blocks = (count as u32).div_ceil(BLOCK_TEXELS);
        let Some(slot) = self.take(gpu, blocks) else {
            self.note_overflow(faces);
            return None;
        };
        let whole = (blocks * BLOCK_TEXELS) as usize;
        let mut texels = Vec::with_capacity(whole);
        texels.push([x, y, z, (shape.cell_size as f32).to_bits()]);
        texels.push(light.map(f32::to_bits));
        let (pairs, last) = cubes.faces.as_chunks::<2>();
        texels.extend_from_slice(bytemuck::cast_slice(pairs));
        texels.extend(last.iter().map(|[low, high]| [*low, *high, 0, 0]));
        // To the end of its last block, where the next mesh's often begin.
        texels.resize(whole, [0; 4]);
        let at = u64::from(slot.first()) * BLOCK_BYTES;
        self.writes.put(at, bytemuck::cast_slice(&texels));
        if self.writes.bytes() > MOST_WAITING {
            self.writes.flush(gpu, &self.data);
        }
        let flag = |has: bool, flag: u32| if has { flag } else { 0 };
        Some(CubeRanges {
            vertices: pages.no_vertices(),
            indices,
            place: Place {
                chunk: PLACES,
                index_chunk: PLACES,
                streams: Streams::Plain,
                base_vertex: 0,
                first_index: 0,
            },
            page: CubePage {
                slot,
                faces,
                flags: (halves.trailing_zeros() << WIDER_AT)
                    | flag(shape.corner_light.is_some(), SHADED)
                    | flag(shape.brighter_diagonal, BRIGHTER),
                runs: cubes.runs.clone(),
            },
        })
    }

    pub fn overflowed(&self) -> u64 {
        self.overflowed
    }

    pub fn readout(&self) -> TexelRunsReadout {
        TexelRunsReadout {
            bytes: u64::from(self.blocks) * BLOCK_BYTES,
            taken_bytes: u64::from(lock(&self.room).taken) * BLOCK_BYTES,
            grown: self.grown,
            shrunk: self.shrunk,
            moved_bytes: self.moved_blocks * BLOCK_BYTES,
        }
    }

    /// Reserve `texels` (rounded up to 64-byte blocks) for overflow tests.
    #[cfg(test)]
    fn hold_texels(&mut self, gpu: &Gpu, texels: u32) -> Option<CubeSlot> {
        self.take(gpu, texels.div_ceil(BLOCK_TEXELS))
    }

    /// Ensure the shared index buffer holds indices for at least `faces` faces.
    /// `CubePages` is the sole owner of `self.quads`, so growing releases the
    /// obsolete smaller buffer immediately rather than pinning it per mesh.
    fn ensure_quads(&mut self, gpu: &Gpu, faces: u32) -> Option<()> {
        if self.quads.is_some() && faces <= self.faces {
            return Some(());
        }
        let room = faces.max(FIRST_FACES).next_power_of_two();
        let indices: Vec<u32> = quads(room).collect();
        let made = crate::gpu::allocating(&gpu.device, || {
            crate::gpu::buffer_init(
                &gpu.device,
                &wgpu::util::BufferInitDescriptor {
                    label: Some("render-wgpu cube faces"),
                    contents: bytemuck::cast_slice(&indices),
                    usage: wgpu::BufferUsages::INDEX | crate::arena::mesh_usage(&gpu.device),
                },
            )
        });
        let made = made.ok()?;
        self.faces = room;
        self.quads = Some(made);
        Some(())
    }

    /// Tiny fixed-size index buffer for unit cubes (<= 6 faces).
    fn unit_quads(&mut self, gpu: &Gpu) -> Option<wgpu::Buffer> {
        if let Some(held) = &self.unit_quads {
            return Some(held.clone());
        }
        let indices: Vec<u32> = quads(UNIT_FACES).collect();
        let made = crate::gpu::allocating(&gpu.device, || {
            crate::gpu::buffer_init(
                &gpu.device,
                &wgpu::util::BufferInitDescriptor {
                    label: Some("render-wgpu unit cube faces"),
                    contents: bytemuck::cast_slice(&indices),
                    usage: wgpu::BufferUsages::INDEX | crate::arena::mesh_usage(&gpu.device),
                },
            )
        });
        let made = made.ok()?;
        Some(self.unit_quads.insert(made).clone())
    }
}

fn alloc_staging(gpu: &Gpu, copies: &[Move]) -> Option<(wgpu::Buffer, u32)> {
    let count: u32 = copies.iter().map(|run| run.count).sum();
    let between = crate::gpu::allocating(&gpu.device, || {
        gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("render-wgpu cube pages move"),
            size: u64::from(count) * BLOCK_BYTES,
            usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    })
    .ok()?;
    Some((between, count))
}

fn allocate_buffer(gpu: &Gpu, blocks: u32) -> Option<wgpu::Buffer> {
    crate::gpu::allocating(&gpu.device, || {
        gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("render-wgpu cube pages"),
            size: u64::from(blocks) * BLOCK_BYTES,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    })
    .ok()
}

fn enough_blocks(taken: u32) -> u32 {
    let blocks = (u64::from(taken) * 5 / 4).min(u64::from(u32::MAX)) as u32;
    blocks.next_multiple_of(FIRST_BLOCKS).max(FIRST_BLOCKS)
}

/// The two triangles of each of `faces` faces, as `rusty::cubes` reads them.
pub(crate) fn quads(faces: u32) -> impl Iterator<Item = u32> {
    (0..faces).flat_map(|face| [0, 1, 2, 0, 2, 3].map(|corner| face * 4 + corner))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overflow_is_counted_when_capacity_is_exhausted() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut pages = CubePages::new(&gpu);
        pages.max_blocks = pages.blocks;
        let held = pages
            .hold_texels(&gpu, pages.blocks * BLOCK_TEXELS)
            .expect("fills initial capacity");
        assert!(pages.hold_texels(&gpu, 1).is_none());
        pages.note_overflow(4);
        pages.note_overflow(4);
        assert_eq!(pages.overflowed(), 2);
        drop(held);
        assert!(pages.hold_texels(&gpu, 4).is_some());
    }

    #[test]
    fn cube_ranges_do_not_pin_obsolete_quads_index_buffers() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut pages = CubePages::new(&gpu);
        let mut shaders = crate::shaders::Shaders::new();
        let derive = shaders
            .module(
                &gpu.device,
                crate::shaders::Entry::TerrainDerive,
                crate::shaders::Features::default(),
            )
            .expect("terrain derive shader composes");
        let terrain = TerrainPages::new(&gpu, derive);
        let payload = |faces: usize| CubeFacesPayload {
            shape: svc_cube_faces::CubeShape {
                base: [0, 0, 0],
                cell_size: 0.04,
                tile_scale: 1.0,
                corner_light: None,
                brighter_diagonal: false,
            },
            faces: vec![[0u32, 0u32]; faces].into(),
            runs: vec![],
        };
        // A tiny unit cube (<= 6 faces, e.g. debris) uses the fixed 144-byte
        // `unit_quads` buffer rather than pinning the growing shared `quads`.
        let unit = pages
            .mesh(&gpu, &terrain, &payload(6))
            .expect("unit cube fits");
        assert_eq!(unit.indices.size, u64::from(UNIT_FACES) * 6 * 4);

        // Regular meshes (> 6 faces) do not hold a reference to `self.quads`,
        // so growing `quads` drops the obsolete smaller buffer immediately.
        let small = pages
            .mesh(&gpu, &terrain, &payload(100))
            .expect("100-face mesh fits");
        let small_quads_size = pages.indices().expect("quads allocated").size();
        assert_eq!(small_quads_size, u64::from(FIRST_FACES) * 6 * 4);
        assert!(
            small.indices.size < small_quads_size,
            "mesh range must not pin the shared quads buffer"
        );
        let large = pages
            .mesh(&gpu, &terrain, &payload(FIRST_FACES as usize * 2))
            .expect("large mesh fits");
        let grown_quads_size = pages.indices().expect("quads grown").size();
        assert!(grown_quads_size > small_quads_size);
        assert!(large.indices.size < small_quads_size);
    }

    #[test]
    fn fragmented_high_occupancy_pages_compact_in_place_without_overflow() {
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut pages = CubePages::new(&gpu);
        // Pin max_blocks to a small 64-block buffer so no buffer growth (2x
        // headroom) is possible; compaction must reclaim fragmented holes in
        // place even above 80% occupancy.
        let cap: u32 = 64;
        pages.data = allocate_buffer(&gpu, cap).expect("small test buffer");
        pages.blocks = cap;
        pages.max_blocks = cap;
        {
            let mut room = lock(&pages.room);
            room.free = Ranges::default();
            room.free.give(0, cap);
        }

        // Fill all 64 blocks with 16 runs of 4 blocks, a distinct u32 tag for
        // each so we can verify bit-exact GPU copy integrity.
        let mut slots: Vec<Option<(CubeSlot, u32)>> = Vec::new();
        for i in 0..16u32 {
            let slot = pages.take(&gpu, 4).expect("initial fill");
            let tag = 0x1000_0000 + i;
            slots.push(Some((slot, tag)));
        }
        // They are put down as meshes are: every other one and then the rest,
        // each first with what is written over, and still wait as the pages
        // move.
        for (tags, odd) in [(0, 0), (1, 1), (1, 0)] {
            for (slot, tag) in slots.iter().flatten().filter(|(_, tag)| tag % 2 == odd) {
                let data = vec![tag * tags; (4 * BLOCK_BYTES / 4) as usize];
                let at = u64::from(slot.first()) * BLOCK_BYTES;
                pages.writes.put(at, bytemuck::cast_slice(&data));
            }
        }
        // Free two non-adjacent 4-block runs (blocks 4..8 and 24..28) -> 87.5%
        // occupied (56/64 blocks taken), max contiguous hole is only 4 blocks!
        slots[1] = None;
        slots[6] = None;
        assert_eq!(lock(&pages.room).taken, 56);

        // Request an 8-block run: larger than every individual hole (4), at
        // 87.5% occupancy with zero growth headroom. Left-slide compaction must
        // coalesce both holes into an 8-block contiguous tail and succeed.
        let big = pages
            .take(&gpu, 8)
            .expect("in-place compaction must satisfy 8-block allocation at 87.5% occupancy");
        assert_eq!(pages.overflowed(), 0);
        assert_eq!(pages.grown, 0);
        assert!(pages.moved_blocks > 0);
        assert!(!pages.moved().is_empty());

        // Read back the whole buffer and verify every surviving slot's payload
        // landed bit-for-bit at its updated `slot.first()` offset.
        let bytes = u64::from(cap) * BLOCK_BYTES;
        let staging = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cube pages compaction readback"),
            size: bytes,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(&pages.data, 0, &staging, 0, bytes);
        gpu.queue.submit([encoder.finish()]);
        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
        rx.recv().unwrap().unwrap();
        let words: Vec<u32> = bytemuck::cast_slice(&slice.get_mapped_range().unwrap()).to_vec();
        staging.unmap();

        let words_per_block = (BLOCK_BYTES / 4) as usize;
        for (slot, tag) in slots.iter().flatten() {
            let start = slot.first() as usize * words_per_block;
            let end = start + 4 * words_per_block;
            assert!(
                words[start..end].iter().all(|&w| w == *tag),
                "moved slot at {} corrupted (expected {tag:#x})",
                slot.first()
            );
        }
        drop(big);
    }
}
