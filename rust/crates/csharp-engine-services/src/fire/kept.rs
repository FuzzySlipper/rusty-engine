//! A fire's cells as bytes, for a product's save: those of a body by its own
//! cells, those of a box by its voxels.
//!
//! A version; how many cells of the body a cell here is of along each side, and
//! which of those the body starts with; the cells along each side of all; how
//! many are told of; and each of those: its number (x first, then y, then z)
//! after the one before, its material slot, a bit for each number that follows,
//! and those numbers. Little-endian, a number that is not there is as in a cell
//! that nothing happened to. Of a solid that does not burn and has a cover that
//! does, one more bit says that its slot is not told.

use flow_fire::Skin;

use super::worker::Blocks;

const VERSION: u32 = 1;
/// High bit on the serialized `side` word marks a coarse body whose cells were
/// subdivided into `split³` fire cells (`side == 1, split > 1`). Version 1
/// bytes with `split == 1` remain bit-for-bit identical.
const SPLIT_TAG: u32 = 1 << 31;
const COVER: u8 = 1 << 5;
const PLAIN: u8 = 1 << 6;

/// A cell with the slots of what it and its cover are of.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Kept {
    pub(super) own: [u32; 3],
    /// None for a solid that does not burn: its cover does.
    pub(super) slot: Option<u16>,
    pub(super) cover: Option<u16>,
    /// Its kinds say nothing.
    pub(super) skin: Skin,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Keepsake {
    pub(super) blocks: Blocks,
    pub(super) size: [u32; 3],
    /// In order of their numbers.
    pub(super) cells: Vec<Kept>,
}

impl Keepsake {
    pub(super) fn write(&self, bytes: &mut Vec<u8>) {
        let Blocks { side, split, phase } = self.blocks;
        let scale_word = if split > 1 { SPLIT_TAG | split } else { side };
        let [wide, high, _] = self.size;
        let head = [VERSION, scale_word]
            .into_iter()
            .chain(phase)
            .chain(self.size);
        for word in head.chain([self.cells.len() as u32]) {
            bytes.extend(word.to_le_bytes());
        }
        let mut last = 0;
        for cell in &self.cells {
            let [x, y, z] = cell.own;
            let number = x + wide * (y + high * z);
            bytes.extend((number - std::mem::replace(&mut last, number)).to_le_bytes());
            bytes.extend(cell.slot.unwrap_or(0).to_le_bytes());
            let skin = &cell.skin;
            let numbers = [
                (skin.left, 1.0),
                (skin.wet, 0.0),
                (skin.warm, 0.0),
                (skin.fire, 0.0),
                (skin.creep, 0.0),
            ];
            let mut has = if cell.cover.is_some() { COVER } else { 0 };
            if cell.slot.is_none() {
                has |= PLAIN;
            }
            for (bit, (is, new)) in numbers.iter().enumerate() {
                has |= u8::from(is != new) << bit;
            }
            bytes.push(has);
            for (is, _) in numbers.iter().filter(|(is, new)| is != new) {
                bytes.extend(is.to_le_bytes());
            }
            if let Some(cover) = cell.cover {
                bytes.extend(cover.to_le_bytes());
                bytes.extend(skin.coat.to_le_bytes());
            }
        }
    }

    /// None for bytes of another version, or that are not whole.
    pub(super) fn read(mut bytes: &[u8]) -> Option<Self> {
        let from = &mut bytes;
        if word(from)? != VERSION {
            return None;
        }
        let raw_scale = word(from)?;
        let (side, split) = if raw_scale & SPLIT_TAG != 0 {
            (1, raw_scale & !SPLIT_TAG)
        } else {
            (raw_scale, 1)
        };
        let mut three = || Some([word(from)?, word(from)?, word(from)?]);
        let (phase, size) = (three()?, three()?);
        let [wide, high, _] = size;
        let count = word(from)?;
        if side == 0 || split == 0 || wide == 0 || high == 0 {
            return None;
        }
        let mut cells = Vec::new();
        let mut number = 0u32;
        for _ in 0..count {
            number = number.checked_add(word(from)?)?;
            let slot = u16::from_le_bytes(take(from)?);
            let [has] = take(from)?;
            let mut real = |bit: u8, new: f32| {
                if has >> bit & 1 == 0 {
                    return Some(new);
                }
                take(from).map(f32::from_le_bytes)
            };
            let mut skin = Skin {
                kind: 0,
                cover: 0,
                coat: 1.0,
                left: real(0, 1.0)?,
                wet: real(1, 0.0)?,
                warm: real(2, 0.0)?,
                fire: real(3, 0.0)?,
                creep: real(4, 0.0)?,
            };
            let mut cover = None;
            if has & COVER != 0 {
                cover = Some(u16::from_le_bytes(take(from)?));
                skin.coat = f32::from_le_bytes(take(from)?);
            }
            let own = [number % wide, number / wide % high, number / wide / high];
            cells.push(Kept {
                own,
                slot: (has & PLAIN == 0).then_some(slot),
                cover,
                skin,
            });
        }
        let blocks = Blocks { side, split, phase };
        Some(Self {
            blocks,
            size,
            cells,
        })
    }

