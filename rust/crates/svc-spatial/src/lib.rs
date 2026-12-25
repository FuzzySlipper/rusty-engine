//! World partitioning: which chunks of a grid hold voxels.
//!
//! The world-level map over chunk-local storage (`svc-volume`). It does not
//! own storage layout, meshing, collision, generation or render state. The
//! map is a `BTreeMap`, so iteration is in ascending chunk coordinates
//! whatever the insertion order.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::sync::Arc;

use core_space::{ChunkCoord, VoxelGridSpec, WorldPos};
use svc_volume::VoxelChunk;

/// The world-level voxel partition for a single grid.
#[derive(Debug, Clone)]
pub struct VoxelWorld {
    grid: VoxelGridSpec,
    /// Shared copy-on-write, so a copy of the world (a worker's snapshot)
    /// shares its chunks; a chunk is copied only when changed while shared.
    chunks: BTreeMap<ChunkCoord, Arc<VoxelChunk>>,
}

impl VoxelWorld {
    /// An empty partition for `grid`.
    pub fn new(grid: VoxelGridSpec) -> Self {
        Self {
            grid,
            chunks: BTreeMap::new(),
        }
    }

    /// The grid spec this partition is for.
    pub fn grid(&self) -> VoxelGridSpec {
        self.grid
    }

    /// Whether another world has the same voxels in the same place.
    pub fn holds_as(&self, other: &Self) -> bool {
        // A chunk that both share is not read.
        let chunk = |((at, a), (to, b)): ((_, &Arc<VoxelChunk>), (_, &Arc<VoxelChunk>))| {
            at == to && (Arc::ptr_eq(a, b) || a == b)
        };
        self.grid == other.grid
            && self.chunks.len() == other.chunks.len()
            && self.chunks.iter().zip(&other.chunks).all(chunk)
    }

    /// Shift the continuous world frame without changing signed chunk/voxel
    /// identity or resident payloads.
    pub fn with_world_origin(mut self, origin: WorldPos) -> Self {
        self.grid = self.grid.with_origin(origin);
        self
    }

    /// Number of resident chunks.
    pub fn resident_len(&self) -> usize {
        self.chunks.len()
    }

    /// Insert or replace a chunk's voxels. Returns the previous ones.
    pub fn insert(&mut self, coord: ChunkCoord, chunk: VoxelChunk) -> Option<VoxelChunk> {
        self.insert_shared(coord, Arc::new(chunk))
            .map(Arc::unwrap_or_clone)
    }

    /// [`insert`](Self::insert) without copying a chunk another world shares.
    pub fn insert_shared(
        &mut self,
        coord: ChunkCoord,
        chunk: Arc<VoxelChunk>,
    ) -> Option<Arc<VoxelChunk>> {
        self.chunks.insert(coord, chunk)
    }

    /// Remove a chunk. Returns its voxels if it was resident.
    pub fn remove(&mut self, coord: ChunkCoord) -> Option<VoxelChunk> {
        self.remove_shared(coord).map(Arc::unwrap_or_clone)
    }

    /// [`remove`](Self::remove) without copying a chunk another world shares.
    pub fn remove_shared(&mut self, coord: ChunkCoord) -> Option<Arc<VoxelChunk>> {
        self.chunks.remove(&coord)
    }

    /// Borrow a resident chunk's data.
    pub fn get(&self, coord: ChunkCoord) -> Option<&VoxelChunk> {
        self.chunks.get(&coord).map(Arc::as_ref)
    }

    /// A resident chunk's shared data, for another world to hold without
    /// copying it.
    pub fn get_shared(&self, coord: ChunkCoord) -> Option<&Arc<VoxelChunk>> {
        self.chunks.get(&coord)
    }

    /// Mutably borrow a resident chunk's data, copying it first when another
    /// world shares it.
    pub fn get_mut(&mut self, coord: ChunkCoord) -> Option<&mut VoxelChunk> {
        self.chunks.get_mut(&coord).map(Arc::make_mut)
    }

