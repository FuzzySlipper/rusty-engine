//! A sea and what its conditions are doing.

use crate::{Sea, SeaConditions};

/// How many conditions one change may start from. A change made while another
/// runs starts from the mixture of the moment.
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

    /// Starts moving to `to` at sea time `at`, over `duration` seconds.
    pub fn change(&mut self, to: SeaConditions, at: f64, duration: f64) {
        let settled = self.blend(at);
        let mut from = std::mem::take(&mut self.from);
        for (_, weight) in &mut from {
            *weight *= 1.0 - settled;
        }
        from.push((self.to, settled));
        from.retain(|(_, weight)| *weight > 0.0);
        // Folding the lightest two together moves the sea by at most the
        // lighter one's weight, which is small when changes come this fast.
        while from.len() > MIXED {
            from.sort_by(|a, b| b.1.total_cmp(&a.1));
            let (_, light) = from.pop().unwrap_or((to, 0.0));
            if let Some(last) = from.last_mut() {
                last.1 += light;
            }
        }
        if duration > 0.0 {
            self.from = from;
        }
        self.to = to;
        self.start = at;
        self.duration = duration.max(0.0);
    }

    /// How far the change has come at sea time `t`: 0 is `from`, 1 is `to`,
    /// eased at both ends.
    pub fn blend(&self, t: f64) -> f64 {
        if self.from.is_empty() || self.duration <= 0.0 {
            return 1.0;
        }
        let u = ((t - self.start) / self.duration).clamp(0.0, 1.0);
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
