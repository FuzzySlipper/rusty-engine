//! What burning things are made of, and what heat does at their skin.

/// The outside's temperature that warmth is counted from, in degrees Celsius.
pub const AMBIENT: f32 = 15.0;
/// Warmth at which water boils away.
pub(crate) const BOILS: f32 = 100.0 - AMBIENT;
/// Joules that take a kilogram of water away.
pub(crate) const EVAPORATION: f32 = 2.6e6;

const KELVIN: f32 = 273.15 + AMBIENT;
/// Watts per square metre and kelvin to the fourth, for a sooty surface.
const RADIATION: f32 = 0.9 * 5.67e-8;
/// What a cell is once it has burnt out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Remains {
    /// Nothing: what it held up is loose, what it closed off is open.
    #[default]
    Air,
    /// Itself, and it never burns again.
    Same,
    Kind(u8),
}

/// How a kind of cell, or of cover laid on cells, burns. Areas are of one face
/// of a cell.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Matter {
    /// Warmth over the outside at which it catches, in kelvin.
    pub ignites: f32,
    /// Joules that warm a square metre of its skin by a kelvin.
    pub skin: f32,
    /// Watts a square metre loses to the air by for each kelvin: 10 off
    /// something solid, several times that off blades and leaves.
    pub sheds: f32,
    /// Watts a square metre gives in full fire.
    pub power: f32,
    /// Seconds it burns, in full fire.
    pub seconds: f32,
    /// Seconds from catching to nearly full fire.
    pub grows: f32,
    /// What its own flames give back to it, as a share of what it loses at the
    /// warmth it catches at. Below about two thirds it goes out alone.
    pub sustains: f32,
    /// Metres a second it eats its way sideways to cells of what burns too,
    /// with no wind and no flame over them: a front that is finer than a cell.
    pub creeps: f32,
    /// Grams of smoke in a joule.
    pub smoke: f32,
    /// The most water it holds, in kilograms a square metre.
    pub holds: f32,
    /// The kind it turns to half burnt, and goes on burning as.
    pub chars: Option<u8>,
    pub remains: Remains,
    /// It does not burn: as warm as it would catch at, it cracks, and falls out
    /// in pieces.
    pub breaks: bool,
}

/// The air by a surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Air {
    /// Kelvin over the outside.
    pub warmth: f32,
    /// Grams of smoke in a cubic metre.
    pub smoke: f32,
    /// How well a fire burns in it: 1 in fresh air, 0 where it goes out.
    pub fresh: f32,
    /// Metres a second.
    pub wind: [f32; 3],
}

impl Air {
    pub const OUTSIDE: Self = Self {
        warmth: 0.0,
        smoke: 0.0,
        fresh: 1.0,
        wind: [0.0; 3],
    };

    /// Watts a square metre as warm as `skin` gets from this air and what lies
    /// behind it, and how much less for each kelvin it is warmer.
    pub(crate) fn warms(&self, skin: f32, sheds: f32) -> [f32; 2] {
        let fourth = |warmth: f32| (KELVIN + warmth).max(0.0).powi(4);
        // Clear air lets the walls behind it be seen; smoke shines itself.
        let shines = (0.1 + 0.6 * self.smoke).min(1.0);
        let seen = shines * fourth(self.warmth) + (1.0 - shines) * fourth(0.0);
        let watts = sheds * (self.warmth - skin) + RADIATION * (seen - fourth(skin));
        let slope = sheds + 4.0 * RADIATION * (KELVIN + skin).max(0.0).powi(3);
        [watts, slope]
    }
}

impl Matter {
    /// Watts a square metre its own fire keeps it warm with.
    pub(crate) fn feeds(&self) -> f32 {
        -self.sustains * Air::OUTSIDE.warms(self.ignites, self.sheds)[0]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plate in the open loses some 10 kW a square metre at 345 °C, which is
    /// why wood needs about that to catch.
    #[test]
    fn a_hot_surface_loses_what_the_books_say() {
        let [watts, _] = Air::OUTSIDE.warms(330.0, 10.0);
        assert!((-10_800.0..-9_800.0).contains(&watts), "{watts}");
        let hot = Air {
            warmth: 600.0,
            smoke: 2.0,
            ..Air::OUTSIDE
        };
        // The layer under the ceiling of a room about to flash over.
        let [watts, _] = hot.warms(20.0, 10.0);
        assert!((25_000.0..45_000.0).contains(&watts), "{watts}");
    }
}
