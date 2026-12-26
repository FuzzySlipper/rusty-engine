//! Boxes a product makes solid for sound alone, beside a scene's collision:
//! the leaf of a shut door that navigation closes as an area.

use std::collections::BTreeMap;

/// A box, turned about the vertical through its middle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TurnedBox {
    middle: [f64; 3],
    half: [f64; 3],
    /// Radians from +z towards +x, as a rotation about +y is.
    turn: f64,
    sin: f64,
    cos: f64,
}

impl TurnedBox {
    /// Between `min` and `max` before it is turned.
    pub fn new(min: [f64; 3], max: [f64; 3], turn: f64) -> Self {
        let (sin, cos) = turn.sin_cos();
        Self {
            middle: [0, 1, 2].map(|axis| (min[axis] + max[axis]) * 0.5),
            half: [0, 1, 2].map(|axis| (max[axis] - min[axis]) * 0.5),
            turn,
            sin,
            cos,
        }
    }

    fn moved(mut self, by: [f64; 3]) -> Self {
        for (at, by) in self.middle.iter_mut().zip(by) {
            *at += by;
        }
        self
    }

    /// The least box along the axes around it.
    pub fn bounds(&self) -> ([f64; 3], [f64; 3]) {
        let (sin, cos) = (self.sin.abs(), self.cos.abs());
        let reach = [
            self.half[0] * cos + self.half[2] * sin,
            self.half[1],
            self.half[0] * sin + self.half[2] * cos,
        ];
        (
            [0, 1, 2].map(|axis| self.middle[axis] - reach[axis]),
            [0, 1, 2].map(|axis| self.middle[axis] + reach[axis]),
        )
    }

    /// Whether the line from `from` along a unit `direction` for `length`
    /// metres goes through it.
    pub fn meets(&self, from: [f64; 3], direction: [f64; 3], length: f64) -> bool {
        self.span(from, direction, length).is_some()
    }

    /// The stretch in it of the line from `from` along a unit `direction`
    /// for `length` metres, as distances from `from`.
    pub(crate) fn span(
        &self,
        from: [f64; 3],
        direction: [f64; 3],
        length: f64,
    ) -> Option<(f64, f64)> {
        // Along its own sides.
        let own = |at: [f64; 3]| {
            [
                at[0] * self.cos - at[2] * self.sin,
                at[1],
                at[0] * self.sin + at[2] * self.cos,
            ]
        };
        let from = own([0, 1, 2].map(|axis| from[axis] - self.middle[axis]));
        let along = own(direction);
        let (mut enters, mut leaves) = (0.0_f64, length);
        for axis in 0..3 {
            if along[axis].abs() < 1.0e-12 {
                if from[axis].abs() > self.half[axis] {
                    return None;
                }
                continue;
            }
            let one = (-self.half[axis] - from[axis]) / along[axis];
            let other = (self.half[axis] - from[axis]) / along[axis];
            enters = enters.max(one.min(other));
            leaves = leaves.min(one.max(other));
        }
        (enters < leaves).then_some((enters, leaves))
    }
}

/// The boxes of one session, by the product's own numbers.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SoundSolids {
    /// Changes with them.
    revision: u64,
    boxes: BTreeMap<u64, TurnedBox>,
}

impl SoundSolids {
    /// None shut.
    pub const NONE: &'static Self = &Self {
        revision: 0,
        boxes: BTreeMap::new(),
    };

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn iter(&self) -> impl Iterator<Item = &TurnedBox> {
        self.boxes.values()
    }

    /// With the boxes `removed` names taken away and `set` put in; `None`
    /// when that changes nothing.
    pub fn changed(
        &self,
        set: impl IntoIterator<Item = (u64, TurnedBox)>,
        removed: &[u64],
    ) -> Option<Self> {
        let mut boxes = self.boxes.clone();
        for id in removed {
            boxes.remove(id);
        }
        boxes.extend(set);
        (boxes != self.boxes).then(|| Self {
            revision: self.revision + 1,
            boxes,
        })
    }

    /// Where `was` had other boxes than these: the bounds of each box that
    /// only one of the two has.
    pub(crate) fn differs<'a>(
        &'a self,
        was: &'a Self,
    ) -> impl Iterator<Item = ([f64; 3], [f64; 3])> + 'a {
        let only = |one: &'a Self, other: &'a Self| {
            (one.boxes.iter())
                .filter(|(id, solid)| other.boxes.get(id) != Some(solid))
                .map(|(_, solid)| solid.bounds())
        };
        only(was, self).chain(only(self, was))
    }

    /// Moved with the world's origin.
    pub fn moved(&self, by: [f64; 3]) -> Self {
        Self {
            revision: self.revision + 1,
            boxes: (self.boxes.iter())
                .map(|(id, solid)| (*id, solid.moved(by)))
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_in_a_box_as_it_is_turned() {
        // A leaf a metre wide along x and 10 cm thick, turned by a quarter.
        let turned = |turn| TurnedBox::new([-0.5, 0.0, -0.05], [0.5, 2.0, 0.05], turn);
        let along_z = |solid: TurnedBox, x: f64| solid.span([x, 1.0, -2.0], [0.0, 0.0, 1.0], 4.0);
        let near = |span: Option<(f64, f64)>, from: f64, to: f64| {
            span.is_some_and(|span| (span.0 - from).abs() < 1.0e-9 && (span.1 - to).abs() < 1.0e-9)
        };
        assert!(near(along_z(turned(0.0), 0.4), 1.95, 2.05));
        assert_eq!(along_z(turned(std::f64::consts::FRAC_PI_2), 0.4), None);
        assert!(near(
            along_z(turned(std::f64::consts::FRAC_PI_2), 0.0),
            1.5,
            2.5
        ));
        // Turned from +z towards +x, its end at +x goes to -z.
        let askew = turned(0.5);
        let end = [0.45 * 0.5_f64.cos(), -0.45 * 0.5_f64.sin()];
        let (enters, leaves) = along_z(askew, end[0]).unwrap();
        assert!(((enters + leaves) * 0.5 - 2.0 - end[1]).abs() < 1.0e-9);
        // Its height counts, and a line that starts or ends in it is in it.
        assert_eq!(
            turned(0.0).span([0.0, 2.1, -2.0], [0.0, 0.0, 1.0], 4.0),
            None
        );
        assert!(near(
            turned(0.0).span([0.0, 1.0, 0.0], [0.0, 0.0, 1.0], 0.02),
            0.0,
            0.02
        ));
        let (min, max) = askew.bounds();
        assert!(min[2] < end[1] && max[0] > end[0]);
    }

    #[test]
    fn only_what_a_change_moves_is_told() {
        let leaf = TurnedBox::new([0.0; 3], [1.0, 2.0, 0.1], 0.0);
        let told = |one: &SoundSolids, was: &SoundSolids| one.differs(was).collect::<Vec<_>>();
        let one = SoundSolids::NONE.changed([(7, leaf)], &[]).unwrap();
        assert_eq!(told(&one, SoundSolids::NONE), [leaf.bounds()]);
        assert!(one.changed([(7, leaf)], &[8]).is_none());
        let turned = TurnedBox::new([0.0; 3], [1.0, 2.0, 0.1], 1.0);
        let other = one.changed([(7, turned)], &[]).unwrap();
        assert_eq!(told(&other, &one), [leaf.bounds(), turned.bounds()]);
        let none = other.changed([], &[7]).unwrap();
        assert_eq!(told(&none, &other), [turned.bounds()]);
        assert_eq!(none.iter().count(), 0);
        assert!(none.revision() > one.revision());
    }
}
