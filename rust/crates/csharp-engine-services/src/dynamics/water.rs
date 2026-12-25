//! What a Dynamics world's bodies float in: the product's planes, water
//! fields, voxel places and oceans asked as each step begins, and the hulls
//! bodies float by.

use engine_spatial::{
    DynamicsFluid, DynamicsHull, DynamicsHullCell, DynamicsHullDrag, DynamicsWave, DynamicsWaves,
};

use super::*;
use crate::{
    ocean::{OceanMoment, RuntimeOceanBridge},
    voxel_place::{PlaceMoment, RuntimeVoxelPlaceBridge},
    water_field::RuntimeWaterFieldBridge,
};

/// How far a world's own water time may stand from the presentation time
/// before a new call sets it by that again, seconds. A product that steps at
/// a fixed rate of its own stays within one of its steps.
const SLIP_SECONDS: f64 = 0.1;

/// The time of the waves a world's bodies float on. It runs with the world's
/// own steps, so the waves move as evenly as the bodies do however the
/// product's updates fall, and stays by the presentation time the waves are
/// drawn at.
#[derive(Debug, Default)]
pub(super) struct WaterClock {
    now: f64,
    /// When the call began that last stepped the world.
    call: Option<f64>,
}

impl WaterClock {
    /// The time a step begins at, in a call that began at `began`.
    fn begin(&mut self, began: f64) -> f64 {
        if self.call != Some(began) {
            if self.call.is_none() || (self.now - began).abs() > SLIP_SECONDS {
                self.now = began;
            }
            self.call = Some(began);
        }
        self.now
    }

    /// The world stepped `seconds` on `waves`. Returns how far its water now
    /// is past the time the call commits.
    pub(super) fn stepped(&mut self, waves: &StepWaves, seconds: f64) -> f32 {
        self.now += seconds;
        (self.now - waves.commits) as f32
    }
}

/// The moving water of one step: places, then water fields for the hulls over
/// them, each held as it was when it began, then oceans at each step's own
/// time.
pub(super) struct StepWaves {
    places: Vec<Option<PlaceMoment>>,
    fields: Vec<u64>,
    oceans: Vec<u64>,
    water_fields: Option<&'static RuntimeWaterFieldBridge>,
    ocean_bridge: Option<&'static RuntimeOceanBridge>,
    began: f64,
    commits: f64,
    moments: Vec<Option<OceanMoment>>,
}

impl DynamicsWaves for StepWaves {
    fn advance(&mut self, seconds: f64) {
        self.moments.clear();
        self.moments.extend(
            self.oceans
                .iter()
                .map(|&ocean| self.ocean_bridge?.at(ocean, self.began + seconds)),
        );
    }

    fn water(
        &self,
        index: usize,
        place: [f64; 3],
        span: f64,
        rest: &mut Option<[f64; 2]>,
    ) -> Option<DynamicsWave> {
        if let Some(held) = self.places.get(index) {
            return held.as_ref()?.wave(place);
        }
        let index = index - self.places.len();
        let Some(&field) = self.fields.get(index) else {
            let moment = self.moments.get(index - self.fields.len())?;
            return moment.as_ref()?.wave(place, span, rest);
        };
        let [x, _, z] = place.map(|value| value as f32);
        let sample = self.water_fields?.sample_at(field, x, z)?;
        sample.wet.then_some(DynamicsWave {
            surface: f64::from(sample.surface),
            normal: [0.0, 1.0, 0.0],
            velocity: [
                f64::from(sample.velocity_x),
                0.0,
                f64::from(sample.velocity_z),
            ],
            surface_speed: 0.0,
        })
    }

    fn plane_span(&self, index: usize) -> f64 {
        let place = self.places.get(index).and_then(Option::as_ref);
        place.map_or(0.0, PlaceMoment::plane_span)
    }

    fn decides(&self, index: usize, place: [f64; 3]) -> bool {
        match self.places.get(index) {
            Some(held) => held.as_ref().is_some_and(|held| held.holds(place)),
            None => self.water(index, place, f64::INFINITY, &mut None).is_some(),
        }
    }
}

impl RuntimeDynamicsBridge {
    pub(crate) fn bind_places(&mut self, places: &mut RuntimeVoxelPlaceBridge) {
        // As `bind_water_fields`.
        self.places = Some(places as *mut RuntimeVoxelPlaceBridge);
    }