    /// The resident chunks from `lowest` up in its column, lowest first.
    pub fn resident_above(
        &self,
        lowest: ChunkCoord,
    ) -> impl Iterator<Item = (ChunkCoord, &Arc<VoxelChunk>)> {
        let mut next = Some(lowest);
        std::iter::from_fn(move || loop {
            // Chunks are in order of x, then y, then z: a look for each height
            // that has any chunks.
            let (at, chunk) = self.chunks.range(next?..).next()?;
            if at.x != lowest.x {
                return None;
            }
            let found = at.z == lowest.z;
            let y = at.y + i64::from(at.z >= lowest.z);
            next = Some(ChunkCoord::new(lowest.x, y, lowest.z));
            if found {
                return Some((*at, chunk));
            }
        })
    }

    /// Every resident `(coord, &chunk)`, coordinate-ascending.
    pub fn resident_chunks(&self) -> impl Iterator<Item = (ChunkCoord, &VoxelChunk)> {
        self.chunks
            .iter()
            .map(|(coord, chunk)| (*coord, chunk.as_ref()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_space::{ChunkDims, GridId, LocalVoxelCoord};
    use core_voxel::VoxelValue;

    fn grid() -> VoxelGridSpec {
        VoxelGridSpec::new(GridId::new(0), 1.0, ChunkDims::cubic(16).unwrap()).unwrap()
    }

    fn cc(x: i64, y: i64, z: i64) -> ChunkCoord {
        ChunkCoord::new(x, y, z)
    }

    fn chunk(world: &VoxelWorld) -> VoxelChunk {
        VoxelChunk::from_spec(&world.grid())
    }

    #[test]
    fn a_chunk_is_resident_from_its_insert_to_its_removal() {
        let mut w = VoxelWorld::new(grid());
        let c = cc(1, 0, -2);
        assert!(w.get(c).is_none());
        assert!(w.insert(c, chunk(&w)).is_none());
        assert_eq!(w.get(c).unwrap().grid_id(), GridId::new(0));
        assert!(w.insert(c, chunk(&w)).is_some(), "replaced");
        assert_eq!(w.resident_len(), 1);
        assert!(w.remove(c).is_some());
        assert!(w.get(c).is_none());
        assert!(w.remove(c).is_none());
        assert_eq!(w.resident_len(), 0);
    }

    #[test]
    fn a_column_is_read_from_a_chunk_up_whatever_stands_beside_it() {
        let mut w = VoxelWorld::new(grid());
        for y in [-2, 0, 1, 5] {
            w.insert(cc(3, y, 2), chunk(&w));
        }
        for beside in [cc(3, 0, 1), cc(3, 2, 1), cc(3, 3, 7), cc(4, 1, 2)] {
            w.insert(beside, chunk(&w));
        }
        let above = |y| w.resident_above(cc(3, y, 2)).map(|(at, _)| at.y);
        assert_eq!(above(0).collect::<Vec<_>>(), [0, 1, 5]);
        assert_eq!(above(2).collect::<Vec<_>>(), [5]);
        assert_eq!(w.resident_above(cc(3, 0, 9)).count(), 0);
    }

    #[test]
    fn resident_iteration_is_coordinate_ascending_regardless_of_insert_order() {
        let mut w = VoxelWorld::new(grid());
        for c in [cc(2, 0, 0), cc(-1, 0, 0), cc(0, 0, 0), cc(-1, 0, -1)] {
            w.insert(c, chunk(&w));
        }
        let order: Vec<_> = w.resident_chunks().map(|(c, _)| c.to_array()).collect();
        assert_eq!(order, vec![[-1, 0, -1], [-1, 0, 0], [0, 0, 0], [2, 0, 0]]);
    }

    #[test]
    fn editing_a_chunk_leaves_a_copy_of_the_world_as_it_was() {
        let mut w = VoxelWorld::new(grid());
        let c = cc(0, 0, 0);
        w.insert(c, chunk(&w));
        let held = w.clone();
        let at = LocalVoxelCoord::new(0, 0, 0);
        let solid = VoxelValue::solid_raw(1);
        w.get_mut(c).unwrap().set(at, solid).unwrap();
        assert_eq!(w.get(c).unwrap().get(at), Some(solid));
        assert_eq!(held.get(c).unwrap().get(at), Some(VoxelValue::EMPTY));
    }
}
