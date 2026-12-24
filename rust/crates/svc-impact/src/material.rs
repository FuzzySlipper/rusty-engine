use serde::{Deserialize, Serialize};

use crate::recordings::{self, Recording};

/// Bands of [`ImpactMaterial::curve`], evenly spaced by octave from 60 Hz to
/// 16 kHz.
pub const CURVE_BANDS: usize = 20;
/// Bands of [`ImpactMaterial::decay`] over the same range.
pub const DECAY_BANDS: usize = 5;

/// Which recorded hits a material has: those in the folder of its name in
/// `recordings`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Recordings {
    Wood,
    Stone,
    Brick,
    Metal,
    Glass,
    Bone,
    Earth,
    /// None: only the hits a bank is given.
    Own,
}

impl Recordings {
    pub(crate) const fn hits(self) -> &'static [Recording] {
        match self {
            Self::Wood => recordings::WOOD,
            Self::Stone => recordings::STONE,
            Self::Brick => recordings::BRICK,
            Self::Metal => recordings::METAL,
            Self::Glass => recordings::GLASS,
            Self::Bone => recordings::BONE,
            Self::Earth => recordings::EARTH,
            Self::Own => &[],
        }
    }
}

/// How a material sounds: hits recorded of it, and notes and a body computed
/// for the size of the thing. The seven named ones are fitted to recordings of
/// real hits: `curve` and `decay` are the medians over them, one vote for each
/// recording.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ImpactMaterial {
    /// Kilograms per cubic metre: how heavy a thing is, where only its size is
    /// known, and the other way round.
    pub density: f32,
    /// The lowest note of a thing one metre across, in hertz. One of half the
    /// size sounds an octave higher.
    pub pitch: f32,
    /// How far apart its notes lie: each is about this many times the last.
    pub spread: f32,
    /// How long a 1 kHz note rings, to a thousandth of its level.
    pub ring_seconds: f32,
    /// How much sooner higher notes die: 0 not at all, 1 by half for each
    /// octave.
    pub ring_falloff: f32,
    /// How bright a blow at 1 m/s on it is, in hertz.
    pub hardness: f32,
    /// How many notes it has.
    pub modes: u32,
    /// How loud its notes are beside the dull body of the blow.
    pub tone: f32,
    /// The recorded hits in it.
    pub recordings: Recordings,
    /// How loud those are beside what is computed.
    pub recorded: f32,
    /// How loud its computed part is.
    pub computed: f32,
    /// How hollow the thing is: 0 solid, 1 a shell round air.
    pub hollow: f32,
    /// How much a heavy thing of it moves the ground.
    pub weight: f32,
    /// How much a hard blow breaks off, which goes on trickling after it.
    pub crumble: f32,
    /// How much higher all of it sounds than a thing of its size does.
    pub higher: f32,
    /// How much louder it is.
    pub volume: f32,
    /// The body's level by band, in decibels under the strongest.
    pub curve: [f32; CURVE_BANDS],
    /// How long the body rings by band, in seconds to a thousandth.
    pub decay: [f32; DECAY_BANDS],
}

impl ImpactMaterial {
    /// Wood: planks, crates, barrels.
    pub const WOOD: Self = Self {
        density: 650.0,
        pitch: 150.0,
        spread: 1.55,
        ring_seconds: 0.11,
        ring_falloff: 0.6,
        hardness: 1500.0,
        modes: 10,
        tone: 0.45,
        recordings: Recordings::Wood,
        recorded: 1.0,
        computed: 0.8,
        hollow: 0.0,
        weight: 0.7,
        crumble: 0.35,
        higher: 1.0,
        volume: 1.0,
        curve: [
            -20.0, -20.9, -20.9, -17.8, -9.3, -9.1, -2.4, -2.5, -2.8, -1.6, -0.4, 0.0, -5.7, -7.3,
            -14.0, -18.8, -22.4, -22.5, -22.7, -29.6,
        ],
        decay: [0.24, 0.256, 0.221, 0.15, 0.12],
    };

    /// Stone: blocks, slabs, pebbles.
    pub const STONE: Self = Self {
        density: 2600.0,
        pitch: 420.0,
        spread: 1.45,
        ring_seconds: 0.1,
        ring_falloff: 0.35,
        hardness: 3800.0,
        modes: 12,
        tone: 0.22,
        recordings: Recordings::Stone,
        recorded: 1.0,
        computed: 0.4,
        hollow: 0.0,
        weight: 0.8,
        crumble: 1.0,
        higher: 1.0,
        volume: 1.0,
        curve: [
            -13.2, -13.3, -13.3, -13.2, -8.9, -11.5, -4.4, -5.8, -2.9, -1.3, -0.5, 0.0, -3.4, -3.6,
            -9.9, -15.9, -18.9, -21.8, -24.2, -29.5,
        ],
        decay: [0.225, 0.151, 0.08, 0.11, 0.09],
    };