    pub(crate) fn bind_water_fields(&mut self, water_fields: &mut RuntimeWaterFieldBridge) {
        // The sibling bridge is retained by EngineServiceSet; the pointer is
        // refreshed while assembling the call table and used only during a
        // synchronous callback.
        self.water_fields = Some(water_fields as *mut RuntimeWaterFieldBridge);
    }

    fn water_fields(&self) -> Option<&RuntimeWaterFieldBridge> {
        // SAFETY: bind_water_fields points at the sibling owner retained by
        // EngineServiceSet; it is only read during this synchronous call.
        self.water_fields.map(|bridge| unsafe { &*bridge })
    }

    pub(super) fn set_water(
        &mut self,
        request: &NativeDynamicsWaterRequest,
    ) -> Result<NativeDynamicsWaterReceipt, CsharpEngineServicesError> {
        let refused =
            |message: &str| CsharpEngineServicesError::new("CSHARP_DYNAMICS_WATER", message);
        let planes =
            unsafe { borrowed_slice(request.planes, request.planes_len, "Dynamics water planes")? };
        let fields =
            unsafe { borrowed_slice(request.fields, request.fields_len, "Dynamics water fields")? };
        let oceans =
            unsafe { borrowed_slice(request.oceans, request.oceans_len, "Dynamics oceans")? };
        let places =
            unsafe { borrowed_slice(request.places, request.places_len, "Dynamics voxel places")? };
        let bodies = unsafe {
            borrowed_slice(
                request.bodies,
                request.bodies_len,
                "Dynamics floating bodies",
            )?
        };
        for body in bodies {
            self.world_body(request.world.value, body.value, "CSHARP_DYNAMICS_WATER")?;
        }
        let named: Vec<_> = (bodies.iter())
            .map(|body| DynamicsBodyId(body.value))
            .collect();
        let named = (!request.all_bodies).then_some(named);
        let water_fields = self.water_fields();
        let living = self.oceans();
        // SAFETY: as `water_fields`, for `bind_places`.
        let standing = self.places.map(|bridge| unsafe { &*bridge });
        // An entry's density and drags act on every body it floats, every
        // step: not finite, they would spread a NaN impulse; negative, they
        // count as zero.
        let mut negative_entry = false;
        let mut rates = |density: f32, linear_drag: f32, angular_drag: f32| {
            let values = [density, linear_drag, angular_drag];
            if !values.iter().all(|value| value.is_finite()) {
                return Err(refused(
                    "a voxel place, water field or ocean entry's density and drags are finite",
                ));
            }
            negative_entry |= values.iter().any(|value| *value < 0.0);
            Ok(values.map(|value| value.max(0.0)))
        };
        let mut entries = Vec::with_capacity(fields.len());
        for entry in fields {
            if !water_fields.is_some_and(|bridge| bridge.lives(entry.field.value)) {
                return Err(refused(
                    "a Dynamics water field entry names a water field that does not live",
                ));
            }
            let [density, linear_drag, angular_drag] =
                rates(entry.density, entry.linear_drag, entry.angular_drag)?;
            entries.push(NativeDynamicsWaterFieldEntry {
                density,
                linear_drag,
                angular_drag,
                ..*entry
            });
        }
        let mut seas = Vec::with_capacity(oceans.len());
        for entry in oceans {
            if !living.is_some_and(|bridge| bridge.lives(entry.ocean.value)) {
                return Err(refused(
                    "a Dynamics ocean entry names an ocean that does not live",
                ));
            }
            let [density, linear_drag, angular_drag] =
                rates(entry.density, entry.linear_drag, entry.angular_drag)?;
            seas.push(NativeDynamicsOceanEntry {
                density,
                linear_drag,
                angular_drag,
                ..*entry
            });
        }
        let mut flooded = Vec::with_capacity(places.len());
        for entry in places {
            if !standing.is_some_and(|bridge| bridge.lives(entry.place.value)) {
                return Err(refused(
                    "a Dynamics place water entry names a voxel place that does not live",
                ));
            }
            let [density, linear_drag, angular_drag] =
                rates(entry.density, entry.linear_drag, entry.angular_drag)?;
            flooded.push(NativeDynamicsPlaceWaterEntry {
                density,
                linear_drag,
                angular_drag,
                ..*entry
            });
        }
        let fluid = |density: f32, linear_drag: f32, angular_drag: f32| DynamicsFluid {
            density: f64::from(density),
            linear_drag: f64::from(linear_drag),
            angular_drag: f64::from(angular_drag),
        };
        let moving_fields: Vec<_> = entries
            .iter()
            .map(|entry| fluid(entry.density, entry.linear_drag, entry.angular_drag))
            .collect();
        let moving_places: Vec<_> = flooded
            .iter()
            .map(|entry| fluid(entry.density, entry.linear_drag, entry.angular_drag))
            .collect();
        let moving_seas: Vec<_> = seas
            .iter()
            .map(|entry| fluid(entry.density, entry.linear_drag, entry.angular_drag))
            .collect();
        let planes: Vec<DynamicsWaterPlane> = planes
            .iter()
            .map(|plane| DynamicsWaterPlane {
                min: [f64::from(plane.min_x), f64::from(plane.min_z)],
                max: [f64::from(plane.max_x), f64::from(plane.max_z)],
                surface: f64::from(plane.surface),
                current: [f64::from(plane.current_x), f64::from(plane.current_z)],
                density: f64::from(plane.density),
                linear_drag: f64::from(plane.linear_drag),
                angular_drag: f64::from(plane.angular_drag),
            })
            .collect();
        let world = self.active_world_mut(request.world.value)?;
        let perceived = world
            .solver
            .set_water(planes, named.as_deref())
            .map_err(|error| match error {
                DynamicsError::InvalidWater { plane } => {
                    refused(&format!("Dynamics water plane {plane} is not finite"))
                }
                other => solver_error("CSHARP_DYNAMICS_WATER")(other),
            })?;
        world
            .solver
            .set_moving_water(&moving_places, &moving_fields, &moving_seas);
        world.water_fields = entries;
        world.oceans = seas;
        world.places = flooded;
        let floating = world.solver.floating().count();
        self.warn(
            "CSHARP_DYNAMICS_WATER",
            perceived.or(negative_entry.then_some("water entry")),
        );
        Ok(NativeDynamicsWaterReceipt {
            planes: request.planes_len as u32,
            fields: request.fields_len as u32,
            oceans: request.oceans_len as u32,
            places: request.places_len as u32,
            bodies: floating as u32,
        })
    }

