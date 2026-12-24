//! Meshes the Engine makes of others: in the call, or on a worker while the
//! mesh's handle is already the product's (`deferred`).

use std::panic::{catch_unwind, AssertUnwindSafe};

use csharp_engine_abi::NativeFoliageMeshRequest;

use super::*;

/// A mesh once a worker has made it, or why it could not.
pub(super) type Made = Arc<OnceLock<Result<Arc<StaticMeshAsset>, String>>>;

/// A mesh that others are made of: whole, or still being made itself.
#[derive(Clone)]
pub(super) enum MeshSource {
    Whole(Arc<StaticMeshAsset>),
    Making(Made),
}

impl MeshSource {
    /// The mesh, once it is made: on a worker, or in a call that reads its
    /// triangles.
    pub(super) fn whole(&self) -> Result<Arc<StaticMeshAsset>, CsharpEngineServicesError> {
        match self {
            Self::Whole(mesh) => Ok(Arc::clone(mesh)),
            Self::Making(made) => made
                .wait()
                .clone()
                .map_err(|reason| CsharpEngineServicesError::new("CSHARP_MESH_MADE", reason)),
        }
    }
}

/// A deferred mesh being made for a preparation batch.
struct Making {
    mesh: u64,
    batch: u64,
    made: Made,
}

/// The deferred meshes being made.
#[derive(Default)]
pub(crate) struct MeshMakings {
    making: Vec<Making>,
    /// The batches of those made and defined, each with the later batch its
    /// upload belongs to.
    settling: Vec<(u64, u64)>,
    failed: u64,
}

impl MeshMakings {
    #[cfg(test)]
    pub(crate) fn are_finished(&self) -> bool {
        (self.making.iter()).all(|making| making.made.get().is_some())
    }
}

/// What a mesh being made is until then: one triangle of no size, within the
/// bounds of what it is made of.
fn stand_in(source: &MeshPayloadDescriptor) -> MeshPayloadDescriptor {
    let bounds = source.bounds;
    let middle: [f32; 3] = std::array::from_fn(|axis| (bounds.min[axis] + bounds.max[axis]) * 0.5);
    let attribute = |name| MeshAttribute {
        name,
        components: 3,
        kind: MeshAttributeKind::F32,
    };
    MeshPayloadDescriptor {
        texture_space: None,
        distance_field: None,
        layout: MeshBufferLayout {
            vertex_count: 3,
            index_count: 3,
            index_width: MeshIndexWidth::U32,
            attributes: vec![
                attribute(MeshAttributeName::Position),
                attribute(MeshAttributeName::Normal),
            ],
        },
        groups: (source.groups.first())
            .map(|group| MeshGroupDescriptor {
                start: 0,
                count: 3,
                ..*group
            })
            .into_iter()
            .collect(),
        bounds,
        provenance: MeshProvenance::Generated,
        layer_weights: None,
        layer_palette: Default::default(),
        billboard: false,
        vertex_occlusion: false,
        morph: None,
        product_data: None,
        water_bed: None,
        source: MeshPayloadSource::Inline {
            positions: middle.repeat(3).into(),
            normals: [0.0, 1.0, 0.0].repeat(3).into(),
            uvs: None,
            colors: None,
            indices: vec![0, 1, 2].into(),
        },
    }
}

impl RuntimeAppearanceBridge {
    /// A new mesh with the materials of the live mesh `source`, its payload
    /// `make` of that one. A deferred one is made on a worker: its handle
    /// can be used at once, and what shows it draws nothing until it is
    /// taken in and uploaded.
    pub(super) fn make_mesh_of(
        &mut self,
        source: NativeMeshResourceHandle,
        deferred: bool,
        make: impl FnOnce(&MeshPayloadDescriptor) -> Result<MeshPayloadDescriptor, String>
            + Send
            + 'static,
    ) -> Result<NativeMeshResourceHandle, CsharpEngineServicesError> {
        let refused = |message: String| CsharpEngineServicesError::new("CSHARP_MESH_MADE", message);
        let meshes = &mut self.call.state.generated_meshes;
        let origin = (meshes.resources.get(&source.value))
            .ok_or_else(|| refused("the mesh it is made of is not live".to_owned()))?;
        let handle = meshes.next_resource;
        let asset = format!("mesh/runtime-{handle}");
        let made_of = move |source: &StaticMeshAsset, payload| StaticMeshAsset {
            asset: asset.clone(),
            payload,
            material_slots: source.material_slots.clone(),
            collision: MeshCollisionPolicy::VisualOnly,
            deferred,
        };
        let (definition, making) = if deferred {
            let made = Made::default();
            let definition = made_of(&origin.definition, stand_in(&origin.definition.payload));
            let (worker, from) = (Arc::clone(&made), origin.source());
            std::thread::Builder::new()
                .name("rusty-mesh-made".to_owned())
                .spawn(move || {
                    crate::worker_priority::below_normal();
                    let work = || {
                        let from = from.whole().map_err(|error| error.detail().to_owned())?;
                        Ok(Arc::new(made_of(&from, make(&from.payload)?)))
                    };
                    let mesh = catch_unwind(AssertUnwindSafe(work))
                        .unwrap_or_else(|_| Err("the worker making the mesh panicked".to_owned()));
                    let _ = worker.set(mesh);
                })
                .map_err(|error| refused(format!("no worker thread to make the mesh: {error}")))?;
            (definition, Some(made))
        } else {
            let from = origin.source().whole()?;
            let payload = make(&from.payload).map_err(refused)?;
            (made_of(&from, payload), None)
        };
        let bound = BoundGeneratedMesh {
            handle,
            next: handle + 1,
            definition,
            material_handles: origin.material_handles.clone(),
        };
        let definition = meshes.insert(bound);
        if let Some(mesh) = meshes.resources.get_mut(&handle) {
            mesh.made = making.clone();
        }
        self.call.state.project_static_mesh(definition);
        if deferred {
            defer_publication(self)?;
        }
        if let Some(made) = making {
            let batch = self.preparation_batch();
            self.mesh_makings.making.push(Making {
                mesh: handle,
                batch,
                made,
            });
        }
        Ok(NativeMeshResourceHandle { value: handle })
    }

