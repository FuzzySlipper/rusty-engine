//! The ocean a scene shows: what the renderer retains of it, sent when it
//! changes and never for a frame. The renderer works the waves out itself,
//! from the same description gameplay evaluates.

use std::{collections::BTreeMap, ffi::c_void, sync::Arc};

use csharp_engine_abi::*;
use render_model::{
    EnvironmentOp, OceanDescriptor, OceanDryVolumeDescriptor, OceanLook, RenderDiff,
};
use svc_ocean::Coast;

use super::{refused, RuntimeOceanBridge};
use crate::{
    appearance::RuntimeAppearanceBridge, operation_diagnostics::serve, CsharpEngineServicesError,
};

/// What is shown, and what of it was last sent.
#[derive(Default)]
pub(super) struct Shown {
    ocean: Option<(u64, OceanLook)>,
    sent: Option<OceanDescriptor>,
    sent_coast: Option<Arc<Coast>>,
    sent_outer_coast: Option<Arc<Coast>>,
    /// The dry volumes the renderer holds, by the object each moves with and
    /// its place among that object's.
    sent_dry: BTreeMap<(Option<u64>, usize), (u32, OceanDryVolumeDescriptor)>,
    next_dry: u32,
}

impl RuntimeOceanBridge {
    fn show(&mut self, request: &NativeOceanShowRequest) -> Result<(), CsharpEngineServicesError> {
        self.live(request.ocean)?;
        self.shown.ocean = Some((request.ocean.value, look(&request.look)?));
        Ok(())
    }

    fn hide(&mut self, ocean: NativeOceanHandle) {
        self.shown.ocean.take_if(|(shown, _)| *shown == ocean.value);
    }

    /// What this call changed of the ocean the scene shows. The dry volumes
    /// follow the objects `appearance` has published by its end.
    pub(crate) fn take_drawing(&mut self, appearance: &RuntimeAppearanceBridge) -> Vec<RenderDiff> {
        let shown = self
            .shown
            .ocean
            .and_then(|(handle, look)| Some((self.oceans.get(&handle)?, look)));
        let mut ops = Vec::new();
        let same_coast = |sent: &Option<Arc<Coast>>, next: &Option<Arc<Coast>>| match (sent, next) {
            (None, None) => true,
            (Some(sent), Some(next)) => Arc::ptr_eq(sent, next),
            _ => false,
        };
        let coast = shown.and_then(|(ocean, _)| ocean.coast.clone());
        let same = same_coast(&self.shown.sent_coast, &coast);
        let outer_coast = shown.and_then(|(ocean, _)| ocean.outer_coast.clone());
        let same_outer = same_coast(&self.shown.sent_outer_coast, &outer_coast);
        let sea = shown.map(|(ocean, look)| {
            let (sea, coming) = ocean.evaluation.course();
            OceanDescriptor {
                sea,
                coming,
                epoch: ocean.epoch,
                anchor: ocean.placement(&self.spatial),
                look,
            }
        });
        if !same {
            ops.push(EnvironmentOp::SetOceanCoast {
                coast: coast.clone(),
            });
            self.shown.sent_coast = coast;
        }
        if !same_outer {
            ops.push(EnvironmentOp::SetOceanOuterCoast {
                coast: outer_coast.clone(),
            });
            self.shown.sent_outer_coast = outer_coast;
        }
        if self.shown.sent != sea {
            ops.push(EnvironmentOp::SetOcean { ocean: sea.clone() });
            self.shown.sent = sea;
        }
        self.take_dry(appearance, &mut ops);
        ops.into_iter().map(RenderDiff::Environment).collect()
    }

