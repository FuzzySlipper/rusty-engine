//! A mesh made of cubes, for a mesh resource: a tree or a rock that stands in
//! many places. It is the mesh a voxel body of the same cells and look draws
//! ([`crate::VoxelBodyDrawings`]), whole, so a copy that breaks can become
//! that body without a visible change.

use std::collections::BTreeSet;

use core_space::ChunkDims;
use core_voxel::VoxelValue;
use render_model::{MeshMaterialSlot, MeshPayloadDescriptor};
use svc_mesh::{
    coarser_grid, mesh_cube_grid, mesh_relief_grid, MeshError, MeshGroup, SurfaceMeshOptions,
    VoxelMesh, RELIEF_GRID_MAX_EDGE,
};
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

/// The material slots the meshes of a look draw with, whatever their cells
/// show: the look's own, then one for each other material its faces have.
pub fn cube_mesh_slots(look: &VoxelBodyLook) -> Vec<MeshMaterialSlot> {
    let slot = |(slot, material): (u16, &String)| MeshMaterialSlot {
        slot,
        material: material.clone(),
    };
    let last = look.materials.keys().max().copied();
    let after = last.map_or(0, |last| last.saturating_add(1));
    let faces: BTreeSet<_> = look.face_materials.values().collect();
    let own = look.materials.iter().map(|(at, material)| (*at, material));
    own.chain((after..).zip(faces)).map(slot).collect()
}

/// The mesh of `cells` with a look's materials, corner shade and see-through
/// slots, and its relief, which wider cells and grids past
/// [`RELIEF_GRID_MAX_EDGE`] have none of; `None` when no cell shows a face. Its
/// slots are those of [`cube_mesh_slots`] it shows. `period` is how many cells a material's
/// pictures repeat after (`RenderMaterialDescriptor::voxel_tile_period`).
pub fn cube_mesh(
    cells: CubeMeshCells<'_>,
    look: &VoxelBodyLook,
    period: impl Fn(&str) -> Option<f64>,
) -> Result<Option<CubeMesh>, MeshError> {
    let options = SurfaceMeshOptions {
        vertex_occlusion: look.corner_occlusion,
        non_occluding: look.see_through.clone(),
        glowing: look.glowing.clone(),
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
    let fits = |edge: &u32| *edge <= RELIEF_GRID_MAX_EDGE;
    let relief = (look.relief.as_deref())
        .filter(|_| cells.doublings == 0 && grid.dims().to_array().iter().all(fits));
    let mesh = match relief {
        Some(reliefs) => {
            mesh_relief_grid(grid, foot, cell_size, texture_origin, reliefs, &options)?
        }
        // Pictures are as large on wide cubes as on narrow ones.
        None => mesh_cube_grid(grid, foot, cell_size, &options)?.map(|mut mesh| {
            mesh.shape.tile_scale = f64::from(wide);
            mesh
        }),
    };
    let Some(mesh) = mesh else {
        return Ok(None);
    };
    let origin =
        std::array::from_fn(|axis| texture_origin[axis] + mesh.origin[axis] * i64::from(wide));
    let slots = cube_mesh_slots(look);
    let (own_slots, face_slots) = slots.split_at(look.materials.len());
    let mut shown = BTreeSet::new();
    let mut unbound = Vec::new();
    let mut slot = |group: &MeshGroup| {
        let own = group.material_slot;
        let (state, direction) = (group.state, group.direction.expect("a cube's face"));
        let Some(id) = look.material(own, state, direction) else {
            unbound.push(own);
            return own;
        };
        let is_own = |bound: &&MeshMaterialSlot| bound.slot == own && bound.material == id;
        let bound = (own_slots.iter().find(is_own))
            .or_else(|| face_slots.iter().find(|bound| bound.material == id))
            .expect("a slot for each of the look's materials");
        shown.insert(bound.slot);
        bound.slot
    };
    let drawn: Vec<u16> = mesh.groups.iter().map(&mut slot).collect();
    unbound.dedup();
    let materials: Vec<_> = (slots.into_iter())
        .filter(|bound| shown.contains(&bound.slot))
        .collect();
    let periods: Periods = (materials.iter())
        .filter_map(|bound| Some((bound.slot, period(&bound.material)?)))
        .collect();
    let mesh = VoxelMesh::Cubes(Box::new(mesh));
    let payload = voxel_payload(
        mesh,
        &drawn,
        (cells.cell_size, origin),
        &periods,
        true,
        &look.see_through,
    );
    Ok(Some(CubeMesh {
        payload,
        materials,
        unbound,
    }))
}
