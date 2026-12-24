//! How a chunk holds its cells' values: one value for all of them, or a byte
//! a cell that names one of up to 256 values. Most chunks of a landscape are
//! ground of one stuff or hold a handful of materials, so a cell written out
//! whole, six bytes, is kept only where a chunk has more values than that.

use core_voxel::VoxelValue;

/// The values a byte can name.
const NAMED: usize = 256;

/// A chunk's values in storage order.
#[derive(Debug, Clone)]
pub(crate) enum Cells {
    One(VoxelValue),
    Named {
        /// Each value once, though a cell need not still hold it.
        values: Vec<VoxelValue>,
        cells: Box<[u8]>,
    },
    Whole(Box<[VoxelValue]>),
}

impl Cells {
    pub fn from_values(cells: &[VoxelValue]) -> Self {
        let Some(first) = cells.first() else {
            return Self::One(VoxelValue::EMPTY);
        };
        let Some(other) = cells.iter().position(|value| value != first) else {
            return Self::One(*first);
        };
        let mut values = vec![*first];
        let mut named = vec![0_u8; cells.len()].into_boxed_slice();
        // The values named last, by what they encode as: a chunk of many
        // mixed materials is not searched for in full at every cell.
        let mut recent = [(*first, 0_u8); 64];
        let mut last = (*first, 0_u8);
        for (cell, value) in named[other..].iter_mut().zip(&cells[other..]) {
            if last.0 != *value {
                let at = (value.to_encoded().wrapping_mul(0x9e37_79b1) >> 26) as usize;
                if recent[at].0 != *value {
                    let Some(name) = name_of(&mut values, *value) else {
                        return Self::Whole(cells.into());
                    };
                    recent[at] = (*value, name);
                }
                last = recent[at];
            }
            *cell = last.1;
        }
        values.shrink_to_fit();
        Self::Named {
            values,
            cells: named,
        }
    }

    #[inline]
    pub fn at(&self, index: usize) -> VoxelValue {
        match self {
            Self::One(value) => *value,
            Self::Named { values, cells } => values[usize::from(cells[index])],
            Self::Whole(cells) => cells[index],
        }
    }

    /// Put `value` in one of the chunk's `count` cells. Returns what was
    /// there.
    pub fn replace(&mut self, index: usize, value: VoxelValue, count: usize) -> VoxelValue {
        let was = self.at(index);
        if was == value {
            return was;
        }
        if let Self::One(one) = self {
            *self = Self::Named {
                values: vec![*one],
                cells: vec![0; count].into_boxed_slice(),
            };
        }
        if let Self::Named { values, cells } = self {
            let name = name_of(values, value).or_else(|| {
                // All are taken: by cells, or by values no cell holds now.
                let mut held = [false; NAMED];
                for cell in &cells[..] {
                    held[usize::from(*cell)] = true;
                }
                let free = held.iter().position(|held| !held)?;
                values[free] = value;
                Some(free as u8)
            });
            match name {
                Some(name) => cells[index] = name,
                None => {
                    let mut whole: Box<[VoxelValue]> = cells
                        .iter()
                        .map(|name| values[usize::from(*name)])
                        .collect();
                    whole[index] = value;
                    *self = Self::Whole(whole);
                }
            }
        } else if let Self::Whole(cells) = self {
            cells[index] = value;
        }
        was
    }

    /// The `count` cells from `first`.
    #[inline]
    pub fn row(&self, first: usize, count: usize) -> CellRow<'_> {
        CellRow(match self {
            Self::One(value) => Row::One(*value, count),
            Self::Named { values, cells } => Row::Named(values, &cells[first..first + count]),
            Self::Whole(cells) => Row::Whole(&cells[first..first + count]),
        })
    }

    pub fn all_empty(&self) -> bool {
        match self {
            Self::One(value) => value.is_empty(),
            Self::Named { values, cells } => {
                let mut solid = [false; NAMED];
                for (solid, value) in solid.iter_mut().zip(values) {
                    *solid = value.is_solid();
                }
                !cells.iter().any(|name| solid[usize::from(*name)])
            }
            Self::Whole(cells) => cells.iter().all(|value| value.is_empty()),
        }
    }

    /// Whether `count` cells hold the same values here and in `other`,
    /// however each holds them.
    pub fn same(&self, other: &Self, count: usize) -> bool {
        match (self, other) {
            (Self::One(one), Self::One(other)) => one == other,
            (
                Self::Named { values, cells },
                Self::Named {
                    values: other_values,
                    cells: other_cells,
                },
            ) if values == other_values => cells == other_cells,
            _ => (0..count).all(|index| self.at(index) == other.at(index)),
        }
    }
}

/// The name of `value` among `values`, which it joins while there is a name
/// left.
fn name_of(values: &mut Vec<VoxelValue>, value: VoxelValue) -> Option<u8> {
    let name = values.iter().position(|held| *held == value).or_else(|| {
        (values.len() < NAMED).then(|| {
            values.push(value);
            values.len() - 1
        })
    })?;
    Some(name as u8)
}

/// Voxels side by side along x ([`crate::VoxelChunk::row`]).
#[derive(Clone, Copy)]
pub struct CellRow<'a>(Row<'a>);

