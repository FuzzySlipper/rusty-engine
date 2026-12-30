//! What a fire did to cells, read to be kept and put back later, into the same
//! fire or another. Flames in the air are not of it, nor what lit them.

use crate::{
    bodies::Skin,
    cells::{cell_of, chunk_of, Spot},
    step::WARM,
    Cell, Fire, Plot, Put, CELLS,
};

impl Skin {
    /// Whether nothing happened to it: another of its kind is as good.
    pub fn is_new(&self) -> bool {
        self.cover == 0
            && self.left == 1.0
            && self.wet <= 0.0
            && self.warm <= WARM
            && self.fire <= 0.0
            && self.creep <= 0.0
    }
}

impl Plot {
    fn look_at(&self, index: usize, rained: &[(usize, f32)]) -> Skin {
        let hot = self.hot.as_ref();
        let wet = rained.iter().find(|(at, _)| *at == index);
        Skin {
            kind: self.kinds[index],
            cover: self.covers[index],
            left: self.left[index],
            coat: self.coat[index],
            wet: wet.map_or(self.wet[index], |(_, wet)| *wet),
            warm: hot.map_or(0.0, |hot| hot.warm[index]),
            fire: hot.map_or(0.0, |hot| hot.fire[index]),
            creep: hot.map_or(0.0, |hot| hot.creep[index]),
        }
    }
}

impl Fire {
    /// The rain a chunk that sleeps has missed, which it is given as it wakes.
    fn missed(&self, slot: u32) -> Vec<(usize, f32)> {
        let plot = self.chunks.get(slot);
        let more = self.damp - plot.damp;
        if plot.hot.is_some() || more == 0.0 {
            return Vec::new();
        }
        self.rained(slot, more)
    }

    /// Every cell of a body as it is now, x first, then y, then z, and how many
    /// there are each way.
    pub fn body_cells(&self, id: u64) -> Option<([u32; 3], Vec<Skin>)> {
        let body = self.bodies.get(&id)?;
        let mut skins = body.skins().to_vec();
        let mut last: Option<(u32, Vec<(usize, f32)>)> = None;
        for (own, spot) in body.stands() {
            if !self.chunks.has(spot.slot) {
                continue;
            }
            let plot = self.chunks.get(spot.slot);
            if plot.bodies.get(&spot.index) != Some(&(id, *own)) {
                continue;
            }
            if last.as_ref().is_none_or(|(slot, _)| *slot != spot.slot) {
                last = Some((spot.slot, self.missed(spot.slot)));
            }
            let rained = last.as_ref().map_or(&[][..], |(_, rained)| rained);
            skins[*own as usize] = plot.look_at(usize::from(spot.index), rained);
        }
        Some((body.size(), skins))
    }

    /// The cells of ground in a box that something happened to, as far as the
    /// ground is known. `max` is past the last.
    pub fn ground_cells(&self, min: Cell, max: Cell) -> Vec<(Cell, Skin)> {
        let (first, last) = (chunk_of(min), chunk_of(max.map(|along| along - 1)));
        let mut cells = Vec::new();
        for slot in self.chunks.slots() {
            let chunk = self.chunks.at(slot);
            if (0..3).any(|axis| !(first[axis]..=last[axis]).contains(&chunk[axis])) {
                continue;
            }
            let (plot, rained) = (self.chunks.get(slot), self.missed(slot));
            for index in 0..CELLS {
                let cell = cell_of(chunk, index);
                let inside = (0..3).all(|axis| (min[axis]..max[axis]).contains(&cell[axis]));
                if !inside || plot.kinds[index] == 0 || plot.bodies.contains_key(&(index as u16)) {
                    continue;
                }
                let skin = plot.look_at(index, &rained);
                if !skin.is_new() {
                    cells.push((cell, skin));
                }
            }
        }
        cells
    }