    /// Takes in the deferred meshes made since the last call, without
    /// waiting for any still being made: each takes the place of its
    /// stand-in, unless its product released it.
    pub(crate) fn take_in_made_meshes(&mut self) {
        let drawn = (self.renderer_preparation).map(|renderer| renderer.completed_batch);
        (self.mesh_makings.settling)
            .retain(|(_, defined)| drawn.is_some_and(|drawn| drawn < *defined));
        if self.mesh_makings.making.is_empty() {
            return;
        }
        let (finished, making): (Vec<_>, Vec<_>) = std::mem::take(&mut self.mesh_makings.making)
            .into_iter()
            .partition(|making| runtime_replay::ready("mesh", || making.made.get().is_some()));
        self.mesh_makings.making = making;
        for Making { mesh, batch, made } in finished {
            let state = &mut self.call.state;
            let Some(held) = state.generated_meshes.resources.get_mut(&mesh) else {
                continue;
            };
            let definition = match made.wait() {
                Ok(definition) => Arc::clone(definition),
                Err(reason) => {
                    self.mesh_makings.failed += 1;
                    self.request_warnings.warn("CSHARP_MESH_MADE", || {
                        format!("a deferred mesh could not be made and draws nothing: {reason}")
                    });
                    continue;
                }
            };
            held.definition = Arc::clone(&definition);
            held.made = None;
            state.project_static_mesh(definition);
            // It is uploaded in this call's batch; its own waits for that.
            self.call.join_preparation_batch();
            self.call.reconcile_resources = true;
            if drawn.is_some() {
                let defined = self.preparation_batch();
                self.mesh_makings.settling.push((batch, defined));
            }
        }
    }

    /// The oldest preparation batch a mesh is still being made or uploaded
    /// for, how many are being made, and how many could not be.
    pub(crate) fn meshes_being_made(&self) -> (Option<u64>, u32, u64) {
        let drawn = (self.renderer_preparation).map(|renderer| renderer.completed_batch);
        let MeshMakings {
            making,
            settling,
            failed,
        } = &self.mesh_makings;
        let settling = (settling.iter())
            .filter(|(_, defined)| drawn.is_some_and(|drawn| drawn < *defined))
            .map(|(batch, _)| *batch);
        let oldest = (making.iter().map(|making| making.batch))
            .chain(settling)
            .min();
        (oldest, making.len() as u32, *failed)
    }
}

/// A lighter mesh of a live one's, bound to its materials
/// (`render_model::lighter_foliage`).
unsafe fn create_lighter_foliage(
    bridge: &mut RuntimeAppearanceBridge,
    request: &NativeFoliageMeshRequest,
) -> Result<NativeMeshResourceHandle, CsharpEngineServicesError> {
    let slots = borrowed_slice(request.leaf_slots, request.leaf_slots_len, "leaf slots")?;
    let leaf_slots: Vec<u16> = (slots.iter())
        .filter_map(|slot| u16::try_from(*slot).ok())
        .collect();
    let lighter = render_model::LighterFoliage {
        leaves: request.leaves,
        branches: request.branches,
        cover: request.cover,
    };
    bridge.make_mesh_of(request.source, request.deferred, move |plant| {
        render_model::lighter_foliage(plant, &leaf_slots, lighter).map_err(str::to_owned)
    })
}

pub(crate) unsafe extern "C" fn create_foliage_mesh(
    context: *mut c_void,
    request: *const NativeFoliageMeshRequest,
    result: *mut NativeMeshResourceHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        operation_error,
        |bridge: &mut RuntimeAppearanceBridge| create_lighter_foliage(bridge, &*request),
    )
}
