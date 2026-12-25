//! Runs of texels that shaders read by their places, in textures that grow as
//! they fill and get smaller once much is gone: the pages of heightfield
//! tiles and the faces of cubes (`terrain_pages.rs`, `cube_pages.rs`), and the
//! marks in soft ground (`ground_marks.rs`).
//!
//! Places count on from one texture to the next (`rusty::terrain`
//! `terrain_texel`), and only the last may have fewer lines than the rest: to
//! grow is to have one more, and none before it changes. That keeps what a
//! frame waits for small, as a driver takes the longer to bring in a texture
//! the larger it is, whoever asks and whatever is drawn meanwhile: 11 ms for
//! 512 MiB on a GeForce with Windows.
//!
//! Once much of them is gone, a few runs a frame go from past the new end into
//! gaps before it (`TexelRuns::prepare`), and what keeps a run's place by value
//! is told (`TexelRuns::moved`).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use wgpu::util::DeviceExt;

use crate::ids::IdSet;
use crate::volumes::Ranges;
use crate::Gpu;

/// `rusty::terrain` `TERRAIN_ACROSS`.
pub(crate) const TEXELS_ACROSS: u32 = 4096;
pub(crate) const TEXEL_BYTES: u64 = 16;
/// The lines there are first, 4 MiB, and at most, 512 MiB.
const FIRST_LINES: u32 = 64;
const MOST_LINES: u32 = 8192;
/// They double up to so many, 32 MiB, and grow by no fewer from there.
const LARGE_LINES: u32 = 512;
/// How long there are more than need be before there are fewer: a place that is
/// left goes seconds before the one that is entered is all there.
const ROOMY: Duration = Duration::from_secs(5);
/// How long after the device had no memory for more before a thread asks again.
const REFUSED: Duration = Duration::from_secs(2);
/// How long a thread waits between two things that a frame may wait for: to
/// make a texture and to clear it, and to let go of one and of the next.
const APART: Duration = Duration::from_millis(50);
/// What moves in one frame, at most: so many runs, and 4 MiB.
const STEP_RUNS: usize = 64;
const STEP_TEXELS: u32 = 1 << 18;

/// Textures that a thread makes, since a driver may take milliseconds for one;
/// without a thread to spare they are made when they are needed.
struct Coming {
    /// The lines there are with them.
    lines: u32,
    /// Which they are, and each one's own lines.
    made: Vec<(usize, u32)>,
    thread: Option<Making>,
}

/// A thread that makes textures, and what tells it, once for each, that a
/// frame waits for it.
type Making = (
    std::thread::JoinHandle<Option<Vec<wgpu::Texture>>>,
    Sender<()>,
);

impl Coming {
    /// Have a thread make them, and clear each only `apart` later, unless a
    /// frame needs it before.
    fn on_a_thread(
        gpu: &Gpu,
        label: &'static str,
        lines: u32,
        made: Vec<(usize, u32)>,
        apart: Duration,
    ) -> Self {
        let (gpu, all) = (gpu.clone(), made.clone());
        let (needed, wait) = channel();
        let thread = std::thread::Builder::new()
            .name("rusty-render-texels".to_owned())
            .spawn(move || {
                (all.into_iter())
                    .map(|(_, lines)| {
                        let texture = allocated(&gpu, label, lines)?;
                        if wait.recv_timeout(apart) == Err(RecvTimeoutError::Disconnected) {
                            // Nobody wants it any more.
                            return None;
                        }
                        touch(&gpu, &texture);
                        Some(texture)
                    })
                    .collect()
            })
            .ok();
        Self {
            lines,
            made,
            thread: thread.map(|thread| (thread, needed)),
        }
    }

    fn is_made(&self) -> bool {
        (self.thread.as_ref()).is_none_or(|(thread, _)| thread.is_finished())
    }

    /// None where the device has no memory for them.
    fn textures(self, gpu: &Gpu, label: &'static str) -> Option<Vec<wgpu::Texture>> {
        if let Some((thread, needed)) = self.thread {
            for _ in &self.made {
                // An error says that it is through already.
                let _ = needed.send(());
            }
            return thread.join().ok()?;
        }
        (self.made.iter())
            .map(|&(_, lines)| allocated(gpu, label, lines))
            .collect()
    }
}

