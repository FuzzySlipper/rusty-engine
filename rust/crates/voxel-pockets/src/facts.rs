use std::mem::{size_of, size_of_val};

use crate::{shared::Shared, AIR, MAX_SIDE};

/// A pocket or a part of one coarse cell: which it is follows from where the
/// node is named. Its index holds until its cell is next edited.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Node {
    /// The coarse cell, x fastest, then y, then z.
    pub cell: u32,
    pub index: u16,
}

/// Air connected by whole voxel faces inside one cell, up to where it narrows:
/// the two sides of a small hole are two pockets.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pocket {
    /// Its volume in fine voxels.
    pub voxels: u32,
    /// Its voxels in each layer of the cell, from the floor up.
    pub by_layer: [u16; MAX_SIDE],
    /// The middle of its voxels, in fine voxels from the space's corner.
    pub middle: [f32; 3],
}

/// Solid of one material, connected by whole voxel faces inside one cell.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Part {
    pub material: u8,
    pub voxels: u32,
    /// The middle of its voxels, in fine voxels from the space's corner.
    pub middle: [f32; 3],
}

/// Where the air of a cell is parted beyond where solid parts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Parting {
    /// Nowhere: all the air connected inside a cell is one pocket, however
    /// narrow the way. A small hole in a wall that stands inside a cell is
    /// then as wide as the cell.
    Joined,
    /// At a plane across the cell that is open for much less than what lies
    /// on both sides of it. Both sides of a wall that runs askew are still
    /// one pocket once there is a hole in it.
    Planes,
    /// Where it is narrower than on both sides, whichever way the wall runs,
    /// and then by planes: a doorway is no narrower than the space beside a
    /// wall in the middle of a cell.
    #[default]
    Rooms,
}

/// Where a pocket meets another across a plane: a pocket of the next cell, or
/// one of the same cell where the air between them narrows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Opening {
    /// The axis it is crossed along; 1 is up.
    pub axis: u8,
    /// Where the plane is along the axis, in fine voxels from the space's
    /// corner; the middle of its faces where it runs askew inside a cell.
    pub plane: f32,
    /// The pocket on its low side, none beyond the space's edge.
    pub low: Option<Node>,
    pub high: Option<Node>,
    /// The fine faces it is made of.
    pub faces: u32,
    /// Its area, a fine face being 1. Two pockets of one cell that meet askew
    /// have an opening along each axis the way between them leans to, and
    /// these share the area across it, which is less than their faces.
    pub area: f32,
    /// For a side face, its fine faces in each layer of the cell, from the
    /// floor up. For a floor or a ceiling, nothing.
    pub by_layer: [u16; MAX_SIDE],
}

/// Where a part touches a pocket or another part, in one cell or across the
/// face between two.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Contact {
    pub part: Node,
    /// The pocket it touches, or the other part.
    pub other: Node,
    pub other_is_part: bool,
    /// The area they share, in fine faces.
    pub faces: u32,
    /// How far heat goes from the shared faces to the middle of `part`, along
    /// their normals and on average, in fine voxels: half the thickness of a
    /// plate.
    pub part_depth: f32,
    /// The same into `other` when it is a part; 0 into a pocket.
    pub other_depth: f32,
}

/// Fine voxels an old node and a new one share, or that one has no more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moved {
    /// None for voxels that were not of this kind before.
    pub from: Option<Node>,
    /// None for voxels that are not of this kind any more.
    pub to: Option<Node>,
    pub voxels: u32,
}

/// What an edit did to the pockets and parts of the cells that are not what
/// they were. Every voxel of an old pocket of such a cell is counted once, and
/// every voxel of a new one; the same for parts. Node indices are the old ones in `from`
/// and the new ones in `to`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Change {
    /// Those cells, in order.
    pub cells: Vec<u32>,
    pub pockets: Vec<Moved>,
    pub parts: Vec<Moved>,
}

/// One coarse cell as read.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Cell {
    pub pockets: Vec<Pocket>,
    pub parts: Vec<Part>,
    /// Each fine voxel's node: a pocket by its index, a part by its index
    /// from the top down. None when the whole cell is one node.
    pub labels: Option<Box<[u16]>>,
    /// Openings and contacts between this cell's own nodes.
    pub openings: Vec<Opening>,
    pub contacts: Vec<Contact>,
}

/// One face between two cells, or at the space's edge.
#[derive(Debug, Clone, Default)]
pub(crate) struct Face {
    pub openings: Vec<Opening>,
    pub contacts: Vec<Contact>,
}

/// The facts of a whole space, cell by cell. A copy shares every cell and
/// face with the one it was made of until either is edited, so a reader on
/// another thread can keep one.
#[derive(Debug, Clone)]
pub struct Pockets {
    pub(crate) side: usize,
    pub(crate) dims: [usize; 3],
    pub(crate) parting: Parting,
    pub(crate) widest: usize,
    pub(crate) cells: Shared<Cell>,
    /// By axis, the faces low to high: one more along the axis than cells.
    pub(crate) faces: [Shared<Face>; 3],
    pub(crate) totals: Totals,
}

