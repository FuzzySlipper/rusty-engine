//! Bodies made of several shapes (#12294).

use std::sync::Arc;

use engine_spatial::{DynamicsCompound, DynamicsConvex, DynamicsPart};

use super::*;

impl RuntimeDynamicsBridge {
    pub(super) fn create_compound_body(
        &mut self,
        request: &NativeDynamicsCreateCompoundBodyRequest,
    ) -> Result<NativeDynamicsBodyHandle, CsharpEngineServicesError> {
        let (parts, points) = unsafe {
            (
                borrowed_slice(request.parts, request.parts_len, "Dynamics body parts")?,
                borrowed_slice(request.points, request.points_len, "Dynamics hull points")?,
            )
        };
        let mut left_out = 0;
        let parts = (parts.iter())
            .filter_map(|part| {
                let half_height = f64::from(part.half_height);
                let radius = f64::from(part.radius);
                let shape = match part.shape {
                    NativeDynamicsPartShape::Box => DynamicsShape::Cuboid {
                        half_extents: vec3_f64(native_vec3_value(part.half_extents)),
                    },
                    NativeDynamicsPartShape::Sphere => DynamicsShape::Sphere { radius },
                    NativeDynamicsPartShape::Capsule => DynamicsShape::CapsuleY {
                        half_height,
                        radius,
                    },
                    NativeDynamicsPartShape::Cylinder => DynamicsShape::CylinderY {
                        half_height,
                        radius,
                    },
                    NativeDynamicsPartShape::Convex => {
                        let points = (points.iter())
                            .skip(part.first_point as usize)
                            .take(part.point_count as usize)
                            .map(|&point| vec3_f64(native_vec3_value(point)))
                            .collect::<Vec<_>>();
                        let Some(convex) = DynamicsConvex::of(&points) else {
                            left_out += 1;
                            return None;
                        };
                        DynamicsShape::Convex(Arc::new(convex))
                    }
                };
                Some(DynamicsPart {
                    translation: vec3_f64(native_vec3_value(part.position)),
                    rotation: quat_f64(native_quat_value(part.rotation)),
                    shape,
                })
            })
            .collect();
        if left_out > 0 {
            self.warnings.warn("CSHARP_DYNAMICS_PART", || {
                format!("{left_out} convex parts of a Dynamics body have no hull (fewer than three points, or all on one line, or not finite) and were left out")
            });
        }
        let shape = DynamicsShape::Compound(Arc::new(DynamicsCompound::new(parts)));
        self.create_body_with_config(
            request.world.value,
            body_config_with_properties(
                checked_transform(request.transform),
                shape,
                request.properties,
            )?,
        )
    }
}

pub(super) unsafe extern "C" fn create_compound_body(
    context: *mut c_void,
    request: *const NativeDynamicsCreateCompoundBodyRequest,
    handle: *mut NativeDynamicsBodyHandle,
    operation_error: *mut NativeOperationErrorReceipt,
) -> i32 {
    serve(
        context,
        handle,
        operation_error,
        |bridge: &mut RuntimeDynamicsBridge| bridge.create_compound_body(&*request),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(x: f32, y: f32, z: f32) -> NativeVec3 {
        NativeVec3 { x, y, z }
    }

    const NOWHERE: NativeVec3 = NativeVec3 {
        x: 0.0,
        y: 0.0,
        z: 0.0,
    };
    const LEVEL: NativeQuat = NativeQuat {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        w: 1.0,
    };

    fn part(shape: NativeDynamicsPartShape, position: NativeVec3) -> NativeDynamicsPart {
        NativeDynamicsPart {
            shape,
            position,
            rotation: LEVEL,
            half_extents: point(0.5, 0.25, 1.0),
            half_height: 0.5,
            radius: 0.25,
            first_point: 0,
            point_count: 0,
        }
    }

    /// One of each kind makes one body: it has the mass it was given, its
    /// centre is among its parts, each is drawn, and a hull without an extent
    /// is left out.
    #[test]
    fn a_body_of_each_kind_of_part() {
        use NativeDynamicsPartShape::{Box, Capsule, Convex, Cylinder, Sphere};
        let spatial = crate::spatial::RuntimeSpatialBridge::new();
        let mut bridge = RuntimeDynamicsBridge::new(spatial.collision_source());
        let world = bridge
            .create_world(NativeDynamicsWorldConfig {
                gravity: point(0.0, -9.81, 0.0),
            })
            .unwrap();
        let single = super::super::tests::body_config(point(0.0, 10.0, 0.0));
        // A wedge, and three points on a line.
        let points = [
            point(-1.0, 0.0, 0.0),
            point(1.0, 0.0, 0.0),
            point(0.0, 1.0, 0.0),
            point(0.0, 0.0, 1.0),
            point(5.0, 0.0, 0.0),
            point(6.0, 0.0, 0.0),
            point(7.0, 0.0, 0.0),
        ];
        let hull = |first_point, point_count| NativeDynamicsPart {
            first_point,
            point_count,
            ..part(Convex, NOWHERE)
        };
        let kinds = [
            part(Box, point(4.0, 0.0, 0.0)),
            part(Sphere, point(2.0, 0.0, 0.0)),
            part(Capsule, point(-2.0, 0.0, 0.0)),
            part(Cylinder, point(-4.0, 0.0, 0.0)),
            hull(0, 4),
            hull(4, 3),
        ];
        let mut create = |parts: &[NativeDynamicsPart]| {
            bridge.create_compound_body(&NativeDynamicsCreateCompoundBodyRequest {
                world,
                transform: single.transform,
                parts: parts.as_ptr(),
                parts_len: parts.len(),
                points: points.as_ptr(),
                points_len: points.len(),
                properties: NativeDynamicsBodyProperties {
                    mass: 12.0,
                    ..single.properties
                },
            })
        };
        let body = create(&kinds).unwrap();
        // Nothing is left of this one.
        assert!(create(&kinds[5..]).is_err());

        let mass = bridge.worlds.live[&world.value].mass_properties(body.value);
        assert!(mass.available);
        assert_eq!(mass.mass, 12.0);
        assert!(mass.center_of_mass.x > 0.5 && mass.center_of_mass.x < 4.0);

        let mut inspection = Default::default();
        let mut wires = crate::collision_inspection::Wires {
            inspection: &mut inspection,
            budget: 10_000,
        };
        let about = crate::collision_inspection::Region::around([0.0, 10.0, 0.0], 1.0);
        bridge.inspect_bodies(about, &mut wires);
        let [drawn] = &inspection.colliders[..] else {
            panic!("{:?}", inspection.colliders);
        };
        let close = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1.0e-6);
        assert!(close(drawn.min, [-4.25, 9.25, -1.0]), "{drawn:?}");
        assert!(close(drawn.max, [4.5, 11.0, 1.0]), "{drawn:?}");
        assert!(
            inspection.lines.len() > 12 + 6,
            "{}",
            inspection.lines.len()
        );
    }
}