pub(crate) struct TexelRuns {
    label: &'static str,
    /// The lines of each texture but the last.
    down: u32,
    textures: Vec<wgpu::Texture>,
    /// Theirs, then those of a texture with nothing in it for each there may
    /// be.
    views: Vec<wgpu::TextureView>,
    nothing: wgpu::TextureView,
    lines: u32,
    /// There are other textures: what binds them is stale.
    renewed: bool,
    room: Arc<Mutex<Room>>,
    coming: Option<Coming>,
    /// Since when there are more lines than need be.
    roomy: Option<crate::Instant>,
    /// When the device last had no memory for more.
    refused: Option<crate::Instant>,
    grown: u64,
    shrunk: u64,
    moved_texels: u64,
}

/// What the runs take and how often that changed (`TerrainPageReadout`).
pub(crate) struct TexelRunsReadout {
    pub bytes: u64,
    pub taken_bytes: u64,
    pub grown: u64,
    pub shrunk: u64,
    pub moved_bytes: u64,
}

/// The runs taken, by their first texels: how long each is, and where the one
/// who has it reads that place.
type Runs = BTreeMap<u32, (u32, Arc<AtomicU32>)>;

/// What of the lines is taken, and what is not.
#[derive(Default)]
struct Room {
    free: Ranges,
    runs: Runs,
    taken: u32,
    /// The places runs moved from.
    left: IdSet<u32>,
}

/// Runs side by side that go to another place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Move {
    from: u32,
    to: u32,
    count: u32,
}

impl Room {
    /// The lines from `was` on to `lines` are there too. No run has texel 0,
    /// as marks name runs with 0 for none.
    fn reaches(&mut self, was: u32, lines: u32) {
        let first = (was * TEXELS_ACROSS).max(1);
        self.free.give(first, lines * TEXELS_ACROSS - first);
    }

    /// Move some of the runs that end past `end` to where there is room
    /// before them, as many as one frame takes.
    fn moves(&mut self, end: u32) -> Vec<Move> {
        let before = self.runs.range(..end).next_back();
        let from = before.map_or(end, |(&first, _)| first);
        let past: Vec<(u32, u32)> = (self.runs.range(from..))
            .map(|(&first, &(count, _))| (first, count))
            .filter(|(first, count)| first + count > end)
            .collect();
        let mut moves: Vec<Move> = Vec::new();
        let (mut runs, mut texels) = (0, 0);
        for (from, count) in past {
            if runs == STEP_RUNS || (runs > 0 && texels + count > STEP_TEXELS) {
                break;
            }
            let Some(to) = self.free.take(count) else {
                continue;
            };
            if to > from {
                self.free.give(to, count);
                continue;
            }
            let run = self.runs.remove(&from).expect("listed above");
            run.1.store(to, Ordering::Relaxed);
            self.left.insert(from);
            self.runs.insert(to, run);
            (runs, texels) = (runs + 1, texels + count);
            match moves.last_mut() {
                Some(last) if last.from + last.count == from && last.to + last.count == to => {
                    last.count += count;
                }
                _ => moves.push(Move { from, to, count }),
            }
        }
        for run in &moves {
            self.free.give(run.from, run.count);
        }
        moves
    }

    /// Where its last run ends.
    fn end(&self) -> u32 {
        (self.runs.last_key_value()).map_or(0, |(first, (count, _))| first + count)
    }
}

fn lock(room: &Mutex<Room>) -> MutexGuard<'_, Room> {
    room.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A run of texels, free again once dropped.
pub(crate) struct Texels {
    place: Arc<AtomicU32>,
    pub count: u32,
    room: Arc<Mutex<Room>>,
}

impl Texels {
    /// Where it is now: `TexelRuns::prepare` may move it.
    pub fn first(&self) -> u32 {
        self.place.load(Ordering::Relaxed)
    }
}

impl Drop for Texels {
    fn drop(&mut self) {
        let mut room = lock(&self.room);
        let first = self.first();
        room.runs.remove(&first);
        room.taken -= self.count;
        room.free.give(first, self.count);
    }
}

