//! A cube object's file: a table, a vase or a lamp of small cubes, drawn as a
//! `voxel_model` in the Voxel Lab and packed by `rusty asset cube-objects`
//! ([`pack`]). The packed file is what a product ships and a game opens. It is
//! trusted: all checks are the packing tool's.
//!
//! Axes are the Engine's: x east, y up, z south. The object's origin is its
//! foot, where a game puts it, and lengths are in cells but where metres are
//! said.

mod source;

use serde::{Deserialize, Serialize};

pub use source::{pack, PackedModel};

/// How a packed file's name ends.
pub const CUBE_OBJECT_EXTENSION: &str = ".cubeobject";

/// What an object's origin lies on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stands {
    #[default]
    Floor,
    /// The wall is to the north of the origin.
    Wall,
    Ceiling,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CubeObject {
    pub id: String,
    /// Metres across a cell.
    pub cell_size: f64,
    pub stands: Stands,
    /// What its cells are made of, by the names the game knows.
    pub surfaces: Vec<String>,
    pub looks: Vec<CellLook>,
    /// The glued parts with a glue weaker than what they are made of, by their
    /// numbers from 1 ([`CellLook::part`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub glues: Vec<f32>,
    /// All that hangs together is one body. The one that holds the others
    /// comes first.
    pub bodies: Vec<ObjectBody>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lamps: Vec<ObjectLamp>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pictures: Vec<ObjectPicture>,
}

/// What a cell may be.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CellLook {
    /// Of [`CubeObject::surfaces`].
    pub surface: u16,
    /// Quarter turns, clockwise from above, and a variant, as a voxel's state
    /// has them.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub state: u16,
    /// Of [`CubeObject::glues`], from 1; 0 for what is of one piece.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub part: u16,
    /// It holds the object to what that stands on.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub held: bool,
    /// The variant its author gave a cell that has one of its own for its
    /// picture: what its other sides look like.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub plain: u16,
}

fn is_zero(value: &u16) -> bool {
    *value == 0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ObjectBody {
    /// The part it is, or nothing for what is glued together.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub part: String,
    pub size: [u32; 3],
    /// Its first cell, from the object's origin.
    pub corner: [i32; 3],
    /// Runs of equal cells, x fastest, then y, then z: how many, and of which
    /// look, from 1, or 0 for none.
    pub runs: Vec<[u32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hinge: Option<ObjectHinge>,
}

impl ObjectBody {
    /// The look of every cell, from 1, or 0 for none.
    pub fn cells(&self) -> impl Iterator<Item = u32> + '_ {
        let runs = self.runs.iter();
        runs.flat_map(|&[count, look]| std::iter::repeat_n(look, count as usize))
    }
}

/// What a door or a lid turns on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ObjectHinge {
    /// The body it hangs on.
    pub on: u32,
    /// A point of the axis, from the object's origin.
    pub pivot: [f32; 3],
    /// Unit length.
    pub axis: [f32; 3],
    /// Degrees from how it is drawn, by the right hand about the axis: about
    /// `up` it goes round against the clock seen from above, and about `east`
    /// what is on top goes south.
    pub from: f32,
    pub to: f32,
    /// What resists its turning, in newton metre seconds a radian.
    pub drag: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ObjectLamp {
    pub name: String,
    /// The body it is on.
    pub body: u32,
    /// Where it shines from, from the object's origin.
    pub at: [f32; 3],
    /// Linear.
    pub color: [f32; 3],
    pub candela: f32,
    /// Metres.
    pub reach: f32,
    /// Unit length; all round for a lamp without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aim: Option<[f32; 3]>,
    /// Degrees across the cone of a lamp with an aim.
    #[serde(default)]
    pub angle: f32,
    /// The looks that shine, from 1: it is out once half of these cells have
    /// gone.
    pub looks: Vec<u32>,
    /// What a look turns to when it is out, both from 1.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spent: Vec<[u32; 2]>,
}

/// A side of an object as it is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    North,
    East,
    South,
    West,
    Top,
    Under,
}

/// One picture over a side of some of its cells.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ObjectPicture {
    pub name: String,
    /// The picture it has where a game names no other.
    pub shows: String,
    pub side: Side,
    /// The box it covers, seen from that side: its first cell and the one past
    /// its last, from the object's origin.
    pub from: [i32; 3],
    pub to: [i32; 3],
    /// On the top or under it: the quarter turns of a cell that shows it the
    /// right way round. One that stands half a turn from that, for a picture
    /// on its other side, shows it from its far corner.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn: Option<u16>,
    /// The looks of its cells, from 1. No other cell has one of them.
    pub looks: Vec<u32>,
}

/// Read a packed file.
pub fn read(bytes: &[u8]) -> Result<CubeObject, String> {
    let reader = &mut serde_json::Deserializer::from_slice(bytes);
    serde_path_to_error::deserialize(reader).map_err(|error| {
        format!("this is no cube object of this Engine's `rusty asset cube-objects`: {error}")
    })
}
