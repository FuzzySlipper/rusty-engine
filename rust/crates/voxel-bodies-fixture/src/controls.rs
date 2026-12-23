//! The two structural controls: a pillar cut in two and a door shot off its
//! hinges. Each is one batch on a pristine solid with removal power to spare,
//! no rubble threshold, no extra damage, and connectivity resolved once after
//! the whole batch. Scorch changes appearance alone.

use crate::{CellBox, Grid, Sphere};

/// A solid block, the one batch that cuts it, and what must come of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StructuralControl {
    pub name: &'static str,
    pub dims: [u32; 3],
    /// The byte every cell holds before the batch.
    pub material: u8,
    /// Cells that hold the body fixed while any of them survives.
    pub anchors: &'static [CellBox],
    /// Boxes the batch removes, supports included.
    pub removed_boxes: &'static [CellBox],
    /// The sphere the same batch removes.
    pub cut: Sphere,
    /// Kilograms a cubic metre, uniform through the block.
    pub density: f64,
    /// Given to the free piece once the batch has settled.
    pub impulse: Impulse,
    pub expected: Expected,
}

/// A push on a free piece. The block is unrotated when it lands, so local
/// and world directions agree.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Impulse {
    /// Where it lands, in the block's cell units before the cut.
    pub point: [f64; 3],
    /// Newton-seconds.
    pub newton_seconds: [f64; 3],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Expected {
    pub solid_before: usize,
    /// Every cell the batch removes, boxes and sphere, each counted once.
    pub removed: usize,
    pub anchors_removed: usize,
    /// In the order of their lowest cell index.
    pub pieces: &'static [ExpectedPiece],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExpectedPiece {
    pub cells: usize,
    pub bounds: CellBox,
    /// Still holds an anchor cell, so stays fixed.
    pub anchored: bool,
    /// Keeps the block's own identity; any other piece is a new body.
    pub keeps_identity: bool,
}

/// Cut through the middle: the foot stays anchored and the top comes free.
pub const PILLAR: StructuralControl = StructuralControl {
    name: "pillar",
    dims: [10, 24, 10],
    material: 1,
    anchors: &[CellBox::new([0, 0, 0], [10, 2, 10])],
    removed_boxes: &[],
    cut: Sphere::new([5.0, 12.0, 5.0], 6.5),
    density: 1000.0,
    impulse: Impulse {
        point: [0.0, 21.0, 5.0],
        newton_seconds: [2400.0, 0.0, 0.0],
    },
    expected: Expected {
        solid_before: 2400,
        removed: 960,
        anchors_removed: 0,
        pieces: &[
            ExpectedPiece {
                cells: 720,
                bounds: CellBox::new([0, 0, 0], [10, 11, 10]),
                anchored: true,
                keeps_identity: true,
            },
            ExpectedPiece {
                cells: 720,
                bounds: CellBox::new([0, 13, 0], [10, 24, 10]),
                anchored: false,
                keeps_identity: false,
            },
        ],
    },
};

/// Its four hinge boxes, through the whole depth.
const DOOR_HINGES: [CellBox; 4] = [
    CellBox::new([0, 3, 0], [2, 7, 3]),
    CellBox::new([14, 3, 0], [16, 7, 3]),
    CellBox::new([0, 13, 0], [2, 17, 3]),
    CellBox::new([14, 13, 0], [16, 17, 3]),
];

/// Every hinge and a hole through the middle in one batch. The one survivor
/// is still the door, now free to fall.
pub const DOOR: StructuralControl = StructuralControl {
    name: "door",
    dims: [16, 20, 3],
    material: 1,
    anchors: &DOOR_HINGES,
    removed_boxes: &DOOR_HINGES,
    cut: Sphere::new([8.0, 10.0, 1.5], 5.0),
    density: 1000.0,
    impulse: Impulse {
        point: [11.0, 18.0, 3.0],
        newton_seconds: [0.0, 0.0, -2000.0],
    },
    expected: Expected {
        solid_before: 960,
        removed: 328,
        anchors_removed: 96,
        pieces: &[ExpectedPiece {
            cells: 632,
            bounds: CellBox::new([0, 0, 0], [16, 20, 3]),
            anchored: false,
            keeps_identity: true,
        }],
    },
};

/// Both controls.
pub const CONTROLS: [StructuralControl; 2] = [PILLAR, DOOR];

/// How long to step a control after its batch, at
/// [`STEPS_PER_SECOND`](crate::STEPS_PER_SECOND). Contact and rest are
/// readings of the simulation, not expectations here.
pub const CONTROL_TICKS: u32 = 120;

impl StructuralControl {
    /// The solid block before the batch.
    pub fn grid(&self) -> Grid {
        Grid::filled(self.dims, self.material)
    }

    pub fn is_anchor(&self, cell: [u32; 3]) -> bool {
        self.anchors.iter().any(|anchor| anchor.contains(cell))
    }

    /// Whether the batch removes `cell`.
    pub fn removes(&self, cell: [u32; 3]) -> bool {
        self.removed_boxes.iter().any(|part| part.contains(cell)) || self.cut.contains(cell)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_control_cuts_and_splits_as_stated() {
        for control in CONTROLS {
            let name = control.name;
            let expected = control.expected;
            let mut grid = control.grid();
            assert_eq!(grid.solid_count(), expected.solid_before, "{name}");

            let removed = grid.remove(|cell| control.removes(cell));
            assert_eq!(removed.len(), expected.removed, "{name}");
            let anchors = removed
                .iter()
                .filter(|&&index| control.is_anchor(grid.cell(index)))
                .count();
            assert_eq!(anchors, expected.anchors_removed, "{name}");

            let pieces = grid.pieces();
            assert_eq!(pieces.len(), expected.pieces.len(), "{name}");
            for (piece, expected) in pieces.iter().zip(expected.pieces) {
                assert_eq!(piece.cells.len(), expected.cells, "{name}");
                assert_eq!(piece.bounds, expected.bounds, "{name}");
                let anchored = piece
                    .cells
                    .iter()
                    .any(|&index| control.is_anchor(grid.cell(index)));
                assert_eq!(anchored, expected.anchored, "{name}");
            }
        }
    }
}