impl TexelRuns {
    /// None yet, in as many as `most` textures of `down` lines each.
    pub fn new(gpu: &Gpu, label: &'static str, most: usize, down: u32) -> Self {
        let nothing = texture(gpu, label, [1; 2]).create_view(&Default::default());
        Self {
            label,
            down: down.min(gpu.device.limits().max_texture_dimension_2d),
            textures: Vec::new(),
            views: vec![nothing.clone(); most],
            nothing,
            lines: 0,
            renewed: false,
            room: Default::default(),
            coming: None,
            roomy: None,
            refused: None,
            grown: 0,
            shrunk: 0,
            moved_texels: 0,
        }
    }

    /// All a shader binds: as many as there may be textures.
    pub fn views(&self) -> &[wgpu::TextureView] {
        &self.views
    }

    /// The texture that `first` is in, and the next, which a run may go on in.
    pub fn views_from(&self, first: u32) -> [&wgpu::TextureView; 2] {
        let at = (first / TEXELS_ACROSS / self.down) as usize;
        [at, at + 1].map(|at| self.views.get(at).unwrap_or(&self.nothing))
    }

    /// `count` texels one after another, for which there is made more room
    /// where there is none; none past the most there may be.
    pub fn take(&mut self, gpu: &Gpu, count: u32) -> Option<Texels> {
        let taken = lock(&self.room).free.take(count);
        let first = match taken {
            Some(first) => first,
            None => {
                self.grow(gpu, count)?;
                lock(&self.room).free.take(count)?
            }
        };
        let place = Arc::new(AtomicU32::new(first));
        let mut room = lock(&self.room);
        room.runs.insert(first, (count, place.clone()));
        room.taken += count;
        drop(room);
        let room = self.room.clone();
        Some(Texels { place, count, room })
    }

    /// Have more lines, with room for `count` texels at their end.
    fn grow(&mut self, gpu: &Gpu, count: u32) -> Option<()> {
        // The first line lacks a texel (`Room::reaches`).
        let needed = self.lines + (count + 1).div_ceil(TEXELS_ACROSS);
        if needed > self.most(gpu) {
            return None;
        }
        let coming = (self.coming.take()).filter(|coming| coming.lines >= needed);
        let coming = coming.unwrap_or_else(|| {
            let lines = self.whole(needed).max(self.larger(gpu));
            Coming {
                lines,
                made: self.differing(lines),
                thread: None,
            }
        });
        self.renew(gpu, coming)
    }

    /// The most lines there may be, none on a device whose textures are not as
    /// wide.
    fn most(&self, gpu: &Gpu) -> u32 {
        if gpu.device.limits().max_texture_dimension_2d < TEXELS_ACROSS {
            return 0;
        }
        MOST_LINES.min(self.down * self.views.len() as u32)
    }

    /// `lines`, or those of whole textures past the first.
    fn whole(&self, lines: u32) -> u32 {
        if lines > self.down {
            lines.next_multiple_of(self.down)
        } else {
            lines
        }
    }

    /// The lines there are once there are more.
    fn larger(&self, gpu: &Gpu) -> u32 {
        let more = if self.lines < LARGE_LINES {
            self.lines.max(FIRST_LINES)
        } else {
            (self.lines / 4).clamp(LARGE_LINES, self.down)
        };
        self.whole(self.lines + more).min(self.most(gpu))
    }

    /// The textures there are none of yet that `lines` lines are in, and each
    /// one's own.
    fn differing(&self, lines: u32) -> Vec<(usize, u32)> {
        let own =
            |lines: u32, at: usize| (lines.saturating_sub(at as u32 * self.down)).min(self.down);
        (0..self.views.len())
            .map(|at| (at, own(lines, at)))
            .filter(|&(at, now)| now > 0 && now != own(self.lines, at))
            .collect()
    }

    /// Have a thread make what `lines` lines are in.
    fn come(&mut self, gpu: &Gpu, lines: u32) {
        let made = self.differing(lines);
        self.coming = Some(Coming::on_a_thread(gpu, self.label, lines, made, APART));
    }

