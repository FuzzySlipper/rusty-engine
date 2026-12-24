//! Powder smoke in the open air (#12373): `flow_powder`'s bank stepped with
//! the scene's wind in the time each call admits, and committed to the scene
//! as the clouds the renderer draws.

use std::{ffi::c_void, sync::Arc};

use csharp_engine_abi::*;
use flow_powder::{Bank, Cloud, Policy, Shot};
use render_model::{
    EnvironmentOp, PowderSmokeDescriptor, RenderDiff, SmokeCloud, SmokeClouds, WindDescriptor,
    WIND_METRES_PER_SECOND,
};
use runtime_diagnostics::RuntimeDiagnosticsSink;

use crate::{
    composition::borrowed_slice,
    diagnostics::RequestWarnings,
    operation_diagnostics::{serve, BorrowedResult},
    CsharpEngineServicesError,
};

#[derive(Default)]
pub(crate) struct RuntimePowderSmokeBridge {
    bank: Bank,
    look: NativePowderSmokeLook,
    /// Whether the scene has smoke, and whether that is not what is here.
    shown: bool,
    changed: bool,
    warnings: RequestWarnings,
    borrowed: BorrowedResult,
}

impl RuntimePowderSmokeBridge {
    pub(crate) fn bind_diagnostics_sink(&mut self, sink: RuntimeDiagnosticsSink) {
        self.warnings.bind(sink);
    }

    /// As a call finishes: the smoke takes the seconds it admitted, in the
    /// scene's wind.
    pub(crate) fn settle(&mut self, seconds: f64, wind: Option<WindDescriptor>) {
        if self.bank.clouds.is_empty() || seconds <= 0.0 {
            return;
        }
        let blown = wind
            .filter(|wind| wind.strength > 0.0)
            .map_or([0.0; 2], |wind| {
                let speed = wind.strength * WIND_METRES_PER_SECOND;
                wind.unit_direction().map(|side| side * speed)
            });
        self.bank.step(seconds as f32, blown);
        self.changed = true;
    }

    /// The scene's smoke, where this call changed it.
    pub(crate) fn take_drawing(&mut self) -> Option<RenderDiff> {
        if !std::mem::take(&mut self.changed) {
            return None;
        }
        // Also while there is none: the renderer readies what draws it.
        let shows = !self.look.hidden;
        if !shows && !self.shown {
            return None;
        }
        self.shown = shows;
        let smoke = shows.then(|| {
            let plain = PowderSmokeDescriptor::default();
            let NativePowderSmokeLook {
                albedo,
                forward,
                billows,
                ..
            } = self.look;
            let albedo = [albedo.x, albedo.y, albedo.z];
            let or = |value: f32, plain: f32| if value == 0.0 { plain } else { value.max(0.0) };
            PowderSmokeDescriptor {
                clouds: Arc::new(SmokeClouds(self.bank.clouds.iter().map(drawn).collect())),
                albedo: if albedo == [0.0; 3] {
                    plain.albedo
                } else {
                    albedo
                },
                anisotropy: or(forward, plain.anisotropy),
                billows: or(billows, plain.billows),
                drifted: self.bank.drifted,
            }
        });
        Some(RenderDiff::Environment(EnvironmentOp::SetPowderSmoke {
            smoke,
        }))
    }

    fn fire(
        &mut self,
        request: &NativePowderShotsRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let shots = unsafe { borrowed_slice(request.shots, request.shots_len, "powder shots")? };
        for shot in shots {
            let NativePowderShot {
                at,
                direction,
                grams,
                height,
            } = *shot;
            let shot = Shot {
                at: [at.x, at.y, at.z],
                direction: [direction.x, direction.y, direction.z],
                grams,
                height,
            };
            // One would be in every sight line for good.
            if !finite(&[shot.at, shot.direction, [grams, height, 0.0]]) {
                self.warnings.warn("CSHARP_POWDER_SMOKE", || {
                    "a powder shot's values were not all finite; it gave no smoke".to_owned()
                });
                continue;
            }
            self.bank.discharge(shot);
        }
        self.changed |= !shots.is_empty();
        Ok(())
    }

    fn set_policy(
        &mut self,
        policy: &NativePowderSmokePolicy,
    ) -> Result<(), CsharpEngineServicesError> {
        let plain = Policy::default();
        let or = |value: f32, plain: f32| if value > 0.0 { value } else { plain };
        self.changed = true;
        self.bank.policy = Policy {
            hides: or(policy.hides, plain.hides),
            half_life: or(policy.half_life_seconds, plain.half_life),
            most: match policy.most_clouds {
                0 => plain.most,
                most => most,
            },
        };
        Ok(())
    }

