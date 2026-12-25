//! The air that chunks of cells stand in, and what the fire gives to it: by
//! bodies of air and parts of walls, few beside the cells that are of each.

use std::{
    collections::BTreeMap,
    sync::{Arc, LazyLock},
};

use crate::{
    cells::{chunk_of, index_of, Cell},
    Air, CELLS,
};

/// What a chunk's cells are of, by number.
#[derive(Debug, Clone, PartialEq)]
pub struct Airs {
    /// The number of each cell: x fastest, then y, then z.
    pub of: Arc<[u16; CELLS]>,
    /// The air of each number.
    pub airs: Vec<Air>,
}

impl Airs {
    /// A chunk that is all in the same.
    pub fn same(air: Air) -> Self {
        static ONE: LazyLock<Arc<[u16; CELLS]>> = LazyLock::new(|| Arc::new([0; CELLS]));
        Self {
            of: ONE.clone(),
            airs: vec![air],
        }
    }

    pub(crate) fn at(&self, index: usize) -> &Air {
        &self.airs[usize::from(self.of[index])]
    }
}

/// What the air of a body of it got, or a part of a wall: joules, grams of
/// smoke, joules burnt there, which use the air up, and grams of steam.
pub type Gift = [f64; 4];

/// What the fire gave to the parts of chunks, by their numbers in the [`Airs`]
/// it ran in.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Given(pub BTreeMap<Cell, Vec<Gift>>);

/// The airs of a run, asked for as the fire comes to them, and what it gave
/// them.
pub(crate) struct Sky<'a> {
    ask: &'a mut dyn FnMut(Cell) -> Airs,
    places: BTreeMap<Cell, usize>,
    /// The chunk looked for last, for they come in runs.
    last: Option<(Cell, usize)>,
    airs: Vec<Airs>,
    given: Vec<Vec<Gift>>,
}

impl<'a> Sky<'a> {
    pub fn new(ask: &'a mut dyn FnMut(Cell) -> Airs) -> Self {
        Self {
            ask,
            places: BTreeMap::new(),
            last: None,
            airs: Vec::new(),
            given: Vec::new(),
        }
    }

    /// The number that a chunk has here.
    pub fn find(&mut self, chunk: Cell) -> usize {
        if let Some((_, found)) = self.last.filter(|last| last.0 == chunk) {
            return found;
        }
        let found = *self.places.entry(chunk).or_insert_with(|| {
            let airs = (self.ask)(chunk);
            self.given.push(vec![[0.0; 4]; airs.airs.len()]);
            self.airs.push(airs);
            self.airs.len() - 1
        });
        self.last = Some((chunk, found));
        found
    }

    pub fn airs(&self, chunk: usize) -> &Airs {
        &self.airs[chunk]
    }

    pub fn at(&mut self, cell: Cell) -> Air {
        let chunk = self.find(chunk_of(cell));
        *self.airs[chunk].at(index_of(cell))
    }

    /// Gives something to what a cell is part of.
    pub fn give(&mut self, chunk: usize, index: usize, gift: [f32; 4]) {
        let part = usize::from(self.airs[chunk].of[index]);
        for (all, more) in self.given[chunk][part].iter_mut().zip(gift) {
            *all += f64::from(more);
        }
    }

    pub fn warm(&mut self, chunk: usize, index: usize, joules: f64) {
        let part = usize::from(self.airs[chunk].of[index]);
        self.given[chunk][part][0] += joules;
    }

    pub fn into_given(self) -> Given {
        let mut given = self.given;
        let taken = self.places.into_iter();
        Given(
            taken
                .map(|(chunk, at)| (chunk, std::mem::take(&mut given[at])))
                .collect(),
        )
    }
}
