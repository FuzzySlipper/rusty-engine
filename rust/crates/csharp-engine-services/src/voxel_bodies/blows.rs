//! What a Dynamics world did to its bodies: the blows that may break them, told
//! to a product that breaks what falls or is run into, and which came to rest.
//! What a blow does is an ordinary edit of the product's.

use super::*;
use crate::impacts::touched_cell;
use svc_impact::Touch;

impl RuntimeVoxelBodiesBridge {
    fn listen_for_blows(
        &mut self,
        request: &NativeVoxelBodyBlowsRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        // SAFETY: the generated caller keeps the request's array for the call.
        let stands =
            unsafe { borrowed_slice(request.stands, request.stands_len, "voxel body stands")? };
        let stands = (stands.iter())
            .map(|row| Ok((VoxelMaterialId::new(slot(row.material_slot)?), row.speed)))
            .collect::<Result<_, CsharpEngineServicesError>>()?;
        let dynamics = sibling(self.dynamics).ok_or_else(|| refused("the host has no Dynamics"))?;
        dynamics.hear_knocks(request.world.value, stands)
    }

    fn read_blows(
        &mut self,
        world: NativeDynamicsWorldHandle,
    ) -> Result<NativeVoxelBodyBlowsResult, CsharpEngineServicesError> {
        let dynamics = sibling(self.dynamics).ok_or_else(|| refused("the host has no Dynamics"))?;
        let mut told = Vec::new();
        let (touches, stands) = match dynamics.knocks(world.value)? {
            Some(knocks) if !knocks.blows.is_empty() => {
                (std::mem::take(&mut knocks.blows), knocks.stands.clone())
            }
            _ => Default::default(),
        };
        // What has no stand of its own, as an iron band, passes a blow on to what
        // breaks beside it, so it is told from the least of them.
        let least = stands.values().copied().fold(f32::INFINITY, f32::min);
        for touch in &touches {
            for side in [touch.first.body, touch.second.body] {
                let Some((id, pose)) = dynamics.voxel_body(world.value, side) else {
                    continue;
                };
                let Some(body) = self.bodies.get(id) else {
                    continue;
                };
                let Some((cell, material, at)) = touched_cell(body, pose, touch)
                    .map(|(cell, material)| (cell, material, touch.point))
                    .or_else(|| nearest_cell(body, pose, touch))
                else {
                    continue;
                };
                let stand = stands.get(&material).copied();
                let weakest = body.parts().map_or(1.0, |parts| parts.weakest().min(1.0));
                if touch.speed <= stand.unwrap_or(least) * weakest {
                    continue;
                }
                let [x, y, z] = at;
                // The solver's normal goes either way: a body is pushed towards
                // its middle.
                let middle = body.occupied().map_or([0.0; 3], |occupied| {
                    let (min, max) = (body.cell_min(occupied.min), body.cell_min(occupied.max));
                    std::array::from_fn(|axis| 0.5 * (min[axis] + max[axis]))
                });
                let middle = point(pose.to_world(middle));
                let [across, up, along] = touch.normal;
                let towards =
                    (middle.x - x) * across + (middle.y - y) * up + (middle.z - z) * along;
                let length = (across * across + up * up + along * along).sqrt();
                let way = towards.signum() / length.max(f32::MIN_POSITIVE);
                told.push(NativeVoxelBodyBlow {
                    body: NativeVoxelBodyReference { value: id.0 },
                    cell: native_cell(cell),
                    material_slot: material.raw().into(),
                    point: NativeVec3 { x, y, z },
                    direction: NativeVec3 {
                        x: across * way,
                        y: up * way,
                        z: along * way,
                    },
                    speed: touch.speed,
                    stands: stand.unwrap_or(0.0),
                    energy: touch.energy,
                });
            }
        }
        let result = NativeVoxelBodyBlowsResult {
            blows: told.as_ptr(),
            blows_len: told.len(),
        };
        self.result.hold(told);
        Ok(result)
    }

    fn read_rests(
        &mut self,
        world: NativeDynamicsWorldHandle,
    ) -> Result<NativeVoxelBodyRestsResult, CsharpEngineServicesError> {
        let dynamics = sibling(self.dynamics).ok_or_else(|| refused("the host has no Dynamics"))?;
        let rests = dynamics.voxel_bodies_rested(world.value)?;
        let rests = rests.into_iter().map(|(id, rests)| NativeVoxelBodyRest {
            body: NativeVoxelBodyReference { value: id.0 },
            rests,
        });
        let rests: Vec<_> = rests.collect();
        let result = NativeVoxelBodyRestsResult {
            rests: rests.as_ptr(),
            rests_len: rests.len(),
        };
        self.result.hold(rests);
        Ok(result)
    }
}

/// The cell of a body nearest to a touch that is on none, and its middle: what
/// stands on legs is touched between them, where the solver has the middle of
/// all it stands on.
fn nearest_cell(
    body: &VoxelBody,
    pose: VoxelBodyPose,
    touch: &Touch,
) -> Option<(LocalVoxelCoord, VoxelMaterialId, [f32; 3])> {
    let [x, y, z] = touch.point.map(f64::from);
    let to = pose.to_local(WorldPos::new(x, y, z));
    let away = |cell: &LocalVoxelCoord| {
        let middle = body.cell_center(*cell);
        (0..3).map(|axis| (middle[axis] - to[axis]).powi(2)).sum()
    };
    let cell =
        (body.solid().iter()).min_by(|one, other| f64::total_cmp(&away(one), &away(other)))?;
    let NativeVec3 { x, y, z } = point(pose.to_world(body.cell_center(cell)));
    Some((cell, body.value(cell).material()?, [x, y, z]))
}

pub(super) unsafe extern "C" fn listen_for_blows(
    context: *mut c_void,
    request: *const NativeVoxelBodyBlowsRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeVoxelBodiesBridge| bridge.listen_for_blows(&*request),
    )
}

pub(super) unsafe extern "C" fn read_blows(
    context: *mut c_void,
    world: NativeDynamicsWorldHandle,
    result: *mut NativeVoxelBodyBlowsResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelBodiesBridge| bridge.read_blows(world),
    )
}

pub(super) unsafe extern "C" fn read_rests(
    context: *mut c_void,
    world: NativeDynamicsWorldHandle,
    result: *mut NativeVoxelBodyRestsResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeVoxelBodiesBridge| bridge.read_rests(world),
    )
}