/// What all the facts of a space come to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Totals {
    pub pockets: usize,
    pub openings: usize,
    /// The bytes they hold.
    pub bytes: usize,
}

impl Totals {
    pub(crate) fn add(&mut self, of: Self) {
        self.pockets += of.pockets;
        self.openings += of.openings;
        self.bytes += of.bytes;
    }

    pub(crate) fn take(&mut self, of: Self) {
        self.pockets -= of.pockets;
        self.openings -= of.openings;
        self.bytes -= of.bytes;
    }
}

impl Pockets {
    /// Fine voxels along a cell's side.
    pub fn side(&self) -> usize {
        self.side
    }

    /// Cells along x, y and z.
    pub fn dims(&self) -> [usize; 3] {
        self.dims
    }

    pub fn cell_count(&self) -> usize {
        self.cells.len()
    }

    pub fn cell_at(&self, at: [usize; 3]) -> u32 {
        (at[0] + self.dims[0] * (at[1] + self.dims[1] * at[2])) as u32
    }

    pub fn cell_place(&self, cell: u32) -> [usize; 3] {
        let cell = cell as usize;
        [
            cell % self.dims[0],
            cell / self.dims[0] % self.dims[1],
            cell / (self.dims[0] * self.dims[1]),
        ]
    }

    pub fn pockets(&self, cell: u32) -> &[Pocket] {
        &self.cells[cell as usize].pockets
    }

    pub fn parts(&self, cell: u32) -> &[Part] {
        &self.cells[cell as usize].parts
    }

    /// The pocket a fine voxel is in; none in solid.
    pub fn pocket_at(&self, voxel: [usize; 3]) -> Option<Node> {
        self.node_at(voxel, true)
    }

    /// The part a fine voxel is in; none in air.
    pub fn part_at(&self, voxel: [usize; 3]) -> Option<Node> {
        self.node_at(voxel, false)
    }