    /// The cells by the blocks they are in now, where a body's were told apart
    /// by others: of two that come together the one more on fire.
    pub(super) fn by(mut self, blocks: Blocks) -> Vec<Kept> {
        if self.blocks == blocks {
            return self.cells;
        }
        let body_cell_of = |own: [u32; 3]| -> [u32; 3] {
            if self.blocks.split > 1 {
                own.map(|along| along / self.blocks.split)
            } else {
                [0, 1, 2].map(|axis| {
                    let along = own[axis] * self.blocks.side + self.blocks.side / 2;
                    along.saturating_sub(self.blocks.phase[axis])
                })
            }
        };
        if blocks.split > 1 {
            let mut expanded = Vec::with_capacity(self.cells.len());
            for cell in self.cells {
                if self.blocks.split > 1 {
                    let to = blocks.split;
                    let from = self.blocks.split;
                    let span = |axis: usize| {
                        let start = cell.own[axis] * to / from;
                        let end = ((cell.own[axis] + 1) * to / from).max(start + 1);
                        start..end
                    };
                    for z in span(2) {
                        for y in span(1) {
                            for x in span(0) {
                                expanded.push(Kept {
                                    own: [x, y, z],
                                    ..cell
                                });
                            }
                        }
                    }
                } else {
                    let base = body_cell_of(cell.own).map(|along| along * blocks.split);
                    for dz in 0..blocks.split {
                        for dy in 0..blocks.split {
                            for dx in 0..blocks.split {
                                expanded.push(Kept {
                                    own: [base[0] + dx, base[1] + dy, base[2] + dz],
                                    ..cell
                                });
                            }
                        }
                    }
                }
            }
            self.cells = expanded;
        } else {
            for cell in &mut self.cells {
                cell.own = blocks.of(body_cell_of(cell.own));
            }
        }
        let heat = |cell: &Kept| (cell.skin.fire, cell.skin.warm);
        self.cells.sort_by(|a, b| {
            let (one, other) = (heat(a), heat(b));
            (a.own.cmp(&b.own))
                .then(other.0.total_cmp(&one.0))
                .then(other.1.total_cmp(&one.1))
        });
        self.cells.dedup_by_key(|cell| cell.own);
        self.cells
    }
}

fn take<const N: usize>(from: &mut &[u8]) -> Option<[u8; N]> {
    let (first, rest) = from.split_first_chunk()?;
    *from = rest;
    Some(*first)
}

fn word(from: &mut &[u8]) -> Option<u32> {
    take(from).map(u32::from_le_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keepsake() -> Keepsake {
        let new = Skin {
            kind: 0,
            cover: 0,
            left: 1.0,
            coat: 1.0,
            wet: 0.0,
            warm: 0.0,
            fire: 0.0,
            creep: 0.0,
        };
        let cell = |own, cover, skin| Kept {
            own,
            slot: Some(7),
            cover,
            skin,
        };
        let hot = Skin {
            left: 0.4,
            warm: 512.5,
            fire: 0.9,
            ..new
        };
        let wet = Skin {
            wet: 0.3,
            creep: 2.0,
            coat: 0.25,
            ..new
        };
        Keepsake {
            blocks: Blocks {
                side: 4,
                split: 1,
                phase: [1, 0, 3],
            },
            size: [5, 3, 9],
            cells: vec![cell([0, 0, 0], None, hot), cell([4, 2, 8], Some(9), wet)],
        }
    }

    #[test]
    fn a_keepsake_is_read_as_it_was_written() {
        let (kept, mut bytes) = (keepsake(), Vec::new());
        kept.write(&mut bytes);
        assert_eq!(Keepsake::read(&bytes), Some(kept));
        for short in 0..bytes.len() {
            assert_eq!(Keepsake::read(&bytes[..short]), None, "{short}");
        }
        bytes[0] = 2;
        assert_eq!(Keepsake::read(&bytes), None);
    }

    /// Saves of games have these bytes in them: a new layout is a new version,
    /// and this one is read for as long as a game may have it.
    #[test]
    fn the_first_version_is_read_for_good() {
        let mut bytes = Vec::new();
        for word in [1u32, 4, 1, 0, 3, 5, 3, 9, 2, 0] {
            bytes.extend(word.to_le_bytes());
        }
        bytes.extend([7, 0, 0b01101]);
        for real in [0.4f32, 512.5, 0.9] {
            bytes.extend(real.to_le_bytes());
        }
        bytes.extend(134u32.to_le_bytes());
        bytes.extend([7, 0, 0b110010]);
        for real in [0.3f32, 2.0] {
            bytes.extend(real.to_le_bytes());
        }
        bytes.extend([9, 0]);
        bytes.extend(0.25f32.to_le_bytes());
        assert_eq!(Keepsake::read(&bytes), Some(keepsake()));
    }

    #[test]
    fn a_cover_is_told_of_without_what_it_lies_on() {
        let (mut kept, mut bytes) = (keepsake(), Vec::new());
        kept.cells[1].slot = None;
        kept.write(&mut bytes);
        assert_eq!(Keepsake::read(&bytes), Some(kept));
    }

    #[test]
    fn cells_find_the_blocks_they_are_in_now() {
        let blocks = Blocks {
            side: 4,
            split: 1,
            phase: [0; 3],
        };
        let own: Vec<_> = keepsake().by(blocks).iter().map(|cell| cell.own).collect();
        assert_eq!(own, [[0, 0, 0], [4, 2, 7]]);
    }

    #[test]
    fn split_coarse_body_keepsake_roundtrips_and_maps() {
        let mut kept = keepsake();
        kept.blocks = Blocks {
            side: 1,
            split: 2,
            phase: [0; 3],
        };
        let mut bytes = Vec::new();
        kept.write(&mut bytes);
        assert_eq!(Keepsake::read(&bytes), Some(kept.clone()));
        let pooled = kept.by(Blocks {
            side: 1,
            split: 1,
            phase: [0; 3],
        });
        let own: Vec<_> = pooled.iter().map(|cell| cell.own).collect();
        assert_eq!(own, [[0, 0, 0], [2, 1, 4]]);
    }
}
