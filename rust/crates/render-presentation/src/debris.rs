//! Debris: the voxels an edit took out, flying off as the cubes they were.
//! It is presentation alone, sent once and kept nowhere: the renderer moves,
//! draws and forgets it. What it bounces off is sent beside it, as bricks of
//! which cells are solid ([`DebrisGround`]), for the reach it has at the time.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// Cells along each edge of a brick of [`DebrisGround`].
pub const DEBRIS_BRICK_EDGE: u32 = 16;
/// The words of a brick that holds both solid cells and open ones: a bit a
/// cell, x fastest, then y, then z.
pub const DEBRIS_BRICK_WORDS: usize = 128;

/// Where the grid stands whose cells are meant: the place of the low corner
/// of its cell 0, and its turn (x, y, z, w).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DebrisPose {
    pub position: [f32; 3],
    pub rotation: [f32; 4],
}

/// What cubes of one voxel value look like and are made of.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DebrisLook {
    /// The renderer materials of its faces, toward +x, -x, +y, -y, +z, -z.
    pub materials: [Arc<str>; 6],
    /// Quarter turns of the voxel about the vertical.
    pub turns: u8,
    /// Where the throw's cell 0 is on the materials' pictures, in their cells.
    pub tile_origin: [f32; 3],
    /// How much of its speed a cube keeps in a bounce, and loses along what
    /// it touches: 0 to 1.
    pub restitution: f32,
    pub friction: f32,
}

/// A cube of a throw.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DebrisPiece {
    /// The voxel it was.
    pub cell: [i16; 3],
    /// Which of the throw's looks it has.
    pub look: u16,
    /// How it flies off, in metres per second in the world.
    pub velocity: [f32; 3],
    /// One of the voxel's eight half cubes, a bit an axis; none for all of it.
    pub half: Option<u8>,
}

/// A [`DebrisPiece`] as it is sent: two bytes for each of its cell's x, y and
/// z, its look, its velocity in [`VELOCITY_STEPS`]ths, and its half cube,
/// lowest first.
pub type PackedDebrisPiece = [u32; 4];

const VELOCITY_STEPS: f32 = 128.0;
const HALF: u16 = 8;

impl DebrisPiece {
    pub fn pack(self) -> PackedDebrisPiece {
        let pair = |low: u16, high: u16| u32::from(low) | u32::from(high) << 16;
        let [x, y, z] = self.cell.map(|cell| cell as u16);
        let [a, b, c] = self
            .velocity
            .map(|speed| (speed * VELOCITY_STEPS).round() as i16 as u16);
        let half = self.half.map_or(0, |half| HALF | u16::from(half & 7));
        [pair(x, y), pair(z, self.look), pair(a, b), pair(c, half)]
    }

    pub fn unpack(words: PackedDebrisPiece) -> Self {
        let [[x, y], [z, look], [a, b], [c, half]] =
            words.map(|word| [word as u16, (word >> 16) as u16]);
        Self {
            cell: [x, y, z].map(|cell| cell as i16),
            look,
            velocity: [a, b, c].map(|speed| f32::from(speed as i16) / VELOCITY_STEPS),
            half: (half & HALF != 0).then_some((half & 7) as u8),
        }
    }
}

/// Cubes that fly off together: those an edit took out of one grid.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DebrisThrow {
    /// Another for each throw.
    pub throw: u64,
    /// Where the grid stood when they broke out of it.
    pub pose: DebrisPose,
    pub cell_size: f32,
    pub seed: u32,
    /// How each turns, about its own middle, in radians per second: all of
    /// them alike, and each its own way at up to so much.
    pub spin: [f32; 3],
    pub tumble: f32,
    pub gravity: [f32; 3],
    /// The shortest and the longest any is there.
    pub seconds: [f32; 2],
    pub looks: Vec<DebrisLook>,
    /// Those of a look one after the other, look by look.
    #[serde(with = "render_model::packed")]
    pub pieces: Vec<PackedDebrisPiece>,
}

impl DebrisThrow {
    /// A number from 0 to 1, the same for the same three.
    pub fn random(&self, piece: u32, nth: u32) -> f32 {
        let mut word = self
            .seed
            .wrapping_add(piece.wrapping_mul(747_796_405))
            .wrapping_add(nth.wrapping_mul(2_891_336_453));
        word ^= word >> 16;
        word = word.wrapping_mul(0x7feb_352d);
        word ^= word >> 15;
        word = word.wrapping_mul(0x846c_a68b);
        word ^= word >> 16;
        (word >> 8) as f32 / (1 << 24) as f32
    }

    /// How long one of `pieces` is there.
    pub fn seconds_of(&self, piece: u32) -> f32 {
        let [least, most] = self.seconds;
        least + (most - least) * self.random(piece, 0)
    }

    /// How long one is there yet that is there for `seconds` in all and is
    /// told to go ([`DebrisProjectionOp::Hurry`]), at most: `debris.wgsl` has
    /// the same.
    pub fn goes_in(seconds: f32) -> f32 {
        (seconds * 0.25).min(0.6)
    }
}

/// Which cells of a grid are solid, in the bricks given: added to those the
/// renderer has of it, or in their place.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DebrisGround {
    pub grid: u64,
    pub pose: DebrisPose,
    pub cell_size: f32,
    /// Each one's place in the grid, in bricks as `i32`s, and what is in it:
    /// [`Self::OPEN`], [`Self::SOLID`], or [`Self::CELLS`], and then its
    /// [`DEBRIS_BRICK_WORDS`] are the next of `cells`.
    #[serde(with = "render_model::packed")]
    pub bricks: Vec<[u32; 4]>,
    #[serde(with = "render_model::packed")]
    pub cells: Vec<u32>,
}

impl DebrisGround {
    pub const OPEN: u32 = 0;
    pub const SOLID: u32 = 1;
    pub const CELLS: u32 = 2;
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum DebrisProjectionOp {
    Throw(DebrisThrow),
    Ground(DebrisGround),
    /// The grid is gone, or no debris is near it any more.
    DropGround {
        grid: u64,
    },
    /// These of a throw's pieces go now, before their time: something new
    /// needs their room.
    Hurry {
        throw: u64,
        #[serde(with = "render_model::packed")]
        pieces: Vec<u32>,
    },
    /// Every place in the world is `offset` further on: debris and the grids
    /// it bounces off move with it.
    Shift {
        offset: [f32; 3],
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_piece_is_sent_in_sixteen_bytes() {
        for half in [None, Some(0), Some(7)] {
            let piece = DebrisPiece {
                cell: [-3, 700, -32768],
                look: 65535,
                velocity: [-12.5, 0.0078125, 200.0],
                half,
            };
            assert_eq!(DebrisPiece::unpack(piece.pack()), piece);
        }
    }
}
