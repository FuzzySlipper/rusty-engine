//! A mesh made of cubes, for a mesh resource: a tree or a rock that stands in
//! many places. It is the mesh a voxel body of the same cells and look draws
//! ([`crate::VoxelBodyDrawings`]), whole, so a copy that breaks can become
//! that body without a visible change.

use std::collections::BTreeMap;

use core_space::ChunkDims;
use core_voxel::VoxelValue;
use render_model::{MeshMaterialSlot, MeshPayloadDescriptor, RenderMaterialDescriptor};
use svc_mesh::{coarser_grid, mesh_cube_grid, MeshError, MeshGroup, SurfaceMeshOptions, VoxelMesh};
use svc_volume::VoxelChunk;

use crate::voxel_body_mesh::{voxel_payload, Periods};
use crate::VoxelBodyLook;

/// The cells of a cube mesh and where they are.
#[derive(Debug, Clone, Copy)]
pub struct CubeMeshCells<'a> {
    pub cells: &'a VoxelChunk,
    pub cell_size: f64,
    /// The grid point the mesh's origin lies at, in cells from the first.
    pub foot: [u32; 3],
    /// The address the first cell has for its pictures
    /// (`engine_spatial::VoxelBody::texture_origin`).
    pub texture_origin: [i64; 3],
    /// How often the cells are made twice as wide first
    /// ([`svc_mesh::coarser_grid`]). A wide cell has a corner at the foot, so
    /// every such mesh of the cells stands alike: a foot at a corner of a
    /// trunk keeps it at a width of the trunk, one in its middle does not.
    pub doublings: u32,
}

impl CubeMeshCells<'_> {
    /// The cells as they are drawn, the foot in them, and the address of
    /// their pictures' first cell.
    fn widened(&self, options: &SurfaceMeshOptions) -> Option<(VoxelChunk, [u32; 3], [i64; 3])> {
        let wide = 1 << self.doublings;
        let empty = self.foot.map(|at| (wide - at % wide) % wide);
        let size = self.cells.dims().to_array();
        let [width, height, depth] =
            std::array::from_fn(|axis| (size[axis] + empty[axis]).next_multiple_of(wide));
        let dims = ChunkDims::new(width, height, depth)?;
        let mut values = vec![VoxelValue::EMPTY; dims.volume() as usize];
        for z in 0..size[2] {
            for y in 0..size[1] {
                let first = empty[0] + width * (y + empty[1] + height * (z + empty[2]));
                let row = self.cells.row(y, z).iter();
                for (cell, value) in values[first as usize..].iter_mut().zip(row) {
                    *cell = value;
                }
            }
        }
        let mut cells = VoxelChunk::from_values(self.cells.grid_id(), dims, &values).ok()?;
        for _ in 0..self.doublings {
            cells = coarser_grid(&cells, options)?;
        }
        Some((
            cells,
            std::array::from_fn(|axis| (self.foot[axis] + empty[axis]) / wide),
            std::array::from_fn(|axis| self.texture_origin[axis] - i64::from(empty[axis])),
        ))
    }
}

/// A mesh of cubes and the materials its groups draw with.
#[derive(Debug, Clone, PartialEq)]
pub struct CubeMesh {
    pub payload: MeshPayloadDescriptor,
    pub materials: Vec<MeshMaterialSlot>,
    /// Material slots of cells the look has no material for, which are drawn
    /// with none of `materials`.
    pub unbound: Vec<u16>,
}

/// The mesh of `cells` with a look's materials, corner shade and see-through
/// slots; `None` when no cell shows a face. A group that draws with its
/// slot's own material has that slot; those of face materials follow after
/// the look's last.
pub fn cube_mesh<'m>(
    cells: CubeMeshCells<'_>,
    look: &VoxelBodyLook,
    material: impl Fn(&str) -> Option<&'m RenderMaterialDescriptor>,
) -> Result<Option<CubeMesh>, MeshError> {
    let options = SurfaceMeshOptions {
        vertex_occlusion: look.corner_occlusion,
        non_occluding: look.see_through.clone(),
        ..SurfaceMeshOptions::default()
    };
    let widened;
    let (grid, foot, texture_origin) = if cells.doublings == 0 {
        (cells.cells, cells.foot, cells.texture_origin)
    } else {
        let Some((grid, foot, origin)) = cells.widened(&options) else {
            return Ok(None);
        };
        widened = grid;
        (&widened, foot, origin)
    };
    let wide = 1_u32 << cells.doublings;
    let cell_size = cells.cell_size * f64::from(wide);
    let foot = foot.map(|at| at as i32);
    let Some(mut mesh) = mesh_cube_grid(grid, foot, cell_size, &options)? else {
        return Ok(None);
    };
    // Pictures are as large on wide cubes as on narrow ones.
    mesh.shape.tile_scale = wide;
    let origin =
        std::array::from_fn(|axis| texture_origin[axis] + mesh.origin[axis] * i64::from(wide));
    let mut slots = BTreeMap::new();
    let mut unbound = Vec::new();
    let mut slot = |group: &MeshGroup| {
        let own = group.material_slot;
        let (state, direction) = (group.state, group.direction.expect("a cube's face"));
        let Some(id) = look.material(own, state, direction) else {
            unbound.push(own);
            return own;
        };
        let slot = if look.materials.get(&own).is_some_and(|base| base == id) {
            own
        } else {
            let taken = slots.iter().find(|(_, known)| *known == id);
            let taken = taken.filter(|(slot, _)| !look.materials.contains_key(*slot));
            taken.map(|(slot, _)| *slot).unwrap_or_else(|| {
                let last = slots.keys().chain(look.materials.keys()).max();
                last.map_or(0, |last| last.saturating_add(1))
            })
        };
        slots.insert(slot, id.to_owned());
        slot
    };
    let drawn: Vec<u16> = mesh.groups.iter().map(&mut slot).collect();
    unbound.dedup();
    let period = |(slot, id): (&u16, &String)| Some((*slot, material(id)?.voxel_tile_period()?));
    let periods: Periods = slots.iter().filter_map(period).collect();
    let mesh = VoxelMesh::Cubes(Box::new(mesh));
    let payload = voxel_payload(mesh, &drawn, (cells.cell_size, origin), &periods);
    let materials = slots.into_iter();
    Ok(Some(CubeMesh {
        payload,
        materials: materials
            .map(|(slot, material)| MeshMaterialSlot { slot, material })
            .collect(),
        unbound,
    }))
}