    /// Which of a cell's pockets each of its fine voxels is in, x fastest,
    /// then y, then z; none in solid.
    pub fn pockets_in(&self, cell: u32) -> impl Iterator<Item = Option<usize>> + '_ {
        self.labels(cell).map(|label| match label {
            Label::Pocket(index) => Some(usize::from(index)),
            Label::Part(_) => None,
        })
    }

    /// The same with the parts.
    pub fn labels(&self, cell: u32) -> impl Iterator<Item = Label> + '_ {
        let cell = &self.cells[cell as usize];
        (0..self.side.pow(3)).map(|voxel| cell.label(voxel))
    }

    /// What one of a cell's fine voxels is in, by its number there: x fastest,
    /// then y, then z.
    pub fn label_in(&self, cell: u32, voxel: usize) -> Label {
        self.cells[cell as usize].label(voxel)
    }

    /// The cell a fine voxel is in, and what of the cell.
    pub fn label_at(&self, voxel: [usize; 3]) -> (u32, Label) {
        let side = self.side;
        // Nearly every place has cells of 8 or 16, where six divisions, which
        // take longer than all the rest, are shifts.
        let (cell, [x, y, z]) = if side.is_power_of_two() {
            let power = side.trailing_zeros();
            (
                voxel.map(|along| along >> power),
                voxel.map(|along| along & (side - 1)),
            )
        } else {
            (
                voxel.map(|along| along / side),
                voxel.map(|along| along % side),
            )
        };
        let cell = self.cell_at(cell);
        (cell, self.label_in(cell, x + side * (y + side * z)))
    }

    /// The material of each of a cell's fine voxels, in the same order.
    pub fn materials_in(&self, cell: u32) -> impl Iterator<Item = u8> + '_ {
        self.labels(cell).map(move |label| match label {
            Label::Pocket(_) => AIR,
            Label::Part(index) => self.parts(cell)[usize::from(index)].material,
        })
    }

    /// The cells that are not what they were in `was`, an earlier copy of these.
    pub fn read_since<'a>(&'a self, was: &'a Self) -> impl Iterator<Item = u32> + 'a {
        self.cells.others(&was.cells).map(|cell| cell as u32)
    }

    fn node_at(&self, voxel: [usize; 3], pocket: bool) -> Option<Node> {
        let (cell, label) = self.label_at(voxel);
        match (label, pocket) {
            (Label::Pocket(index), true) | (Label::Part(index), false) => {
                Some(Node { cell, index })
            }
            _ => None,
        }
    }

    /// Every opening between two pockets, or from one to beyond the space.
    pub fn openings(&self) -> impl Iterator<Item = &Opening> {
        self.cells
            .iter()
            .flat_map(|cell| &cell.openings)
            .chain(self.all_faces().flat_map(|face| &face.openings))
    }

    /// Every contact of a part.
    pub fn contacts(&self) -> impl Iterator<Item = &Contact> {
        self.cells
            .iter()
            .flat_map(|cell| &cell.contacts)
            .chain(self.all_faces().flat_map(|face| &face.contacts))
    }

    /// Where a cell's pockets and parts meet others: inside it, and in its six
    /// faces. Neighbours share the seam that is the face between them.
    pub fn seams_of(&self, cell: u32) -> [u32; 7] {
        let at = self.cell_place(cell);
        let mut seams = [cell; 7];
        let mut before = self.cells.len();
        for axis in 0..3 {
            let mut next = at;
            next[axis] += 1;
            seams[1 + 2 * axis] = (before + self.face_index(axis, at)) as u32;
            seams[2 + 2 * axis] = (before + self.face_index(axis, next)) as u32;
            before += self.faces[axis].len();
        }
        seams
    }

    /// How many seams there are.
    pub fn seam_count(&self) -> usize {
        self.cells.len() + self.faces.iter().map(Shared::len).sum::<usize>()
    }

    /// The openings of one seam.
    pub fn openings_in(&self, seam: u32) -> &[Opening] {
        match self.seam(seam) {
            Ok(cell) => &cell.openings,
            Err(face) => &face.openings,
        }
    }

    /// The contacts of one seam.
    pub fn contacts_in(&self, seam: u32) -> &[Contact] {
        match self.seam(seam) {
            Ok(cell) => &cell.contacts,
            Err(face) => &face.contacts,
        }
    }

    fn seam(&self, seam: u32) -> Result<&Cell, &Face> {
        let mut index = seam as usize;
        if index < self.cells.len() {
            return Ok(&self.cells[index]);
        }
        index -= self.cells.len();
        for faces in &self.faces[..2] {
            if index < faces.len() {
                return Err(&faces[index]);
            }
            index -= faces.len();
        }
        Err(&self.faces[2][index])
    }

    /// The openings inside one cell and in its six faces.
    pub fn openings_of(&self, cell: u32) -> impl Iterator<Item = &Opening> {
        (self.seams_of(cell).into_iter()).flat_map(|seam| self.openings_in(seam))
    }

    fn all_faces(&self) -> impl Iterator<Item = &Face> {
        self.faces.iter().flat_map(Shared::iter)
    }

    /// What all there is comes to.
    pub fn totals(&self) -> Totals {
        self.totals
    }

    /// The same, added up anew.
    pub(crate) fn add_up(&self) -> Totals {
        let mut totals = Totals::default();
        self.cells.iter().for_each(|cell| totals.add(cell.totals()));
        self.all_faces().for_each(|face| totals.add(face.totals()));
        totals
    }

    /// The face at the low side of the cell `at`, along `axis`.
    pub(crate) fn face_index(&self, axis: usize, at: [usize; 3]) -> usize {
        let [across, up, _] = self.face_dims(axis);
        at[0] + across * (at[1] + up * at[2])
    }

    /// How many faces along `axis` there are each way: one more along it than cells.
    pub(crate) fn face_dims(&self, axis: usize) -> [usize; 3] {
        let mut dims = self.dims;
        dims[axis] += 1;
        dims
    }
}

/// What a fine voxel is in, by its index in the cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Label {
    Pocket(u16),
    Part(u16),
}

impl Label {
    pub(crate) fn pack(self) -> u16 {
        match self {
            Self::Pocket(index) => index,
            Self::Part(index) => u16::MAX - index,
        }
    }

    pub(crate) fn unpack(label: u16) -> Self {
        // A cell of 16³ voxels has far fewer nodes than half the numbers.
        if label < u16::MAX / 2 {
            Self::Pocket(label)
        } else {
            Self::Part(u16::MAX - label)
        }
    }
}

impl Cell {
    pub fn totals(&self) -> Totals {
        let labels = self.labels.as_ref();
        Totals {
            pockets: self.pockets.len(),
            openings: self.openings.len(),
            bytes: size_of::<Self>()
                + size_of_val(self.pockets.as_slice())
                + size_of_val(self.parts.as_slice())
                + size_of_val(self.openings.as_slice())
                + size_of_val(self.contacts.as_slice())
                + labels.map_or(0, |labels| size_of_val(&**labels)),
        }
    }

    pub fn label(&self, voxel: usize) -> Label {
        match &self.labels {
            Some(labels) => Label::unpack(labels[voxel]),
            None if self.pockets.is_empty() => Label::Part(0),
            None => Label::Pocket(0),
        }
    }
}

impl Face {
    pub fn totals(&self) -> Totals {
        Totals {
            pockets: 0,
            openings: self.openings.len(),
            bytes: size_of::<Self>()
                + size_of_val(self.openings.as_slice())
                + size_of_val(self.contacts.as_slice()),
        }
    }
}