    /// As a step begins, give each floating body over a water field's wet
    /// cells its own plane of the surface and current the field reports
    /// there; other floating bodies take the product's planes.
    pub(super) fn sample_water_fields(
        &mut self,
        world_handle: u64,
    ) -> Result<(), CsharpEngineServicesError> {
        let world = self.active_world(world_handle)?;
        if world.water_fields.is_empty() {
            return Ok(());
        }
        let Some(water_fields) = self.water_fields() else {
            return Ok(());
        };
        let mut local = Vec::new();
        for body in world.solver.floating() {
            let Some(output) = world.solver.body(body) else {
                continue;
            };
            let [x, _, z] = output.translation;
            let sampled = world.water_fields.iter().find_map(|entry| {
                let sample = water_fields.sample_at(entry.field.value, x as f32, z as f32)?;
                sample.wet.then_some((entry, sample))
            });
            local.push((
                body,
                sampled.map(|(entry, sample)| DynamicsWaterPlane {
                    min: [x, z],
                    max: [x, z],
                    surface: f64::from(sample.surface),
                    current: [f64::from(sample.velocity_x), f64::from(sample.velocity_z)],
                    density: f64::from(entry.density),
                    linear_drag: f64::from(entry.linear_drag),
                    angular_drag: f64::from(entry.angular_drag),
                }),
            ));
        }
        let solver = &mut self.active_world_mut(world_handle)?.solver;
        for (body, plane) in local {
            solver
                .set_body_water(body, plane)
                .map_err(solver_error("CSHARP_DYNAMICS_WATER"))?;
        }
        Ok(())
    }

    pub(crate) fn bind_oceans(&mut self, oceans: &mut RuntimeOceanBridge) {
        // As `bind_water_fields`.
        self.oceans = Some(oceans as *mut RuntimeOceanBridge);
    }