    /// Have `coming`'s textures in their places, with what is in those they
    /// take the place of, and none past its lines.
    fn renew(&mut self, gpu: &Gpu, coming: Coming) -> Option<()> {
        let (was, lines) = (self.lines, coming.lines);
        let made = coming.made.clone();
        let textures = coming.textures(gpu, self.label)?;
        let mut encoder = encoder(gpu, self.label);
        let mut gone = Vec::new();
        for ((at, own), texture) in made.into_iter().zip(textures) {
            match self.textures.get_mut(at) {
                Some(before) => {
                    encoder.copy_texture_to_texture(
                        before.as_image_copy(),
                        texture.as_image_copy(),
                        crate::target::extent(TEXELS_ACROSS, before.height().min(own)),
                    );
                    gone.push(std::mem::replace(before, texture));
                }
                None => self.textures.push(texture),
            }
        }
        gpu.queue.submit([encoder.finish()]);
        let stay = lines.div_ceil(self.down) as usize;
        gone.extend(self.textures.drain(stay.min(self.textures.len())..));
        leave(gone);
        self.views = (0..self.views.len())
            .map(|at| match self.textures.get(at) {
                Some(texture) => texture.create_view(&Default::default()),
                None => self.nothing.clone(),
            })
            .collect();
        self.lines = lines;
        self.renewed = true;
        self.roomy = None;
        let mut room = lock(&self.room);
        if lines > was {
            room.reaches(was, lines);
            self.grown += 1;
        } else {
            room.free.end_at(lines * TEXELS_ACROSS);
            self.shrunk += 1;
        }
        Some(())
    }

    /// Once a frame, before what keeps places by value is written: have more
    /// lines made before these are full, and fewer where there have been more
    /// than need be for a while. First some of the runs past the new end move
    /// each frame, until none is there.
    pub fn prepare(&mut self, gpu: &Gpu) {
        let now = crate::Instant::now();
        let held = self.room.clone();
        let mut room = lock(&held);
        if let Some(coming) = self.coming.take_if(|coming| coming.is_made()) {
            // Something may have been taken past its end meanwhile.
            if room.end() <= coming.lines * TEXELS_ACROSS {
                drop(room);
                let refused = self.renew(gpu, coming).is_none();
                self.refused = refused.then_some(now);
            }
            return;
        }
        if self.coming.is_some() {
            return;
        }
        let nearly = self.lines * (TEXELS_ACROSS / 8 * 7);
        if self.lines >= LARGE_LINES && room.taken > nearly {
            let larger = self.larger(gpu);
            let refused = (self.refused).is_some_and(|at| now.duration_since(at) < REFUSED);
            if larger > self.lines && !refused {
                self.come(gpu, larger);
            }
            return;
        }
        let lines = self.whole(enough(room.taken));
        if lines + (lines / 2).min(self.down) > self.lines {
            self.roomy = None;
            return;
        }
        if now.duration_since(*self.roomy.get_or_insert(now)) < ROOMY {
            return;
        }
        let moves = room.moves(lines * TEXELS_ACROSS);
        if !moves.is_empty() {
            self.carry(gpu, &moves);
            return;
        }
        // One that no gap before it holds stays, and is where it ends.
        let end = room.end().div_ceil(TEXELS_ACROSS);
        let lines = self.whole(end).max(lines);
        self.roomy = Some(now);
        if lines + (lines / 4).min(self.down) <= self.lines {
            self.come(gpu, lines);
        }
    }

    /// Copy runs to other places: all of them out first, as one may go where
    /// another was.
    fn carry(&mut self, gpu: &Gpu, moves: &[Move]) {
        let count: u32 = moves.iter().map(|run| run.count).sum();
        self.moved_texels += u64::from(count);
        let between = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(self.label),
            size: u64::from(count) * TEXEL_BYTES,
            usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = encoder(gpu, self.label);
        for out in [true, false] {
            let mut offset = 0;
            for run in moves {
                let first = if out { run.from } else { run.to };
                for (first, [width, height]) in boxes(first, run.count, self.down) {
                    let there = self.place(first);
                    let here = wgpu::TexelCopyBufferInfo {
                        buffer: &between,
                        layout: wgpu::TexelCopyBufferLayout {
                            offset,
                            bytes_per_row: (height > 1).then_some(width * TEXEL_BYTES as u32),
                            rows_per_image: None,
                        },
                    };
                    let extent = crate::target::extent(width, height);
                    if out {
                        encoder.copy_texture_to_buffer(there, here, extent);
                    } else {
                        encoder.copy_buffer_to_texture(here, there, extent);
                    }
                    offset += u64::from(width * height) * TEXEL_BYTES;
                }
            }
        }
        gpu.queue.submit([encoder.finish()]);
    }