    /// Sends the dry volumes that are new, changed or gone. One whose object
    /// is not in the scene is nowhere.
    fn take_dry(&mut self, appearance: &RuntimeAppearanceBridge, ops: &mut Vec<EnvironmentOp>) {
        if self.dry.is_empty() && self.shown.sent_dry.is_empty() {
            return;
        }
        let state = &appearance.call.state;
        let mut wanted = BTreeMap::new();
        for (&object, volumes) in &self.dry {
            let node = object.map(|id| state.projector.object_handle(id));
            if node == Some(None) {
                continue;
            }
            for (index, volume) in volumes.iter().enumerate() {
                wanted.insert((object, index), volume.drawn(node.flatten()));
            }
        }
        self.shown.sent_dry.retain(|key, (id, _)| {
            let kept = wanted.contains_key(key);
            if !kept {
                ops.push(EnvironmentOp::RemoveOceanDryVolume { id: *id });
            }
            kept
        });
        for (key, volume) in wanted {
            let id = match self.shown.sent_dry.get(&key) {
                Some((_, sent)) if *sent == volume => continue,
                Some((id, _)) => *id,
                None => {
                    self.shown.next_dry += 1;
                    self.shown.next_dry
                }
            };
            ops.push(EnvironmentOp::PlaceOceanDryVolume { id, volume });
            self.shown.sent_dry.insert(key, (id, volume));
        }
    }
}

/// The look as the renderer takes it. A NaN would spread over the whole
/// picture, so it is refused.
fn look(look: &NativeOceanLook) -> Result<OceanLook, CsharpEngineServicesError> {
    let rgb = |color: NativeColor| [color.r, color.g, color.b];
    let look = OceanLook {
        water_color: rgb(look.water_color),
        absorption: rgb(look.absorption),
        crest_color: rgb(look.crest_color),
        foam_color: rgb(look.foam_color),
        foam: look.foam,
    };
    let finite = [
        look.water_color,
        look.absorption,
        look.crest_color,
        look.foam_color,
        [look.foam; 3],
    ]
    .as_flattened()
    .iter()
    .all(|value| value.is_finite());
    if finite {
        Ok(look)
    } else {
        Err(refused("an ocean's look is finite"))
    }
}

fn preset(water: NativeOceanWater) -> NativeOceanLook {
    let look = match water {
        NativeOceanWater::Temperate => OceanLook::default(),
        NativeOceanWater::Tropical => OceanLook {
            water_color: [0.003, 0.038, 0.062],
            absorption: [0.35, 0.045, 0.028],
            crest_color: [0.010, 0.110, 0.095],
            ..OceanLook::default()
        },
        NativeOceanWater::Silty => OceanLook {
            water_color: [0.055, 0.060, 0.036],
            absorption: [0.75, 0.62, 0.95],
            crest_color: [0.050, 0.060, 0.028],
            foam_color: [0.80, 0.79, 0.72],
            ..OceanLook::default()
        },
    };
    let color = |[r, g, b]: [f32; 3]| NativeColor { r, g, b, a: 1.0 };
    NativeOceanLook {
        water_color: color(look.water_color),
        absorption: color(look.absorption),
        crest_color: color(look.crest_color),
        foam_color: color(look.foam_color),
        foam: look.foam,
    }
}

pub(super) unsafe extern "C" fn preset_look(
    context: *mut c_void,
    water: NativeOceanWater,
    result: *mut NativeOceanLook,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(context, result, error, |_: &mut RuntimeOceanBridge| {
        Ok::<_, CsharpEngineServicesError>(preset(water))
    })
}

pub(super) unsafe extern "C" fn show(
    context: *mut c_void,
    request: *const NativeOceanShowRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeOceanBridge| bridge.show(&*request),
    )
}

