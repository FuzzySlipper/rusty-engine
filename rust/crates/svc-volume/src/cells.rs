//! How a chunk holds its cells' values: one value for all of them, or each
//! value once and for each cell the name of its own, in as few bits as name
//! them all (1, 2, 4, 8 or 16). Most chunks of a landscape are ground of one
//! stuff or hold a handful of materials, and 16-bit names cover every distinct
//! value a `32³` chunk can hold, so a cell written out whole, six bytes, is
//! kept only where a chunk has more values than two bytes can name.

use std::collections::HashMap;

use core_voxel::{VoxelState, VoxelValue};

/// The values two bytes can name.
const NAMED: usize = 65_536;
/// The values a single byte can name.
const BYTE_NAMED: usize = 256;

/// The names a chunk has at least when some are given to other values.
const ROOMY: usize = 16;

/// A chunk's values in storage order.
#[derive(Debug, Clone)]
pub(crate) enum Cells {
    One(VoxelValue),
    Named {
        /// Each value once, though a cell need not still hold it.
        values: Vec<VoxelValue>,
        names: Names,
    },
    Whole(Box<[VoxelValue]>),
}

/// The names of cells in a row, of 1, 2, 4, 8 or 16 bits each, from the lowest
/// bits of each word. What is left of the last word is 0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Names {
    width: Width,
    words: Box<[u64]>,
}

/// How many bits a name has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Width {
    /// Their number as a power of two.
    power: u8,
    /// The bits themselves.
    mask: u16,
    /// The lowest bit of every name in a word.
    lowest: u64,
}

impl Width {
    const ALL: [Self; 5] = [
        Self::new(0),
        Self::new(1),
        Self::new(2),
        Self::new(3),
        Self::new(4),
    ];
    const BYTE: Self = Self::ALL[3];
    const WORD: Self = Self::ALL[4];

    const fn new(power: u8) -> Self {
        let bits = 1_u32 << power;
        let mask = (u32::MAX >> (32 - bits)) as u16;
        Self {
            power,
            mask,
            lowest: u64::MAX / mask as u64,
        }
    }

    /// The least that names `values` values, of which there are at most
    /// [`NAMED`].
    fn of(values: usize) -> Self {
        let fits = |width: &Self| values <= width.named();
        Self::ALL.into_iter().find(fits).unwrap_or(Self::WORD)
    }

    /// How many values it can name.
    fn named(self) -> usize {
        usize::from(self.mask) + 1
    }

    /// The word and the bit in it where a cell's name starts.
    #[inline]
    fn place(self, cell: usize) -> (usize, usize) {
        let bit = cell << self.power;
        (bit / 64, bit % 64)
    }

    #[inline]
    fn name(self, words: &[u64], cell: usize) -> usize {
        let (word, bit) = self.place(cell);
        usize::from((words[word] >> bit) as u16 & self.mask)
    }
}

/// After each step in which the lowest bits of a word's names are brought
/// together, two groups of them into one at a time: the bits that hold them.
const GATHERED: [[u64; 6]; 5] = {
    let mut all = [[0; 6]; 5];
    let mut power = 0;
    while power < 5 {
        let mut step = 0;
        while step + power < 6 {
            let (held, apart) = (2_u32 << step, 2_u32 << (step + power));
            let group = if held < 64 { (1 << held) - 1 } else { u64::MAX };
            let mut at = 0;
            while at < 64 {
                all[power][step] |= group << at;
                at += apart;
            }
            step += 1;
        }
        power += 1;
    }
    all
};

impl Width {
    /// The cells of a word whose names have any bit in `names`, a bit each.
    #[inline]
    fn gathered(self, mut names: u64) -> u64 {
        if self.power == 0 {
            return names;
        }
        for half in (0..self.power).rev() {
            names |= names >> (1 << half);
        }
        names &= self.lowest;
        let apart = (1 << self.power) - 1;
        let power = usize::from(self.power);
        for (step, held) in GATHERED[power][..6 - power].iter().enumerate() {
            names = (names | names >> (apart << step)) & held;
        }
        names
    }
}

impl Names {
    fn new(width: Width, count: usize) -> Self {
        Self {
            width,
            words: vec![0; (count << width.power).div_ceil(64)].into_boxed_slice(),
        }
    }

