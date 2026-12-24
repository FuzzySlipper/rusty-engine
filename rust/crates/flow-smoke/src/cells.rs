//! A set of a place's cells.

use voxel_pockets::Pockets;

/// Which cells, and the same as a list in no order.
#[derive(Debug, Clone, Default)]
pub(crate) struct Cells {
    is: Vec<bool>,
    all: Vec<u32>,
}

impl Cells {
    /// None of a place's cells.
    pub fn none(pockets: &Pockets) -> Self {
        Self {
            is: vec![false; pockets.cell_count()],
            all: Vec::new(),
        }
    }

    pub fn has(&self, cell: u32) -> bool {
        self.is.get(cell as usize).is_some_and(|is| *is)
    }

    pub fn add(&mut self, cell: u32) {
        if !std::mem::replace(&mut self.is[cell as usize], true) {
            self.all.push(cell);
        }
    }

    pub fn extend(&mut self, cells: impl IntoIterator<Item = u32>) {
        cells.into_iter().for_each(|cell| self.add(cell));
    }

    pub fn iter(&self) -> impl Iterator<Item = u32> + '_ {
        self.all.iter().copied()
    }

    pub fn len(&self) -> usize {
        self.all.len()
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    /// Whether every one of these is one of `others` too.
    pub fn within(&self, others: &Self) -> bool {
        self.iter().all(|cell| others.has(cell))
    }

    /// Adds the cells that share a face with one of these.
    pub fn spread(&mut self, pockets: &Pockets) {
        let dims = pockets.dims();
        let steps = [1, dims[0], dims[0] * dims[1]].map(|step| step as u32);
        for index in 0..self.all.len() {
            let cell = self.all[index];
            let place = pockets.cell_place(cell);
            for axis in 0..3 {
                if place[axis] > 0 {
                    self.add(cell - steps[axis]);
                }
                if place[axis] + 1 < dims[axis] {
                    self.add(cell + steps[axis]);
                }
            }
        }
    }
}
