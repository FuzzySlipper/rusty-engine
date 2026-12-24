//! Buffers that meshes share. Each mesh holds a range of one, which returns
//! to the arena when the last holder of the range drops, and a range freed
//! is given out again. A mesh keeps its place for as long as it lives, so
//! what was listed with it stays right.
//!
//! Meshes the GPU skins have their vertices in an arena of their own and
//! their indices, which every instance of an asset shares, in the mesh arena;
//! their rest data are in arenas too (`skin.rs`). Every other mesh's vertices and indices are in the device's
//! mesh arena ([`Arena::meshes`]), one range each, vertices first: draws of
//! different meshes in one buffer bind it once and name a mesh by its base
//! vertex and first index, so a run of batches with one pipeline and
//! material is one multi-draw whatever their meshes (`draw_args.rs`). A base
//! vertex moves every stream alike, so layered meshes' weights are in a
//! buffer beside it, each vertex's at the vertex's own index
//! ([`Arena::layer_weights`]); so are skinned meshes' tangents and previous
//! positions ([`Beside`]).
//!
//! Queue writes run before the next submission and after every earlier one,
//! so a range is written again without waiting for the frames that drew
//! from it.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::pipelines::VERTEX_FLOATS;
use crate::queue::Queue;

const VERTEX_BYTES: u64 = (VERTEX_FLOATS * 4) as u64;
const INDEX_BYTES: u64 = 4;
const WEIGHTS_BYTES: u64 = render_model::LAYER_WEIGHTS_PER_VERTEX as u64;
const EXTRA_BYTES: u64 = (crate::pipelines::EXTRA_VERTEX_FLOATS * 4) as u64;
/// An arena's first buffer, and the largest it makes unless one range needs
/// a larger one.
const CHUNK_BYTES: u64 = 4 << 20;
const MAX_CHUNK_BYTES: u64 = 64 << 20;

/// A range of a buffer: all of a mesh's own, or its part of one it shares,
/// which it holds.
#[derive(Clone)]
pub(crate) struct BufferRange {
    pub buffer: wgpu::Buffer,
    /// Where it starts in `buffer`, and its bytes.
    pub offset: u64,
    pub size: u64,
    /// The arena range it lies in (never read), returned to the arena when
    /// its last holder drops.
    _slot: Option<Arc<Slot>>,
}

impl BufferRange {
    /// All of `buffer`.
    pub fn own(buffer: wgpu::Buffer) -> Self {
        Self {
            size: buffer.size(),
            buffer,
            offset: 0,
            _slot: None,
        }
    }

    pub fn slice(&self) -> wgpu::BufferSlice<'_> {
        self.buffer.slice(self.offset..self.offset + self.size)
    }
}

/// A range of an arena buffer, returned to the arena on drop.
struct Slot {
    chunks: Arc<Mutex<Vec<Chunk>>>,
    chunk: usize,
    offset: u64,
    size: u64,
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut chunks = locked(&self.chunks);
        chunks[self.chunk].release(self.offset, self.size);
        // One empty buffer stays for what comes next; more are let go.
        let empty = |chunk: &Chunk| chunk.buffer.is_some() && chunk.is_empty();
        if empty(&chunks[self.chunk]) && chunks.iter().filter(|chunk| empty(chunk)).count() > 1 {
            chunks[self.chunk] = Chunk::default();
        }
    }
}

fn locked(chunks: &Mutex<Vec<Chunk>>) -> MutexGuard<'_, Vec<Chunk>> {
    chunks.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One buffer of an arena and its free ranges, in offset order; none once it
/// was let go, until its place is taken by another.
#[derive(Default)]
struct Chunk {
    buffer: Option<wgpu::Buffer>,
    size: u64,
    free: Vec<(u64, u64)>,
    /// Further streams of the vertices in `buffer`, by [`Beside`], each from
    /// the first mesh in it that has one.
    beside: [Option<wgpu::Buffer>; 3],
}

/// A stream in a buffer beside its meshes' vertices, each vertex's at the
/// vertex's own index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Beside {
    LayerWeights,
    /// A skinned mesh's tangents and second uvs (`GpuMesh::extra`).
    Extra,
    /// A skinned mesh's vertices as the last frame with motion drew them, of
    /// which the positions are written.
    Previous,
}

