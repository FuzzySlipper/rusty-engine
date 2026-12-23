//! Taking voxels out of a scene as a destructible body.

use core_space::{ChunkDims, VoxelCoord, VoxelRegion};
use svc_volume::{VoxelBody, VoxelBodyPose};

use crate::VoxelCollisionScene;

impl VoxelCollisionScene {
    /// The solid voxels among `addresses` as a body standing where they stand,
    /// or `None` when none is solid. The scene keeps its voxels.
    ///
    /// The body is cropped to them and starts at the least address on each
    /// axis. Each cell keeps its slot and state, so the scene's face bindings
    /// and quarter turns still apply to it, and its texture origin is that
    /// least address, so its textures stay where the scene drew them.
    ///
    /// Voxels are cubes in a body. A slot the scene draws as cubes moves
    /// without loss; one it reconstructs loses its densities and crossing
    /// normals, and shows as the blocks it was sampled from.
    pub fn voxel_body(&self, addresses: impl IntoIterator<Item = [i64; 3]>) -> Option<VoxelBody> {
        let grid = self.voxel_world.grid();
        let mut region: Option<VoxelRegion> = None;
        let mut voxels = Vec::new();
        for [x, y, z] in addresses {
            let address = VoxelCoord::new(x, y, z);
            let (chunk, local) = grid.voxel_to_chunk_local(address);
            let value = self
                .voxel_world
                .get(chunk)
                .and_then(|chunk| chunk.get(local))
                .unwrap_or_default();
            if value.is_empty() {
                continue;
            }
            voxels.push((address, value));
            let one = VoxelRegion::from_inclusive_corners(address, address);
            region = Some(region.map_or(one, |region| {
                VoxelRegion::new(
                    VoxelCoord::new(
                        region.min.x.min(x),
                        region.min.y.min(y),
                        region.min.z.min(z),
                    ),
                    VoxelCoord::new(
                        region.max.x.max(x + 1),
                        region.max.y.max(y + 1),
                        region.max.z.max(z + 1),
                    ),
                )
            }));
        }
        let VoxelRegion { min, max } = region?;
        let dims = ChunkDims::new(
            (max.x - min.x) as u32,
            (max.y - min.y) as u32,
            (max.z - min.z) as u32,
        )?;
        let mut values = vec![Default::default(); dims.volume() as usize];
        for (address, value) in voxels {
            let [x, y, z] = [address.x - min.x, address.y - min.y, address.z - min.z];
            let index = x + i64::from(dims.x()) * (y + i64::from(dims.y()) * z);
            values[index as usize] = value;
        }
        Some(
            VoxelBody::new(dims, self.voxel_size, &values)
                .expect("a value for every cell")
                .with_pose(VoxelBodyPose::at(grid.voxel_min_world(min)))
                .with_texture_origin(min),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use core_space::{ChunkCoord, GridId, LocalVoxelCoord, VoxelGridSpec, WorldPos, WorldVec};
    use core_voxel::{VoxelMaterialId, VoxelState, VoxelValue};
    use svc_mesh::texture_mapping::voxel_tile_offset;
    use svc_mesh::{mesh_chunk_in_world_with_options, MeshGroup, SurfaceMeshOptions};
    use svc_spatial::VoxelWorld;

    use super::*;
    use crate::{
        MaterialVoxel, WorldOrigin, WorldOriginRebaseRequest, WorldOriginRebaseService,
        WorldOriginState,
    };

    /// Two arms across a chunk corner, turned and in several variants.
    fn scene_voxels() -> Vec<MaterialVoxel> {
        [
            ([-2, 7, 7], 5, (3 << 2) | 1),
            ([-1, 7, 7], 5, (3 << 2) | 1),
            ([0, 7, 7], 300, 2),
            ([0, 8, 7], 300, 2),
            ([0, 8, 8], 7, 0),
        ]
        .map(|(address, material_slot, state)| MaterialVoxel {
            address,
            material_slot,
            state,
        })
        .to_vec()
    }

    fn scene(voxels: Vec<MaterialVoxel>) -> VoxelCollisionScene {
        VoxelCollisionScene::from_material_voxels(0.5, 8, voxels).unwrap()
    }

    /// Every corner of every drawn triangle: where it is in the scene, in
    /// millimetres, with its group's slot, state and face and its absolute tile
    /// coordinates.
    type Corner = ([i64; 3], u16, u16, u8, [i64; 2]);

    fn corners(
        groups: &[MeshGroup],
        indices: &[u32],
        positions: &[f32],
        tiles: &[f32],
        origin_voxel: [i64; 3],
        origin: WorldPos,
    ) -> BTreeSet<Corner> {
        let mut corners = BTreeSet::new();
        for group in groups {
            let direction = group.direction.unwrap();
            let offset =
                voxel_tile_offset(direction, group.state, origin_voxel.map(|at| at as f64));
            for &vertex in &indices[group.start as usize..(group.start + group.count) as usize] {
                let vertex = vertex as usize;
                let at = |axis: usize| f64::from(positions[vertex * 3 + axis]);
                corners.insert((
                    [origin.x + at(0), origin.y + at(1), origin.z + at(2)]
                        .map(|metres| (metres * 1000.0).round() as i64),
                    group.material_slot,
                    group.state,
                    direction as u8,
                    std::array::from_fn(|axis| {
                        (f64::from(tiles[vertex * 2 + axis]) + offset[axis]).round() as i64
                    }),
                ));
            }
        }
        corners
    }

    #[test]
    fn a_body_draws_the_faces_and_textures_its_voxels_drew_in_the_scene() {
        let voxels = scene_voxels();
        let scene = scene(voxels.clone());
        let mut drawn = BTreeSet::new();
        for chunk in scene.mesh_chunks() {
            let groups: Vec<_> = chunk
                .groups
                .iter()
                .map(|group| MeshGroup {
                    state: group.state,
                    material_slot: group.material_slot,
                    direction: group.direction,
                    surface_mode: group.surface_mode,
                    start: group.start,
                    count: group.count,
                })
                .collect();
            let [x, y, z] = chunk.translation.map(f64::from);
            drawn.extend(corners(
                &groups,
                &chunk.indices,
                &chunk.positions,
                &chunk.tile_coordinates,
                chunk.origin_voxel,
                WorldPos::new(x, y, z),
            ));
        }

        let body = scene.voxel_body(voxels.iter().map(|v| v.address)).unwrap();
        // The body meshed as the one chunk of a world of its own.
        let grid = VoxelGridSpec::new(GridId::new(0), body.cell_size(), body.dims()).unwrap();
        let mut world = VoxelWorld::new(grid);
        world.insert(ChunkCoord::ORIGIN, body.cells().clone());
        let options = SurfaceMeshOptions::default();
        let mesh = mesh_chunk_in_world_with_options(&world, ChunkCoord::ORIGIN, &options)
            .unwrap()
            .unwrap();
        let taken = corners(
            &mesh.groups,
            &mesh.indices,
            &mesh.positions,
            &mesh.tile_coordinates,
            body.texture_origin().to_array(),
            body.pose().translation,
        );
        assert!(!taken.is_empty());
        // The scene cuts its faces at chunk borders, so it has corners the body
        // does not; every corner the body has, the scene drew the same.
        assert_eq!(taken.difference(&drawn).collect::<Vec<_>>(), [] as [&_; 0]);
    }

    #[test]
    fn a_body_is_cropped_to_the_solid_voxels_named_and_keeps_their_values() {
        let voxels = scene_voxels();
        let scene = scene(voxels.clone());
        assert!(scene.voxel_body([[100, 0, 0], [1, 7, 7]]).is_none());
        let named = voxels.iter().map(|v| v.address).chain([[40, 40, 40]]);
        let body = scene.voxel_body(named).unwrap();
        assert_eq!(body.dims().to_array(), [3, 2, 2]);
        assert_eq!(body.texture_origin(), VoxelCoord::new(-2, 7, 7));
        assert_eq!(
            body.pose(),
            VoxelBodyPose::at(WorldPos::new(-1.0, 3.5, 3.5))
        );
        assert_eq!(body.solid().count(), 5);
        assert_eq!(body.support().count(), 0);
        for voxel in voxels {
            let [x, y, z] = voxel.address;
            let cell = LocalVoxelCoord::new((x + 2) as u32, (y - 7) as u32, (z - 7) as u32);
            assert_eq!(
                body.value(cell),
                VoxelValue::solid(VoxelMaterialId::new(voxel.material_slot))
                    .with_state(VoxelState::from_raw(voxel.state).unwrap())
            );
        }
        assert_eq!(scene.solid_voxel_count(), 5, "the scene keeps its voxels");
    }

    #[test]
    fn a_body_from_a_rebased_scene_stands_in_the_moved_frame() {
        let address = [-2, 7, 7];
        let mut scene = scene(scene_voxels());
        let before = scene.voxel_body([address]).unwrap();
        let mut origin = WorldOriginState::default();
        let request = WorldOriginRebaseRequest {
            target_origin: WorldOrigin::new([4, 0, -2]),
            entities: Vec::new(),
            exclude_outside_envelope: false,
        };
        let prepared = WorldOriginRebaseService.prepare(&origin, request).unwrap();
        (scene, _) = WorldOriginRebaseService
            .commit(&mut origin, &scene, &prepared)
            .unwrap();
        let after = scene.voxel_body([address]).unwrap();
        assert_eq!(
            after.pose().translation,
            before.pose().translation - WorldVec::new(4.0, 0.0, -2.0)
        );
        assert_eq!(after.texture_origin(), before.texture_origin());
    }
}
