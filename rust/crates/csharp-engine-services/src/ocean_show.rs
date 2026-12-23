//! The ocean a scene shows: what the renderer retains of it, sent when it
//! changes and never for a frame. The renderer works the waves out itself,
//! from the same description gameplay evaluates.

use std::{ffi::c_void, sync::Arc};

use csharp_engine_abi::*;
use render_model::{EnvironmentOp, OceanDescriptor, OceanLook, RenderDiff};
use svc_ocean::Coast;

use super::{refused, RuntimeOceanBridge};
use crate::{operation_diagnostics::serve, CsharpEngineServicesError};

/// What is shown, and what of it was last sent.
#[derive(Default)]
pub(super) struct Shown {
    ocean: Option<(u64, OceanLook)>,
    sent: Option<OceanDescriptor>,
    sent_coast: Option<Arc<Coast>>,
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

    /// What this call changed of the ocean the scene shows.
    pub(crate) fn take_drawing(&mut self) -> Vec<RenderDiff> {
        let shown = self
            .shown
            .ocean
            .and_then(|(handle, look)| Some((self.oceans.get(&handle)?, look)));
        let mut ops = Vec::new();
        let coast = shown.and_then(|(ocean, _)| ocean.coast.clone());
        let same = match (&self.shown.sent_coast, &coast) {
            (None, None) => true,
            (Some(sent), Some(coast)) => Arc::ptr_eq(sent, coast),
            _ => false,
        };
        let sea = shown.map(|(ocean, look)| OceanDescriptor {
            sea: ocean.evaluation.state.clone(),
            epoch: ocean.epoch,
            anchor: ocean.placement(&self.spatial),
            look,
        });
        if !same {
            ops.push(EnvironmentOp::SetOceanCoast {
                coast: coast.clone(),
            });
            self.shown.sent_coast = coast;
        }
        if self.shown.sent != sea {
            ops.push(EnvironmentOp::SetOcean { ocean: sea.clone() });
            self.shown.sent = sea;
        }
        ops.into_iter().map(RenderDiff::Environment).collect()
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
}
