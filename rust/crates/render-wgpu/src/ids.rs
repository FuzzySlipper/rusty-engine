//! Maps and sets keyed by the renderer's own numbers: parts and render
//! handles, given out one after another. A frame looks each moving figure up
//! in them many times, where the standard hasher, made for keys a stranger
//! picks, took a tenth of the frame. The parts themselves lie so close that
//! a set of them is a bit each.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

use crate::tables::PartId;

pub(crate) type IdMap<K, V> = HashMap<K, V, BuildHasherDefault<IdHasher>>;
pub(crate) type IdSet<K> = HashSet<K, BuildHasherDefault<IdHasher>>;

/// Spreads a number over all bits: the maps read the lowest and the highest.
#[derive(Default)]
pub(crate) struct IdHasher(u64);

impl Hasher for IdHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        let (words, rest) = bytes.as_chunks::<8>();
        for word in words {
            self.write_u64(u64::from_le_bytes(*word));
        }
        if !rest.is_empty() {
            let mut word = [0; 8];
            word[..rest.len()].copy_from_slice(rest);
            self.write_u64(u64::from_le_bytes(word));
        }
    }

    fn write_u32(&mut self, number: u32) {
        self.write_u64(u64::from(number));
    }

    fn write_u64(&mut self, number: u64) {
        let spread = (self.0 ^ number).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        self.0 = spread ^ (spread >> 32);
    }
}

/// Parts, a bit each: they are numbered densely from 0. It goes through them
/// in their order, so whoever reads their rows does so too.
#[derive(Clone, Debug, Default)]
pub(crate) struct PartSet {
    words: Vec<u64>,
    count: usize,
}

impl PartSet {
    /// Whether it was not one of them.
    pub fn insert(&mut self, id: PartId) -> bool {
        let (word, bit) = (id as usize / 64, 1u64 << (id % 64));
        if word >= self.words.len() {
            self.words.resize(word + 1, 0);
        }
        let new = self.words[word] & bit == 0;
        self.words[word] |= bit;
        self.count += usize::from(new);
        new
    }

    /// Whether it was one of them.
    pub fn remove(&mut self, id: &PartId) -> bool {
        let was = self.contains(id);
        if was {
            self.words[*id as usize / 64] &= !(1 << (id % 64));
            self.count -= 1;
        }
        was
    }

    pub fn contains(&self, id: &PartId) -> bool {
        (self.words.get(*id as usize / 64)).is_some_and(|bits| bits >> (id % 64) & 1 == 1)
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn clear(&mut self) {
        self.words.clear();
        self.count = 0;
    }

    pub fn iter(&self) -> impl Iterator<Item = PartId> + '_ {
        let words = if self.is_empty() {
            &[]
        } else {
            &self.words[..]
        };
        bits(words.iter().copied())
    }

    /// Those of either.
    pub fn union<'a>(&'a self, other: &'a Self) -> impl Iterator<Item = PartId> + 'a {
        let word = |of: &Self, at: usize| of.words.get(at).copied().unwrap_or(0);
        let words = self.words.len().max(other.words.len());
        bits((0..words).map(move |at| word(self, at) | word(other, at)))
    }

    pub fn retain(&mut self, keep: impl Fn(&PartId) -> bool) {
        for (at, word) in self.words.iter_mut().enumerate() {
            for id in bits([*word].into_iter()) {
                if !keep(&(id + at as PartId * 64)) {
                    *word &= !(1 << id);
                    self.count -= 1;
                }
            }
        }
    }
}

/// The places of the bits set in `words`.
fn bits(words: impl Iterator<Item = u64>) -> impl Iterator<Item = PartId> {
    (0..).step_by(64).zip(words).flat_map(|(first, word)| {
        let after = |word: &u64| Some(word & (word - 1)).filter(|rest| *rest != 0);
        std::iter::successors(Some(word).filter(|word| *word != 0), after)
            .map(move |word| first + word.trailing_zeros())
    })
}

impl PartialEq for PartSet {
    fn eq(&self, other: &Self) -> bool {
        self.count == other.count && self.iter().eq(other.iter())
    }
}

impl Extend<PartId> for PartSet {
    fn extend<T: IntoIterator<Item = PartId>>(&mut self, ids: T) {
        for id in ids {
            self.insert(id);
        }
    }
}

impl FromIterator<PartId> for PartSet {
    fn from_iter<T: IntoIterator<Item = PartId>>(ids: T) -> Self {
        let mut set = Self::default();
        set.extend(ids);
        set
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_set_holds_what_a_hash_set_does() {
        let mut state = 9u32;
        let mut below = |most: u32| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 8) % most
        };
        let (mut set, mut other) = (PartSet::default(), std::collections::BTreeSet::new());
        for _ in 0..4_000 {
            let id = below(700);
            match below(3) {
                0 => assert_eq!(set.remove(&id), other.remove(&id)),
                _ => assert_eq!(set.insert(id), other.insert(id)),
            }
            assert_eq!(set.contains(&id), other.contains(&id));
            assert_eq!(set.is_empty(), other.is_empty());
        }
        assert!(set.iter().eq(other.iter().copied()));
        set.retain(|id| id % 3 == 0);
        other.retain(|id| id % 3 == 0);
        assert!(set.iter().eq(other.iter().copied()));
        let far: PartSet = [5, 900, 64].into_iter().collect();
        other.extend(far.iter());
        assert!(set.union(&far).eq(other.iter().copied()));
        assert!(!set.is_empty() && PartSet::default().is_empty());
    }
}