    /// Of cells that have `names`.
    fn of(width: Width, mut names: Vec<u8>) -> Self {
        names.resize(names.len().next_multiple_of(64 >> width.power), 0);
        // Two bytes become one, until its bits are all taken: in place, each
        // written where it or an earlier pair was read.
        let mut count = names.len();
        for power in width.power..Width::BYTE.power {
            count /= 2;
            for at in 0..count {
                let pair = u16::from_le_bytes([names[2 * at], names[2 * at + 1]]);
                names[at] = (pair | pair >> (8 - (1 << power))) as u8;
            }
        }
        names.truncate(count);
        let words = names.as_chunks().0.iter();
        Self {
            width,
            words: words.map(|names| u64::from_le_bytes(*names)).collect(),
        }
    }

    /// Of cells that have 16-bit `names`.
    fn of_words(mut names: Vec<u16>) -> Self {
        names.resize(names.len().next_multiple_of(4), 0);
        let words = names
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&[a, b, c, d]| {
                u64::from(a) | u64::from(b) << 16 | u64::from(c) << 32 | u64::from(d) << 48
            })
            .collect();
        Self {
            width: Width::WORD,
            words,
        }
    }

    #[inline]
    fn at(&self, cell: usize) -> usize {
        self.width.name(&self.words, cell)
    }

    #[inline]
    fn put(&mut self, cell: usize, name: u16) {
        let (word, bit) = self.width.place(cell);
        let word = &mut self.words[word];
        *word = *word & !(u64::from(self.width.mask) << bit) | u64::from(name) << bit;
    }
}

/// Values as they are given names of a byte.
struct Named {
    values: Vec<VoxelValue>,
    /// Those named last, by what they encode as: a chunk of many mixed
    /// materials is not searched for in full at every cell.
    recent: [(VoxelValue, u8); 64],
}

impl Named {
    fn from(first: VoxelValue) -> Self {
        Self {
            values: vec![first],
            recent: [(first, 0); 64],
        }
    }

    /// `None` when every name is taken.
    fn name(&mut self, value: VoxelValue) -> Option<u8> {
        let at = (value.to_encoded().wrapping_mul(0x9e37_79b1) >> 26) as usize;
        if self.recent[at].0 != value {
            let name = name_of(&mut self.values, value, BYTE_NAMED)?;
            self.recent[at] = (value, name as u8);
        }
        Some(self.recent[at].1)
    }
}

/// How many cells from one on are as it is.
fn equal_from<T: Copy + PartialEq>(cells: &[T], from: usize) -> usize {
    let (first, cells) = (cells[from], &cells[from..]);
    let (rows, _) = cells.as_chunks::<16>();
    // All of a row are looked at, so that it is done at once.
    let is_equal = |row: &&[T; 16]| row.iter().fold(true, |all, cell| all & (*cell == first));
    let equal = 16 * rows.iter().take_while(is_equal).count();
    let rest = cells[equal..].iter().take_while(|cell| **cell == first);
    equal + rest.count()
}

impl Cells {
    pub fn from_values(cells: impl ExactSizeIterator<Item = VoxelValue> + Clone) -> Self {
        let count = cells.len();
        let mut left = cells.clone();
        let Some(first) = left.next() else {
            return Self::One(VoxelValue::EMPTY);
        };
        let Some(other) = left.position(|value| value != first) else {
            return Self::One(first);
        };
        let other = other + 1;
        let mut named = Named::from(first);
        let mut names = vec![0_u8; count];
        let (mut last, mut name) = (first, 0_u8);
        let mut iter = cells.clone().skip(other);
        let mut index = other;
        while let Some(value) = iter.next() {
            if last != value {
                last = value;
                let Some(found) = named.name(value) else {
                    let values = named.values;
                    return Self::from_values_wide(cells, values, names, index, value, iter);
                };
                name = found;
            }
            names[index] = name;
            index += 1;
        }
        let mut values = named.values;
        values.shrink_to_fit();
        Self::Named {
            names: Names::of(Width::of(values.len()), names),
            values,
        }
    }

