//! Dry spaces: the inside of a hull, where there is air whatever the sea does
//! outside. A space moves with an appearance object, so the hull that is
//! drawn and the space inside it share one pose.

use render_model::{OceanDryVolumeDescriptor, RenderHandle, Transform};

use super::{refused, NativeOceanDryVolume};
use crate::{appearance::RuntimeAppearanceBridge, CsharpEngineServicesError};

/// A box that may narrow toward its ends and its floor.
pub(super) struct DryVolume {
    drawn: OceanDryVolumeDescriptor,
    center: [f64; 3],
    rotation: [f64; 4],
    half: [f64; 3],
    /// The share of its width left at its -z end and its +z end.
    ends: [f64; 2],
    /// The share of its width left at its floor.
    floor: f64,
}

impl DryVolume {
    /// A volume that is not finite would hold no point or every one, and the
    /// renderer draws it too: refused.
    pub(super) fn admit(volume: &NativeOceanDryVolume) -> Result<Self, CsharpEngineServicesError> {
        let NativeOceanDryVolume {
            center,
            rotation,
            half_extents,
            ends,
            floor,
        } = *volume;
        let wide = |values: [f32; 3]| values.map(f64::from);
        let admitted = Self {
            drawn: OceanDryVolumeDescriptor {
                node: None,
                center: [center.x, center.y, center.z],
                rotation: [rotation.x, rotation.y, rotation.z, rotation.w],
                half_extents: [half_extents.x, half_extents.y, half_extents.z],
                ends: [ends.x, ends.y],
                floor,
            },
            center: wide([center.x, center.y, center.z]),
            rotation: [rotation.x, rotation.y, rotation.z, rotation.w].map(f64::from),
            half: wide([half_extents.x, half_extents.y, half_extents.z]),
            ends: [ends.x, ends.y].map(f64::from),
            floor: f64::from(floor),
        };
        let finite = admitted
            .center
            .iter()
            .chain(&admitted.rotation)
            .chain(&admitted.half)
            .chain(&admitted.ends)
            .chain([&admitted.floor])
            .all(|value| value.is_finite());
        if !finite {
            return Err(refused("an ocean's dry volumes are finite"));
        }
        Ok(admitted)
    }

    /// The volume as the renderer takes it, moving with `node`.
    pub(super) fn drawn(&self, node: Option<RenderHandle>) -> OceanDryVolumeDescriptor {
        OceanDryVolumeDescriptor { node, ..self.drawn }
    }

    /// Whether a point in the space the volume is given in is inside it.
    fn holds(&self, point: [f64; 3]) -> bool {
        let from: [f64; 3] = std::array::from_fn(|axis| point[axis] - self.center[axis]);
        let at = turned_back(self.rotation, from);
        let [x, y, z] = std::array::from_fn(|axis| at[axis] / self.half[axis]);
        let end = self.ends[usize::from(z > 0.0)];
        let width =
            (1.0 - (1.0 - end) * z * z) * (self.floor + (1.0 - self.floor) * (0.5 * y + 0.5));
        y.abs() <= 1.0 && z.abs() <= 1.0 && x.abs() <= width
    }
}

/// One object's dry volumes where it stands now.
pub(super) struct DrySpace<'a> {
    /// The object's transform under each of its parents, the outermost first.
    frames: Vec<Transform>,
    volumes: &'a [DryVolume],
}

impl<'a> DrySpace<'a> {
    /// `None` when `object` is not in the published scene: the space is
    /// nowhere. Volumes without an object stand in the scene.
    pub(super) fn of(
        object: Option<u64>,
        volumes: &'a [DryVolume],
        appearance: Option<&RuntimeAppearanceBridge>,
    ) -> Option<Self> {
        let frames = match object {
            None => Vec::new(),
            Some(object) => appearance?.call.state.projector.object_frames(object)?,
        };
        Some(Self { frames, volumes })
    }

    pub(super) fn holds(&self, point: [f64; 3]) -> bool {
        let point = self.frames.iter().fold(point, |point, frame| {
            let from = std::array::from_fn(|axis| point[axis] - f64::from(frame.translation[axis]));
            let at = turned_back(frame.rotation.map(f64::from), from);
            std::array::from_fn(|axis| at[axis] / f64::from(frame.scale[axis]))
        });
        self.volumes.iter().any(|volume| volume.holds(point))
    }
}

/// `v` turned by the inverse of the rotation `[x, y, z, w]`.
fn turned_back([x, y, z, w]: [f64; 4], v: [f64; 3]) -> [f64; 3] {
    let square = x * x + y * y + z * z + w * w;
    let axis = [-x, -y, -z];
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let once = cross(axis, v);
    let twice = cross(axis, once);
    std::array::from_fn(|i| v[i] + 2.0 * (w * once[i] + twice[i]) / square)
}

#[cfg(test)]
mod tests {
    use super::*;
    use csharp_engine_abi::{NativeQuat, NativeVec2, NativeVec3};

    fn volume(center: [f32; 3], half: [f32; 3], ends: [f32; 2], floor: f32) -> DryVolume {
        let vec3 = |[x, y, z]: [f32; 3]| NativeVec3 { x, y, z };
        DryVolume::admit(&NativeOceanDryVolume {
            center: vec3(center),
            rotation: NativeQuat {
                x: 0.0,
                y: 0.0,
                z: 0.0,
                w: 1.0,
            },
            half_extents: vec3(half),
            ends: NativeVec2 {
                x: ends[0],
                y: ends[1],
            },
            floor,
        })
        .expect("a finite volume")
    }

    #[test]
    fn a_tapered_hold_is_as_wide_as_its_ends_and_floor_leave_it() {
        let hold = volume([0.0, 1.0, 0.0], [3.0, 1.0, 10.0], [0.5, 0.0], 0.4);
        // Amidships it is whole at the top and 0.4 of that at the floor.
        assert!(hold.holds([2.9, 1.99, 0.0]) && !hold.holds([3.1, 1.99, 0.0]));
        assert!(hold.holds([1.1, 0.01, 0.0]) && !hold.holds([1.4, 0.01, 0.0]));
        // Astern (-z) half its width is left, at the bow (+z) none.
        assert!(hold.holds([1.4, 1.99, -9.99]) && !hold.holds([1.6, 1.99, -9.99]));
        assert!(!hold.holds([0.1, 1.99, 9.99]) && !hold.holds([0.0, 1.0, 10.1]));
        assert!(!hold.holds([0.0, 2.01, 0.0]) && !hold.holds([0.0, -0.01, 0.0]));
    }

    #[test]
    fn a_space_follows_its_object_and_its_parents() {
        let half = std::f32::consts::FRAC_1_SQRT_2;
        let volumes = [volume([0.0; 3], [1.0, 1.0, 5.0], [1.0; 2], 1.0)];
        let space = DrySpace {
            frames: vec![
                // A quarter turn about y: the volume's z runs along the scene's x.
                Transform {
                    translation: [100.0, 0.0, 0.0],
                    rotation: [0.0, half, 0.0, half],
                    scale: [1.0; 3],
                },
                Transform {
                    translation: [0.0, 2.0, 0.0],
                    scale: [2.0; 3],
                    ..Transform::IDENTITY
                },
            ],
            volumes: &volumes,
        };
        assert!(space.holds([109.0, 2.0, 0.0]) && !space.holds([111.0, 2.0, 0.0]));
        assert!(space.holds([100.0, 3.9, 1.9]) && !space.holds([100.0, 2.0, 2.1]));
    }
}