    fn set_look(&mut self, look: &NativePowderSmokeLook) -> Result<(), CsharpEngineServicesError> {
        self.changed = true;
        self.look = *look;
        Ok(())
    }

    fn read_along(
        &mut self,
        request: &NativePowderSmokeLinesRequest,
    ) -> Result<NativePowderSmokeLinesResult, CsharpEngineServicesError> {
        let lines =
            unsafe { borrowed_slice(request.lines, request.lines_len, "powder smoke lines")? };
        let point = |of: NativeVec3| [of.x, of.y, of.z];
        let seen: Vec<f32> = lines
            .iter()
            .map(|line| self.bank.seen(point(line.from), point(line.to)))
            .collect();
        let result = NativePowderSmokeLinesResult {
            seen: seen.as_ptr(),
            seen_len: seen.len(),
        };
        self.borrowed.hold(seen);
        Ok(result)
    }

    fn read(&mut self) -> Result<NativePowderSmokeCloudsResult, CsharpEngineServicesError> {
        let clouds: Vec<NativePowderSmokeCloud> = self.bank.clouds.iter().map(kept).collect();
        let result = NativePowderSmokeCloudsResult {
            clouds: clouds.as_ptr(),
            clouds_len: clouds.len(),
        };
        self.borrowed.hold(clouds);
        Ok(result)
    }

    fn restore(
        &mut self,
        request: &NativePowderSmokeCloudsRequest,
    ) -> Result<(), CsharpEngineServicesError> {
        let clouds =
            unsafe { borrowed_slice(request.clouds, request.clouds_len, "powder smoke clouds")? };
        self.bank.clouds = clouds.iter().map(restored).collect();
        self.changed = true;
        Ok(())
    }

    fn shift(&mut self, offset: NativeVec3) -> Result<(), CsharpEngineServicesError> {
        self.bank.shift([offset.x, offset.y, offset.z]);
        self.changed = true;
        Ok(())
    }
}

fn finite(vectors: &[[f32; 3]]) -> bool {
    vectors.iter().flatten().all(|value| value.is_finite())
}

fn drawn(cloud: &Cloud) -> SmokeCloud {
    SmokeCloud {
        at: cloud.at,
        hides: cloud.hides,
        spread: cloud.spread,
        ground: cloud.ground,
    }
}

fn kept(cloud: &Cloud) -> NativePowderSmokeCloud {
    let [xx, yy, zz, xy, xz, yz] = cloud.spread;
    let vector = |[x, y, z]: [f32; 3]| NativeVec3 { x, y, z };
    NativePowderSmokeCloud {
        at: vector(cloud.at),
        hides: cloud.hides,
        spread: vector([xx, yy, zz]),
        lean: vector([xy, xz, yz]),
        direction: vector(cloud.direction),
        jet: cloud.jet,
        age_seconds: cloud.age,
        ground: cloud.ground,
        rise: cloud.rise,
    }
}

fn restored(cloud: &NativePowderSmokeCloud) -> Cloud {
    let NativePowderSmokeCloud {
        at,
        spread,
        lean,
        direction,
        ..
    } = *cloud;
    Cloud {
        at: [at.x, at.y, at.z],
        hides: cloud.hides,
        spread: [spread.x, spread.y, spread.z, lean.x, lean.y, lean.z],
        direction: [direction.x, direction.y, direction.z],
        age: cloud.age_seconds,
        ground: cloud.ground,
        rise: cloud.rise,
        jet: cloud.jet,
    }
}

pub(crate) fn api(bridge: &mut RuntimePowderSmokeBridge) -> NativePowderSmokeApi {
    NativePowderSmokeApi {
        context: (bridge as *mut RuntimePowderSmokeBridge).cast(),
        fire,
        set_policy,
        set_look,
        read_along,
        read,
        restore,
        shift,
    }
}

unsafe extern "C" fn fire(
    context: *mut c_void,
    request: *const NativePowderShotsRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimePowderSmokeBridge| bridge.fire(&*request),
    )
}

unsafe extern "C" fn set_policy(
    context: *mut c_void,
    policy: *const NativePowderSmokePolicy,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimePowderSmokeBridge| bridge.set_policy(&*policy),
    )
}

unsafe extern "C" fn set_look(
    context: *mut c_void,
    look: *const NativePowderSmokeLook,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimePowderSmokeBridge| bridge.set_look(&*look),
    )
}

unsafe extern "C" fn read_along(
    context: *mut c_void,
    request: *const NativePowderSmokeLinesRequest,
    result: *mut NativePowderSmokeLinesResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimePowderSmokeBridge| bridge.read_along(&*request),
    )
}

unsafe extern "C" fn read(
    context: *mut c_void,
    result: *mut NativePowderSmokeCloudsResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimePowderSmokeBridge| bridge.read(),
    )
}

