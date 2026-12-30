//! Voxels between a Spatial session's scene and a body: taken out as one, and
//! put back where it lies. The scene changes as it does for the product's own
//! edits.

use core_space::VoxelRegion;
use engine_spatial::{SettledCell, VoxelEdit};

use super::*;

/// How far into a voxel, by its edge, a support cell has to reach to be held by
/// it: a thing on a wall may stand a little off it.
const TOUCHES: f64 = 0.25;

impl RuntimeVoxelBodiesBridge {
    pub(crate) fn bind_spatial(&mut self, spatial: &mut RuntimeSpatialBridge) {
        // As `bind_dynamics`.
        self.spatial = Some(spatial as *mut RuntimeSpatialBridge);
    }

    pub(super) fn spatial<'a>(
        &self,
    ) -> Result<&'a mut RuntimeSpatialBridge, CsharpEngineServicesError> {
        sibling(self.spatial).ok_or_else(|| refused("the host has no Spatial"))
    }

    fn let_go(
        &mut self,
        request: &NativeVoxelBodyLetGoRequest,
    ) -> Result<NativeVoxelBodyLetGoResult, CsharpEngineServicesError> {
        // SAFETY: the generated caller keeps the request's arrays for the call.
        let (bodies, regions) = unsafe {
            (
                borrowed_slice(request.bodies, request.bodies_len, "held voxel bodies")?,
                borrowed_slice(request.regions, request.regions_len, "changed regions")?,
            )
        };
        let spatial = self.spatial()?;
        spatial.settle_deferred(request.session)?;
        let scene = &spatial.session_mut(request.session)?.scene;
        let voxels = scene.voxel_world().grid();
        let regions: Vec<_> = regions.iter().map(scene_region).collect();
        // What changed there, or beside it: a cell's middle is no further from
        // the voxel it touches.
        let near = |at: VoxelCoord| {
            let at = at.to_array();
            (regions.iter()).any(|region| {
                let (min, max) = (region.min.to_array(), region.max.to_array());
                (0..3).all(|axis| at[axis] + 1 >= min[axis] && at[axis] <= max[axis])
            })
        };
        let solid = |at: WorldPos| {
            let at = voxels.world_to_voxel(at).to_array();
            scene.material_voxel(at).is_some()
        };
        let mut free = Vec::new();
        for named in bodies {
            let Some(id) = self.named(named.value)? else {
                continue;
            };
            let handle = self.follow(id);
            let Some(body) = self.bodies.get(id) else {
                continue;
            };
            // From a cell's middle to just inside of the voxel beside it.
            let reach = 0.5 * body.cell_size() + TOUCHES * voxels.voxel_size();
            let pose = body.pose();
            let holds = |cell: LocalVoxelCoord| {
                let middle = body.cell_center(cell);
                (0..6).any(|way| {
                    let mut at = middle;
                    at[way / 2] += if way % 2 == 0 { reach } else { -reach };
                    solid(pose.to_world(at))
                })
            };
            let lost: Vec<_> = (body.support().iter())
                .filter(|&cell| {
                    near(voxels.world_to_voxel(pose.to_world(body.cell_center(cell))))
                        && !holds(cell)
                })
                .collect();
            let Some(edit) = self.bodies.let_go(id, &lost).filter(VoxelBodyEdit::freed) else {
                continue;
            };
            self.note_place_body(id);
            if let (Some(handle), Some(dynamics)) = (handle, sibling(self.dynamics)) {
                dynamics.edit_voxel_body(handle, &edit, &self.bodies, &self.surfaces)?;
            }
            free.push(*named);
        }
        let result = NativeVoxelBodyLetGoResult {
            bodies: free.as_ptr(),
            bodies_len: free.len(),
        };
        self.result.hold(free);
        Ok(result)
    }

    fn detach(
        &mut self,
        request: &NativeVoxelBodyDetachRequest,
    ) -> Result<NativeVoxelBodyDetachReceipt, CsharpEngineServicesError> {
        // SAFETY: the generated caller keeps the request's arrays for the call.
        let (addresses, regions, slots, support, protected) = unsafe {
            (
                borrowed_slice(
                    request.addresses,
                    request.addresses_len,
                    "voxel addresses to detach",
                )?,
                borrowed_slice(
                    request.regions,
                    request.regions_len,
                    "voxel regions to detach",
                )?,
                borrowed_slice(
                    request.material_slots,
                    request.material_slots_len,
                    "material slots to detach",
                )?,
                borrowed_slice(
                    request.support_regions,
                    request.support_regions_len,
                    "voxel body support regions",
                )?,
                borrowed_slice(
                    request.protected_regions,
                    request.protected_regions_len,
                    "voxel body protected regions",
                )?,
            )
        };
        let spatial = self.spatial()?;
        // Changes still building are in the scene before voxels are read.
        spatial.settle_deferred(request.session)?;
        let scene = &spatial.session_mut(request.session)?.scene;
        let wanted = |value: VoxelValue| {
            let slot = native_value(value).material_slot;
            slots.is_empty() || slots.contains(&slot)
        };
        let named = addresses.iter().map(|address| native_address(*address));
        let boxed = regions.iter().flat_map(|region| {
            let voxels = scene.solid_voxels_within(scene_region(region));
            voxels.filter_map(|(address, value)| wanted(value).then_some(address))
        });
        let Some(detached) = scene.detach_voxels(named.chain(boxed)) else {
            return Ok(NativeVoxelBodyDetachReceipt::default());
        };
        let body = detached.body;
        let surface = body
            .has_surface()
            .then(|| Arc::new(scene.mesh_options().clone()));
        let origin = body.texture_origin();
        let address = |cell: LocalVoxelCoord| {
            let [x, y, z] = cell.to_array().map(i64::from);
            VoxelCoord::new(origin.x + x, origin.y + y, origin.z + z)
        };
        let within = |regions: &[NativeVoxelBodySceneRegion]| -> Vec<_> {
            let regions: Vec<_> = regions.iter().map(scene_region).collect();
            let solid = body.solid().iter();
            solid
                .filter(|&cell| regions.iter().any(|region| region.contains(address(cell))))
                .collect()
        };
        let (support, protected) = (within(support), within(protected));
        let reconstructed = body.solid().iter().filter(|&cell| {
            let slot = body.value(cell).material();
            slot.is_some_and(|slot| !scene.draws_cubes(slot.raw()))
        });
        let reconstructed_count = reconstructed.count() as u32;
        let scene = match detached.broken {
            Some(broken) => spatial.apply_scene_surface(request.session, broken)?,
            None => {
                let cleared: Vec<_> = (body.solid().iter())
                    .map(|cell| VoxelEdit::Clear {
                        address: address(cell).to_array(),
                    })
                    .collect();
                spatial.apply_scene_edits(request.session, &cleared)?
            }
        };
        let body = body.with_support(support).with_protected(protected);
        let state = native_state(body.state());
        let id = self.bodies.insert(body);
        self.surfaces.extend(surface.map(|surface| (id, surface)));
        self.note_place_body(id);
        self.presentations.detached(id);
        let first = [origin.x, origin.y, origin.z];
        self.parted
            .push((id, Parent::Session(request.session, first)));
        Ok(NativeVoxelBodyDetachReceipt {
            body: NativeVoxelBodyReference { value: id.0 },
            state,
            reconstructed_count,
            scene,
        })
    }

    fn settle(
        &mut self,
        request: &NativeVoxelBodySettleRequest,
    ) -> Result<NativeVoxelBodySettleResult, CsharpEngineServicesError> {
        let Some(id) = self.named(request.body.value)? else {
            return Ok(self.settled(Vec::new(), Vec::new()));
        };
        self.follow(id);
        let spatial = self.spatial()?;
        spatial.settle_deferred(request.session)?;
        let scene = &spatial.session_mut(request.session)?.scene;
        let Some(body) = self.bodies.get(id) else {
            return Ok(self.settled(Vec::new(), Vec::new()));
        };
        let (cells, voxels) = (body.cell_size(), scene.voxel_size());
        if (cells / voxels - 1.0).abs() > 1e-6 {
            return Err(refused(format!(
                "a body of {cells} m cells has no place in a scene of {voxels} m voxels"
            )));
        }
        let settling = scene.settle_voxel_body(body);
        let settled = settling.blocked.is_empty() || request.drop_blocked;
        let mut receipt = NativeVoxelEditReceipt::default();
        if settled {
            receipt = match settling.surface {
                Some(surface) => spatial.apply_scene_surface(request.session, surface)?,
                None => {
                    let edits: Vec<_> = (settling.free.iter())
                        .map(|settled| {
                            let value = native_value(settled.value);
                            VoxelEdit::SetState {
                                address: settled.address,
                                material_slot: value.material_slot as u16,
                                state: value.state as u16,
                            }
                        })
                        .collect();
                    spatial.apply_scene_edits(request.session, &edits)?
                }
            };
            self.destroy(NativeVoxelBodyHandle { value: id.0 })?;
        }
        let rows = |cells: Vec<SettledCell>| cells.into_iter().map(native_scene_cell).collect();
        Ok(NativeVoxelBodySettleResult {
            settled,
            transform: native_pose(settling.pose),
            scene: receipt,
            ..self.settled(rows(settling.free), rows(settling.blocked))
        })
    }

    /// Lends the product the two lists of a settling.
    fn settled(
        &mut self,
        placed: Vec<NativeVoxelBodySceneCell>,
        blocked: Vec<NativeVoxelBodySceneCell>,
    ) -> NativeVoxelBodySettleResult {
        let result = NativeVoxelBodySettleResult {
            placed: placed.as_ptr(),
            placed_len: placed.len(),
            blocked: blocked.as_ptr(),
            blocked_len: blocked.len(),
            settled: false,
            transform: NativeTransform::default(),
            scene: NativeVoxelEditReceipt::default(),
        };
        self.result.hold((placed, blocked));
        result
    }
}