impl Beside {
    fn bytes(self) -> u64 {
        match self {
            Self::LayerWeights => WEIGHTS_BYTES,
            Self::Extra => EXTRA_BYTES,
            Self::Previous => VERTEX_BYTES,
        }
    }
}

impl Chunk {
    fn is_empty(&self) -> bool {
        self.free == [(0, self.size)]
    }

    /// The first free range of `size` bytes, taken.
    fn take(&mut self, size: u64) -> Option<u64> {
        let at = self.free.iter().position(|(_, free)| *free >= size)?;
        let (offset, free) = self.free[at];
        if free == size {
            self.free.remove(at);
        } else {
            self.free[at] = (offset + size, free - size);
        }
        Some(offset)
    }

    /// A range given back, joined to its free neighbours.
    fn release(&mut self, offset: u64, size: u64) {
        let at = self.free.partition_point(|(free, _)| *free < offset);
        self.free.insert(at, (offset, size));
        if at + 1 < self.free.len() && offset + size == self.free[at + 1].0 {
            self.free[at].1 += self.free[at + 1].1;
            self.free.remove(at + 1);
        }
        if at > 0 && self.free[at - 1].0 + self.free[at - 1].1 == offset {
            self.free[at - 1].1 += self.free[at].1;
            self.free.remove(at);
        }
    }
}

/// Buffers of one usage, each allocation a whole number of `unit` bytes (one
/// vertex, or one skin word), so a range's first unit is an index into its
/// buffer.
#[derive(Clone)]
pub(crate) struct Arena {
    label: &'static str,
    pub unit: u64,
    usage: wgpu::BufferUsages,
    chunks: Arc<Mutex<Vec<Chunk>>>,
}

/// What tells the buffers a mesh in an arena draws from: `Place::chunk`,
/// `Place::index_chunk` and `Place::streams`.
pub(crate) type Buffers = (u32, u32, Streams);

/// The streams a mesh in an arena draws with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Streams {
    /// Its vertices, in the mesh arena.
    Plain,
    /// Its layer weights too, in the buffer beside those.
    Weighted,
    /// Vertices the GPU skins, in their own arena (`skin.rs`), with their
    /// previous positions beside them, and their tangents when `extra`.
    Posed { extra: bool },
}

/// Where a mesh in an arena lies: the buffers its vertices and its indices
/// are in, by their places among their arenas', and its first vertex and
/// index there. A mesh of the mesh arena has both in one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    pub chunk: u32,
    pub index_chunk: u32,
    pub streams: Streams,
    pub base_vertex: u32,
    pub first_index: u32,
}

impl Place {
    /// What tells the buffers it draws from: meshes alike in it bind the
    /// same.
    pub fn buffers(self) -> Buffers {
        (self.chunk, self.index_chunk, self.streams)
    }
}

/// A mesh's vertices and indices, and their place when they share a buffer
/// with other meshes'.
pub(crate) struct MeshRanges {
    pub vertices: BufferRange,
    pub indices: BufferRange,
    pub place: Option<Place>,
}

impl Arena {
    pub fn new(label: &'static str, unit: u64, usage: wgpu::BufferUsages) -> Self {
        Self {
            label,
            unit,
            usage,
            chunks: Arc::default(),
        }
    }

    /// The arena for a device's meshes. None where a buffer cannot hold both
    /// vertices and indices, or a draw may ignore its base vertex (OpenGL ES
    /// before 3.2): there each mesh keeps buffers of its own.
    pub fn meshes(adapter: &wgpu::Adapter, device: &wgpu::Device) -> Option<Self> {
        let needed =
            wgpu::DownlevelFlags::UNRESTRICTED_INDEX_BUFFER | wgpu::DownlevelFlags::BASE_VERTEX;
        let flags = adapter.get_downlevel_capabilities().flags;
        flags.contains(needed).then(|| {
            Self::new(
                "render-wgpu meshes",
                VERTEX_BYTES,
                mesh_usage(device)
                    | wgpu::BufferUsages::VERTEX
                    | wgpu::BufferUsages::INDEX
                    | wgpu::BufferUsages::COPY_DST,
            )
        })
    }

    /// Bytes its buffers hold, free ranges included.
    pub fn bytes(&self) -> u64 {
        let beside = |chunk: &Chunk| -> u64 {
            (chunk.beside.iter().flatten())
                .map(wgpu::Buffer::size)
                .sum()
        };
        (locked(&self.chunks).iter())
            .map(|chunk| chunk.size + beside(chunk))
            .sum()
    }

