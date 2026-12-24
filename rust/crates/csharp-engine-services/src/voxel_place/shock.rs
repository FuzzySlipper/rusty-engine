//! What a shock reaches in a place ([`flow_water::Shock`]), by the snapshot
//! the worker published last. It is found in the call that asks.

use std::collections::BTreeSet;

use csharp_engine_abi::*;
use flow_water::{Conductors, Shock, Through};

use super::{metres, RuntimeVoxelPlaceBridge};
use crate::{composition::borrowed_slice, CsharpEngineServicesError};

/// The depth of water that carries a shock, and how near a point touches what
/// does, where the product names none, in metres.
const DEPTH: f32 = 0.01;
const TOUCH: f32 = 0.1;

impl RuntimeVoxelPlaceBridge {
    pub(super) fn trace_shock(
        &mut self,
        request: &NativeVoxelPlaceShockRequest,
    ) -> Result<NativeVoxelPlaceShockResult, CsharpEngineServicesError> {
        let slots = unsafe {
            borrowed_slice(
                request.conducting_slots,
                request.conducting_slots_len,
                "conducting slots",
            )?
        };
        let points = unsafe { borrowed_slice(request.points, request.points_len, "shock points")? };
        let place = self.place(request.place)?;
        let corner = self.corner(place)?;
        let (mut shocked, mut answers) = (Vec::new(), Vec::new());
        // Water goes by a reading of its own.
        let water = place
            .water
            .latest
            .as_ref()
            .filter(|water| water.of.is_some());
        let reading = water.map(|water| &water.reading).or(place.reading.as_ref());
        if let Some(reading) = reading {
            let grates: BTreeSet<u16> = slots.iter().map(|slot| *slot as u16).collect();
            let mut solids = [false; 256];
            for (slot, conducts) in reading.materials.iter().zip(&mut solids[1..]) {
                *conducts = grates.contains(slot);
            }
            let or = |given: f32, default| if given > 0.0 { given } else { default };
            let conductors = Conductors {
                pockets: &reading.pockets,
                gratings: &reading.gratings,
                water: place.water.of().map(|water| &water.readings),
                solids: &solids,
                grates: &grates,
                edge: place.area.fine() as f32,
                depth: or(request.water_depth, DEPTH),
                touch: or(request.touch, TOUCH),
            };
            let from_corner = |point: NativeVec3| {
                let point = metres(point);
                [0, 1, 2].map(|axis| (point[axis] - corner[axis]) as f32)
            };
            let shock = Shock::from(&conductors, from_corner(request.from), request.reach);
            shocked.extend(shock.places().iter().map(|place| {
                let [x, y, z] = [0, 1, 2].map(|axis| corner[axis] + f64::from(place.at[axis]));
                NativeVoxelPlaceShocked {
                    at: NativeVec3 {
                        x: x as f32,
                        y: y as f32,
                        z: z as f32,
                    },
                    distance: place.distance,
                    kind: match place.through {
                        Through::Solid => NativeVoxelPlaceShockedKind::Dry,
                        Through::Surface => NativeVoxelPlaceShockedKind::Surface,
                        Through::Depths => NativeVoxelPlaceShockedKind::UnderWater,
                    },
                }
            }));
            answers.extend(points.iter().map(|point| {
                let distance = shock.at(&conductors, from_corner(*point));
                NativeVoxelPlaceShockPoint {
                    reached: distance.is_some(),
                    distance: distance.unwrap_or(0.0),
                }
            }));
        }
        // None before the place was first read.
        answers.resize(points.len(), NativeVoxelPlaceShockPoint::default());
        let result = NativeVoxelPlaceShockResult {
            shocked: shocked.as_ptr(),
            shocked_len: shocked.len(),
            points: answers.as_ptr(),
            points_len: answers.len(),
        };
        self.borrowed.hold((shocked, answers));
        Ok(result)
    }
}