fn native_address(value: NativeVoxelAddress) -> [i64; 3] {
    [value.x, value.y, value.z]
}

fn scene_region(value: &NativeVoxelBodySceneRegion) -> VoxelRegion {
    let corner = |at: NativeVoxelAddress| VoxelCoord::new(at.x, at.y, at.z);
    VoxelRegion::new(corner(value.min), corner(value.max))
}

fn native_scene_cell(settled: SettledCell) -> NativeVoxelBodySceneCell {
    let [x, y, z] = settled.address;
    NativeVoxelBodySceneCell {
        cell: native_cell(settled.cell),
        address: NativeVoxelAddress { x, y, z },
        value: native_value(settled.value),
    }
}

pub(super) unsafe extern "C" fn detach(
    context: *mut c_void,
    request: *const NativeVoxelBodyDetachRequest,
    result: *mut NativeVoxelBodyDetachReceipt,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelBodiesBridge| bridge.detach(&*request),
    )
}

pub(super) unsafe extern "C" fn settle(
    context: *mut c_void,
    request: *const NativeVoxelBodySettleRequest,
    result: *mut NativeVoxelBodySettleResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelBodiesBridge| bridge.settle(&*request),
    )
}

pub(super) unsafe extern "C" fn let_go(
    context: *mut c_void,
    request: *const NativeVoxelBodyLetGoRequest,
    result: *mut NativeVoxelBodyLetGoResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelBodiesBridge| bridge.let_go(&*request),
    )
}
