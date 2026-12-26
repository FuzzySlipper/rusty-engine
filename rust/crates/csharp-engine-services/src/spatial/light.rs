//! The direct light on many points at once, for a product that asks how lit its
//! places are.

use super::collision_scene::turned_box;
use super::*;

/// Lights as a call hands them over, and what was perceived wrong with one.
pub(crate) fn lights(
    values: &[NativeLightDescriptor],
) -> Result<(Vec<render_model::LightDescriptor>, Option<String>), CsharpEngineServicesError> {
    let mut perceived = None;
    let lights = (values.iter().copied())
        .map(|light| {
            crate::appearance::native_light_descriptor(light).map(|(light, seen)| {
                perceived = perceived.take().or(seen);
                light
            })
        })
        .collect::<Result<_, _>>()?;
    Ok((lights, perceived))
}

pub(crate) fn luminance([red, green, blue]: [f32; 3]) -> f32 {
    0.2126 * red + 0.7152 * green + 0.0722 * blue
}

/// A normal of length one, or of none.
pub(crate) fn unit_normal(normal: [f64; 3]) -> [f64; 3] {
    let length = normal.iter().map(|value| value * value).sum::<f64>().sqrt();
    if length > 0.0 {
        normal.map(|value| value / length)
    } else {
        normal
    }
}

/// Whether light from it can meet a box on the way to where it still falls.
fn lights_reach(light: &render_model::LightDescriptor, shut: &TurnedBox) -> bool {
    use render_model::LightDescriptor::{Point, Spot};
    let (Point {
        position,
        range: Some(range),
        ..
    }
    | Spot {
        position,
        range: Some(range),
        ..
    }) = light
    else {
        return true;
    };
    let (min, max) = shut.bounds();
    let off = (0..3).map(|axis| {
        let at = f64::from(position[axis]);
        at - at.clamp(min[axis].min(max[axis]), max[axis].max(min[axis]))
    });
    off.map(|off| off * off).sum::<f64>() <= f64::from(*range).powi(2)
}

impl RuntimeSpatialBridge {
    fn sample_light(
        &mut self,
        request: &NativeSpatialLightRequest,
    ) -> Result<NativeSpatialLightResult, CsharpEngineServicesError> {
        let points = unsafe { borrowed_slice(request.points, request.points_len, "light points") }?;
        let values = unsafe { borrowed_slice(request.lights, request.lights_len, "lights") }?;
        let blockers =
            unsafe { borrowed_slice(request.blockers, request.blockers_len, "light blockers") }?;
        let (lights, mut perceived) = lights(values)?;
        let blockers: Vec<TurnedBox> = blockers.iter().map(turned_box).collect();
        // A whole town's doors are not asked of every line.
        let lights: Vec<_> = (lights.into_iter())
            .map(|light| {
                let near = |shut: &&TurnedBox| lights_reach(&light, shut);
                let near: Vec<TurnedBox> = blockers.iter().filter(near).copied().collect();
                (light, near)
            })
            .collect();
        let horizon = f64::from(request.directional_distance);
        let scene = &self.session_mut(request.session)?.scene;
        let samples: Vec<_> = (points.iter())
            .map(|point| {
                let position = native_array(point.position);
                let normal = unit_normal(native_array(point.normal));
                let mut sample = NativeSpatialLightSample::default();
                if !(position.iter().chain(&normal).chain([&horizon])).all(|at| at.is_finite()) {
                    // A line from nowhere has no end to walk to.
                    let seen = "a point of light, or how far it looks, is not finite: it is dark";
                    perceived.get_or_insert_with(|| seen.to_owned());
                    return sample;
                }
                let mut irradiance = [0.0; 3];
                for (light, near) in &lights {
                    let from = render_model::sample_direct_lighting(
                        position,
                        normal,
                        horizon,
                        std::slice::from_ref(light),
                        |direction, distance| {
                            (near.iter()).any(|shut| shut.meets(position, direction, distance))
                                || (scene.raycast_world(position, direction, distance)).is_some()
                        },
                    );
                    for (sum, value) in irradiance.iter_mut().zip(from.irradiance) {
                        *sum += value;
                    }
                    sample.contributing_lights += from.contributing_lights;
                    sample.occluded_lights += from.occluded_lights;
                }
                let [x, y, z] = irradiance;
                sample.irradiance = NativeVec3 { x, y, z };
                sample.luminance = luminance(irradiance);
                sample
            })
            .collect();
        if let Some(perceived) = perceived {
            let warnings = &mut self.request_warnings;
            warnings.warn("CSHARP_LIGHT_DESCRIPTOR", || perceived);
        }
        let result = NativeSpatialLightResult {
            samples: samples.as_ptr(),
            samples_len: samples.len(),
        };
        self.borrowed.hold(samples);
        Ok(result)
    }
}

pub(super) unsafe extern "C" fn sample_light(
    context: *mut c_void,
    request: *const NativeSpatialLightRequest,
    result: *mut NativeSpatialLightResult,
    error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        result,
        error,
        |bridge: &mut RuntimeSpatialBridge| bridge.sample_light(&*request),
    )
}
