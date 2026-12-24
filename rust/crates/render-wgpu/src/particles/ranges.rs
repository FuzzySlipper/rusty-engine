//! Runs of places taken from a line of them and given back.

use std::collections::BTreeMap;
use std::ops::Range;

/// The free runs under `end`, by their first place; past `end` nothing was
/// ever taken.
#[derive(Default)]
pub(super) struct Ranges {
    free: BTreeMap<u32, u32>,
    end: u32,
}

impl Ranges {
    /// How far the places taken so far reach: what a buffer must hold.
    pub fn end(&self) -> u32 {
        self.end
    }

    /// `count` places in a row: the first free run they fit, or past the
    /// end, but none past `limit`.
    pub fn take(&mut self, count: u32, limit: u32) -> Option<Range<u32>> {
        let fit = (self.free.iter())
            .find(|(_, free)| **free >= count)
            .map(|(first, free)| (*first, *free));
        if let Some((first, free)) = fit {
            self.free.remove(&first);
            if free > count {
                self.free.insert(first + count, free - count);
            }
            return Some(first..first + count);
        }
        // The last free run may reach the end.
        let first = match self.free.last_key_value() {
            Some((first, free)) if first + free == self.end => *first,
            _ => self.end,
        };
        if first.checked_add(count)? > limit {
            return None;
        }
        self.free.remove(&first);
        self.end = first + count;
        Some(first..self.end)
    }

    pub fn give(&mut self, range: Range<u32>) {
        let (mut first, mut count) = (range.start, range.end - range.start);
        if let Some((before, free)) = self.free.range(..first).next_back() {
            if before + free == first {
                (first, count) = (*before, free + count);
            }
        }
        if let Some(free) = self.free.remove(&range.end) {
            count += free;
        }
        self.free.insert(first, count);
    }
}

#[cfg(test)]
mod tests {
    use super::Ranges;

    #[test]
    fn what_is_given_back_is_taken_again_whole() {
        let mut ranges = Ranges::default();
        let a = ranges.take(4, 16).unwrap();
        let b = ranges.take(4, 16).unwrap();
        let c = ranges.take(4, 16).unwrap();
        assert_eq!((a.clone(), b.clone(), c.clone()), (0..4, 4..8, 8..12));
        ranges.give(a);
        ranges.give(b);
        // The two runs are one, and what they lack is past the end.
        assert_eq!(ranges.take(8, 16), Some(0..8));
        ranges.give(c);
        assert_eq!(ranges.take(8, 16), Some(8..16));
        assert_eq!(ranges.take(1, 16), None);
        assert_eq!(ranges.end(), 16);
    }
}