    /// Of cells with these material slots, 0 for none, and states, which may
    /// be empty for the default: a run of equal ones at a time, as most of a
    /// landscape is in. `None` with a slot that no material has.
    pub fn from_slots<T: Copy + PartialEq + Into<u32>>(slots: &[T], states: &[T]) -> Option<Self> {
        let value = |cell: usize| {
            let material = u16::try_from(slots[cell].into()).ok()?;
            if material == 0 {
                return Some(VoxelValue::EMPTY);
            }
            // A state past the encoding has no meaning and reads as the
            // default.
            let state = states.get(cell).and_then(|state| {
                let state = u16::try_from((*state).into()).ok()?;
                VoxelState::from_raw(state)
            });
            Some(VoxelValue::solid_raw(material).with_state(state.unwrap_or_default()))
        };
        // Where the slots' run and the states' end. Each is looked for again
        // only from its own end, so that many short runs of one within a long
        // run of the other do not read the long one each time.
        let (mut slots_to, mut states_to) = (0, 0);
        let mut run_to = |from: usize| {
            if from == slots_to {
                slots_to += equal_from(slots, from);
            }
            if states.is_empty() {
                return slots_to;
            }
            if from == states_to {
                states_to += equal_from(states, from);
            }
            slots_to.min(states_to)
        };
        if slots.is_empty() {
            return Some(Self::One(VoxelValue::EMPTY));
        }
        let (first, mut from) = (value(0)?, run_to(0));
        if from == slots.len() {
            return Some(Self::One(first));
        }
        let mut named = Named::from(first);
        let mut names = vec![0_u8; slots.len()];
        while from < slots.len() {
            let Some(name) = named.name(value(from)?) else {
                let all = (0..slots.len()).map(value).collect::<Option<Vec<_>>>()?;
                return Some(Self::from_values(all.into_iter()));
            };
            let to = run_to(from);
            names[from..to].fill(name);
            from = to;
        }
        let values = named.values;
        // Slots without a material may have differed in their states alone.
        if let [one] = values[..] {
            return Some(Self::One(one));
        }
        Some(Self::Named {
            names: Names::of(Width::of(values.len()), names),
            values,
        })
    }

    /// Continue `from_values` in 16-bit palette mode once more than 256
    /// distinct values appear, falling back to `Whole` past 65,536.
    fn from_values_wide(
        cells: impl ExactSizeIterator<Item = VoxelValue>,
        mut values: Vec<VoxelValue>,
        names: Vec<u8>,
        first_wide: usize,
        first_value: VoxelValue,
        rest: impl Iterator<Item = VoxelValue>,
    ) -> Self {
        let mut wide: Vec<u16> = Vec::with_capacity(names.len());
        wide.extend(names[..first_wide].iter().map(|&n| u16::from(n)));
        let mut index_by_value: HashMap<VoxelValue, u16> = HashMap::with_capacity(values.len() * 2);
        for (idx, &v) in values.iter().enumerate() {
            index_by_value.insert(v, idx as u16);
        }
        let first_id = values.len() as u16;
        values.push(first_value);
        index_by_value.insert(first_value, first_id);
        wide.push(first_id);
        for value in rest {
            let id = match index_by_value.get(&value) {
                Some(&id) => id,
                None => {
                    if values.len() >= NAMED {
                        return Self::Whole(cells.collect());
                    }
                    let id = values.len() as u16;
                    values.push(value);
                    index_by_value.insert(value, id);
                    id
                }
            };
            wide.push(id);
        }
        values.shrink_to_fit();
        Self::Named {
            names: Names::of_words(wide),
            values,
        }
    }

    #[inline]
    pub fn at(&self, index: usize) -> VoxelValue {
        match self {
            Self::One(value) => *value,
            Self::Named { values, names } => values[names.at(index)],
            Self::Whole(cells) => cells[index],
        }
    }

