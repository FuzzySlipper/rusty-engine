//! Mesh resources made of cubes (`Graphics.CreateCubeMesh`,
//! `render_projection::cube_mesh`).

use core_space::{ChunkDims, GridId};
use csharp_engine_abi::{NativeCubeMeshRequest, NativeMaterialHandle};
use render_projection::{cube_mesh, CubeMeshCells, VoxelBodyLook};
use svc_volume::VoxelChunk;

use super::*;
use crate::{voxel_bodies::value, voxel_scene_presentation::material_bindings};

/// Cells along each side of the widest cubes a mesh is made of.
const MOST_CELLS_AS_ONE: u32 = 8;

fn refused(message: impl Into<String>) -> CsharpEngineServicesError {
    CsharpEngineServicesError::new("CSHARP_CUBE_MESH", message)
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
    let values = (slots.iter().enumerate())
        .map(|(index, &slot)| value(slot, states.get(index).copied().unwrap_or(0)))
        .collect::<Result<Vec<_>, _>>()?;
    let cells = VoxelChunk::from_values(GridId::new(0), dims, &values)
        .expect("a value for each of its cells");

    let (materials, faces) = material_bindings(materials, faces)?;
    let state = &bridge.call.state;
    // The mesh holds the materials it draws with, by the ids it names.
    let mut handles = BTreeMap::new();
    let mut id = |material: NativeMaterialHandle| {
        let id = state.material_id(material.value)?.to_owned();
        handles.insert(id.clone(), material.value);
        Some(id)
    };
    let look = VoxelBodyLook {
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
        ..VoxelBodyLook::default()
    };
    let origin = request.texture_origin;
    let cells = CubeMeshCells {
        cells: &cells,
        cell_size: request.cell_size,
        foot: [request.foot.x, request.foot.y, request.foot.z],
        texture_origin: [origin.x, origin.y, origin.z],
        doublings: step.ilog2(),
    };
    let mesh = cube_mesh(cells, &look, |id| bridge.catalog_material(id))
        .map_err(|error| refused(format!("the cubes make no mesh: {error:?}")))?
        .ok_or_else(|| refused("a cube mesh has at least one solid cell"))?;
    if !mesh.unbound.is_empty() {
        return Err(refused(format!(
            "no live material is bound to material slots {:?}",
            mesh.unbound
        )));
    }
    let meshes = &mut bridge.call.state.generated_meshes;
    let handle = meshes.next_resource;
    let bound = BoundGeneratedMesh {
        handle,
        next: handle + 1,
        material_handles: (mesh.materials.iter())
            .map(|slot| handles[&slot.material])
            .collect(),
        definition: StaticMeshAsset {
            asset: format!("mesh/runtime-{handle}"),
            payload: mesh.payload,
            material_slots: mesh.materials,
            collision: MeshCollisionPolicy::VisualOnly,
            deferred: request.deferred,
        },
    };
    let definition = meshes.insert(bound);
    bridge.call.state.project_static_mesh(definition);
    if request.deferred {
        defer_publication(bridge)?;
    }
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