    /// Brick, tile and plaster.
    pub const BRICK: Self = Self {
        density: 1900.0,
        pitch: 330.0,
        spread: 1.4,
        ring_seconds: 0.06,
        ring_falloff: 0.4,
        hardness: 2800.0,
        modes: 12,
        tone: 0.22,
        recordings: Recordings::Brick,
        recorded: 1.0,
        computed: 0.4,
        hollow: 0.0,
        weight: 0.8,
        crumble: 1.0,
        higher: 1.0,
        volume: 1.0,
        curve: [
            -17.3, -13.1, -13.1, -10.9, -6.1, -9.9, -6.7, -5.0, -1.8, -2.3, 0.0, -1.2, -7.6, -8.4,
            -6.9, -13.9, -15.4, -13.9, -17.0, -20.1,
        ],
        decay: [0.184, 0.09, 0.067, 0.113, 0.102],
    };

    /// Metal: plates, pipes, drums.
    pub const METAL: Self = Self {
        density: 2700.0,
        pitch: 210.0,
        spread: 1.3,
        ring_seconds: 1.3,
        ring_falloff: 0.45,
        hardness: 6000.0,
        modes: 22,
        tone: 0.9,
        recordings: Recordings::Metal,
        recorded: 1.0,
        computed: 0.8,
        hollow: 0.0,
        weight: 0.4,
        crumble: 0.1,
        higher: 1.0,
        volume: 1.0,
        curve: [
            -13.8, -3.3, -3.3, -2.4, -3.8, -4.0, -1.5, -4.6, -4.4, 0.0, -3.2, -7.0, -5.8, -2.4,
            -1.9, -7.7, -11.9, -12.5, -17.1, -22.0,
        ],
        decay: [0.39, 0.479, 0.51, 0.39, 0.285],
    };

    /// Glass: panes, bottles, shards.
    pub const GLASS: Self = Self {
        density: 2500.0,
        pitch: 460.0,
        spread: 1.42,
        ring_seconds: 0.45,
        ring_falloff: 0.3,
        hardness: 9000.0,
        modes: 14,
        tone: 0.7,
        recordings: Recordings::Glass,
        recorded: 1.0,
        computed: 0.8,
        hollow: 0.0,
        weight: 0.15,
        crumble: 1.2,
        higher: 1.0,
        volume: 1.0,
        curve: [
            -16.9, -21.2, -21.2, -18.8, -14.2, -19.4, -10.7, -12.0, -9.5, -12.0, -7.2, -5.8, -4.6,
            -5.8, -2.5, -0.7, -2.3, 0.0, -2.4, -5.7,
        ],
        decay: [0.325, 0.359, 0.372, 0.285, 0.255],
    };

    /// Bone, horn and antler.
    pub const BONE: Self = Self {
        density: 1800.0,
        pitch: 230.0,
        spread: 1.6,
        ring_seconds: 0.05,
        ring_falloff: 0.5,
        hardness: 3000.0,
        modes: 8,
        tone: 0.45,
        recordings: Recordings::Bone,
        recorded: 1.0,
        computed: 0.8,
        hollow: 0.0,
        weight: 0.3,
        crumble: 0.4,
        higher: 1.0,
        volume: 1.0,
        curve: [
            -14.4, -14.6, -14.6, -16.8, -13.9, -16.0, -14.3, -15.9, -14.4, -15.5, -11.7, -5.6,
            -4.6, -3.3, -2.0, 0.0, -0.8, -3.1, -9.3, -14.7,
        ],
        decay: [0.283, 0.296, 0.169, 0.127, 0.157],
    };

    /// Earth, sand and mud: no ring, a dull weight.
    pub const EARTH: Self = Self {
        density: 1500.0,
        pitch: 60.0,
        spread: 1.5,
        ring_seconds: 0.05,
        ring_falloff: 0.8,
        hardness: 350.0,
        modes: 4,
        tone: 0.22,
        recordings: Recordings::Earth,
        recorded: 1.0,
        computed: 0.4,
        hollow: 0.0,
        weight: 1.3,
        crumble: 1.3,
        higher: 1.0,
        volume: 1.0,
        curve: [
            -5.0, 0.0, 0.0, -3.8, -1.6, -7.1, -5.0, -8.5, -4.7, -6.8, -9.0, -5.7, -8.7, -11.8,
            -9.4, -11.1, -14.3, -14.1, -16.5, -17.3,
        ],
        decay: [0.18, 0.117, 0.116, 0.097, 0.124],
    };
}
