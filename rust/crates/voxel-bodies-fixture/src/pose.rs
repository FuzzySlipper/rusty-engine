use serde::{Deserialize, Serialize};

/// Where a body's grid stands: its minimum corner in world metres and its
/// turn about that corner, a unit quaternion x, y, z, w.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pose {
    pub translation: [f64; 3],
    pub rotation: [f64; 4],
}

impl Pose {
    pub const fn at(translation: [f64; 3]) -> Self {
        Self {
            translation,
            rotation: [0.0, 0.0, 0.0, 1.0],
        }
    }

    /// A box of `half` extents whose centre is at `centre`, turned by
    /// `radians` about the unit `axis` through it.
    pub fn about_centre(centre: [f64; 3], half: [f64; 3], axis: [f64; 3], radians: f64) -> Self {
        Self::centred(centre, half, turned([0.0, 0.0, 0.0, 1.0], axis, radians))
    }

    /// The same with its turn as a quaternion.
    pub fn centred(centre: [f64; 3], half: [f64; 3], rotation: [f64; 4]) -> Self {
        let corner = rotate(rotation, half);
        Self {
            translation: std::array::from_fn(|axis| centre[axis] - corner[axis]),
            rotation,
        }
    }

    /// A local point in the world.
    pub fn point(&self, local: [f64; 3]) -> [f64; 3] {
        let turned = rotate(self.rotation, local);
        std::array::from_fn(|axis| turned[axis] + self.translation[axis])
    }

    /// A world point in the body.
    pub fn local(&self, world: [f64; 3]) -> [f64; 3] {
        self.local_direction(std::array::from_fn(|axis| {
            world[axis] - self.translation[axis]
        }))
    }

    /// A world direction in the body.
    pub fn local_direction(&self, world: [f64; 3]) -> [f64; 3] {
        let [x, y, z, w] = self.rotation;
        rotate([-x, -y, -z, w], world)
    }
}

impl Default for Pose {
    fn default() -> Self {
        Self::at([0.0; 3])
    }
}

/// `from` turned a further `radians` about the world's unit `axis`.
pub(crate) fn turned(from: [f64; 4], axis: [f64; 3], radians: f64) -> [f64; 4] {
    let (sine, w) = (radians * 0.5).sin_cos();
    let a = axis.map(|part| part * sine);
    let (b, v) = ([from[0], from[1], from[2]], from[3]);
    let across = cross(a, b);
    let dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    [
        w * b[0] + v * a[0] + across[0],
        w * b[1] + v * a[1] + across[1],
        w * b[2] + v * a[2] + across[2],
        w * v - dot,
    ]
}

pub(crate) fn rotate([x, y, z, w]: [f64; 4], v: [f64; 3]) -> [f64; 3] {
    let axis = [x, y, z];
    let twice = cross(axis, v).map(|part| part * 2.0);
    let again = cross(axis, twice);
    std::array::from_fn(|i| v[i] + w * twice[i] + again[i])
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