    fn oceans(&self) -> Option<&RuntimeOceanBridge> {
        // SAFETY: as `water_fields`, for `bind_oceans`.
        self.oceans.map(|bridge| unsafe { &*bridge })
    }

    /// The moving water of a step about to run, if the world has any.
    pub(super) fn waves(
        &mut self,
        world_handle: u64,
    ) -> Result<Option<StepWaves>, CsharpEngineServicesError> {
        // SAFETY: as `water_fields` and `oceans`. The step this is for ends
        // within the synchronous call.
        let water_fields = self.water_fields.map(|bridge| unsafe { &*bridge });
        let ocean_bridge = self.oceans.map(|bridge| unsafe { &*bridge });
        let place_bridge = self.places.map(|bridge| unsafe { &*bridge });
        let world = self.active_world_mut(world_handle)?;
        if world.water_fields.is_empty() && world.oceans.is_empty() && world.places.is_empty() {
            return Ok(None);
        }
        let [began, commits] = ocean_bridge.map_or([0.0; 2], RuntimeOceanBridge::call);
        Ok(Some(StepWaves {
            places: (world.places.iter())
                .map(|entry| place_bridge?.at(entry.place.value))
                .collect(),
            fields: world
                .water_fields
                .iter()
                .map(|entry| entry.field.value)
                .collect(),
            oceans: world.oceans.iter().map(|entry| entry.ocean.value).collect(),
            water_fields,
            ocean_bridge,
            began: world.water_clock.begin(began),
            commits,
            moments: Vec::new(),
        }))
    }

    pub(super) fn set_hull(
        &mut self,
        request: &NativeDynamicsHullRequest,
    ) -> Result<NativeDynamicsHullReceipt, CsharpEngineServicesError> {
        let cells =
            unsafe { borrowed_slice(request.cells, request.cells_len, "Dynamics hull cells")? };
        let axes = |value: NativeVec3| vec3_f64(native_vec3_value(value));
        let hull = (!cells.is_empty()).then(|| DynamicsHull {
            cells: cells
                .iter()
                .map(|cell| DynamicsHullCell {
                    center: axes(cell.center),
                    rotation: quat_f64(native_quat_value(cell.rotation)),
                    half_extents: axes(cell.half_extents),
                })
                .collect(),
            drag: DynamicsHullDrag {
                linear: axes(request.drag.linear),
                quadratic: axes(request.drag.quadratic),
            },
        });
        let world = self.active_body(request.body.value)?;
        let body = DynamicsBodyId(request.body.value);
        let solver = &mut self.active_world_mut(world)?.solver;
        let perceived = solver.set_body_hull(body, hull).map_err(|error| {
            CsharpEngineServicesError::new(
                "CSHARP_DYNAMICS_HULL",
                match error {
                    DynamicsError::InvalidHull { .. } => {
                        "a hull's cells and drag are finite and its cells' rotations are not zero"
                    }
                    other => other.code(),
                },
            )
        })?;
        let (cells, volume) = solver.body_hull(body).unwrap_or_default();
        self.warn("CSHARP_DYNAMICS_HULL", perceived);
        Ok(NativeDynamicsHullReceipt {
            cells: cells as u32,
            volume: volume as f32,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::WaterClock;

    /// Updates at 144 Hz of a world that steps at 60 Hz: the waves move by
    /// the world's own steps, never by how the updates fell.
    #[test]
    fn a_worlds_water_moves_with_its_own_steps_and_stays_by_the_clock() {
        let (step, update) = (1.0 / 60.0, 1.0 / 144.0);
        let mut clock = WaterClock::default();
        let (mut owed, mut last) = (0.0, None::<f64>);
        for call in 0..2000 {
            let began = 5.0 + update * f64::from(call);
            owed += update;
            while owed >= step {
                owed -= step;
                let now = clock.begin(began);
                if let Some(last) = last {
                    assert!((now - last - step).abs() < 1.0e-9);
                }
                assert!((now - began).abs() < 1.5 * step, "{now} at {began}");
                last = Some(now);
                clock.now += step;
            }
        }
        // A jump in time takes the water with it.
        assert_eq!(clock.begin(400.0), 400.0);
        // A world stepped on in one call runs ahead of it.
        clock.now += 3.0;
        assert_eq!(clock.begin(400.0), 403.0);
        assert_eq!(clock.begin(400.0 + update), 400.0 + update);
    }
}