    /// Every value a cell has, and maybe some that none has now.
    pub fn values(&self) -> &[VoxelValue] {
        match self {
            Self::One(value) => std::slice::from_ref(value),
            Self::Named { values, .. } => values,
            Self::Whole(cells) => cells,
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
                names: Names::new(Width::of(2), count),
            };
        }
        if let Self::Named { values, names } = self {
            let name = name_of(values, value, names.width.named()).or_else(|| {
                name_anew(values, names, count);
                name_of(values, value, names.width.named())
            });
            match name {
                Some(name) => names.put(index, name),
                None => *self = Self::Whole((0..count).map(|cell| self.at(cell)).collect()),
            }
        }
        if let Self::Whole(cells) = self {
            cells[index] = value;
        }
        was
    }

    /// The `count` cells from `first`.
    #[inline]
    pub fn row(&self, first: usize, count: usize) -> CellRow<'_> {
        CellRow(match self {
            Self::One(value) => Row::One(*value, count),
            Self::Named { values, names } => Row::Named(NamedRow {
                values,
                words: &names.words,
                width: names.width,
                first: first as u32,
                count: count as u32,
            }),
            Self::Whole(cells) => Row::Whole(&cells[first..first + count]),
        })
    }

    /// Which cells are solid, to be read by the row.
    pub fn solid(&self) -> SolidCells<'_> {
        match self {
            Self::One(value) => SolidCells::All(value.is_solid()),
            Self::Named { values, names } => {
                match values.iter().position(|value| value.is_empty()) {
                    Some(empty) => SolidCells::Named {
                        words: &names.words,
                        width: names.width,
                        empty: names.width.lowest * empty as u64,
                    },
                    None => SolidCells::All(true),
                }
            }
            Self::Whole(cells) => SolidCells::Whole(cells),
        }
    }

    /// Whether all of its `count` cells are empty.
    pub fn all_empty(&self, count: usize) -> bool {
        self.row(0, count).runs().all(|(value, _)| value.is_empty())
    }

    /// Whether `count` cells hold the same values here and in `other`,
    /// however each holds them.
    pub fn same(&self, other: &Self, count: usize) -> bool {
        match (self, other) {
            (Self::One(one), Self::One(other)) => one == other,
            (
                Self::Named { values, names },
                Self::Named {
                    values: other_values,
                    names: other_names,
                },
            ) if values == other_values && names.width == other_names.width => names == other_names,
            _ => (0..count).all(|index| self.at(index) == other.at(index)),
        }
    }
}

/// Which of a chunk's cells are solid.
#[derive(Debug, Clone, Copy)]
pub(crate) enum SolidCells<'a> {
    All(bool),
    Named {
        words: &'a [u64],
        width: Width,
        /// The name of the empty value in every place of a word.
        empty: u64,
    },
    Whole(&'a [VoxelValue]),
}

impl SolidCells<'_> {
    /// The `count` cells from `first`, of which there are 1 to 64, a bit each.
    #[inline]
    pub fn row(&self, first: usize, count: usize) -> u64 {
        let all = u64::MAX >> (64 - count);
        match self {
            Self::All(solid) => all * u64::from(*solid),
            Self::Named {
                words,
                width,
                empty,
            } => {
                let (mut bits, mut read) = (0, 0);
                while read < count {
                    let (word, bit) = width.place(first + read);
                    bits |= width.gathered((words[word] ^ empty) >> bit) << read;
                    read += (64 - bit) >> width.power;
                }
                bits & all
            }
            Self::Whole(cells) => (cells[first..first + count].iter().enumerate())
                .fold(0, |bits, (x, value)| {
                    bits | u64::from(value.is_solid()) << x
                }),
        }
    }
}

/// The name of `value` among `values`, which it joins unless there are `most`.
fn name_of(values: &mut Vec<VoxelValue>, value: VoxelValue, most: usize) -> Option<u16> {
    let name = values.iter().position(|held| *held == value).or_else(|| {
        (values.len() < most).then(|| {
            values.push(value);
            values.len() - 1
        })
    })?;
    Some(name as u16)
}

