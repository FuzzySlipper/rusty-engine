//! The palette: what every cell byte is, shared by both renderers and the
//! smooth reference. Colours are linear unless a name says otherwise.

use crate::paint::Pattern;

/// A power no shot has: hull and floor survive everything.
pub const UNBREAKABLE: u8 = u8::MAX;

pub const CONCRETE: u8 = 1;
pub const AGGREGATE: u8 = 2;
pub const IRON: u8 = 3;
pub const PAINT: u8 = 4;
pub const INSULATION: u8 = 5;
pub const HULL: u8 = 6;
pub const RIB: u8 = 7;
pub const FLOOR: u8 = 8;
pub const CEILING: u8 = 9;
pub const LIGHT: u8 = 10;
pub const STRIPE: u8 = 11;
pub const DOOR: u8 = 12;
pub const DOOR_CORE: u8 = 13;
pub const HINGE: u8 = 14;
pub const HAZARD: u8 = 15;
pub const AMBER: u8 = 16;
pub const PANEL: u8 = 17;
pub const CHARRED: u8 = 18;
pub const SOOTED_CONCRETE: u8 = 19;
pub const SINGED_STEEL: u8 = 20;
pub const EMBER: u8 = 21;

/// One palette entry. Its id is its place in [`MATERIALS`], from 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Material {
    pub name: &'static str,
    /// The base colour's picture, tiled over the faces (`paint.rs`).
    pub pattern: Pattern,
    pub roughness: f32,
    pub metalness: f32,
    /// Light it gives off: linear colour times intensity.
    pub emission: [f32; 3],
    /// The weakest shot power that removes a cell of it.
    pub resistance: u8,
    /// What a cell of it becomes at the rim of a hit: itself where heat does
    /// not show. Appearance alone; support, mass and resistance stay.
    pub scorched: u8,
}

const fn matte(name: &'static str, pattern: Pattern, resistance: u8, scorched: u8) -> Material {
    Material {
        name,
        pattern,
        roughness: 0.85,
        metalness: 0.0,
        emission: [0.0; 3],
        resistance,
        scorched,
    }
}

const fn metal(
    name: &'static str,
    pattern: Pattern,
    roughness: f32,
    resistance: u8,
    scorched: u8,
) -> Material {
    Material {
        name,
        pattern,
        roughness,
        metalness: 0.55,
        emission: [0.0; 3],
        resistance,
        scorched,
    }
}

const fn glowing(mut material: Material, emission: [f32; 3]) -> Material {
    material.emission = emission;
    material
}

/// The palette in id order; byte 0 is air. Skins char black at a hit's rim
/// and what is inside keeps its own pale or ochre colour, so a hole reads as
/// a dark ring about a bright exposed interior.
pub const MATERIALS: [Material; 21] = [
    matte("concrete", Pattern::Concrete, 1, SOOTED_CONCRETE),
    matte("aggregate", Pattern::Aggregate, 1, AGGREGATE),
    metal("iron core", Pattern::Iron, 0.6, 3, EMBER),
    matte("olive panel", Pattern::Bay, 1, CHARRED),
    matte("insulation", Pattern::Insulation, 1, INSULATION),
    metal("hull", Pattern::Hull, 0.55, UNBREAKABLE, HULL),
    metal("rib", Pattern::Rib, 0.5, 3, RIB),
    Material {
        roughness: 0.42,
        ..matte("cobalt floor", Pattern::Floor, UNBREAKABLE, FLOOR)
    },
    matte("ceiling", Pattern::Ceiling, 2, CHARRED),
    glowing(
        matte("warm light", Pattern::Lamp, 1, LIGHT),
        [5.0, 3.1, 1.5],
    ),
    matte("striped cover", Pattern::Stripe, 1, CHARRED),
    metal("door steel", Pattern::Door, 0.6, 3, SINGED_STEEL),
    metal("door core", Pattern::Bright, 0.35, 3, DOOR_CORE),
    metal("hinge", Pattern::Rib, 0.4, 3, SINGED_STEEL),
    matte("hazard border", Pattern::Hazard, 3, CHARRED),
    glowing(
        matte("amber lamp", Pattern::Lamp, 1, AMBER),
        [6.0, 2.2, 0.25],
    ),
    matte("service panel", Pattern::Panel, 2, CHARRED),
    matte("charred skin", Pattern::Charred, 1, CHARRED),
    matte("sooted concrete", Pattern::Sooted, 1, SOOTED_CONCRETE),
    metal("singed steel", Pattern::Singed, 0.65, 3, SINGED_STEEL),
    glowing(
        metal("ember iron", Pattern::Iron, 0.6, 3, EMBER),
        [0.24, 0.055, 0.003],
    ),
];

/// The palette entry of a solid cell's byte.
pub fn material(id: u8) -> &'static Material {
    &MATERIALS[id as usize - 1]
}

/// Every id with its entry.
pub fn palette() -> impl Iterator<Item = (u8, &'static Material)> {
    (1..).zip(&MATERIALS)
}