    /// A buffer of `size` bytes, or none when the device has no room.
    ///
    /// One that is written from outside the GPU is cleared whole here, before
    /// anything is placed in it: wgpu clears what was never written of a
    /// buffer when a submission first reads it, and a range another thread
    /// writes while that submission is taken is cleared after the write.
    fn made(
        &self,
        device: &wgpu::Device,
        queue: &Queue,
        size: u64,
        usage: wgpu::BufferUsages,
    ) -> Option<wgpu::Buffer> {
        let buffer = crate::gpu::allocating(device, || {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(self.label),
                size,
                usage,
                mapped_at_creation: false,
            })
        })
        .ok()?;
        if usage.contains(wgpu::BufferUsages::COPY_DST) {
            let mut encoder = device.create_command_encoder(&Default::default());
            encoder.clear_buffer(&buffer, 0, None);
            queue.submit([encoder.finish()]);
        }
        Some(buffer)
    }

    /// A range of `units`; none when the device has no room.
    pub fn allocate(
        &self,
        device: &wgpu::Device,
        queue: &Queue,
        units: u64,
    ) -> Option<BufferRange> {
        self.take(device, queue, units).map(|(range, _)| range)
    }

    /// A range of `units` and the place of its buffer among the arena's.
    pub fn take(
        &self,
        device: &wgpu::Device,
        queue: &Queue,
        units: u64,
    ) -> Option<(BufferRange, u32)> {
        let size = units.max(1) * self.unit;
        let mut chunks = locked(&self.chunks);
        let found = chunks
            .iter_mut()
            .enumerate()
            .find_map(|(index, chunk)| Some((index, chunk.take(size)?)));
        let (chunk, offset) = match found {
            Some(found) => found,
            None => {
                // Each new buffer twice the last, from 4 MiB to 64 MiB, or
                // the one range when it is larger.
                let limits = device.limits();
                let largest = match self.usage.contains(wgpu::BufferUsages::STORAGE) {
                    true => limits
                        .max_buffer_size
                        .min(limits.max_storage_buffer_binding_size),
                    false => limits.max_buffer_size,
                };
                let grown = (CHUNK_BYTES << chunks.len().min(4)).min(MAX_CHUNK_BYTES);
                let bytes = (grown.max(size).min(largest) / self.unit) * self.unit;
                if bytes < size {
                    return None;
                }
                let buffer = self.made(device, queue, bytes, self.usage)?;
                let mut chunk = Chunk {
                    buffer: Some(buffer),
                    size: bytes,
                    free: vec![(0, bytes)],
                    beside: Default::default(),
                };
                let offset = chunk.take(size)?;
                let gone = chunks.iter().position(|chunk| chunk.buffer.is_none());
                let at = gone.unwrap_or(chunks.len());
                match gone {
                    Some(at) => chunks[at] = chunk,
                    None => chunks.push(chunk),
                }
                (at, offset)
            }
        };
        let range = BufferRange {
            buffer: chunks[chunk].buffer.clone()?,
            offset,
            size,
            _slot: Some(Arc::new(Slot {
                chunks: self.chunks.clone(),
                chunk,
                offset,
                size,
            })),
        };
        Some((range, chunk as u32))
    }

    /// Write a mesh into one range: its vertices, then its indices. None when
    /// the device has no room for it.
    pub fn mesh(
        &self,
        device: &wgpu::Device,
        queue: &Queue,
        vertices: &[u8],
        indices: &[u8],
    ) -> Option<MeshRanges> {
        let (vertex_bytes, index_bytes) = (vertices.len() as u64, indices.len() as u64);
        let units = (vertex_bytes + index_bytes).div_ceil(self.unit);
        let (range, chunk) = self.take(device, queue, units)?;
        if let Some(size) = wgpu::BufferSize::new(vertex_bytes + index_bytes) {
            // No staging memory is a refusal too. A lost device gives none and
            // no error, and draws nothing any more.
            let staged = crate::gpu::allocating(device, || {
                queue.write_buffer_with(&range.buffer, range.offset, size)
            });
            if let Some(mut staged) = staged.ok()? {
                staged.slice(..vertices.len()).copy_from_slice(vertices);
                staged.slice(vertices.len()..).copy_from_slice(indices);
            }
        }
        let part = |offset, size| BufferRange {
            offset,
            size,
            ..range.clone()
        };
        let first = range.offset + vertex_bytes;
        Some(MeshRanges {
            place: Some(Place {
                chunk,
                index_chunk: chunk,
                streams: Streams::Plain,
                base_vertex: (range.offset / self.unit) as u32,
                first_index: (first / INDEX_BYTES) as u32,
            }),
            vertices: part(range.offset, vertex_bytes),
            indices: part(first, index_bytes),
        })
    }

    /// Write the layer weights of a mesh at `place`, which draws with them
    /// from now on, into the buffer beside its vertices'. None when the
    /// device has no room for it.
    pub fn layer_weights(
        &self,
        gpu: &crate::Gpu,
        place: &mut Place,
        weights: &[u8],
    ) -> Option<BufferRange> {
        let usage = wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST;
        let vertex = u64::from(place.base_vertex);
        let buffer = self.beside(gpu, place.chunk, Beside::LayerWeights, usage)?;
        place.streams = Streams::Weighted;
        let offset = vertex * WEIGHTS_BYTES;
        gpu.queue.write_buffer(&buffer, offset, weights);
        Some(BufferRange {
            buffer,
            offset,
            size: weights.len() as u64,
            _slot: None,
        })
    }

    /// The part of `stream` that is `vertices`', a range of this arena's
    /// buffer `chunk`. None when the device has no room for the buffer.
    pub fn range_beside(
        &self,
        gpu: &crate::Gpu,
        vertices: &BufferRange,
        chunk: u32,
        stream: Beside,
    ) -> Option<BufferRange> {
        let scaled = |bytes: u64| bytes / self.unit * stream.bytes();
        Some(BufferRange {
            buffer: self.beside(gpu, chunk, stream, self.usage)?,
            offset: scaled(vertices.offset),
            size: scaled(vertices.size),
            _slot: vertices._slot.clone(),
        })
    }

    /// The buffer of `stream` beside buffer `chunk`, made at its first use.
    fn beside(
        &self,
        gpu: &crate::Gpu,
        chunk: u32,
        stream: Beside,
        usage: wgpu::BufferUsages,
    ) -> Option<wgpu::Buffer> {
        let mut chunks = locked(&self.chunks);
        let chunk = &mut chunks[chunk as usize];
        let held = &mut chunk.beside[stream as usize];
        if held.is_none() {
            let size = chunk.size / self.unit * stream.bytes();
            *held = Some(self.made(&gpu.device, &gpu.queue, size, usage)?);
        }
        held.clone()
    }

    /// Let go of `stream` beside every buffer.
    pub fn drop_beside(&self, stream: Beside) {
        for chunk in locked(&self.chunks).iter_mut() {
            chunk.beside[stream as usize] = None;
        }
    }
}