    fn place(&self, first: u32) -> wgpu::TexelCopyTextureInfo<'_> {
        let line = first / TEXELS_ACROSS;
        wgpu::TexelCopyTextureInfo {
            origin: wgpu::Origin3d {
                x: first % TEXELS_ACROSS,
                y: line % self.down,
                z: 0,
            },
            ..self.textures[(line / self.down) as usize].as_image_copy()
        }
    }

    /// Write texels of a run, before the next submit.
    pub fn write(&self, gpu: &Gpu, first: u32, texels: &[[u32; 4]]) {
        let mut rest = texels;
        for (first, [width, height]) in boxes(first, texels.len() as u32, self.down) {
            let (now, later) = rest.split_at((width * height) as usize);
            gpu.queue.write_texture(
                self.place(first),
                bytemuck::cast_slice(now),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * TEXEL_BYTES as u32),
                    rows_per_image: None,
                },
                crate::target::extent(width, height),
            );
            rest = later;
        }
    }

    /// Whether there are other textures since this was last asked: what binds
    /// them is stale.
    pub fn renewed(&mut self) -> bool {
        std::mem::take(&mut self.renewed)
    }

    /// The places runs moved from since this was last asked: one of them kept
    /// by value is stale.
    pub fn moved(&mut self) -> IdSet<u32> {
        std::mem::take(&mut lock(&self.room).left)
    }

    pub fn readout(&self) -> TexelRunsReadout {
        TexelRunsReadout {
            bytes: u64::from(self.lines * TEXELS_ACROSS) * TEXEL_BYTES,
            taken_bytes: u64::from(lock(&self.room).taken) * TEXEL_BYTES,
            grown: self.grown,
            shrunk: self.shrunk,
            moved_bytes: self.moved_texels * TEXEL_BYTES,
        }
    }
}

/// Have a thread let go of `textures`, once the frames that draw with them are
/// over: a driver may take milliseconds to have their memory back.
fn leave(textures: Vec<wgpu::Texture>) {
    if textures.is_empty() {
        return;
    }
    // Without a thread to spare they go here.
    let _ = std::thread::Builder::new()
        .name("rusty-render-texels".to_owned())
        .spawn(move || {
            for texture in textures {
                std::thread::sleep(APART);
                drop(texture);
            }
        });
}

/// The lines that hold `texels` with a quarter as much to spare.
fn enough(texels: u32) -> u32 {
    let lines = (u64::from(texels) * 5 / 4).div_ceil(u64::from(TEXELS_ACROSS));
    (lines as u32)
        .next_multiple_of(FIRST_LINES)
        .max(FIRST_LINES)
}

/// The parts of a run that are a box of one texture of `down` lines each: the
/// rest of a line, whole lines, and the start of one.
fn boxes(first: u32, count: u32, down: u32) -> impl Iterator<Item = (u32, [u32; 2])> {
    let end = first + count;
    let mut next = first;
    std::iter::from_fn(move || {
        let (at, left) = (next, end - next);
        let (column, line) = (at % TEXELS_ACROSS, at / TEXELS_ACROSS % down);
        let size = if column > 0 || left < TEXELS_ACROSS {
            [left.min(TEXELS_ACROSS - column), 1]
        } else {
            [TEXELS_ACROSS, (left / TEXELS_ACROSS).min(down - line)]
        };
        next += size[0] * size[1];
        (left > 0).then_some((at, size))
    })
}