#[derive(Clone, Copy)]
enum Row<'a> {
    One(VoxelValue, usize),
    Named(&'a [VoxelValue], &'a [u8]),
    Whole(&'a [VoxelValue]),
}

impl<'a> CellRow<'a> {
    /// A row of these.
    pub fn of(values: &'a [VoxelValue]) -> Self {
        Self(Row::Whole(values))
    }

    #[allow(clippy::len_without_is_empty)] // No row is.
    #[inline]
    pub fn len(self) -> usize {
        match self.0 {
            Row::One(_, count) => count,
            Row::Named(_, cells) => cells.len(),
            Row::Whole(cells) => cells.len(),
        }
    }

    /// The voxel `x` along it.
    #[inline]
    pub fn at(self, x: usize) -> VoxelValue {
        match self.0 {
            Row::One(value, _) => value,
            Row::Named(values, cells) => values[usize::from(cells[x])],
            Row::Whole(cells) => cells[x],
        }
    }

    /// The voxels `xs` of it.
    #[inline]
    pub fn columns(self, xs: std::ops::Range<usize>) -> Self {
        Self(match self.0 {
            Row::One(value, _) => Row::One(value, xs.len()),
            Row::Named(values, cells) => Row::Named(values, &cells[xs]),
            Row::Whole(cells) => Row::Whole(&cells[xs]),
        })
    }

    pub fn iter(self) -> impl DoubleEndedIterator<Item = VoxelValue> + ExactSizeIterator + 'a {
        (0..self.len()).map(move |x| self.at(x))
    }

    /// The runs of one value along it, in order: how many voxels each is
    /// long. Two runs beside each other differ.
    #[inline]
    pub fn runs(self) -> impl Iterator<Item = (VoxelValue, usize)> + 'a {
        let mut start = 0;
        std::iter::from_fn(move || {
            if start >= self.len() {
                return None;
            }
            fn same<T: PartialEq>(cells: &[T]) -> usize {
                let (first, rest) = cells.split_first().expect("a cell is left");
                1 + (rest.iter().position(|other| other != first)).unwrap_or(rest.len())
            }
            let value = self.at(start);
            let length = match self.0 {
                Row::One(_, count) => count,
                Row::Named(_, cells) => same(&cells[start..]),
                Row::Whole(cells) => same(&cells[start..]),
            };
            start += length;
            Some((value, length))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(material: usize) -> VoxelValue {
        VoxelValue::solid_raw(material as u16)
    }

    #[test]
    fn a_chunk_holds_what_was_put_in_it_however_many_values_it_has() {
        for kinds in [1, 2, 255, 256, 257, 700] {
            let wanted: Vec<_> = (0..4096).map(|cell| solid(cell * 11 % kinds)).collect();
            let read = Cells::from_values(&wanted);
            assert_eq!(matches!(read, Cells::One(_)), kinds == 1, "{kinds}");
            assert_eq!(matches!(read, Cells::Whole(_)), kinds > 256, "{kinds}");
            let mut written = Cells::One(VoxelValue::EMPTY);
            for (index, value) in wanted.iter().enumerate() {
                assert_eq!(
                    written.replace(index, *value, wanted.len()),
                    VoxelValue::EMPTY
                );
            }
            for (index, value) in wanted.iter().enumerate() {
                assert_eq!((read.at(index), written.at(index)), (*value, *value));
            }
            assert!(read.same(&written, wanted.len()) && written.same(&read, wanted.len()));
            assert!(!read.all_empty());
            written.replace(9, solid(9999), wanted.len());
            assert!(!read.same(&written, wanted.len()));
        }
    }

    #[test]
    fn values_no_cell_holds_any_more_give_up_their_names() {
        let mut cells = Cells::One(VoxelValue::EMPTY);
        for edit in 0..2000 {
            cells.replace(edit % 8, solid(edit), 64);
        }
        assert!(matches!(&cells, Cells::Named { values, .. } if values.len() == 256));
        for (index, edit) in (1992..2000).enumerate() {
            assert_eq!(cells.at(index), solid(edit));
        }
        for index in 0..8 {
            cells.replace(index, VoxelValue::EMPTY, 64);
        }
        assert!(cells.all_empty());
        assert!(cells.same(&Cells::One(VoxelValue::EMPTY), 64));
    }

    #[test]
    fn a_row_reads_alike_from_each_way_of_holding_it() {
        let values: Vec<_> = [0, 0, 3, 3, 3, 1, 0, 0].map(solid).into();
        let named = Cells::from_values(&values);
        let rows = [named.row(1, 6), CellRow::of(&values).columns(1..7)];
        for row in rows {
            assert_eq!(row.len(), 6);
            assert!(row.iter().eq(values[1..7].iter().copied()));
            assert!(row.iter().rev().eq(values[1..7].iter().rev().copied()));
            let runs: Vec<_> = row.runs().collect();
            assert_eq!(
                runs,
                [(solid(0), 1), (solid(3), 3), (solid(1), 1), (solid(0), 1)]
            );
        }
        let one = Cells::One(solid(4));
        let one = one.row(0, 5);
        assert_eq!(one.runs().collect::<Vec<_>>(), [(solid(4), 5)]);
        assert_eq!(one.columns(2..4).iter().count(), 2);
    }
}