    /// Whether a kind is what another chars to.
    pub fn is_char(&self, kind: u8) -> bool {
        let mut chars = self.matter.iter().flatten().map(|matter| matter.chars);
        kind != 0 && chars.any(|char| char == Some(kind))
    }

    /// Joules a cell still gives as it burns out, of which so much is there.
    pub fn fuel(&self, skin: &Skin, filled: f32) -> f32 {
        let all = |kind: u8| {
            let matter = self.matter[usize::from(kind)].filter(|matter| !matter.breaks);
            matter.map_or(0.0, |of| of.power * of.seconds * self.edge * self.edge)
        };
        let chars = self.matter[usize::from(skin.kind)].and_then(|matter| matter.chars);
        let cell = match chars {
            Some(char) if skin.left > 0.5 => (skin.left - 0.5) * all(skin.kind) + 0.5 * all(char),
            _ => skin.left * all(skin.kind),
        };
        let cover = if skin.cover == 0 {
            0.0
        } else {
            skin.coat * all(skin.cover)
        };
        cell * filled + cover
    }

    /// Joules all of a body's cells still give, by what [`Fire::body_cells`]
    /// gave.
    pub fn fuel_of(&self, id: u64, skins: &[Skin]) -> f64 {
        let filled = self.bodies.get(&id).map_or(&[][..], |body| body.filled());
        (skins.iter().enumerate())
            .map(|(index, skin)| {
                let filled = filled.get(index).copied().unwrap_or(1.0);
                f64::from(self.fuel(skin, filled))
            })
            .sum()
    }

    /// What was kept of a cell, for the one that is there now: of another kind
    /// it keeps the heat, the water and the cover. None where neither it nor a
    /// cover on it burns.
    fn suits(&self, kind: u8, kept: &Skin) -> Option<Skin> {
        let burns = |kind: u8| kind != 0 && self.matter[usize::from(kind)].is_some();
        let cover = if burns(kept.cover) { kept.cover } else { 0 };
        if kind == 0 || (cover == 0 && !burns(kind)) {
            return None;
        }
        let chars = self.matter[usize::from(kept.kind)].and_then(|matter| matter.chars);
        let left = if kept.kind == kind {
            kept.left
        } else if chars == Some(kind) {
            kept.left.min(0.5)
        } else {
            1.0
        };
        Some(Skin {
            kind,
            left,
            cover,
            ..*kept
        })
    }

    /// Puts back what was kept of a body's cells, each by which of its own it
    /// is. Cells that are gone, or have nothing that burns, stay as they are.
    pub fn put_body(&mut self, id: u64, kept: impl IntoIterator<Item = ([u32; 3], Skin)>) {
        self.lift(id);
        let Some(mut body) = self.bodies.remove(&id) else {
            return;
        };
        for (own, kept) in kept {
            if let Some(skin) = body.skin(own) {
                if let Some(suits) = self.suits(skin.kind, &kept) {
                    *skin = suits;
                }
            }
        }
        // It is not at rest before those that are hot stand somewhere.
        body.waits_hot |= body.skins().iter().any(Skin::is_hot);
        self.bodies.insert(id, body);
    }

    /// The same for cells of the ground, as soon as that is known.
    pub fn put_ground(&mut self, kept: impl IntoIterator<Item = (Cell, Skin)>) {
        for (cell, skin) in kept {
            self.put(vec![cell], Put::Skin(skin));
        }
    }

    pub(crate) fn settle_skin(&mut self, spot: Spot, kept: &Skin) {
        let (plot, index) = (self.chunks.get(spot.slot), usize::from(spot.index));
        if plot.bodies.contains_key(&spot.index) {
            return;
        }
        let Some(skin) = self.suits(plot.kinds[index], kept) else {
            return;
        };
        if skin.is_hot() {
            self.wake(spot.slot);
        } else {
            self.catch_up(spot.slot);
        }
        let plot = self.chunks.get_mut(spot.slot);
        plot.stand(index, &skin);
        plot.touched = true;
    }
}