/// The entries of a layout for textures that runs are in, at `bindings`.
pub(crate) fn layout_entries(
    bindings: &[u32],
    visibility: wgpu::ShaderStages,
) -> impl Iterator<Item = wgpu::BindGroupLayoutEntry> + '_ {
    bindings
        .iter()
        .map(move |&binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Uint,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        })
}

/// And of a group.
pub(crate) fn group_entries<'a>(
    bindings: &'a [u32],
    views: &'a [wgpu::TextureView],
) -> impl Iterator<Item = wgpu::BindGroupEntry<'a>> {
    (bindings.iter().zip(views)).map(|(&binding, view)| wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::TextureView(view),
    })
}

fn encoder(gpu: &Gpu, label: &'static str) -> wgpu::CommandEncoder {
    let label = Some(label);
    (gpu.device).create_command_encoder(&wgpu::CommandEncoderDescriptor { label })
}

/// Copy one texel into a new texture. wgpu clears all of it before the first
/// copy that leaves some of it out: here, and not in the frame that first
/// writes to it.
fn touch(gpu: &Gpu, texture: &wgpu::Texture) {
    let zero = gpu
        .device
        .create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("render-wgpu texels clear"),
            contents: &[0; TEXEL_BYTES as usize],
            usage: wgpu::BufferUsages::COPY_SRC,
        });
    let mut encoder = encoder(gpu, "render-wgpu texels clear");
    encoder.copy_buffer_to_texture(
        wgpu::TexelCopyBufferInfo {
            buffer: &zero,
            layout: Default::default(),
        },
        texture.as_image_copy(),
        crate::target::extent(1, 1),
    );
    gpu.queue.submit([encoder.finish()]);
}

fn allocated(gpu: &Gpu, label: &'static str, lines: u32) -> Option<wgpu::Texture> {
    let size = [TEXELS_ACROSS, lines];
    crate::gpu::allocating(&gpu.device, || texture(gpu, label, size)).ok()
}