/// Make room for another value where every name is taken: by cells, or by
/// values none of the `count` cells holds now. Names get wider unless that
/// leaves room for a good few more values: a cell whose value changes with
/// every edit must not have the chunk read each time. With 16-bit names there
/// may be no room.
fn name_anew(values: &mut Vec<VoxelValue>, names: &mut Names, count: usize) {
    let mut held = vec![false; values.len()];
    let mut anew: Vec<u16> = (0..count).map(|cell| names.at(cell) as u16).collect();
    for &name in &anew {
        held[usize::from(name)] = true;
    }
    let mut renamed = vec![0_u16; values.len()];
    let mut kept = Vec::with_capacity(values.len().min(NAMED));
    for (name, value) in values.iter().enumerate() {
        renamed[name] = kept.len() as u16;
        if held[name] {
            kept.push(*value);
        }
    }
    for name in &mut anew {
        *name = renamed[usize::from(*name)];
    }
    let named = names.width.named();
    let roomy = named >= ROOMY && kept.len() <= named / 2;
    let width = Width::of(if roomy { named } else { NAMED.min(2 * named) });
    let packed = if width == Width::WORD {
        Names::of_words(anew)
    } else {
        Names::of(width, anew.into_iter().map(|n| n as u8).collect())
    };
    (*values, *names) = (kept, packed);
}

/// Voxels side by side along x ([`crate::VoxelChunk::row`]).
#[derive(Clone, Copy)]
pub struct CellRow<'a>(Row<'a>);

#[derive(Clone, Copy)]
enum Row<'a> {
    One(VoxelValue, usize),
    Named(NamedRow<'a>),
    Whole(&'a [VoxelValue]),
}

#[derive(Clone, Copy)]
struct NamedRow<'a> {
    values: &'a [VoxelValue],
    /// The whole chunk's names.
    words: &'a [u64],
    width: Width,
    /// The row's first cell in the chunk.
    first: u32,
    count: u32,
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
            Row::Named(row) => row.count as usize,
            Row::Whole(cells) => cells.len(),
        }
    }

    /// The voxel `x` along it.
    #[inline]
    pub fn at(self, x: usize) -> VoxelValue {
        match self.0 {
            Row::One(value, _) => value,
            Row::Named(row) => {
                debug_assert!(x < row.count as usize);
                row.values[row.width.name(row.words, row.first as usize + x)]
            }
            Row::Whole(cells) => cells[x],
        }
    }

    /// The voxels `xs` of it.
    #[inline]
    pub fn columns(self, xs: std::ops::Range<usize>) -> Self {
        Self(match self.0 {
            Row::One(value, _) => Row::One(value, xs.len()),
            Row::Named(row) => {
                assert!(xs.start <= xs.end && xs.end <= row.count as usize);
                Row::Named(NamedRow {
                    first: row.first + xs.start as u32,
                    count: xs.len() as u32,
                    ..row
                })
            }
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
        match self.0 {
            Row::One(value, count) => Runs::One(value, count),
            // Most rows a mesher takes from a chunk's neighbours are.
            Row::Named(row) if row.count == 1 => Runs::One(self.at(0), 1),
            Row::Named(row) => Runs::Named(NamedRuns::new(row)),
            Row::Whole(cells) => Runs::Whole(cells),
        }
    }
}

/// What is left of a row's runs.
enum Runs<'a> {
    One(VoxelValue, usize),
    Named(NamedRuns<'a>),
    Whole(&'a [VoxelValue]),
}

impl Iterator for Runs<'_> {
    type Item = (VoxelValue, usize);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::One(value, count) => {
                let count = std::mem::take(count);
                (count > 0).then_some((*value, count))
            }
            Self::Named(runs) => runs.next(),
            Self::Whole(cells) => {
                let value = *cells.first()?;
                let length = cells.iter().position(|other| *other != value);
                let length = length.unwrap_or(cells.len());
                *cells = &cells[length..];
                Some((value, length))
            }
        }
    }
}

struct NamedRuns<'a> {
    values: &'a [VoxelValue],
    width: Width,
    /// The names of the next cells from the lowest bits, of `held` cells.
    word: u64,
    held: usize,
    /// The words after it.
    words: std::slice::Iter<'a, u64>,
    /// How many cells of the row are left.
    left: usize,
}

impl<'a> NamedRuns<'a> {
    #[inline]
    fn new(row: NamedRow<'a>) -> Self {
        let (word, bit) = row.width.place(row.first as usize);
        let mut words = row.words[word..].iter();
        Self {
            values: row.values,
            width: row.width,
            word: words.next().map_or(0, |word| word >> bit),
            held: (64 - bit) >> row.width.power,
            words,
            left: row.count as usize,
        }
    }

