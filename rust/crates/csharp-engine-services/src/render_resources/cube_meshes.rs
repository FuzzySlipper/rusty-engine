//! Mesh resources made of cubes (`Graphics.CreateCubeMesh`,
//! `render_projection::cube_mesh`).

use core_space::{ChunkDims, GridId};
use csharp_engine_abi::{NativeCubeMeshRequest, NativeMaterialHandle};
use render_model::RenderMaterialDescriptor;
use render_projection::{cube_mesh, cube_mesh_slots, CubeMeshCells, VoxelBodyLook};
use svc_mesh::Reliefs;
use svc_volume::VoxelChunk;

use super::made_meshes::stand_in;
use super::*;
use crate::{voxel_bodies::value, voxel_scene_presentation::material_bindings};

/// Cells along each side of the widest cubes a mesh is made of.
const MOST_CELLS_AS_ONE: u32 = 8;

fn refused(message: impl Into<String>) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new("CSHARP_CUBE_MESH", message)
}

/// What a cube mesh is made with, beside its cells.
struct CubeWork {
    asset: String,
    dims: ChunkDims,
    cell_size: f64,
    foot: [u32; 3],
    texture_origin: [i64; 3],
    doublings: u32,
    look: VoxelBodyLook,
    /// How many cells the pictures of the look's materials repeat after.
    periods: BTreeMap<String, f64>,
    deferred: bool,
}

impl CubeWork {
    /// The mesh of the cells of these slots and states: in the call, or on a
    /// worker.
    fn mesh(&self, slots: &[u32], states: &[u32]) -> Result<StaticMeshAsset, String> {
        let values = (slots.iter().enumerate())
            .map(|(index, &slot)| value(slot, states.get(index).copied().unwrap_or(0)))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.detail().to_owned())?;
        let cells = VoxelChunk::from_values(GridId::new(0), self.dims, &values)
            .expect("a value for each of its cells");
        let cells = CubeMeshCells {
            cells: &cells,
            cell_size: self.cell_size,
            foot: self.foot,
            texture_origin: self.texture_origin,
            doublings: self.doublings,
        };
        let mesh = cube_mesh(cells, &self.look, |id| self.periods.get(id).copied())
            .map_err(|error| format!("the cubes make no mesh: {error:?}"))?
            .ok_or("a cube mesh has at least one solid cell")?;
        if !mesh.unbound.is_empty() {
            return Err(format!(
                "no live material is bound to material slots {:?}",
                mesh.unbound
            ));
        }
        Ok(self.asset(mesh.payload, mesh.materials))
    }

    fn asset(
        &self,
        payload: MeshPayloadDescriptor,
        material_slots: Vec<MeshMaterialSlot>,
    ) -> StaticMeshAsset {
        StaticMeshAsset {
            asset: self.asset.clone(),
            payload,
            material_slots,
            collision: MeshCollisionPolicy::VisualOnly,
            deferred: self.deferred,
        }
    }

    /// What the mesh is until a worker has made it: within its box of cells,
    /// with every slot it can have.
    fn stand_in(&self) -> StaticMeshAsset {
        let size = self.dims.to_array();
        let place = |cell: u32, axis: usize| {
            ((f64::from(cell) - f64::from(self.foot[axis])) * self.cell_size) as f32
        };
        let bounds = MeshBoundsDescriptor {
            min: std::array::from_fn(|axis| place(0, axis)),
            max: std::array::from_fn(|axis| place(size[axis], axis)),
        };
        let slots = cube_mesh_slots(&self.look);
        let first = slots.first().map(|bound| bound.slot);
        self.asset(stand_in(bounds, first), slots)
    }
}