fn texture(gpu: &Gpu, label: &'static str, [width, height]: [u32; 2]) -> wgpu::Texture {
    gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: crate::target::extent(width, height),
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba32Uint,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::STORAGE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs of `counts` texels in `lines` lines, before each of which `gap`
    /// says how many are free.
    fn room(counts: &[u32], gap: impl Fn(usize) -> u32, lines: u32) -> Room {
        let mut room = Room::default();
        room.reaches(0, lines);
        let mut skipped = Vec::new();
        for (run, &count) in counts.iter().enumerate() {
            let gap = gap(run);
            if gap > 0 {
                skipped.push((room.free.take(gap).unwrap(), gap));
            }
            let first = room.free.take(count).unwrap();
            room.runs
                .insert(first, (count, Arc::new(AtomicU32::new(first))));
            room.taken += count;
        }
        for (first, gap) in skipped {
            room.free.give(first, gap);
        }
        room
    }

    /// Move what ends past `end`, a step at a time, with a value in each texel
    /// that says whose it is: how many steps, and where the last run ends.
    fn moved(mut room: Room, lines: u32, end: u32) -> (usize, u32) {
        let mut texels = vec![0; (lines * TEXELS_ACROSS) as usize];
        let held: Vec<(u32, Arc<AtomicU32>)> = room.runs.values().cloned().collect();
        for (&first, &(count, _)) in &room.runs {
            texels[first as usize..][..count as usize].fill(first + 1);
        }
        let whose: Vec<u32> = (held.iter())
            .map(|(_, place)| place.load(Ordering::Relaxed) + 1)
            .collect();
        for step in 0.. {
            let moves = room.moves(end);
            if moves.is_empty() {
                return (step, room.end());
            }
            let count: u32 = moves.iter().map(|run| run.count).sum();
            assert!(count <= STEP_TEXELS);
            let range = |first: u32, count: u32| first as usize..(first + count) as usize;
            let out: Vec<Vec<u32>> = (moves.iter())
                .map(|run| texels[range(run.from, run.count)].to_vec())
                .collect();
            for (run, out) in moves.iter().zip(out) {
                texels[range(run.to, run.count)].copy_from_slice(&out);
            }
            let mut taken = 0;
            for ((count, place), whose) in held.iter().zip(&whose) {
                let first = place.load(Ordering::Relaxed);
                assert!(texels[range(first, *count)].iter().all(|of| of == whose));
                assert_eq!(room.runs[&first].0, *count);
                taken += count;
            }
            let mut free = 0;
            for part in (0..24).rev().map(|bit| 1 << bit) {
                while room.free.take(part).is_some() {
                    free += part;
                }
            }
            assert_eq!(
                taken + free,
                lines * TEXELS_ACROSS - 1,
                "all but the first is one or the other"
            );
            // Put back what was counted.
            let mut at = 1;
            for (&first, &(count, _)) in &room.runs {
                room.free.give(at, first - at);
                at = first + count;
            }
            room.free.give(at, lines * TEXELS_ACROSS - at);
        }
        unreachable!()
    }

    #[test]
    fn runs_past_the_end_go_into_the_gaps_before_it() {
        // A place that was entered while the one before it was there.
        let first = |run| if run == 0 { 100 * TEXELS_ACROSS } else { 0 };
        let mut entered = room(&[3000; 100], first, 200);
        let end = 92 * TEXELS_ACROSS;
        assert_eq!(entered.moves(end).len(), 1, "side by side they go as one");
        let (steps, last) = moved(entered, 200, end);
        assert_eq!((steps, last), (1, 300_001));
        // Many sizes, with twice as much gone between them as is left.
        let sizes: Vec<u32> = (0..500).map(|run| 200 + run * 7919 % 9000).collect();
        let sparse = room(&sizes, |run| 2 * sizes[(run * 7 + 3) % 500], 2000);
        let end = enough(sparse.taken) * TEXELS_ACROSS;
        let (steps, last) = moved(sparse, 2000, end);
        assert!(last <= end && steps >= 3, "{steps} steps: {last} of {end}");
        // One that no gap holds stays where it is.
        let large = room(&[1000, 1000, 5000], |_| 4000, 6);
        assert_eq!(moved(large, 6, 12_000), (0, 19_001));
    }

    #[test]
    fn a_frame_that_needs_a_texture_does_not_wait_for_the_time_between() {
        const APART: Duration = Duration::from_secs(20);
        let (_turn, gpu) = crate::gpu::test_device::shared();
        let mut runs = TexelRuns::new(&gpu, "needed", 8, 64);
        let most = 63 * TEXELS_ACROSS;
        let first = runs.take(&gpu, most).unwrap();
        // What `prepare` begins once the first is nearly full.
        let made = runs.differing(128);
        assert_eq!((runs.lines, &made[..]), (64, &[(1, 64)][..]));
        runs.coming = Some(Coming::on_a_thread(&gpu, "needed", 128, made, APART));
        let started = crate::Instant::now();
        let second = runs.take(&gpu, most).unwrap();
        assert!(started.elapsed() < APART / 2);
        assert_eq!((runs.lines, runs.grown), (128, 2));
        assert!(runs.coming.is_none() && first.first() < second.first());
        // One nobody wants any more goes at once, too.
        let mut unwanted = Coming::on_a_thread(&gpu, "unwanted", 192, vec![(2, 64)], APART);
        let (thread, needed) = unwanted.thread.take().unwrap();
        drop(needed);
        assert!(thread.join().unwrap().is_none());
        assert!(started.elapsed() < APART / 2);
    }

    #[test]
    fn a_run_is_three_boxes_of_a_texture_at_most() {
        let of = |first, count| boxes(first, count, 1024).collect::<Vec<_>>();
        let line = TEXELS_ACROSS;
        assert_eq!(of(0, 10 * line), [(0, [line, 10])]);
        assert_eq!(of(100, 50), [(100, [50, 1])]);
        assert_eq!(
            of(100, 2 * line),
            [
                (100, [line - 100, 1]),
                (line, [line, 1]),
                (2 * line, [100, 1])
            ]
        );
        assert_eq!(
            of(1022 * line + 1, 1030 * line),
            [
                (1022 * line + 1, [line - 1, 1]),
                (1023 * line, [line, 1]),
                (1024 * line, [line, 1024]),
                (2048 * line, [line, 4]),
                (2052 * line, [1, 1])
            ]
        );
    }
}