unsafe extern "C" fn restore(
    context: *mut c_void,
    request: *const NativePowderSmokeCloudsRequest,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimePowderSmokeBridge| bridge.restore(&*request),
    )
}

unsafe extern "C" fn shift(
    context: *mut c_void,
    offset: NativeVec3,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        &mut (),
        error,
        |bridge: &mut RuntimePowderSmokeBridge| bridge.shift(offset),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn musket() -> NativePowderShot {
        NativePowderShot {
            at: NativeVec3 {
                x: 0.0,
                y: 1.45,
                z: 0.0,
            },
            direction: NativeVec3 {
                x: 0.0,
                y: 0.0,
                z: -1.0,
            },
            grams: 9.0,
            height: 1.45,
        }
    }

    fn fired(shots: &[NativePowderShot]) -> RuntimePowderSmokeBridge {
        let mut bridge = RuntimePowderSmokeBridge::default();
        bridge
            .fire(&NativePowderShotsRequest {
                shots: shots.as_ptr(),
                shots_len: shots.len(),
            })
            .expect("fired");
        bridge
    }

    fn clouds(drawing: Option<RenderDiff>) -> Option<Arc<SmokeClouds>> {
        match drawing {
            Some(RenderDiff::Environment(EnvironmentOp::SetPowderSmoke { smoke })) => {
                smoke.map(|smoke| smoke.clouds)
            }
            _ => None,
        }
    }

    #[test]
    fn a_shot_is_drawn_blown_and_gone() {
        let mut bridge = fired(&[musket()]);
        let first = clouds(bridge.take_drawing()).expect("smoke at once");
        // Nothing passes in a call that admits no time.
        bridge.settle(0.0, None);
        assert!(bridge.take_drawing().is_none());
        let wind = WindDescriptor {
            direction: [1.0, 0.0],
            strength: 1.0,
            gust: 0.0,
        };
        for _ in 0..120 {
            bridge.settle(1.0 / 60.0, Some(wind));
        }
        let later = clouds(bridge.take_drawing()).expect("smoke still");
        assert!(
            later.0[0].at[0] > first.0[0].at[0] + 4.0,
            "{:?}",
            later.0[0]
        );
        for _ in 0..600 {
            bridge.settle(1.0, Some(wind));
        }
        let gone = clouds(bridge.take_drawing()).expect("the scene's smoke");
        assert!(gone.0.is_empty());
        bridge.settle(1.0, Some(wind));
        assert!(bridge.take_drawing().is_none());
    }

    #[test]
    fn a_look_before_the_first_shot_has_the_renderer_ready_for_it() {
        let mut bridge = RuntimePowderSmokeBridge::default();
        bridge.settle(1.0, None);
        assert!(bridge.take_drawing().is_none());
        bridge.set_look(&Default::default()).expect("a look");
        let none = clouds(bridge.take_drawing()).expect("the scene's smoke");
        assert!(none.0.is_empty());
    }

    #[test]
    fn hidden_smoke_still_hides() {
        let mut bridge = fired(&[musket(); 20]);
        bridge
            .set_look(&NativePowderSmokeLook {
                hidden: true,
                ..Default::default()
            })
            .expect("a look");
        bridge.settle(1.0, None);
        assert!(bridge.take_drawing().is_none());
        let line = [NativePowderSmokeLine {
            from: NativeVec3 {
                x: -5.0,
                y: 1.5,
                z: -2.0,
            },
            to: NativeVec3 {
                x: 5.0,
                y: 1.5,
                z: -2.0,
            },
        }];
        let read = bridge
            .read_along(&NativePowderSmokeLinesRequest {
                lines: line.as_ptr(),
                lines_len: 1,
            })
            .expect("a line");
        assert!(unsafe { *read.seen } < 0.05);
    }

    #[test]
    fn restored_smoke_goes_on_as_it_was() {
        let mut bridge = fired(&[musket(); 3]);
        bridge.settle(0.3, None);
        let read = bridge.read().expect("clouds");
        let kept: Vec<_> =
            unsafe { std::slice::from_raw_parts(read.clouds, read.clouds_len) }.to_vec();
        let mut other = RuntimePowderSmokeBridge::default();
        other
            .restore(&NativePowderSmokeCloudsRequest {
                clouds: kept.as_ptr(),
                clouds_len: kept.len(),
            })
            .expect("restored");
        for bridge in [&mut bridge, &mut other] {
            bridge.settle(2.0, None);
        }
        assert_eq!(bridge.bank.clouds, other.bank.clouds);
    }

    #[test]
    fn a_shot_that_is_not_finite_gives_no_smoke() {
        let bridge = fired(&[NativePowderShot {
            grams: f32::NAN,
            ..musket()
        }]);
        assert!(bridge.bank.clouds.is_empty());
    }
}