pub(super) unsafe extern "C" fn hide(
    context: *mut c_void,
    ocean: NativeOceanHandle,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimeOceanBridge| {
            bridge.hide(ocean);
            Ok::<_, CsharpEngineServicesError>(())
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composition::{EngineServiceSet, ABI_OK};
    use crate::ocean::tests::{binding, create_request, services, update};

    /// One update of a product that does `act`: what it told the renderer of
    /// the sea.
    fn told(
        services: &mut EngineServiceSet,
        step: u64,
        act: impl FnOnce(&NativeOceanApi),
    ) -> Vec<EnvironmentOp> {
        services.begin_update_call(binding(), update(step, 1));
        let api = services.api().ocean;
        act(&api);
        let mut call = services.finish_call().expect("update");
        call.take_output()
            .frames
            .into_iter()
            .flat_map(|frame| frame.ops)
            .filter_map(|op| match op {
                RenderDiff::Environment(op) => Some(op),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_shown_sea_is_sent_when_it_changes_and_never_for_a_frame() {
        let null = std::ptr::null_mut();
        let mut services = services();
        let mut ocean = NativeOceanHandle::default();
        let mut look = preset(NativeOceanWater::Tropical);
        // A sea nobody shows is gameplay's alone.
        let ops = told(&mut services, 1, |api| unsafe {
            let mut conditions = std::mem::zeroed();
            let kind = NativeOceanPreset::OpenSwell;
            assert_eq!(
                (api.preset_conditions)(api.context, kind, &mut conditions, null),
                ABI_OK
            );
            let request = create_request(conditions);
            assert_eq!(
                (api.create)(api.context, &request, &mut ocean, null),
                ABI_OK
            );
        });
        assert_eq!(ops, []);
        let show = |api: &NativeOceanApi, look| unsafe {
            let request = NativeOceanShowRequest { ocean, look };
            (api.show)(api.context, &request, null)
        };
        let ops = told(&mut services, 2, |api| assert_eq!(show(api, look), ABI_OK));
        let [EnvironmentOp::SetOcean { ocean: Some(sent) }] = ops.as_slice() else {
            panic!("the sea is sent: {ops:?}");
        };
        // It began at sea time 1000 in the first step.
        assert_eq!(sent.anchor, [100.0, 5.0, -40.0]);
        assert!(
            (sent.epoch - (1_000.0 - 1.0 / 60.0)).abs() < 1e-9,
            "{}",
            sent.epoch
        );
        assert_eq!(sent.look.absorption, [0.35, 0.045, 0.028]);
        // Time passes; it is the same sea.
        for step in 3..20 {
            assert_eq!(told(&mut services, step, |_| ()), []);
        }
        // A change of look, of weather and of coast is each sent once.
        look.foam = 2.0;
        let ops = told(&mut services, 20, |api| assert_eq!(show(api, look), ABI_OK));
        assert!(
            matches!(ops.as_slice(), [EnvironmentOp::SetOcean { ocean: Some(sent) }] if sent.look.foam == 2.0),
            "{ops:?}"
        );
        let ops = told(&mut services, 21, |api| unsafe {
            let bed = [-3.0f32; 4];
            let request = NativeOceanCoastRequest {
                ocean,
                corner: NativeVec2 { x: 0.0, y: 0.0 },
                spacing: 10.0,
                width: 2,
                length: 2,
                bed: bed.as_ptr(),
                bed_len: bed.len(),
                shelter: std::ptr::null(),
                shelter_len: 0,
                share: std::ptr::null(),
                share_len: 0,
                beyond: NativeOceanCoastBeyond::OpenSea,
            };
            let mut readout = NativeOceanReadout::default();
            assert_eq!(
                (api.set_coast)(api.context, &request, &mut readout, null),
                ABI_OK
            );
        });
        assert!(
            matches!(
                ops.as_slice(),
                [EnvironmentOp::SetOceanCoast { coast: Some(_) }]
            ),
            "{ops:?}"
        );
        // A look that is not finite is refused and changes nothing.
        let ops = told(&mut services, 22, |api| {
            let look = NativeOceanLook {
                foam: f32::NAN,
                ..look
            };
            assert_ne!(show(api, look), ABI_OK);
        });
        assert_eq!(ops, []);
        // Destroyed, it is gone from the scene with its coast.
        let ops = told(&mut services, 23, |api| unsafe {
            assert_eq!((api.destroy)(api.context, ocean, null), ABI_OK);
        });
        assert_eq!(
            ops,
            [
                EnvironmentOp::SetOceanCoast { coast: None },
                EnvironmentOp::SetOcean { ocean: None }
            ]
        );
    }

    /// A sea first shown while one change runs and the next is yet to begin
    /// stands where gameplay's does, up to the next one's start and past it.
    #[test]
    fn a_sea_shown_between_two_changes_is_the_sea_of_the_moment() {
        let null = std::ptr::null_mut();
        let mut services = services();
        let mut ocean = NativeOceanHandle::default();
        let mut conditions = unsafe { std::mem::zeroed::<NativeOceanConditions>() };
        told(&mut services, 1, |api| unsafe {
            let kind = NativeOceanPreset::ShelteredBay;
            assert_eq!(
                (api.preset_conditions)(api.context, kind, &mut conditions, null),
                ABI_OK
            );
            let request = create_request(conditions);
            assert_eq!(
                (api.create)(api.context, &request, &mut ocean, null),
                ABI_OK
            );
        });
        let rise = |api: &NativeOceanApi, level| unsafe {
            let request = NativeOceanConditionsRequest {
                ocean,
                conditions: NativeOceanConditions {
                    level,
                    ..conditions
                },
                seconds: 2.0,
            };
            let mut readout = NativeOceanReadout::default();
            assert_eq!(
                (api.set_conditions)(api.context, request, &mut readout, null),
                ABI_OK
            );
        };
        told(&mut services, 2, |api| rise(api, 2.0));
        for step in 3..75 {
            assert_eq!(told(&mut services, step, |_| ()), []);
        }
        let (mut shown, mut sent) = (None, Vec::new());
        for step in 75..240 {
            let mut readout = NativeOceanReadout::default();
            let ops = told(&mut services, step, |api| unsafe {
                if step == 75 {
                    rise(api, -1.0);
                    let request = NativeOceanShowRequest {
                        ocean,
                        look: preset(NativeOceanWater::Temperate),
                    };
                    assert_eq!((api.show)(api.context, &request, null), ABI_OK);
                }
                assert_eq!((api.read)(api.context, ocean, &mut readout, null), ABI_OK);
            });
            for op in ops {
                let EnvironmentOp::SetOcean { ocean: Some(sea) } = op else {
                    panic!("{op:?}");
                };
                sent.push((step, sea.coming.len()));
                shown = Some(sea);
            }
            let shown: &OceanDescriptor = shown.as_ref().expect("the sea is shown");
            let level = shown.anchor[1] + shown.at(readout.time).0.level(readout.time);
            assert!(
                (level - f64::from(readout.level)).abs() < 1e-5,
                "step {step}: {level} and {}",
                readout.level
            );
        }
        // Once with both, and once when the first is over for good.
        assert!(
            matches!(sent.as_slice(), [(75, 1), (over, 0)] if *over > 110),
            "{sent:?}"
        );
    }

    /// A hold is sent once with the object that draws its hull, and goes with
    /// it. The object's moves carry it in the renderer.
    #[test]
    fn a_dry_volume_goes_with_its_object() {
        let null = std::ptr::null_mut();
        let mut services = services();
        let hold = NativeOceanDryVolume {
            center: NativeVec3::default(),
            rotation: NativeQuat {
                x: 0.0,
                y: 0.0,
                z: 0.0,
                w: 1.0,
            },
            half_extents: NativeVec3 {
                x: 3.0,
                y: 1.0,
                z: 10.0,
            },
            ends: NativeVec2 { x: 0.7, y: 0.1 },
            floor: 0.6,
        };
        let mut hull = NativeAppearanceHandle::default();
        let mut step = 0;
        // An update that gives the hull this hold, if any, and publishes the
        // hull at a place, if there.
        let mut sail = |holds: Option<&[NativeOceanDryVolume]>, at: Option<f32>| {
            step += 1;
            services.begin_update_call(binding(), update(step, 1));
            let api = services.api();
            unsafe {
                if hull.value == 0 {
                    let request = crate::appearance::tests::primitive_request();
                    let graphics = &api.graphics;
                    assert_eq!(
                        (graphics.create_primitive)(graphics.context, request, &mut hull, null),
                        ABI_OK
                    );
                }
                let mut fact = crate::appearance::tests::appearance_fact(hull);
                if let Some(holds) = holds {
                    let request = NativeOceanDryVolumesRequest {
                        has_object: true,
                        object_id: fact.object_id,
                        volumes: holds.as_ptr(),
                        volumes_len: holds.len(),
                    };
                    assert_eq!(
                        (api.ocean.set_dry_volumes)(api.ocean.context, &request, null),
                        ABI_OK
                    );
                }
                fact.transform.translation.x = at.unwrap_or(0.0);
                let facts = usize::from(at.is_some());
                assert_eq!(
                    (api.graphics.publish_snapshot)(api.graphics.context, &fact, facts, null),
                    ABI_OK
                );
            }
            let mut call = services.finish_call().expect("update");
            let ops: Vec<EnvironmentOp> = call
                .take_output()
                .frames
                .into_iter()
                .flat_map(|frame| frame.ops)
                .filter_map(|op| match op {
                    RenderDiff::Environment(op) => Some(op),
                    _ => None,
                })
                .collect();
            ops
        };
        // No hull is drawn yet, so its hold is nowhere.
        assert_eq!(sail(Some(&[hold]), None), []);
        let ops = sail(None, Some(0.0));
        let [EnvironmentOp::PlaceOceanDryVolume { id, volume }] = ops.as_slice() else {
            panic!("the hold is sent: {ops:?}");
        };
        let (id, node) = (*id, volume.node);
        assert!(node.is_some());
        assert_eq!((volume.ends, volume.floor), ([0.7, 0.1], 0.6));
        assert_eq!(volume.half_extents, [3.0, 1.0, 10.0]);
        for x in 1..5 {
            assert_eq!(sail(None, Some(x as f32)), []);
        }
        let lower = NativeOceanDryVolume { floor: 0.5, ..hold };
        assert!(matches!(
            sail(Some(&[lower]), Some(5.0)).as_slice(),
            [EnvironmentOp::PlaceOceanDryVolume { id: again, volume }]
                if *again == id && volume.node == node && volume.floor == 0.5
        ));
        // The hull leaves the scene and comes back.
        assert_eq!(
            sail(None, None),
            [EnvironmentOp::RemoveOceanDryVolume { id }]
        );
        assert_eq!(sail(None, Some(6.0)).len(), 1);
        assert!(matches!(
            sail(Some(&[]), Some(6.0)).as_slice(),
            [EnvironmentOp::RemoveOceanDryVolume { .. }]
        ));
    }

    /// Streaming the fine coast does not resend the outer coast, and
    /// destroying the ocean clears both.
    #[test]
    fn outer_coast_is_sent_independently_and_cleared_on_destroy() {
        let null = std::ptr::null_mut();
        let mut services = services();
        let mut ocean = NativeOceanHandle::default();
        let look = preset(NativeOceanWater::Temperate);
        told(&mut services, 1, |api| unsafe {
            let mut conditions = std::mem::zeroed();
            assert_eq!(
                (api.preset_conditions)(
                    api.context,
                    NativeOceanPreset::ShelteredBay,
                    &mut conditions,
                    null
                ),
                ABI_OK
            );
            let request = create_request(conditions);
            assert_eq!(
                (api.create)(api.context, &request, &mut ocean, null),
                ABI_OK
            );
            let show_req = NativeOceanShowRequest { ocean, look };
            assert_eq!((api.show)(api.context, &show_req, null), ABI_OK);
        });
        let bed = [-5.0f32; 4];
        let coast_req = |corner_x: f32, spacing: f32| NativeOceanCoastRequest {
            ocean,
            corner: NativeVec2 {
                x: corner_x,
                y: 0.0,
            },
            spacing,
            width: 2,
            length: 2,
            bed: bed.as_ptr(),
            bed_len: bed.len(),
            shelter: std::ptr::null(),
            shelter_len: 0,
            share: std::ptr::null(),
            share_len: 0,
            beyond: NativeOceanCoastBeyond::OpenSea,
        };
        let ops = told(&mut services, 2, |api| unsafe {
            let mut readout = NativeOceanReadout::default();
            let req = coast_req(-1000.0, 500.0);
            assert_eq!(
                (api.set_outer_coast)(api.context, &req, &mut readout, null),
                ABI_OK
            );
        });
        assert!(
            matches!(
                ops.as_slice(),
                [EnvironmentOp::SetOceanOuterCoast { coast: Some(_) }]
            ),
            "{ops:?}"
        );
        // Streaming the fine coast sends only SetOceanCoast, leaving the outer coast untouched.
        let ops = told(&mut services, 3, |api| unsafe {
            let mut readout = NativeOceanReadout::default();
            let req = coast_req(0.0, 8.0);
            assert_eq!(
                (api.set_coast)(api.context, &req, &mut readout, null),
                ABI_OK
            );
        });
        assert!(
            matches!(
                ops.as_slice(),
                [EnvironmentOp::SetOceanCoast { coast: Some(_) }]
            ),
            "{ops:?}"
        );
        // Destroying clears both coasts and the sea.
        let ops = told(&mut services, 4, |api| unsafe {
            assert_eq!((api.destroy)(api.context, ocean, null), ABI_OK);
        });
        assert_eq!(
            ops,
            [
                EnvironmentOp::SetOceanCoast { coast: None },
                EnvironmentOp::SetOceanOuterCoast { coast: None },
                EnvironmentOp::SetOcean { ocean: None },
            ]
        );
    }
}