/// What mesh buffers are read as beside drawing: copied from by the traced
/// shadows' own pool, and built from on a device with ray queries.
pub(crate) fn mesh_usage(device: &wgpu::Device) -> wgpu::BufferUsages {
    wgpu::BufferUsages::COPY_SRC | crate::ray_scene::mesh_input(device)
}

/// Upload a mesh: into the device's mesh arena, or where it has none into
/// buffers of its own.
pub(crate) fn upload(
    gpu: &crate::Gpu,
    label: &str,
    vertices: &[f32],
    indices: &[u32],
) -> Result<MeshRanges, String> {
    let device = &gpu.device;
    let (vertices, indices): (&[u8], &[u8]) = (
        bytemuck::cast_slice(vertices),
        bytemuck::cast_slice(indices),
    );
    if let Some(arena) = &gpu.meshes {
        return (arena.mesh(device, &gpu.queue, vertices, indices)).ok_or_else(|| {
            format!("{label} could not be uploaded: the device has no room for it")
        });
    }
    let buffer = |contents, usage| {
        crate::gpu::buffer_init(
            device,
            &wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents,
                usage: usage | mesh_usage(device),
            },
        )
    };
    let (vertices, indices) = crate::gpu::allocating(device, || {
        (
            buffer(vertices, wgpu::BufferUsages::VERTEX),
            buffer(indices, wgpu::BufferUsages::INDEX),
        )
    })
    .map_err(|error| format!("{label} could not be uploaded: {error}"))?;
    Ok(MeshRanges {
        vertices: BufferRange::own(vertices),
        indices: BufferRange::own(indices),
        place: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::test_device::shared;

    fn arena() -> Arena {
        let usage = wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST;
        Arena::new("test", VERTEX_BYTES, usage)
    }

    fn units(arena: &Arena, gpu: &crate::Gpu, units: u64) -> BufferRange {
        (arena.allocate(&gpu.device, &gpu.queue, units)).expect("the device has room")
    }

    #[test]
    fn a_range_given_back_is_given_out_again_and_joins_its_neighbours() {
        let ((_turn, gpu), arena) = (shared(), arena());
        let [a, b, c] = [10, 20, 30].map(|count| units(&arena, &gpu, count));
        assert_eq!(
            [&a, &b, &c].map(|range| range.offset / VERTEX_BYTES),
            [0, 10, 30]
        );
        let held = b.clone();
        drop(b);
        assert_eq!(units(&arena, &gpu, 20).offset / VERTEX_BYTES, 60);
        drop(held);
        let small = units(&arena, &gpu, 5);
        assert_eq!(small.offset / VERTEX_BYTES, 10);
        drop((a, small));
        // The first thirty units are one range again.
        assert_eq!(units(&arena, &gpu, 30).offset, 0);
        drop(c);
    }

    #[test]
    fn empty_buffers_go_but_for_one() {
        let ((_turn, gpu), arena) = (shared(), arena());
        let whole = CHUNK_BYTES / VERTEX_BYTES;
        let mut held: Vec<_> = (0..4).map(|_| units(&arena, &gpu, whole)).collect();
        let full = arena.bytes();
        assert!(full > 3 * CHUNK_BYTES);
        held.clear();
        let kept = arena.bytes();
        assert!(kept > 0 && kept < full, "{kept} of {full} bytes");
        // Another takes the place of one that went.
        held.extend((0..8).map(|_| units(&arena, &gpu, whole)));
        assert!(arena.bytes() >= 8 * whole * VERTEX_BYTES);
    }

    /// The race `Arena::made` clears a buffer for: one thread submits work
    /// reading a buffer whole while another writes meshes into it.
    #[test]
    fn meshes_written_while_another_thread_draws_stay_written() {
        const MESHES: usize = 400;
        let (_turn, gpu) = shared();
        for round in 0..6u32 {
            let arena = arena();
            let first = units(&arena, &gpu, 1);
            let read = gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: first.buffer.size(),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let submit = || {
                let mut encoder = gpu.device.create_command_encoder(&Default::default());
                encoder.copy_buffer_to_buffer(&first.buffer, 0, &read, 0, read.size());
                gpu.queue.submit([encoder.finish()])
            };
            let written = std::sync::atomic::AtomicBool::new(false);
            let meshes: Vec<(MeshRanges, u32)> = std::thread::scope(|scope| {
                scope.spawn(|| {
                    while !written.load(std::sync::atomic::Ordering::Relaxed) {
                        submit();
                    }
                });
                let meshes = (0..MESHES as u32).map(|index| {
                    let value = round * 1000 + index + 1;
                    let words = [value; VERTEX_FLOATS * 3];
                    let bytes = bytemuck::cast_slice(&words);
                    let ranges = arena.mesh(&gpu.device, &gpu.queue, bytes, &bytes[..48]);
                    (ranges.expect("the device has room"), value)
                });
                let meshes = meshes.collect();
                written.store(true, std::sync::atomic::Ordering::Relaxed);
                meshes
            });
            let last = submit();
            read.slice(..).map_async(wgpu::MapMode::Read, |_| {});
            gpu.device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(last),
                    timeout: None,
                })
                .expect("the copy is done");
            let mapped = read.slice(..).get_mapped_range();
            let bytes = mapped.expect("the copy is mapped").to_vec();
            for (mesh, value) in &meshes {
                for range in [&mesh.vertices, &mesh.indices] {
                    let at = range.offset as usize..(range.offset + range.size) as usize;
                    let words: &[u32] = bytemuck::cast_slice(&bytes[at]);
                    assert!(
                        words.iter().all(|word| word == value),
                        "round {round}: mesh {value} was wiped"
                    );
                }
            }
        }
    }
}
