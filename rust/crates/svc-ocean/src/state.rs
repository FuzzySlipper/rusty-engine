//! A sea and what its conditions are doing.

use crate::{Sea, SeaConditions};

/// How many conditions one change may start from. A change made while another
/// runs starts from the mixture of the moment, and each adds one.
pub const MIXED: usize = 4;

/// A sea at any time: its identity, the conditions it is coming from and the
/// ones it is going to. Every wave's amplitude, the level and the chop go
/// from the weighted mixture `from` to `to` along [`SeaState::blend`].
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SeaState {
    pub sea: Sea,
    /// Weights add to 1. Empty while no change was made: the sea is `to`.
    pub from: Vec<(SeaConditions, f64)>,
    pub to: SeaConditions,
    /// Sea time the change starts at, and the seconds it takes.
    pub start: f64,
    pub duration: f64,
}

impl SeaState {
    pub fn new(sea: Sea, conditions: SeaConditions) -> Self {
        Self {
            sea,
            from: Vec::new(),
            to: conditions,
            start: 0.0,
            duration: 0.0,
        }
    }

    /// Starts moving to `to` at sea time `at`, over `duration` seconds, and
    /// says whether it did. While [`MIXED`] conditions and the one gone to
    /// all show in the sea, none can be left out without a jump, so another
    /// change is not taken: it can be from [`SeaState::ends`] on. One of no
    /// duration always is.
    #[must_use]
    pub fn change(&mut self, to: SeaConditions, at: f64, duration: f64) -> bool {
        let mut from = Vec::new();
        if duration > 0.0 {
            let settled = self.blend(at);
            from.extend(
                (self.from.iter())
                    .map(|&(conditions, weight)| (conditions, weight * (1.0 - settled)))
                    .chain([(self.to, settled)])
                    .filter(|&(_, weight)| weight > 0.0),
            );
            if from.len() > MIXED {
                return false;
            }
        }
        *self = Self {
            sea: self.sea,
            from,
            to,
            start: at,
            duration: duration.max(0.0),
        };
        true
    }

    /// Whether this is what `earlier` becomes by a change at
    /// [`SeaState::start`]: until then the sea is `earlier`.
    pub fn continues(&self, earlier: &Self) -> bool {
        let mut next = earlier.clone();
        next.change(self.to, self.start, self.duration) && next == *self
    }

    /// Whether its change has begun at sea time `t`. With nothing to come
    /// from it always has.
    pub fn begun(&self, t: f64) -> bool {
        self.from.is_empty() || t >= self.start
    }

    /// The sea time its change ends at.
    pub fn ends(&self) -> f64 {
        self.start + self.duration
    }

    /// How far the change has come at sea time `t`: 0 is `from`, 1 is `to`,
    /// eased at both ends.
    pub fn blend(&self, t: f64) -> f64 {
        if self.from.is_empty() || t >= self.ends() {
            return 1.0;
        }
        let u = ((t - self.start) / self.duration).max(0.0);
        u * u * (3.0 - 2.0 * u)
    }

    /// The mean surface's height above the anchor at `t`.
    pub fn level(&self, t: f64) -> f64 {
        self.mixed(t, |conditions| conditions.level)
    }

    /// The chop at `t`.
    pub fn chop(&self, t: f64) -> f64 {
        self.mixed(t, |conditions| conditions.chop)
    }

    fn mixed(&self, t: f64, value: impl Fn(&SeaConditions) -> f64) -> f64 {
        let blend = self.blend(t);
        let from: f64 = self
            .from
            .iter()
            .map(|(conditions, weight)| weight * value(conditions))
            .sum();
        (1.0 - blend) * from + blend * value(&self.to)
    }
}