    #[inline]
    fn next(&mut self) -> Option<(VoxelValue, usize)> {
        if self.left == 0 {
            return None;
        }
        let power = self.width.power;
        let name = self.word as u16 & self.width.mask;
        // The name in every place of a word.
        let alike = self.width.lowest * u64::from(name);
        let mut length = 0;
        loop {
            let same = (self.word ^ alike).trailing_zeros() as usize >> power;
            if same < self.held {
                self.word >>= same << power;
                self.held -= same;
                length += same;
                break;
            }
            length += self.held;
            let Some(word) = self.words.next().filter(|_| length < self.left) else {
                break;
            };
            (self.word, self.held) = (*word, 64 >> power);
        }
        let length = length.min(self.left);
        self.left -= length;
        Some((self.values[usize::from(name)], length))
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
        for kinds in [1, 2, 3, 4, 5, 16, 17, 255, 256, 257, 700, 4096] {
            let wanted: Vec<_> = (0..4096).map(|cell| solid(cell * 11 % kinds)).collect();
            let read = Cells::from_values(wanted.iter().copied());
            assert_eq!(matches!(read, Cells::One(_)), kinds == 1, "{kinds}");
            assert_eq!(matches!(read, Cells::Whole(_)), kinds > NAMED, "{kinds}");
            if kinds > BYTE_NAMED {
                assert!(matches!(
                    &read,
                    Cells::Named { names, .. } if names.width == Width::WORD
                ));
            }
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
            assert!(!read.all_empty(wanted.len()));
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
        assert!(matches!(&cells, Cells::Named { .. }));
        for (index, edit) in (1992..2000).enumerate() {
            assert_eq!(cells.at(index), solid(edit));
        }
        for index in 0..8 {
            cells.replace(index, VoxelValue::EMPTY, 64);
        }
        assert!(cells.all_empty(64));
        assert!(cells.same(&Cells::One(VoxelValue::EMPTY), 64));

        let mut flickering = Cells::One(VoxelValue::EMPTY);
        for edit in 1..2000 {
            flickering.replace(20, solid(edit), 64);
            assert_eq!(flickering.at(20), solid(edit));
        }
        assert!(matches!(flickering, Cells::Named { names, .. } if names.width.power == 2));
    }

    #[test]
    fn cells_are_the_same_however_they_were_edited() {
        let edited = |values: &[VoxelValue]| {
            let mut cells = Cells::One(VoxelValue::EMPTY);
            for value in values {
                cells.replace(1, *value, 64);
            }
            cells
        };
        // The same values in the same order, though one has wider names.
        let direct = edited(&[solid(2)]);
        let round_about = edited(&[solid(1), VoxelValue::EMPTY, solid(2)]);
        assert!(direct.same(&round_about, 64) && round_about.same(&direct, 64));
        let mut other = round_about.clone();
        other.replace(63, solid(2), 64);
        assert!(!direct.same(&other, 64) && !other.same(&direct, 64));
    }

    #[test]
    fn slots_and_states_make_the_cells_their_values_do() {
        let cells = |material: fn(u32) -> u32, state: fn(u32) -> u32| {
            let slots: Vec<u32> = (0..4096).map(material).collect();
            let states: Vec<u32> = (0..4096).map(state).collect();
            let value = |cell: usize| match slots[cell] {
                0 => VoxelValue::EMPTY,
                slot => VoxelValue::solid_raw(slot as u16)
                    .with_state(VoxelState::from_raw(states[cell] as u16).unwrap_or_default()),
            };
            let values: Vec<_> = (0..slots.len()).map(value).collect();
            for states in [&states[..], &[]] {
                let made = Cells::from_slots(&slots, states).unwrap();
                let plain = |value: &VoxelValue| value.with_state(VoxelState::DEFAULT);
                let wanted = match states {
                    [] => Cells::from_values(values.iter().map(plain)),
                    _ => Cells::from_values(values.iter().copied()),
                };
                assert_eq!(made.values(), wanted.values());
                assert!((0..slots.len()).all(|cell| made.at(cell) == wanted.at(cell)));
            }
        };
        cells(|_| 0, |_| 0);
        cells(|_| 0, |cell| cell % 3);
        cells(|_| 7, |cell| cell / 50 % 3);
        cells(|cell| cell / 37 % 4, |cell| cell / 23 % 5);
        cells(|cell| u32::from(cell < 4095), |_| 1);
        cells(|cell| cell * cell % 89, |cell| cell % 7);
        cells(|cell| cell % 700, |_| 0xffff);
        assert!(Cells::from_slots(&[1_u32, 65_536], &[]).is_none());
    }

    #[test]
    fn long_runs_are_read_once_however_short_the_others_are() {
        thread_local!(static COMPARED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });
        #[derive(Clone, Copy)]
        struct Counted(u32);
        impl PartialEq for Counted {
            fn eq(&self, other: &Self) -> bool {
                COMPARED.set(COMPARED.get() + 1);
                self.0 == other.0
            }
        }
        impl From<Counted> for u32 {
            fn from(value: Counted) -> Self {
                value.0
            }
        }
        const COUNT: u32 = 32 * 32 * 32;
        let same: Vec<_> = (0..COUNT).map(|_| Counted(7)).collect();
        let other: Vec<_> = (0..COUNT).map(|cell| Counted(1 + cell % 3)).collect();
        for (slots, states) in [(&same, &other), (&other, &same)] {
            COMPARED.set(0);
            Cells::from_slots(slots, states).unwrap();
            // A short run may look at a row of 16 twice.
            assert!(COMPARED.get() <= 34 * COUNT as usize, "{}", COMPARED.get());
        }
    }

