//! Bodies that burn: things of cells as large as the fire's that stand among
//! them any way round, and move.
//!
//! For each step a body's cells stand in the fire's cells of air that their
//! middles are in, and there they burn like any ground. As the body moves they
//! are taken up with what the fire did to them, and stood where they are now.
//! Of those that come to the same cell the one most on fire has it, and the
//! others wait, as do those in ground that is not known.

use crate::{
    cells::{chunk_of, index_of, Spot},
    step::WARM,
    Cell, Change, Fire, Plot, What,
};

/// Cells a body moves by and is taken to be where it was.
const SETTLED: f64 = 0.02;

/// Where a body stands, in cells: the corner of its first cell, and the ways
/// its cells go along x, y and z.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stance {
    pub corner: [f64; 3],
    pub axes: [[f64; 3]; 3],
}

impl Stance {
    /// Whether the cells of a body this large are where they were, all but.
    fn is_near(&self, other: &Self, size: [u32; 3]) -> bool {
        let near = |one: [f64; 3], two: [f64; 3], most: f64| {
            (0..3).all(|axis| (one[axis] - two[axis]).abs() <= most)
        };
        near(self.corner, other.corner, SETTLED)
            && (0..3).all(|way| {
                let most = SETTLED / f64::from(size[way]);
                near(self.axes[way], other.axes[way], most)
            })
    }

    /// The cell that the middle of one of the body's is in.
    fn cell(&self, own: [u32; 3]) -> Cell {
        let own = own.map(|along| f64::from(along) + 0.5);
        [0, 1, 2].map(|axis| {
            let along: f64 = (0..3).map(|way| self.axes[way][axis] * own[way]).sum();
            (self.corner[axis] + along).floor() as i32
        })
    }
}

/// What a body's cells were before they were its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Nothing the fire knows of.
    New,
    /// The ground's: its first cell was this one.
    Ground(Cell),
    /// Another body's, whose cell this was.
    Body(u64, [u32; 3]),
}

/// A cell with all the fire did to it, as it goes along with its body.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Skin {
    pub kind: u8,
    pub cover: u8,
    /// Shares of the cell and of what covers it that are left.
    pub left: f32,
    pub coat: f32,
    /// Kilograms of water a square metre.
    pub wet: f32,
    /// Kelvin over the outside, and how far it is in fire, up to 1.
    pub warm: f32,
    pub fire: f32,
    /// Kelvin a step that a front eating its way through adds.
    pub creep: f32,
}

impl Skin {
    pub(crate) fn new(kind: u8) -> Self {
        Self {
            kind,
            cover: 0,
            left: 1.0,
            coat: 1.0,
            wet: 0.0,
            warm: 0.0,
            fire: 0.0,
            creep: 0.0,
        }
    }