unsafe fn create(
    bridge: &mut RuntimeAppearanceBridge,
    request: &NativeCubeMeshRequest,
) -> Result<NativeMeshResourceHandle, CsharpEngineServicesError> {
    let slots = borrowed_slice(
        request.material_slots,
        request.material_slots_len,
        "cube mesh material slots",
    )?;
    let states = borrowed_slice(request.states, request.states_len, "cube mesh states")?;
    let materials = borrowed_slice(
        request.materials,
        request.materials_len,
        "cube mesh materials",
    )?;
    let faces = borrowed_slice(
        request.face_materials,
        request.face_materials_len,
        "cube mesh face materials",
    )?;
    let see_through = borrowed_slice(
        request.see_through_slots,
        request.see_through_slots_len,
        "cube mesh see-through slots",
    )?;
    let step = request.step.max(1);
    if !step.is_power_of_two() || step > MOST_CELLS_AS_ONE {
        return Err(refused(format!(
            "a cube mesh takes 1, 2, 4 or 8 cells as one along each side, not {step}"
        )));
    }
    let size = request.size;
    let dims = ChunkDims::new(size.x, size.y, size.z)
        .filter(|dims| dims.volume() == slots.len() as u64)
        .filter(|_| states.is_empty() || states.len() == slots.len())
        .ok_or_else(|| {
            refused(format!(
                "a mesh of {} by {} by {} cells takes a material slot, and a state or none, for each; {} and {} were given",
                size.x, size.y, size.z, slots.len(), states.len()
            ))
        })?;
    if !(request.cell_size.is_finite() && request.cell_size > 0.0) {
        return Err(refused(format!(
            "a cube mesh's cells are {} metres wide",
            request.cell_size
        )));
    }
    let (materials, faces) = material_bindings(materials, faces)?;
    let relief = match request.relief {
        true => bridge.cube_reliefs(materials.iter().map(|(slot, own)| (*slot, own.value))),
        false => Reliefs::default(),
    };
    let state = &bridge.call.state;
    // The mesh holds the materials it draws with, by the ids it names.
    let mut handles = BTreeMap::new();
    let mut id = |material: NativeMaterialHandle| {
        let id = state.material_id(material.value)?.to_owned();
        handles.insert(id.clone(), material.value);
        Some(id)
    };
    let mut look = VoxelBodyLook {
        materials: (materials.into_iter())
            .filter_map(|(slot, material)| Some((slot, id(material)?)))
            .collect(),
        face_materials: (faces.into_iter())
            .filter_map(|(face, material)| Some((face, id(material)?)))
            .collect(),
        // Not a number is no shade.
        corner_occlusion: request.corner_occlusion.clamp(0.0, 1.0).max(0.0),
        see_through: (see_through.iter())
            .filter_map(|slot| u16::try_from(*slot).ok())
            .collect(),
        relief: (!relief.is_empty()).then(|| Arc::new(relief)),
        ..VoxelBodyLook::default()
    };
    let own = look.materials.iter().map(|(slot, id)| (*slot, id));
    let faces = (look.face_materials.iter()).map(|((slot, _, _), id)| (*slot, id));
    look.glowing = (own.chain(faces))
        .filter(|(_, id)| {
            let material = bridge.catalog_material(id);
            material.is_some_and(RenderMaterialDescriptor::glows)
        })
        .map(|(slot, _)| slot)
        .collect();
    let period = |id: &String| {
        let period = bridge.catalog_material(id)?.voxel_tile_period()?;
        Some((id.clone(), period))
    };
    let origin = request.texture_origin;
    let handle = state.generated_meshes.next_resource;
    let work = CubeWork {
        asset: format!("mesh/runtime-{handle}"),
        dims,
        cell_size: request.cell_size,
        foot: [request.foot.x, request.foot.y, request.foot.z],
        texture_origin: [origin.x, origin.y, origin.z],
        doublings: step.ilog2(),
        periods: handles.keys().filter_map(period).collect(),
        look,
        deferred: request.deferred,
    };
    let bound = |definition: StaticMeshAsset| BoundGeneratedMesh {
        handle,
        next: handle + 1,
        material_handles: (definition.material_slots.iter())
            .map(|slot| handles[&slot.material])
            .collect(),
        definition,
    };
    if request.deferred {
        // It holds every material it was given: which of them show is known
        // once it is made.
        let bound = bound(work.stand_in());
        let (slots, states) = (slots.to_vec(), states.to_vec());
        return bridge.make_on_worker(bound, move || work.mesh(&slots, &states));
    }
    let bound = bound(work.mesh(slots, states).map_err(refused)?);
    let state = &mut bridge.call.state;
    let definition = state.generated_meshes.insert(bound);
    state.project_static_mesh(definition);
    Ok(NativeMeshResourceHandle { value: handle })
}

pub(crate) unsafe extern "C" fn create_cube_mesh(
    context: *mut c_void,
    request: *const NativeCubeMeshRequest,
    result: *mut NativeMeshResourceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| create(bridge, &*request),
    )
}