    #[test]
    fn a_name_has_as_few_bits_as_name_the_values() {
        for (kinds, bits) in [(2, 1), (3, 2), (4, 2), (5, 4), (16, 4), (17, 8), (256, 8)] {
            let values: Vec<_> = (0..512).map(|cell| solid(cell % kinds)).collect();
            let Cells::Named { names, .. } = Cells::from_values(values.iter().copied()) else {
                panic!("{kinds} values are named");
            };
            assert_eq!(1 << names.width.power, bits, "{kinds}");
            assert_eq!(names.words.len() * 64, 512 * bits, "{kinds}");
        }
    }

    #[test]
    fn a_rows_runs_end_where_its_values_change() {
        for kinds in [2, 4, 16, 200] {
            // Runs of 1 to 90 cells, in rows that end within a word.
            let (mut values, mut kind) = (Vec::new(), 0);
            for run in 0..60 {
                kind = (kind + 1 + run % (kinds - 1)) % kinds;
                values.extend(std::iter::repeat_n(solid(kind), 1 + run * 37 % 90));
            }
            let cells = Cells::from_values(values.iter().copied());
            for count in [1, 7, 31, 32, 64, 65, 130] {
                for first in (0..values.len() - count).step_by(count) {
                    let row = cells.row(first, count);
                    let wanted = values[first..][..count].chunk_by(|left, right| left == right);
                    assert!(row.runs().eq(wanted.map(|run| (run[0], run.len()))));
                    let within = row.columns(count / 3..count);
                    assert!(within
                        .iter()
                        .eq(values[first..][count / 3..count].iter().copied()));
                    let length: usize = within.runs().map(|(_, length)| length).sum();
                    assert_eq!(length, within.len());
                }
            }
        }
    }

    #[test]
    fn a_rows_solid_cells_are_those_that_are_not_empty() {
        for kinds in [1, 2, 3, 4, 5, 16, 17, 200, 300] {
            for empty in [0, kinds / 2, kinds] {
                let value = |cell: usize| match cell * cell % 89 * 7 % kinds {
                    kind if kind == empty => VoxelValue::EMPTY,
                    kind => solid(kind),
                };
                let values: Vec<_> = (0..1280).map(value).collect();
                let cells = Cells::from_values(values.iter().copied());
                for count in [1, 5, 16, 31, 32, 48, 64] {
                    for first in (0..values.len() - count).step_by(count) {
                        let wanted = (0..count)
                            .filter(|x| values[first + x].is_solid())
                            .fold(0, |bits, x| bits | 1 << x);
                        assert_eq!(cells.solid().row(first, count), wanted, "{kinds} {count}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_row_reads_alike_from_each_way_of_holding_it() {
        let values: Vec<_> = [0, 0, 3, 3, 3, 1, 0, 0].map(solid).into();
        let named = Cells::from_values(values.iter().copied());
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
