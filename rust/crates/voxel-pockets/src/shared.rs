use std::{iter, ops::Index, sync::Arc};

/// Things a copy of the list copies one by one, once one of them is another.
const BLOCK: usize = 64;

/// A list whose copies share what is in it: a copy costs a few hundred counts
/// for tens of thousands of things, and changing one of them those of its
/// block.
#[derive(Debug)]
pub(crate) struct Shared<T> {
    blocks: Vec<Arc<[Arc<T>]>>,
    len: usize,
}

impl<T> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Self {
            blocks: self.blocks.clone(),
            len: self.len,
        }
    }
}

impl<T> Default for Shared<T> {
    fn default() -> Self {
        Self {
            blocks: Vec::new(),
            len: 0,
        }
    }
}

impl<T> From<Vec<Arc<T>>> for Shared<T> {
    fn from(all: Vec<Arc<T>>) -> Self {
        Self {
            blocks: all.chunks(BLOCK).map(Arc::from).collect(),
            len: all.len(),
        }
    }
}

impl<T> Index<usize> for Shared<T> {
    type Output = T;

    fn index(&self, at: usize) -> &T {
        &self.blocks[at / BLOCK][at % BLOCK]
    }
}

impl<T> Shared<T> {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.blocks
            .iter()
            .flat_map(|block| block.iter())
            .map(|of| &**of)
    }

    /// Puts another thing there, and gives the one that was.
    pub fn replace(&mut self, at: usize, new: T) -> Arc<T> {
        let block = Arc::make_mut(&mut self.blocks[at / BLOCK]);
        std::mem::replace(&mut block[at % BLOCK], Arc::new(new))
    }

    /// Where this is not what `other`, a list as long, has there.
    pub fn others<'a>(&'a self, other: &'a Self) -> impl Iterator<Item = usize> + 'a {
        let blocks = iter::zip(&self.blocks, &other.blocks).enumerate();
        blocks
            .filter(|(_, (is, was))| !Arc::ptr_eq(is, was))
            .flat_map(|(block, (is, was))| {
                (iter::zip(is.iter(), was.iter()).enumerate())
                    .filter(|(_, (is, was))| !Arc::ptr_eq(is, was))
                    .map(move |(at, _)| block * BLOCK + at)
            })
    }
}
