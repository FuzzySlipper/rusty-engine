use crate::AIR;

/// A box of fine voxels, one material byte each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Voxels {
    size: [usize; 3],
    materials: Vec<u8>,
}

impl Voxels {
    /// A box of `material`.
    pub fn filled(size: [usize; 3], material: u8) -> Self {
        Self {
            size,
            materials: vec![material; size.iter().product()],
        }
    }

    pub fn size(&self) -> [usize; 3] {
        self.size
    }

    pub fn materials(&self) -> &[u8] {
        &self.materials
    }

    pub fn index(&self, at: [usize; 3]) -> usize {
        at[0] + self.size[0] * (at[1] + self.size[1] * at[2])
    }

    /// The voxel of an index.
    pub fn place(&self, index: usize) -> [usize; 3] {
        let [wide, high, _] = self.size;
        [index % wide, index / wide % high, index / (wide * high)]
    }

    pub fn get(&self, at: [usize; 3]) -> u8 {
        self.materials[self.index(at)]
    }

    pub fn is_air(&self, at: [usize; 3]) -> bool {
        self.get(at) == AIR
    }

    /// Writes one voxel and says whether it changed.
    pub fn set(&mut self, at: [usize; 3], material: u8) -> bool {
        let index = self.index(at);
        std::mem::replace(&mut self.materials[index], material) != material
    }

    /// Writes a row along x from `at` on, and gives the first and the last of it
    /// that changed.
    pub fn write(&mut self, at: [usize; 3], row: &[u8]) -> Option<[usize; 2]> {
        let from = self.index(at);
        let held = &mut self.materials[from..from + row.len()];
        if held == row {
            return None;
        }
        let other = |(was, is): (&u8, &u8)| was != is;
        let first = held.iter().zip(row).position(other)?;
        let last = held.iter().zip(row).rposition(other)?;
        held.copy_from_slice(row);
        Some([first, last])
    }

    /// Fills the box from `min` up to but not with `max`.
    pub fn fill(&mut self, min: [usize; 3], max: [usize; 3], material: u8) {
        for z in min[2]..max[2] {
            for y in min[1]..max[1] {
                let row = self.index([min[0], y, z]);
                self.materials[row..row + (max[0] - min[0])].fill(material);
            }
        }
    }
}
