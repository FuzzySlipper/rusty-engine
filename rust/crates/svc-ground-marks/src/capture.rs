//! The marks as bytes, for a product's save.

use crate::{settled, Cell, Grid, GroundMarks, Tile, TileKey, CELLS, MOST_GROUNDS};

/// What the bytes begin with; another layout takes another number.
const LAYOUT: u32 = 1;
/// The layout, the tiles, the cell size and the level height.
const HEADER_WORDS: usize = 6;

impl GroundMarks {
    /// Every mark, as bytes [`GroundMarks::restore`] takes. What was laid
    /// into them is worked out first.
    pub fn capture(&mut self) -> Vec<u8> {
        while self.settle(usize::MAX) {}
        let mut words = vec![
            LAYOUT,
            self.tiles.len() as u32,
            self.grid.cell_size.to_bits() as u32,
            (self.grid.cell_size.to_bits() >> 32) as u32,
            self.grid.level_height.to_bits() as u32,
            (self.grid.level_height.to_bits() >> 32) as u32,
        ];
        for (key, tile) in &self.tiles {
            words.extend([key.level as u32, key.z as u32, key.x as u32]);
            // Runs: untouched cells, then marked ones and those themselves.
            let laid = self.laid(tile);
            let mut at = 0;
            while at < CELLS {
                let clear = tile.cells[at..]
                    .iter()
                    .take_while(|cell| **cell == Cell::default())
                    .count();
                let marked = tile.cells[at + clear..]
                    .iter()
                    .take_while(|cell| **cell != Cell::default())
                    .count();
                words.push(clear as u32 | (marked as u32) << 16);
                words.extend(tile.cells[at + clear..][..marked].iter().map(|cell| {
                    let mark = settled(*cell, &laid);
                    let cell = Cell::new(mark.pressed, mark.rim, mark.ground);
                    u32::from(cell.pressed) | u32::from(cell.beside) << 16
                }));
                at += clear + marked;
            }
        }
        words.iter().flat_map(|word| word.to_le_bytes()).collect()
    }

    /// The marks of a [`GroundMarks::capture`] in place of these; whether the
    /// bytes hold any, for a grid of these cells and levels. The oldest order
    /// is not kept.
    pub fn restore(&mut self, bytes: &[u8]) -> bool {
        let Some(tiles) = read(bytes, &self.grid, self.filled) else {
            return false;
        };
        self.clear();
        self.changed.extend(tiles.iter().map(|(key, _)| *key));
        self.tiles.extend(tiles);
        self.forget();
        true
    }
}

fn read(
    bytes: &[u8],
    grid: &Grid,
    filled: [f64; MOST_GROUNDS + 1],
) -> Option<Vec<(TileKey, Tile)>> {
    let (words, _) = bytes.as_chunks::<4>();
    let mut words = words.iter().map(|word| u32::from_le_bytes(*word));
    let header: Vec<u32> = words.by_ref().take(HEADER_WORDS).collect();
    let [layout, count, cell_low, cell_high, level_low, level_high] = header[..] else {
        return None;
    };
    let float = |low: u32, high: u32| f64::from_bits(u64::from(low) | u64::from(high) << 32);
    if layout != LAYOUT
        || float(cell_low, cell_high) != grid.cell_size
        || float(level_low, level_high) != grid.level_height
    {
        return None;
    }
    let mut tiles = Vec::new();
    for _ in 0..count {
        let key = TileKey {
            level: words.next()? as i32,
            z: words.next()? as i32,
            x: words.next()? as i32,
        };
        let mut cells = Vec::with_capacity(CELLS);
        let mut grounds = 0;
        while cells.len() < CELLS {
            let run = words.next()?;
            let (clear, marked) = ((run & 0xffff) as usize, (run >> 16) as usize);
            if clear + marked == 0 || cells.len() + clear + marked > CELLS {
                return None;
            }
            cells.resize(cells.len() + clear, Cell::default());
            for _ in 0..marked {
                let word = words.next()?;
                let cell = Cell {
                    pressed: word as u16,
                    beside: (word >> 16) as u16,
                };
                grounds |= 1 << cell.ground();
                cells.push(cell);
            }
        }
        tiles.push((
            key,
            Tile {
                cells,
                pressed_at: 0,
                filled,
                grounds,
            },
        ));
    }
    Some(tiles)
}