    pub(crate) fn is_hot(&self) -> bool {
        self.warm > WARM || self.fire > 0.0
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Body {
    size: [u32; 3],
    /// The kinds of its cells as last given, and the cells as they were when
    /// last taken up.
    given: Vec<u8>,
    skins: Vec<Skin>,
    /// How much of each cell is there ([`Fire::fill_body`]).
    filled: Vec<f32>,
    stance: Option<Stance>,
    /// Which of its cells stand, and where.
    stand: Vec<(u32, Spot)>,
    /// It has to be stood again.
    moved: bool,
    /// Some of its cells found no place, and some of those were hot.
    waits: bool,
    pub(crate) waits_hot: bool,
}

impl Body {
    fn index(&self, own: [u32; 3]) -> Option<usize> {
        let [x, y, z] = own.map(|along| along as usize);
        let [wide, high, deep] = self.size.map(|along| along as usize);
        (x < wide && y < high && z < deep).then_some(x + wide * (y + high * z))
    }

    fn own(&self, index: u32) -> [u32; 3] {
        own_of(self.size, index)
    }

    pub(crate) fn size(&self) -> [u32; 3] {
        self.size
    }

    pub(crate) fn skins(&self) -> &[Skin] {
        &self.skins
    }

    pub(crate) fn skin(&mut self, own: [u32; 3]) -> Option<&mut Skin> {
        self.index(own).map(|index| &mut self.skins[index])
    }

    pub(crate) fn stands(&self) -> &[(u32, Spot)] {
        &self.stand
    }

    pub(crate) fn filled(&self) -> &[f32] {
        &self.filled
    }

    /// Whether any of the chunks might have cells of it.
    fn is_near(&self, stance: &Stance, chunks: impl IntoIterator<Item = Cell>) -> bool {
        let corners = (0..8).map(|corner| {
            let far = [0, 1, 2].map(|axis| (corner >> axis & 1) * (self.size[axis] - 1));
            chunk_of(stance.cell(far))
        });
        let (mut low, mut high) = ([i32::MAX; 3], [i32::MIN; 3]);
        for corner in corners {
            for axis in 0..3 {
                low[axis] = low[axis].min(corner[axis]);
                high[axis] = high[axis].max(corner[axis]);
            }
        }
        (chunks.into_iter())
            .any(|at| (0..3).all(|axis| (low[axis]..=high[axis]).contains(&at[axis])))
    }
}

fn own_of(size: [u32; 3], index: u32) -> [u32; 3] {
    let [wide, high, _] = size;
    [index % wide, index / wide % high, index / (wide * high)]
}

impl Plot {
    fn is_free(&self, index: usize) -> bool {
        self.kinds[index] == 0
    }

    /// Takes a cell up and leaves air.
    fn lift(&mut self, index: usize) -> Skin {
        let mut skin = Skin {
            kind: self.kinds[index],
            cover: self.covers[index],
            left: self.left[index],
            coat: self.coat[index],
            wet: self.wet[index],
            ..Skin::new(0)
        };
        if let Some(hot) = &self.hot {
            (skin.warm, skin.fire, skin.creep) =
                (hot.warm[index], hot.fire[index], hot.creep[index]);
        }
        self.renew(index, 0, 0);
        self.bodies.remove(&(index as u16));
        skin
    }

    /// Stands a cell somewhere. The chunk is awake if that is hot.
    pub(crate) fn stand(&mut self, index: usize, skin: &Skin) {
        self.renew(index, skin.kind, skin.cover);
        self.left[index] = skin.left;
        self.coat[index] = skin.coat;
        self.wet[index] = skin.wet;
        if let Some(hot) = &mut self.hot {
            hot.warm[index] = skin.warm;
            hot.creep[index] = skin.creep;
            hot.catches(index, skin.fire);
        }
    }
}

impl Fire {
    /// Puts a body in, or says of what kinds the cells of one that is in are
    /// now, x first, then y, then z: those that are not as they were last given
    /// are new. It burns once it stands somewhere ([`Fire::stand`]). What the
    /// fire did to cells it took over, and nobody was told of in time, is told
    /// of the body.
    pub fn set_body(&mut self, id: u64, size: [u32; 3], kinds: Vec<u8>, origin: Origin) {
        self.lift(id);
        if let Some(body) = self.bodies.get_mut(&id).filter(|body| body.size == size) {
            for (index, is) in kinds.iter().enumerate() {
                if body.given[index] != *is && body.skins[index].kind != *is {
                    body.skins[index] = Skin::new(*is);
                }
            }
            body.given = kinds;
            body.moved = true;
            return;
        }
        if let Origin::Body(parent, _) = origin {
            self.lift(parent);
        }
        let mut skins = Vec::with_capacity(kinds.len());
        for (index, kind) in kinds.iter().enumerate() {
            let own = own_of(size, index as u32);
            let was = match origin {
                _ if *kind == 0 => None,
                Origin::New => None,
                Origin::Ground(first) => {
                    self.ground_at([0, 1, 2].map(|axis| first[axis] + own[axis] as i32))
                }
                Origin::Body(parent, first) => self.bodies.get(&parent).and_then(|parent| {
                    let was = parent.index([0, 1, 2].map(|axis| first[axis] + own[axis]))?;
                    Some((parent.given[was], parent.skins[was]))
                }),
            };
            // It took over what it says it is, or what the fire made of that.
            let was = was.filter(|(given, skin)| given == kind || skin.kind == *kind);
            let skin = was.map_or(Skin::new(*kind), |(_, skin)| skin);
            self.owns_up(Some((id, own)), [0; 3], *kind, skin.kind);
            skins.push(skin);
        }
        let body = Body {
            size,
            given: kinds,
            skins,
            filled: Vec::new(),
            stance: None,
            stand: Vec::new(),
            moved: true,
            waits: false,
            waits_hot: false,
        };
        self.bodies.insert(id, body);
    }

    /// Readies a box of a body's cells, from its first up to but not with its
    /// last, to be said to be of this kind ([`Fire::set_body`]). They stand for
    /// one voxel: they stay as they are if it became that while some of them had
    /// not, and are all new otherwise, those that had too.
    pub fn retell_body(&mut self, id: u64, [min, max]: [[u32; 3]; 2], kind: u8, stay: bool) {
        self.lift(id);
        let Some(body) = self.bodies.get_mut(&id) else {
            return;
        };
        for z in min[2]..max[2] {
            for y in min[1]..max[1] {
                for x in min[0]..max[0] {
                    let Some(index) = body.index([x, y, z]) else {
                        continue;
                    };
                    body.given[index] = kind;
                    if !stay {
                        body.skins[index] = Skin::new(kind);
                    }
                }
            }
        }
    }

    /// Says how much of each of a body's cells there is, of 1: what is thin
    /// burns out sooner. All of it before that is said.
    pub fn fill_body(&mut self, id: u64, filled: Vec<f32>) {
        if let Some(body) = self.bodies.get_mut(&id) {
            body.filled = filled;
        }
    }

    /// How much there is of what stands at a spot.
    pub(crate) fn filled_at(&self, spot: Spot) -> f32 {
        let plot = self.chunks.get(spot.slot);
        if let Some((id, own)) = plot.bodies.get(&spot.index) {
            return self
                .bodies
                .get(id)
                .and_then(|body| body.filled.get(*own as usize))
                .map_or(1.0, |filled| filled.max(f32::MIN_POSITIVE));
        }
        plot.given.filled.as_ref().map_or(1.0, |filled| {
            (f32::from(filled[usize::from(spot.index)]) / 255.0).max(f32::MIN_POSITIVE)
        })
    }

    /// Says where a body stands now.
    pub fn stand(&mut self, id: u64, stance: Stance) {
        if let Some(body) = self.bodies.get_mut(&id) {
            let stays = body
                .stance
                .is_some_and(|was| was.is_near(&stance, body.size));
            if !stays {
                body.moved = true;
                body.stance = Some(stance);
            }
        }
    }

    /// How many cells a body fills where it stands, with those that went from
    /// it and those in ground that is not known, and without what is in ground
    /// that is solid.
    pub fn fills(&self, id: u64) -> usize {
        let Some((body, stance)) =
            (self.bodies.get(&id)).and_then(|body| body.stance.map(|stance| (body, stance)))
        else {
            return 0;
        };
        let mut cells: Vec<Cell> = (0..body.skins.len() as u32)
            .map(|index| stance.cell(own_of(body.size, index)))
            .collect();
        cells.sort_unstable();
        cells.dedup();
        cells.retain(|cell| {
            self.chunks.spot(*cell).is_none_or(|spot| {
                let plot = self.chunks.get(spot.slot);
                let own = plot.bodies.get(&spot.index);
                own.map_or(plot.is_free(usize::from(spot.index)), |(of, _)| *of == id)
            })
        });
        cells.len()
    }

    pub fn remove_body(&mut self, id: u64) {
        self.lift(id);
        self.bodies.remove(&id);
    }

    /// A cell of the ground, as it was given and as it is.
    fn ground_at(&mut self, cell: Cell) -> Option<(u8, Skin)> {
        let spot = self.chunks.spot(cell)?;
        self.catch_up(spot.slot);
        let (plot, index) = (self.chunks.get_mut(spot.slot), usize::from(spot.index));
        if plot.bodies.contains_key(&spot.index) {
            return None;
        }
        // The ground is told of what went from it by itself.
        let skin = plot.lift(index);
        plot.stand(index, &skin);
        Some((plot.given.kinds[index], skin))
    }

    /// Tells of what the fire made of a cell while it was another's.
    fn owns_up(&mut self, body: Option<(u64, [u32; 3])>, cell: Cell, told: u8, kind: u8) {
        if told == kind {
            return;
        }
        let chars = self.matter[usize::from(told)].and_then(|matter| matter.chars);
        self.changes.push(Change {
            cell,
            body,
            what: if chars == Some(kind) {
                What::Charred
            } else {
                What::Burnt
            },
            kind,
        });
    }

    /// Whose cell stands at a spot, if a body's does.
    pub(crate) fn body_at(&self, spot: Spot) -> Option<(u64, [u32; 3])> {
        let (id, index) = *self.chunks.get(spot.slot).bodies.get(&spot.index)?;
        Some((id, self.bodies.get(&id)?.own(index)))
    }

    /// Takes a body's cells up from where they stand.
    pub(crate) fn lift(&mut self, id: u64) {
        let Some(body) = self.bodies.get_mut(&id) else {
            return;
        };
        let stood = std::mem::take(&mut body.stand);
        body.moved = true;
        // Those that burnt away have left, and their chunks may have gone since.
        for (own, spot) in stood {
            if self.chunks.has(spot.slot)
                && self.chunks.get(spot.slot).bodies.get(&spot.index) == Some(&(id, own))
            {
                self.catch_up(spot.slot);
                let skin = self.chunks.get_mut(spot.slot).lift(usize::from(spot.index));
                self.bodies.get_mut(&id).expect("found above").skins[own as usize] = skin;
            }
        }
    }

    /// Stands every body that moved, or was taken up to be told of, where it is
    /// now. A step does so first; before that what was taken up burns nowhere.
    pub fn stand_bodies(&mut self) {
        let moved = self.bodies.iter().filter(|(_, body)| body.moved);
        let moved: Vec<u64> = moved.map(|(id, _)| *id).collect();
        for id in &moved {
            self.lift(*id);
        }
        for id in moved {
            let mut body = self.bodies.remove(&id).expect("listed above");
            self.stand_body(id, &mut body);
            self.bodies.insert(id, body);
        }
    }

    fn stand_body(&mut self, id: u64, body: &mut Body) {
        (body.moved, body.waits, body.waits_hot) = (false, false, false);
        let Some(stance) = body.stance else { return };
        let is_hot = body.skins.iter().any(Skin::is_hot);
        let known = self
            .chunks
            .slots()
            .into_iter()
            .map(|slot| self.chunks.at(slot));
        if !is_hot && !body.is_near(&stance, known) {
            body.waits = true;
            return;
        }
        let mut claims: Vec<(Spot, u32)> = Vec::new();
        // The chunk looked for last: they come in runs.
        let mut last = None;
        for (index, skin) in body.skins.iter().enumerate() {
            if skin.kind == 0 {
                continue;
            }
            let cell = stance.cell(own_of(body.size, index as u32));
            let chunk = chunk_of(cell);
            let slot = match last {
                Some((at, slot)) if at == chunk => slot,
                _ => self.chunks.slot(chunk),
            };
            last = Some((chunk, slot));
            if let Some(slot) = slot {
                let within = index_of(cell) as u16;
                claims.push((
                    Spot {
                        slot,
                        index: within,
                    },
                    index as u32,
                ));
                continue;
            }
            body.waits = true;
            if skin.is_hot() {
                body.waits_hot = true;
                self.wants.insert(chunk);
            }
        }
        let heat = |own: u32| {
            let skin = &body.skins[own as usize];
            (skin.fire, skin.warm)
        };
        claims.sort_by(|a, b| {
            let (one, other) = (heat(a.1), heat(b.1));
            (a.0.cmp(&b.0))
                .then(other.0.total_cmp(&one.0))
                .then(other.1.total_cmp(&one.1))
                .then(a.1.cmp(&b.1))
        });
        for (spot, own) in claims {
            let skin = body.skins[own as usize];
            if !self.chunks.get(spot.slot).is_free(usize::from(spot.index)) {
                body.waits = true;
                continue;
            }
            if skin.is_hot() {
                self.wake(spot.slot);
            } else {
                self.catch_up(spot.slot);
            }
            let plot = self.chunks.get_mut(spot.slot);
            plot.stand(usize::from(spot.index), &skin);
            plot.bodies.insert(spot.index, (id, own));
            body.stand.push((own, spot));
        }
    }

    /// Lets go of a body's cell that burnt to nothing.
    pub(crate) fn part(&mut self, spot: Spot) {
        let Some((id, own)) = self.chunks.get_mut(spot.slot).bodies.remove(&spot.index) else {
            return;
        };
        if let Some(body) = self.bodies.get_mut(&id) {
            body.skins[own as usize] = Skin::new(0);
            // What stood behind it has room now.
            body.moved |= body.waits;
        }
    }

    /// Bodies with cells that found no place look again.
    pub(crate) fn let_in(&mut self) {
        for body in self.bodies.values_mut() {
            body.moved |= body.waits;
        }
    }

    /// Ground that was given stands where a body's cell does: that cell itself,
    /// put down there, or something in its way.
    pub(crate) fn oust(&mut self, spot: Spot, kind: u8, cover: u8) {
        let (plot, index) = (self.chunks.get_mut(spot.slot), usize::from(spot.index));
        let owner = plot.bodies.get(&spot.index).copied();
        let skin = plot.lift(index);
        let mut told = None;
        if let Some((id, own)) = owner {
            if let Some(body) = self.bodies.get_mut(&id) {
                body.skins[own as usize] = skin;
                body.moved = true;
                told = Some(body.given[own as usize]);
            }
        }
        if skin.kind != kind && told != Some(kind) {
            plot.renew(index, kind, cover);
            return;
        }
        plot.stand(index, &skin);
        plot.touched = true;
        let cell = self.chunks.cell(spot);
        self.owns_up(None, cell, kind, skin.kind);
    }

    /// The bodies with cells in a chunk.
    pub(crate) fn bodies_in(&self, slot: u32) -> Vec<u64> {
        let mut ids: Vec<u64> = self
            .chunks
            .get(slot)
            .bodies
            .values()
            .map(|(id, _)| *id)
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }
}
