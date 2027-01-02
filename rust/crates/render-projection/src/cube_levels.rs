//! Which pieces a scene's cubes are drawn in: its chunks near the viewer, and
//! farther out sections of its levels (`engine_spatial::CubeLevels`), each
//! level from twice the distance of the one before. Where pieces of two
//! levels meet, a seam, a mesh of the faces neither has
//! (`VoxelCollisionScene::level_seam`), goes with the finer.
//!
//! A section in which cubes touch a reconstructed surface is not drawn: that
//! surface ends at the cubes as they are.
//!
//! Nearest of all, chunks have their relief (`VoxelCollisionScene::relief`),
//! once a worker made it.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use core_space::Direction6;
use engine_spatial::{ReliefPiece, VoxelCollisionScene, VoxelMeshChunk, CUBE_LEVELS};

use crate::voxel::{VoxelLevelOfDetail, Zoom, COARSE_HYSTERESIS};

/// A chunk of the scene at level 0, or a section of a level.
pub(crate) type Piece = (u32, [i64; 3]);

/// What a seam bridges: two LOD levels (`VoxelCollisionScene::level_seam`), or
/// a level-0 chunk with relief beside a level-0 chunk without.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SeamKind {
    Level,
    Relief,
}

/// A retained seam mesh together with its origin.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DrawnSeam {
    pub kind: SeamKind,
    pub mesh: VoxelMeshChunk,
}

/// How far the viewer goes before pieces are chosen again, in widths of a
/// chunk (for coarse voxels where 0.25 chunks is ~2 m) and in metres for fine
/// grids (`voxel_size <= FINE_VOXEL_SIZE`, where 3-4 cm 32³ chunks are 1–1.28 m
/// wide and 0.25 chunks would thrash every 25 cm).
const FINE_VOXEL_SIZE: f64 = 0.125;
const CHOOSE_AGAIN_AFTER: f64 = 0.25;
const CHOOSE_AGAIN_METRES: f64 = 1.75;

/// By what share the distance the levels go by may change before pieces are
/// chosen again: a field of view that eases over a second moves it every
/// update.
const EASES_BY: f64 = 0.04;

/// How far it may go before they are chosen and drawn at once: it jumped, and
/// what it sees now is drawn for elsewhere.
const JUMPED: f64 = 4.0;
const JUMPED_METRES: f64 = 16.0;

/// How many pieces are drawn in finer ones at a time, those that look the
/// coarsest first, and how many in wider ones: a view that zooms in sharpens
/// over some updates, and none of them takes long.
const SPLITS: usize = 16;
const JOINS: usize = 32;

/// For how many updates what a view zoomed in on stays as fine: it may look
/// again. What it sees now turns finer meanwhile as if it never had.
const ZOOM_HOLDS: u32 = 150;

/// By what share of its angle a zoomed view turns before pieces are chosen
/// again, and how much wider than it is what it sees is taken to be, and what
/// it saw.
const TURNS_BY: f64 = 0.1;
const SEES: f64 = 1.15;
const SAW: f64 = 1.4;

/// Over how many updates the seams of pieces chosen again are made.
const SHARES: usize = 4;

/// Seams a helping thread is asked in for: one between two levels takes some
/// hundredths of a millisecond, most of the others nothing.
const SEAMS_PER_THREAD: usize = 16;

/// How long an update waits for the relief of chunks whose cells changed, so
/// that a wall does not lose it for a moment with every shot: 4 ms are enough
/// for those a shot changes. What takes longer is there some frames later, and
/// the hole in whole cubes until then.
const EDIT_WAITS: Duration = Duration::from_millis(4);

/// The chunks drawn with their relief.
type Reliefs = BTreeMap<[i64; 3], Arc<ReliefPiece>>;

type Pieces = BTreeMap<Piece, Option<Arc<VoxelMeshChunk>>>;

/// The pieces an instance is drawn in.
#[derive(Debug, Clone, Default)]
pub(crate) struct DrawnPieces {
    /// Those chosen, with their meshes: `None` where one shows no face.
    pieces: Pieces,
    relief: Reliefs,
    /// Level-0 chunks in the active relief radius whose relief is still being
    /// built on workers, updated incrementally on completion without redoing
    /// the full octree choice.
    awaited_relief: BTreeSet<[i64; 3]>,
    /// The seams on the finer piece's sides, and on that of a chunk with
    /// relief beside one without.
    seams: BTreeMap<(Piece, Direction6), DrawnSeam>,
    /// What they were chosen by; `None` before anything was.
    chosen: Option<Chosen>,
    /// Some are still finer or wider than they should be ([`SPLITS`]).
    unfinished: bool,
    /// Those chosen since, drawn once their seams are made.
    next: Option<Next>,
    /// The closest a view zoomed in of late, and how many updates ago.
    saw: Option<(Zoom, u32)>,
    #[cfg(test)]
    full_choices: usize,
}

/// Whether what is chosen for a view zoomed by one is right for the other.
fn zooms_alike(one: Option<Zoom>, other: Option<Zoom>) -> bool {
    match (one, other) {
        (Some(one), Some(other)) => {
            let along: f64 = (0..3)
                .map(|axis| one.toward[axis] * other.toward[axis])
                .sum();
            (one.times / other.times - 1.0).abs() <= EASES_BY
                && along >= (TURNS_BY * one.half_angle).cos()
        }
        (one, other) => one.is_none() && other.is_none(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Chosen {
    level: VoxelLevelOfDetail,
    /// The viewer's place among the voxels, which stays where it is when the
    /// world's origin moves.
    from: [f64; 3],
    saw: Option<Zoom>,
    levels_state: u64,
    mesh_state: u64,
    relief_epoch: u64,
    relief_state: u64,
}

impl Chosen {
    fn now(scene: &VoxelCollisionScene, level: &VoxelLevelOfDetail, saw: Option<Zoom>) -> Self {
        Self {
            level: *level,
            from: viewer_among(scene, level),
            saw,
            levels_state: scene.cube_levels_state(),
            mesh_state: scene.mesh_state(),
            relief_epoch: scene.relief_epoch(),
            relief_state: scene.relief_state(),
        }
    }

    /// Whether the scene is as it was then.
    fn holds(&self, scene: &VoxelCollisionScene) -> bool {
        (self.levels_state, self.mesh_state) == (scene.cube_levels_state(), scene.mesh_state())
    }

    /// Whether the viewer moved farther than `metres` since.
    fn left_metres(
        &self,
        scene: &VoxelCollisionScene,
        level: &VoxelLevelOfDetail,
        metres: f64,
    ) -> bool {
        let viewer = viewer_among(scene, level);
        let apart = (0..3)
            .map(|axis| (viewer[axis] - self.from[axis]).powi(2))
            .sum::<f64>();
        // Not a number, and so not far, from nobody's place to the same.
        apart.sqrt() > metres
    }
}

/// Where the viewer is from the first voxel, in metres.
fn viewer_among(scene: &VoxelCollisionScene, level: &VoxelLevelOfDetail) -> [f64; 3] {
    let origin = scene.voxel_world().grid().origin_world();
    let origin = [origin.x, origin.y, origin.z];
    std::array::from_fn(|axis| level.viewer[axis] - origin[axis])
}

fn choose_again_metres(scene: &VoxelCollisionScene, level: &VoxelLevelOfDetail) -> f64 {
    let by_chunk = CHOOSE_AGAIN_AFTER * extent(scene, 0);
    if scene.voxel_size() <= FINE_VOXEL_SIZE {
        by_chunk.max(CHOOSE_AGAIN_METRES.min(level.coarse_distance * 0.5))
    } else {
        by_chunk
    }
}

fn jumped_metres(scene: &VoxelCollisionScene, level: &VoxelLevelOfDetail) -> f64 {
    let by_chunk = JUMPED * extent(scene, 0);
    if scene.voxel_size() <= FINE_VOXEL_SIZE {
        by_chunk.max(JUMPED_METRES.min(level.coarse_distance.max(CHOOSE_AGAIN_METRES * 2.0)))
    } else {
        by_chunk
    }
}

/// Pieces chosen again, and what is left to make before they are drawn.
#[derive(Debug, Clone)]
struct Next {
    chosen: Chosen,
    pieces: Pieces,
    relief: Reliefs,
    awaited_relief: BTreeSet<[i64; 3]>,
    unfinished: bool,
    changes: PieceChanges,
    /// The sides that may have another seam than now.
    sides: Vec<(Piece, Direction6)>,
    /// The seams of the first of them.
    seams: Vec<Option<DrawnSeam>>,
}

/// What an update changed: pieces and seams to draw anew, move or remove.
#[derive(Debug, Clone, Default)]
pub(crate) struct PieceChanges {
    pub pieces: BTreeSet<Piece>,
    pub seams: BTreeSet<(Piece, Direction6)>,
    /// The scene is as it was, seen from elsewhere.
    pub detail_alone: bool,
    /// Those that give way to finer ones.
    pub refined: BTreeSet<Piece>,
}

/// What a check found of the pieces drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PieceCheck {
    /// They are right, or the next ones are not ready.
    Stay,
    /// They were chosen again, and the next ones wait for their seams.
    Chosen,
    /// An update changes them.
    Change,
}

impl Next {
    fn new(drawn: &DrawnPieces, scene: &VoxelCollisionScene, level: &VoxelLevelOfDetail) -> Self {
        // A viewer that jumped sees everything anew, and at once.
        let some = (drawn.chosen)
            .is_some_and(|chosen| !chosen.left_metres(scene, level, jumped_metres(scene, level)));
        // Of before the relief is read: what is ready later is applied
        // incrementally.
        let chosen = Chosen::now(scene, level, drawn.saw());
        let Choice {
            pieces,
            unfinished,
            relief,
            awaited_relief,
            ..
        } = Choice::of(scene, level, drawn, some);
        // Both are in the order of the pieces, and gone through side by side.
        let (mut changed, mut gone) = (BTreeSet::new(), BTreeSet::new());
        let mut held = drawn.pieces.iter().peekable();
        for (piece, mesh) in &pieces {
            while let Some((before, _)) = held.next_if(|(held, _)| *held < piece) {
                gone.insert(*before);
            }
            let same = match (held.next_if(|(held, _)| *held == piece), mesh) {
                (Some((_, Some(held))), Some(mesh)) => Arc::ptr_eq(held, mesh),
                (Some((_, None)), None) => true,
                _ => false,
            };
            if !same {
                changed.insert(*piece);
            }
        }
        gone.extend(held.map(|(piece, _)| *piece));
        changed.extend(&gone);
        let mut refined = gone;
        refined.retain(|(level, coord)| {
            let mut wider = (level + 1)..=CUBE_LEVELS;
            *level > 0
                && !wider.any(|over| {
                    pieces.contains_key(&(over, coord.map(|edge| edge >> (over - level))))
                })
        });

        // A piece that changed may meet others anew on each side, and finer
        // ones beside it meet it.
        let mut sides = BTreeSet::new();
        for piece in &changed {
            for side in Direction6::ALL {
                sides.insert((*piece, side));
                finer_beside(&pieces, scene, *piece, side, &mut sides);
                // Relief beside it ends at it, or no longer does.
                let near = beside(piece.1, side);
                if piece.0 == 0 && (relief.contains_key(&near) || drawn.relief.contains_key(&near))
                {
                    sides.insert(((0, near), opposite(side)));
                }
            }
        }
        Self {
            chosen,
            pieces,
            relief,
            awaited_relief,
            unfinished,
            changes: PieceChanges {
                pieces: changed,
                seams: BTreeSet::new(),
                refined,
                detail_alone: drawn.chosen.is_some_and(|chosen| chosen.holds(scene)),
            },
            sides: sides.into_iter().collect(),
            seams: Vec::new(),
        }
    }

    /// Make at most `count` more seams. Returns whether all are made.
    fn make(&mut self, scene: &VoxelCollisionScene, count: usize) -> bool {
        let left = &self.sides[self.seams.len()..];
        let left = &left[..count.min(left.len())];
        let helpers = (left.len() / SEAMS_PER_THREAD).saturating_sub(1);
        let seams = core_threads::share(helpers, left, |(piece, side)| {
            let beside = (self.pieces.contains_key(piece))
                .then(|| wider_beside(&self.pieces, *piece, *side))
                .flatten();
            beside
                .and_then(|beside| scene.level_seam(*piece, *side, beside))
                .map(|mesh| DrawnSeam {
                    kind: SeamKind::Level,
                    mesh,
                })
                .or_else(|| {
                    self.relief_seam(*piece, *side).map(|mesh| DrawnSeam {
                        kind: SeamKind::Relief,
                        mesh,
                    })
                })
        });
        self.seams.extend(seams);
        self.seams.len() == self.sides.len()
    }

    /// The faces missing where a chunk with relief lies beside one without.
    fn relief_seam(&self, (level, coord): Piece, side: Direction6) -> Option<VoxelMeshChunk> {
        let relief = self.relief.get(&coord).filter(|_| level == 0)?;
        let near = beside(coord, side);
        let seam = relief.seams[side as usize].as_deref();
        seam.filter(|_| !self.relief.contains_key(&near)).cloned()
    }
}

impl DrawnPieces {
    pub fn is_chosen(&self) -> bool {
        self.chosen.is_some()
    }

    pub fn mesh(&self, piece: Piece) -> Option<&VoxelMeshChunk> {
        self.pieces.get(&piece)?.as_deref()
    }

    pub fn seam_entry(&self, seam: (Piece, Direction6)) -> Option<&DrawnSeam> {
        self.seams.get(&seam)
    }

    /// How many sections it is drawn in.
    pub fn section_count(&self) -> usize {
        let sections = self.pieces.range((1, [i64::MIN; 3])..);
        sections.filter(|(_, mesh)| mesh.is_some()).count()
    }

    /// Whether the octree piece layout itself may have changed (everything
    /// except incremental completion of awaited relief chunks).
    fn layout_may_change(&self, scene: &VoxelCollisionScene, level: &VoxelLevelOfDetail) -> bool {
        self.chosen.is_none_or(|chosen| {
            chosen.levels_state != scene.cube_levels_state()
                || chosen.relief_epoch != scene.relief_epoch()
                || self.unfinished
                || !zooms_alike(chosen.saw, self.saw())
                || level.zoom.is_some() && !zooms_alike(chosen.level.zoom, level.zoom)
                || (chosen.level.coarse_distance / level.coarse_distance - 1.0).abs() > EASES_BY
                || (chosen.level.relief_distance - level.relief_distance).abs()
                    > EASES_BY * level.relief_distance
                || chosen.left_metres(scene, level, choose_again_metres(scene, level))
        })
    }

    /// Whether the pieces may no longer be those `level` draws: the viewer
    /// went some way, or the levels or awaited relief took in a change. A
    /// change of the scene's own chunks is drawn when it is projected.
    fn may_change(&self, scene: &VoxelCollisionScene, level: &VoxelLevelOfDetail) -> bool {
        self.layout_may_change(scene, level)
            || self
                .chosen
                .is_some_and(|chosen| chosen.relief_state != scene.relief_state())
    }

    /// Incrementally install any chunks in `self.awaited_relief` that finished
    /// on workers, updating only those chunks and their adjacent relief seams
    /// without redoing `Choice::of`.
    fn apply_ready_relief(&mut self, scene: &VoxelCollisionScene) -> PieceChanges {
        let mut changes = PieceChanges {
            detail_alone: true,
            ..PieceChanges::default()
        };
        let state = scene.relief_state();
        let finished = scene.poll_ready_relief(&self.awaited_relief);
        if finished.is_empty() {
            if let Some(chosen) = &mut self.chosen {
                chosen.relief_state = state;
            }
            return changes;
        }
        let mut touched: BTreeSet<[i64; 3]> = BTreeSet::new();
        for (chunk, ready_piece) in finished {
            self.awaited_relief.remove(&chunk);
            let piece = (0, chunk);
            if !self.pieces.contains_key(&piece) {
                continue;
            }
            match ready_piece {
                Some(relief_piece) => {
                    let unchanged = self
                        .relief
                        .get(&chunk)
                        .is_some_and(|old| Arc::ptr_eq(old, &relief_piece));
                    if unchanged {
                        continue;
                    }
                    let plain = scene.mesh_chunk(chunk);
                    let mesh = relief_piece.mesh.as_ref().map(|mesh| match plain {
                        Some(plain) if plain.field_hash != mesh.field_hash => {
                            with_field_of(&self.pieces, piece, mesh, plain)
                        }
                        _ => Arc::clone(mesh),
                    });
                    self.relief.insert(chunk, relief_piece);
                    self.pieces.insert(piece, mesh);
                    changes.pieces.insert(piece);
                    touched.insert(chunk);
                }
                None => {
                    if self.relief.remove(&chunk).is_some() {
                        let plain = scene
                            .shared_mesh_chunk(chunk)
                            .filter(|mesh| mesh.index_count() > 0)
                            .cloned();
                        self.pieces.insert(piece, plain);
                        changes.pieces.insert(piece);
                        touched.insert(chunk);
                    }
                }
            }
        }
        // Recompute only the relief seams on touched chunks and the facing
        // sides of neighboring level-0 chunks with relief.
        let mut sides = BTreeSet::new();
        for chunk in touched {
            let piece = (0, chunk);
            for side in Direction6::ALL {
                sides.insert((piece, side));
                let near = beside(chunk, side);
                if self.relief.contains_key(&near) {
                    sides.insert(((0, near), opposite(side)));
                }
            }
        }
        for (piece, side) in sides {
            // Level seams toward coarser pieces are unaffected by level-0 relief.
            if wider_beside(&self.pieces, piece, side).is_some() {
                continue;
            }
            let coord = piece.1;
            let near = beside(coord, side);
            let seam = self
                .relief
                .get(&coord)
                .filter(|_| !self.relief.contains_key(&near))
                .and_then(|relief| relief.seams[side as usize].as_deref())
                .cloned()
                .map(|mesh| DrawnSeam {
                    kind: SeamKind::Relief,
                    mesh,
                });
            let changed = match seam {
                Some(seam) => {
                    let same = self.seams.get(&(piece, side)) == Some(&seam);
                    if !same {
                        self.seams.insert((piece, side), seam);
                    }
                    !same
                }
                None => self.seams.remove(&(piece, side)).is_some(),
            };
            if changed {
                changes.seams.insert((piece, side));
            }
        }
        if let Some(chosen) = &mut self.chosen {
            chosen.relief_state = state;
        }
        changes
    }

    fn saw(&self) -> Option<Zoom> {
        self.saw.map(|(zoom, _)| zoom)
    }

    /// An update went by with the view at `zoom`.
    fn hold(&mut self, zoom: Option<Zoom>) {
        match (&mut self.saw, zoom) {
            (Some((saw, since)), zoom)
                if *since < ZOOM_HOLDS
                    && zoom.is_none_or(|zoom| zoom.times < saw.times * (1.0 - EASES_BY)) =>
            {
                *since += 1;
            }
            (saw, zoom) => *saw = zoom.map(|zoom| (zoom, 0)),
        }
    }

    /// Drop the next pieces when they are for a scene or a place long gone.
    fn forget_next(&mut self, scene: &VoxelCollisionScene, level: &VoxelLevelOfDetail) {
        self.next.take_if(|next| {
            !next.chosen.holds(scene)
                || next
                    .chosen
                    .left_metres(scene, level, jumped_metres(scene, level))
        });
    }

    /// Whether [`Self::update`] would change the pieces, for a product's
    /// every update. Those that change as the viewer goes about are chosen
    /// here, if it `may_choose`, and their seams made over some updates.
    pub fn check(
        &mut self,
        scene: &VoxelCollisionScene,
        level: &VoxelLevelOfDetail,
        may_choose: bool,
    ) -> PieceCheck {
        scene.take_in_relief();
        self.hold(level.zoom);
        self.forget_next(scene, level);
        if let Some(next) = &mut self.next {
            let share = next.sides.len().div_ceil(SHARES);
            return match next.make(scene, share) {
                true => PieceCheck::Change,
                false => PieceCheck::Stay,
            };
        }
        if !self.layout_may_change(scene, level) {
            let state = scene.relief_state();
            if self
                .chosen
                .is_some_and(|chosen| chosen.relief_state != state)
            {
                if self.awaited_relief.is_empty() {
                    if let Some(chosen) = &mut self.chosen {
                        chosen.relief_state = state;
                    }
                    return PieceCheck::Stay;
                }
                let finished = scene.poll_ready_relief(&self.awaited_relief);
                let mut visual_change = false;
                for (chunk, ready_piece) in finished {
                    match ready_piece {
                        Some(piece) => {
                            if self
                                .relief
                                .get(&chunk)
                                .is_none_or(|old| !Arc::ptr_eq(old, &piece))
                            {
                                visual_change = true;
                            } else {
                                self.awaited_relief.remove(&chunk);
                            }
                        }
                        None => {
                            if self.relief.contains_key(&chunk) {
                                visual_change = true;
                            } else {
                                self.awaited_relief.remove(&chunk);
                            }
                        }
                    }
                }
                if visual_change {
                    return PieceCheck::Change;
                }
                if let Some(chosen) = &mut self.chosen {
                    chosen.relief_state = state;
                }
            }
            return PieceCheck::Stay;
        }
        if (self.chosen)
            .is_none_or(|chosen| chosen.left_metres(scene, level, jumped_metres(scene, level)))
        {
            return PieceCheck::Change;
        }
        if !may_choose {
            return PieceCheck::Stay;
        }
        #[cfg(test)]
        {
            self.full_choices += 1;
        }
        let next = Next::new(self, scene, level);
        if next.changes.pieces.is_empty() {
            self.chosen = Some(next.chosen);
            self.awaited_relief = next.awaited_relief;
            self.unfinished = next.unfinished;
        } else {
            self.next = Some(next);
        }
        PieceCheck::Chosen
    }

    /// Bring the pieces to `level` and the scene as it is. Those that wait
    /// for their seams stay as they are meanwhile.
    pub fn update(
        &mut self,
        scene: &VoxelCollisionScene,
        level: &VoxelLevelOfDetail,
    ) -> PieceChanges {
        self.forget_next(scene, level);
        let mut next = match self.next.take() {
            Some(next) if next.seams.len() < next.sides.len() => {
                self.next = Some(next);
                return PieceChanges::default();
            }
            Some(next) => next,
            None => {
                let right = self.chosen.is_some_and(|chosen| chosen.holds(scene));
                if right && !self.may_change(scene, level) {
                    return PieceChanges::default();
                }
                if right && !self.layout_may_change(scene, level) {
                    return self.apply_ready_relief(scene);
                }
                #[cfg(test)]
                {
                    self.full_choices += 1;
                }
                Next::new(self, scene, level)
            }
        };
        next.make(scene, usize::MAX);
        for (side, seam) in next.sides.into_iter().zip(next.seams) {
            let held = match seam {
                Some(seam) => {
                    self.seams.insert(side, seam);
                    true
                }
                None => self.seams.remove(&side).is_some(),
            };
            if held {
                next.changes.seams.insert(side);
            }
        }
        self.pieces = next.pieces;
        self.relief = next.relief;
        self.awaited_relief = next.awaited_relief;
        self.unfinished = next.unfinished;
        self.chosen = Some(next.chosen);
        next.changes
    }
}

/// The level of the piece that lies on `side` of `piece` when it is wider.
fn wider_beside(pieces: &Pieces, (level, coord): Piece, side: Direction6) -> Option<u32> {
    let mut at = beside(coord, side);
    for wider in level..=CUBE_LEVELS {
        if pieces.contains_key(&(wider, at)) {
            return (wider > level).then_some(wider);
        }
        at = at.map(|edge| edge >> 1);
    }
    None
}

/// The finer pieces on `side` of `piece`, each with its side toward it.
fn finer_beside(
    pieces: &Pieces,
    scene: &VoxelCollisionScene,
    (level, coord): Piece,
    side: Direction6,
    found: &mut BTreeSet<(Piece, Direction6)>,
) {
    let at = beside(coord, side);
    if level == 0 || pieces.contains_key(&(level, at)) {
        return;
    }
    if wider_beside(pieces, (level, coord), side).is_none() {
        finer_within(pieces, scene, (level, at), opposite(side), found);
    }
}

fn finer_within(
    pieces: &Pieces,
    scene: &VoxelCollisionScene,
    (level, coord): Piece,
    side: Direction6,
    found: &mut BTreeSet<(Piece, Direction6)>,
) {
    if !scene
        .cube_levels()
        .is_some_and(|levels| levels.has_section(level, coord))
    {
        return;
    }
    let axis = side.axis().index();
    let last = i64::from(side.is_positive());
    for child in children(coord) {
        if child[axis] & 1 != last {
            continue;
        }
        let child = (level - 1, child);
        if pieces.contains_key(&child) {
            found.insert((child, side));
        } else if child.0 > 0 {
            finer_within(pieces, scene, child, side, found);
        }
    }
}

fn beside(coord: [i64; 3], side: Direction6) -> [i64; 3] {
    let step = side.offset();
    std::array::from_fn(|axis| coord[axis] + i64::from(step[axis]))
}

fn opposite(side: Direction6) -> Direction6 {
    let at = Direction6::ALL.iter().position(|other| *other == side);
    Direction6::ALL[at.expect("one of the six") ^ 1]
}

fn children(coord: [i64; 3]) -> impl Iterator<Item = [i64; 3]> {
    (0..8).map(move |part| std::array::from_fn(|axis| coord[axis] * 2 + (part >> axis & 1)))
}

/// How wide a piece of `level` is.
fn extent(scene: &VoxelCollisionScene, level: u32) -> f64 {
    f64::from(scene.chunk_size() << level) * scene.voxel_size()
}

/// The distance field is of the whole cubes with relief too.
fn with_field_of(
    held: &Pieces,
    piece: Piece,
    mesh: &VoxelMeshChunk,
    plain: &VoxelMeshChunk,
) -> Arc<VoxelMeshChunk> {
    let held = held.get(&piece).and_then(Option::as_ref);
    let same = held.filter(|held| {
        (held.content_hash, held.field_hash, held.translation)
            == (mesh.content_hash, plain.field_hash, mesh.translation)
    });
    same.cloned().unwrap_or_else(|| {
        Arc::new(VoxelMeshChunk {
            distance_field: Arc::clone(&plain.distance_field),
            field_hash: plain.field_hash,
            ..mesh.clone()
        })
    })
}

/// Choosing the pieces, from the widest sections down.
struct Choice<'a> {
    scene: &'a VoxelCollisionScene,
    level: &'a VoxelLevelOfDetail,
    saw: Option<Zoom>,
    held: &'a Pieces,
    held_relief: &'a Reliefs,
    relief: Reliefs,
    awaited_relief: BTreeSet<[i64; 3]>,
    /// The chunks near enough for relief.
    near: BTreeSet<[i64; 3]>,
    /// The sections over chunks that changed since the levels were built,
    /// which may not have them yet: a chunk near the viewer is drawn at once.
    ahead: BTreeSet<Piece>,
    /// Those chosen, in no order: thousands, which a map takes in at once in
    /// less time than one by one.
    chosen: Vec<(Piece, Option<Arc<VoxelMeshChunk>>)>,
    pieces: Pieces,
    /// Whether only some of the held pieces are to change.
    some: bool,
    /// Those held that should be finer, with how coarse each looks: the share
    /// of the distance it is finer to that it is at.
    splits: Vec<(f64, Piece)>,
    joins: usize,
    /// The sections over the held pieces, once it is asked for one.
    over_held: Option<BTreeSet<Piece>>,
    unfinished: bool,
}

impl<'a> Choice<'a> {
    fn of(
        scene: &'a VoxelCollisionScene,
        level: &'a VoxelLevelOfDetail,
        drawn: &'a DrawnPieces,
        some: bool,
    ) -> Self {
        let mut ahead = BTreeSet::new();
        for chunk in scene.chunks_ahead_of_levels() {
            for over in 1..=CUBE_LEVELS {
                ahead.insert((over, chunk.map(|edge| edge >> over)));
            }
        }
        let mut choice = Self {
            scene,
            level,
            saw: drawn.saw(),
            held: &drawn.pieces,
            held_relief: &drawn.relief,
            relief: BTreeMap::new(),
            awaited_relief: BTreeSet::new(),
            near: BTreeSet::new(),
            ahead,
            chosen: Vec::with_capacity(drawn.pieces.len()),
            pieces: BTreeMap::new(),
            some,
            splits: Vec::new(),
            joins: 0,
            over_held: None,
            unfinished: false,
        };
        let widest = scene.cube_levels().into_iter();
        let widest = widest.flat_map(|levels| levels.sections(CUBE_LEVELS));
        let ahead = choice.ahead.range((CUBE_LEVELS, [i64::MIN; 3])..);
        let widest: BTreeSet<_> = widest.chain(ahead.map(|(_, section)| *section)).collect();
        for section in widest {
            choice.choose((CUBE_LEVELS, section));
        }
        choice.pieces = std::mem::take(&mut choice.chosen).into_iter().collect();
        choice.split();
        choice.carve();
        choice
    }

    /// Give the chunks near the viewer their relief, as far as it is made.
    fn carve(&mut self) {
        let scene = self.scene;
        if scene.reliefs().is_none() {
            return;
        }
        let (relief, awaited) = scene.relief_batch(&self.near, self.level.viewer);
        self.relief = relief;
        self.awaited_relief = awaited;
        // Those that had some and changed are whole cubes until theirs is made.
        let gone: Vec<_> = self
            .near
            .iter()
            .filter(|chunk| {
                self.held_relief.contains_key(*chunk) && !self.relief.contains_key(*chunk)
            })
            .copied()
            .collect();
        if !gone.is_empty() {
            scene.await_relief(&gone, EDIT_WAITS);
            let gone_set: BTreeSet<_> = gone.into_iter().collect();
            for (chunk, ready_piece) in scene.poll_ready_relief(&gone_set) {
                self.awaited_relief.remove(&chunk);
                if let Some(piece) = ready_piece {
                    self.relief.insert(chunk, piece);
                }
            }
        }
        for (chunk, relief) in &self.relief {
            let piece = (0, *chunk);
            let plain = scene.mesh_chunk(*chunk);
            let mesh = (relief.mesh.as_ref()).map(|mesh| match plain {
                Some(plain) if plain.field_hash != mesh.field_hash => {
                    with_field_of(self.held, piece, mesh, plain)
                }
                _ => Arc::clone(mesh),
            });
            self.pieces.insert(piece, mesh);
        }
    }

    /// Draw the coarsest of the held pieces that should be finer in the next
    /// finer level.
    fn split(&mut self) {
        let mut splits = std::mem::take(&mut self.splits);
        splits.sort_by(|(one, _), (other, _)| one.total_cmp(other));
        self.unfinished |= splits.len() > SPLITS;
        for (_, (level, coord)) in splits.into_iter().take(SPLITS) {
            self.pieces.remove(&(level, coord));
            for child in children(coord) {
                let child = (level - 1, child);
                match self.section_mesh(child) {
                    Some(mesh) => {
                        self.pieces.insert(child, mesh);
                        self.unfinished |= self.nearness(child) <= 1.0;
                    }
                    None => self.choose(child),
                }
            }
        }
        self.pieces.extend(std::mem::take(&mut self.chosen));
    }

    /// The mesh of a section its level has.
    fn section_mesh(&self, (level, coord): Piece) -> Option<Option<Arc<VoxelMeshChunk>>> {
        let levels = self.scene.cube_levels().filter(|_| level > 0)?;
        levels.section(level, coord).cloned()
    }

    fn choose(&mut self, piece: Piece) {
        let (level, coord) = piece;
        if level == 0 {
            if let Some(mesh) = self.scene.shared_mesh_chunk(coord) {
                // Not by its groups, which are elsewhere in memory: this is
                // asked of thousands at a time.
                let mesh = (mesh.vertices > 0).then(|| Arc::clone(mesh));
                if mesh.is_some() && self.relief_nearness(piece) < 1.0 {
                    self.near.insert(coord);
                }
                self.chosen.push((piece, mesh));
            }
            return;
        }
        let built = self.section_mesh(piece);
        let ahead = self.ahead.contains(&piece);
        if built.is_none() && !ahead {
            return;
        }
        if self.scene.touches_smooth(level, coord) {
            // Of its chunks those are drawn as they are, however far.
            for child in children(coord) {
                self.choose((level - 1, child));
            }
            return;
        }
        let held = self.held.contains_key(&piece);
        let nearness = self.nearness(piece);
        if nearness > 1.0 {
            // Enough others turn wider: this one's pieces stay.
            let full = self.some && !held && !ahead && self.joins >= JOINS;
            if !(full && self.is_drawn_finer(piece)) {
                self.joins += usize::from(!held);
                self.chosen.extend(built.map(|mesh| (piece, mesh)));
                return;
            }
            self.unfinished = true;
        } else if let (true, true, false, Some(mesh)) = (self.some, held, ahead, built) {
            self.chosen.push((piece, mesh));
            self.splits.push((nearness, piece));
            return;
        }
        for child in children(coord) {
            self.choose((level - 1, child));
        }
    }

    /// Whether a section that is not held itself has finer pieces that are.
    fn is_drawn_finer(&mut self, piece: Piece) -> bool {
        let held = self.held;
        let over = self.over_held.get_or_insert_with(|| {
            let mut over = BTreeSet::new();
            for (level, coord) in held.keys() {
                // Those over one that is there already are there too.
                let _ = ((level + 1)..=CUBE_LEVELS)
                    .all(|wide| over.insert((wide, coord.map(|edge| edge >> (wide - level)))));
            }
            over
        });
        over.contains(&piece)
    }

    /// How far a section is, in the distance from which it is drawn. Each
    /// level is from twice the distance of the one before, and a section turns
    /// wider somewhat farther out than it turns back.
    fn nearness(&self, piece: Piece) -> f64 {
        let held = self.held.contains_key(&piece);
        let from = self.level.coarse_distance * f64::from(1 << (piece.0 - 1));
        self.nearness_to(
            piece,
            from,
            held,
            if held { 1.0 } else { COARSE_HYSTERESIS },
        )
    }

    /// How far a chunk is, in the distance up to which it has its relief: it
    /// keeps it somewhat farther out than it gets it.
    fn relief_nearness(&self, piece: Piece) -> f64 {
        let held = self.held_relief.contains_key(&piece.1);
        let hysteresis = if held { COARSE_HYSTERESIS } else { 1.0 };
        self.nearness_to(piece, self.level.relief_distance, !held, hysteresis)
    }

    /// How far a piece is, in the distance `from` with some more. A `coarse`
    /// one is not made finer by what a view zoomed in saw of late.
    fn nearness_to(&self, piece: Piece, from: f64, coarse: bool, hysteresis: f64) -> f64 {
        // What was seen closer of late keeps finer pieces, and makes none.
        let saw = self.saw.filter(|_| !coarse);
        let zooms = self.level.zoom.into_iter().chain(saw);
        let times = zooms
            .filter(|zoom| self.sees(zoom, piece, if coarse { SEES } else { SAW }))
            .map(|zoom| zoom.times)
            .fold(1.0, f64::max);
        self.distance(piece) / (from * times * hysteresis)
    }

    /// Whether any of a piece is within `margin` times the angle of a zoomed
    /// view.
    fn sees(&self, zoom: &Zoom, (level, coord): Piece, margin: f64) -> bool {
        let extent = extent(self.scene, level);
        let origin = self.scene.voxel_world().grid().origin_world();
        let origin = [origin.x, origin.y, origin.z];
        let to: [f64; 3] = std::array::from_fn(|axis| {
            origin[axis] + (coord[axis] as f64 + 0.5) * extent - self.level.viewer[axis]
        });
        let far = to.iter().map(|to| to * to).sum::<f64>().sqrt();
        let radius = extent * 0.75_f64.sqrt();
        if far <= radius {
            return true;
        }
        let along: f64 = (0..3).map(|axis| to[axis] * zoom.toward[axis]).sum();
        let off = (along / far).clamp(-1.0, 1.0).acos();
        off <= zoom.half_angle * margin + (radius / far).asin()
    }

    /// From the viewer to the piece's box.
    fn distance(&self, (level, coord): Piece) -> f64 {
        let extent = extent(self.scene, level);
        let origin = self.scene.voxel_world().grid().origin_world();
        let origin = [origin.x, origin.y, origin.z];
        (0..3)
            .map(|axis| {
                let low = origin[axis] + coord[axis] as f64 * extent;
                let viewer = self.level.viewer[axis];
                let outside = (low - viewer).max(viewer - (low + extent)).max(0.0);
                outside * outside
            })
            .sum::<f64>()
            .sqrt()
    }
}

#[cfg(test)]
mod tests {
    use engine_spatial::{
        MaterialVoxel, VoxelEdit, VoxelEditService, WorldOrigin, WorldOriginRebaseRequest,
        WorldOriginRebaseService, WorldOriginState,
    };
    use render_model::{RenderDiff, Transform};

    use super::*;
    use crate::{VoxelProjectionInstance, VoxelRenderProjector};

    const EDGE: u32 = 4;
    const NEAR: f64 = 9.0;

    fn hills() -> VoxelCollisionScene {
        let voxels = (-48..48).flat_map(|x: i64| {
            (-48..48).flat_map(move |z: i64| {
                let high = 5 + (x / 6 + z / 9).rem_euclid(5) + (x * z).rem_euclid(3);
                (0..high).map(move |y| MaterialVoxel {
                    state: 0,
                    address: [x, y, z],
                    material_slot: 1 + (y == high - 1) as u16,
                })
            })
        });
        let mut scene = VoxelCollisionScene::from_material_voxels(0.5, EDGE, voxels).unwrap();
        scene.set_coarse_meshes(true);
        scene
    }

    fn at(x: f64, z: f64) -> VoxelLevelOfDetail {
        VoxelLevelOfDetail {
            viewer: [x, 6.0, z],
            coarse_distance: NEAR,
            relief_distance: 0.0,
            zoom: None,
        }
    }

    /// That the pieces cover every chunk once, none coarser or finer than its
    /// distance allows, and that every place where two levels meet has its
    /// seam and no other place one.
    fn assert_whole(drawn: &DrawnPieces, scene: &VoxelCollisionScene) {
        let covering = |chunk: [i64; 3]| {
            (0..=CUBE_LEVELS)
                .map(|level| (level, chunk.map(|edge| edge >> level)))
                .filter(|piece| drawn.pieces.contains_key(piece))
                .collect::<Vec<_>>()
        };
        for chunk in scene.mesh_chunks() {
            assert_eq!(covering(chunk.chunk).len(), 1, "{:?}", chunk.chunk);
        }
        let mut seams = BTreeMap::new();
        for piece in drawn.pieces.keys() {
            for side in Direction6::ALL {
                let (level, coord) = *piece;
                // The first chunk of what lies beyond that side.
                let beyond = beside(coord, side).map(|edge| edge << level);
                if let [(wider, _)] = covering(beyond)[..] {
                    if wider > level {
                        let seam = scene.level_seam(*piece, side, wider);
                        seams.extend(seam.map(|mesh| {
                            (
                                (*piece, side),
                                DrawnSeam {
                                    kind: SeamKind::Level,
                                    mesh,
                                },
                            )
                        }));
                    }
                }
            }
        }
        assert!(!seams.is_empty());
        assert!(drawn.seams == seams);
    }

    /// Land that arrives far away comes in its wide pieces: none are drawn
    /// there that turn wider a few at a time.
    #[test]
    fn what_arrives_far_away_is_not_drawn_finer_first() {
        let near = (0..EDGE as i64).map(|x| MaterialVoxel {
            state: 0,
            address: [x, 0, 0],
            material_slot: 1,
        });
        let mut scene = VoxelCollisionScene::from_material_voxels(0.5, EDGE, near).unwrap();
        scene.set_coarse_meshes(true);
        let mut level = at(1.0, 1.0);
        level.coarse_distance = 3.0;
        let mut drawn = DrawnPieces::default();
        drawn.update(&scene, &level);
        let scene = hills();
        drawn.update(&scene, &level);
        assert_whole(&drawn, &scene);
        let mut fresh = DrawnPieces::default();
        fresh.update(&scene, &level);
        assert!(fresh.section_count() > JOINS, "{}", fresh.section_count());
        assert!(drawn.pieces.keys().eq(fresh.pieces.keys()));
    }

    #[test]
    fn pieces_and_seams_follow_the_viewer_and_the_scene() {
        let mut scene = hills();
        let mut drawn = DrawnPieces::default();
        let first = drawn.update(&scene, &at(0.0, 0.0));
        assert_eq!(first.pieces.len(), drawn.pieces.len());
        assert_whole(&drawn, &scene);
        let levels: BTreeSet<_> = drawn.pieces.keys().map(|(level, _)| *level).collect();
        assert_eq!(levels, BTreeSet::from([0, 1, 2]));

        for step in 1..40 {
            let level = at(0.45 * f64::from(step), -0.3 * f64::from(step));
            if drawn.may_change(&scene, &level) {
                let changed = drawn.update(&scene, &level).pieces.len();
                assert!(changed < drawn.pieces.len() / 2);
            }
            assert_whole(&drawn, &scene);
        }
        // As an update asks: chosen in one, made over the next, drawn at once.
        let start = drawn.chosen.unwrap().level;
        let mut level = start;
        let mut waited = Vec::new();
        while level.viewer[2] < 12.0 {
            level.viewer[2] += 0.05;
            let mut updates = 1;
            while drawn.check(&scene, &level, true) != PieceCheck::Change && updates < 20 {
                let before = drawn.pieces.clone();
                assert!(drawn.update(&scene, &level).pieces.is_empty());
                assert!(drawn.pieces == before);
                updates += 1;
                level.viewer[2] += 0.05;
            }
            drawn.update(&scene, &level);
            waited.push(updates);
            assert_whole(&drawn, &scene);
        }
        assert!(waited.iter().any(|updates| (SHARES..20).contains(updates)));
        drawn.update(&scene, &start);
        // A step to and fro at a border changes nothing twice.
        let level = drawn.chosen.unwrap().level;
        let mut away = level;
        away.viewer[0] += 0.6;
        drawn.update(&scene, &away);
        drawn.update(&scene, &level);
        assert!(drawn.update(&scene, &away).pieces.is_empty());

        // A hole goes into what is near at once, and later into its levels.
        let hole: Vec<_> = (30..36)
            .flat_map(|x| {
                (3..12).map(move |y| VoxelEdit::Clear {
                    address: [x, y, -20],
                })
            })
            .collect();
        VoxelEditService::apply(&mut scene, &hole).unwrap();
        assert!(!drawn.may_change(&scene, &away));
        assert!(!drawn.update(&scene, &away).pieces.is_empty());
        assert_whole(&drawn, &scene);
        let rebuild = scene.rebuild_cube_levels().unwrap();
        rebuild.install(&mut scene);
        assert!(drawn.may_change(&scene, &away));
        drawn.update(&scene, &away);
        assert_whole(&drawn, &scene);
    }

    /// The threads that make relief, all with something else to do until this
    /// is dropped.
    struct Busy {
        _held: Vec<(std::sync::mpsc::Sender<()>, engine_spatial::Asked)>,
        _work: engine_spatial::ReliefWork<()>,
    }

    impl Busy {
        fn all() -> Self {
            let (began, begins) = std::sync::mpsc::channel();
            let mut work = engine_spatial::ReliefWork::default();
            let mut all = Vec::new();
            loop {
                let (hold, held) = std::sync::mpsc::channel::<()>();
                let began = began.clone();
                let asked = work.ask(true, move || {
                    let _ = began.send(());
                    let _ = held.recv();
                });
                all.push((hold, asked));
                if begins.recv_timeout(Duration::from_millis(300)).is_err() {
                    return Self {
                        _held: all,
                        _work: work,
                    };
                }
            }
        }
    }

    /// Relief is made on workers while a viewer stands and walks, a shot is
    /// seen at once, and there is a seam wherever it ends.
    #[test]
    fn what_is_near_has_its_relief_and_a_seam_where_it_ends() {
        const RELIEF: f64 = 4.0;
        const LONG: Duration = Duration::from_secs(30);
        let mut scene = hills();
        let cut = vec![true, false, false, false];
        let bricks = Arc::new(svc_mesh::CubeRelief::new(2, cut, 0, 0.0).unwrap());
        let reliefs = svc_mesh::Reliefs::of([1, 2].map(|slot| (slot, bricks.clone())));
        scene.set_reliefs(Arc::new(reliefs));
        let near = |x: f64| VoxelLevelOfDetail {
            relief_distance: RELIEF,
            ..at(x, 0.0)
        };
        let mut drawn = DrawnPieces::default();
        drawn.update(&scene, &near(0.0));
        let settle =
            |drawn: &mut DrawnPieces, scene: &VoxelCollisionScene, level: &VoxelLevelOfDetail| {
                let asked: Vec<_> = scene.mesh_chunks().map(|chunk| chunk.chunk).collect();
                scene.await_relief(&asked, LONG);
                let changes = drawn.update(scene, level);
                assert!(!drawn.may_change(scene, level));
                for chunk in asked {
                    let mesh = drawn.mesh((0, chunk));
                    let relief = drawn.relief.get(&chunk);
                    if let (Some(mesh), Some(relief)) = (mesh, relief) {
                        assert_eq!(Some(mesh), relief.mesh.as_deref());
                        assert!(!scene.is_relief_awaited(chunk));
                    }
                    for side in Direction6::ALL {
                        let beside = beside(chunk, side);
                        let ends = relief.is_some()
                            && drawn.pieces.contains_key(&(0, beside))
                            && !drawn.relief.contains_key(&beside);
                        let seam = relief.and_then(|relief| relief.seams[side as usize].as_deref());
                        if drawn.pieces.contains_key(&(0, chunk)) && (ends || relief.is_none()) {
                            let wider = wider_beside(&drawn.pieces, (0, chunk), side);
                            let seam = match wider {
                                Some(wider) => {
                                    scene.level_seam((0, chunk), side, wider).map(|mesh| {
                                        DrawnSeam {
                                            kind: SeamKind::Level,
                                            mesh,
                                        }
                                    })
                                }
                                None => seam.filter(|_| ends).cloned().map(|mesh| DrawnSeam {
                                    kind: SeamKind::Relief,
                                    mesh,
                                }),
                            };
                            assert_eq!(drawn.seam_entry(((0, chunk), side)), seam.as_ref());
                        }
                    }
                }
                changes
            };
        let changes = settle(&mut drawn, &scene, &near(0.0));
        assert!(changes.detail_alone && !changes.seams.is_empty());
        let first = drawn.relief.len();
        assert!(first > 4 && first < drawn.pieces.len() / 2, "{first}");
        // A walk makes what comes near and forgets what is left.
        for step in 1..12 {
            let level = near(f64::from(step));
            drawn.update(&scene, &level);
            let changes = settle(&mut drawn, &scene, &level);
            assert!(changes.pieces.is_empty() || changes.detail_alone);
        }
        assert!(drawn.relief.len() < 2 * first);
        assert!(!drawn.relief.contains_key(&[-1, 1, 0]));

        // A shot hits the ground at the viewer's feet.
        let level = near(11.0);
        let top = (0..20)
            .rev()
            .find(|y| scene.material_voxel([22, *y, 0]).is_some());
        let address = [22, top.unwrap(), 0];
        let hole = [VoxelEdit::Clear { address }];
        VoxelEditService::apply(&mut scene, &hole).unwrap();
        let hit = address.map(|edge: i64| edge.div_euclid(i64::from(EDGE)));
        let busy = Busy::all();
        let at_once = drawn.update(&scene, &level);
        // Its relief takes longer than the update waits: the hole shows in
        // whole cubes, and its relief is a mere change of detail.
        assert!(!at_once.detail_alone && at_once.pieces.contains(&(0, hit)));
        assert!(!drawn.relief.contains_key(&hit));
        assert_eq!(drawn.mesh((0, hit)), scene.mesh_chunk(hit));
        drop(busy);
        let later = settle(&mut drawn, &scene, &level);
        assert!(later.detail_alone && later.pieces.contains(&(0, hit)));
        assert!(drawn.relief.contains_key(&hit));

        // Without relief it is as it was.
        drawn.update(&scene, &at(11.0, 0.0));
        assert!(drawn.relief.is_empty());
        let mesh = scene.mesh_chunk(hit).unwrap();
        assert_eq!(drawn.mesh((0, hit)), Some(mesh));
        assert_whole(&drawn, &scene);
    }

    /// Checks and updates until nothing is left to change. Returns the most
    /// pieces one update changed, and after how many checks the last did.
    fn settle(
        drawn: &mut DrawnPieces,
        scene: &VoxelCollisionScene,
        level: &VoxelLevelOfDetail,
    ) -> (usize, u32) {
        let (mut most, mut last) = (0, 0);
        for check in 1..=2 * ZOOM_HOLDS {
            if drawn.check(scene, level, true) == PieceCheck::Change {
                most = most.max(drawn.update(scene, level).pieces.len());
                last = check;
                assert_whole(drawn, scene);
            }
        }
        (most, last)
    }

    #[test]
    fn a_zoomed_view_sharpens_what_it_looks_at_in_steps_and_for_a_while() {
        let scene = hills();
        let mut drawn = DrawnPieces::default();
        let ordinary = at(-20.0, 0.0);
        drawn.update(&scene, &ordinary);
        settle(&mut drawn, &scene, &ordinary);
        let before = drawn.pieces.clone();
        let zoomed = VoxelLevelOfDetail {
            zoom: Some(Zoom {
                toward: [1.0, 0.0, 0.0],
                half_angle: 0.2,
                times: 8.0,
            }),
            ..ordinary
        };
        let (most, _) = settle(&mut drawn, &scene, &zoomed);
        assert!(most > 0 && most <= SPLITS * 9, "{most}");
        // Whole chunks to the far edge ahead, and the rest as it was.
        let sharp = drawn.pieces.clone();
        assert!(sharp.contains_key(&(0, [11, 1, 0])));
        assert!(!before.contains_key(&(0, [11, 1, 0])));
        let aside = |pieces: &Pieces| {
            let aside = pieces.keys().filter(|(level, coord)| coord[2] << level > 6);
            aside.copied().collect::<Vec<_>>()
        };
        assert!(!aside(&before).is_empty());
        assert_eq!(aside(&sharp), aside(&before));

        // It looks up and in again: nothing changes, until it stays away.
        for look in [ordinary, zoomed, ordinary] {
            for _ in 1..ZOOM_HOLDS {
                assert_eq!(drawn.check(&scene, &look, true), PieceCheck::Stay);
            }
        }
        let (most, last) = settle(&mut drawn, &scene, &ordinary);
        assert!(most > 0 && last > 0);
        assert!(drawn.pieces == before);
    }

    #[test]
    fn a_view_that_zooms_out_partway_and_turns_sharpens_what_it_sees_now() {
        let scene = hills();
        let zoomed = |toward, half_angle, times| VoxelLevelOfDetail {
            zoom: Some(Zoom {
                toward,
                half_angle,
                times,
            }),
            ..at(-20.0, 0.0)
        };
        let ordinary = at(-20.0, 0.0);
        let mut drawn = DrawnPieces::default();
        drawn.update(&scene, &ordinary);
        settle(&mut drawn, &scene, &ordinary);
        settle(&mut drawn, &scene, &zoomed([1.0, 0.0, 0.0], 0.2, 8.0));
        let (seen, now) = ((0, [11, 1, 0]), (0, [-10, 1, 10]));
        assert!(drawn.pieces.contains_key(&seen) && !drawn.pieces.contains_key(&now));

        let turned = zoomed([0.0, 0.0, 1.0], 0.4, 4.0);
        for _ in 0..ZOOM_HOLDS / 2 {
            if drawn.check(&scene, &turned, true) == PieceCheck::Change {
                drawn.update(&scene, &turned);
                assert_whole(&drawn, &scene);
            }
        }
        assert!(drawn.pieces.contains_key(&now), "it sharpens at once");
        assert!(drawn.pieces.contains_key(&seen), "what it saw stays");
        settle(&mut drawn, &scene, &turned);
        assert!(drawn.pieces.contains_key(&now) && !drawn.pieces.contains_key(&seen));
    }

    /// A new origin puts the voxels and the viewer elsewhere alike: the pieces
    /// are those drawn without it, and what is owed comes a few at a time.
    #[test]
    fn a_moved_origin_is_no_jump() {
        const METRES: i64 = 64;
        let scene = hills();
        let mut stays = DrawnPieces::default();
        let near = |x: f64, coarse_distance| VoxelLevelOfDetail {
            coarse_distance,
            ..at(x, 0.0)
        };
        stays.update(&scene, &near(0.0, 2.0));
        stays.update(&scene, &near(0.0, 16.0));
        assert!(stays.unfinished);
        let mut moves = stays.clone();

        let mut origin = WorldOriginState::default();
        let request = WorldOriginRebaseRequest {
            target_origin: WorldOrigin::new([METRES, 0, 0]),
            entities: Vec::new(),
            exclude_outside_envelope: false,
        };
        let prepared = WorldOriginRebaseService.prepare(&origin, request).unwrap();
        let (moved, _) = WorldOriginRebaseService
            .commit(&mut origin, &scene, &prepared)
            .unwrap();
        let keys = |drawn: &DrawnPieces| drawn.pieces.keys().copied().collect::<BTreeSet<_>>();
        for step in 1..=2 * ZOOM_HOLDS {
            let x = f64::from(step.min(8)) * 0.25;
            let before = keys(&moves);
            stays.update(&scene, &near(x, 16.0));
            moves.update(&moved, &near(x - METRES as f64, 16.0));
            let now = keys(&moves);
            assert_eq!(now, keys(&stays), "{step}");
            assert!(now.difference(&before).count() <= SPLITS * 8 + JOINS);
        }
        assert!(!moves.unfinished);
        assert_whole(&moves, &moved);
    }

    #[test]
    fn a_change_of_level_says_so_and_a_change_of_the_scene_does_not() {
        let mut scene = hills();
        let mut projector = VoxelRenderProjector::new();
        let mut project = |scene: &VoxelCollisionScene, level| {
            projector.set_level_of_detail("land", Some(level));
            let instances = [VoxelProjectionInstance {
                instance_id: "land".into(),
                asset_id: "land".into(),
                transform: Transform::IDENTITY,
                scene,
            }];
            let ops = projector.project(&instances, &BTreeMap::new()).frame.ops;
            let mut named = None;
            let mut changed = BTreeSet::new();
            for operation in &ops {
                match operation {
                    RenderDiff::ChangeDetail { handles, coarse } => {
                        assert!(changed.is_empty(), "it comes first");
                        named = Some(handles.iter().copied().collect::<BTreeSet<_>>());
                        let gone = |handle| {
                            let gone = RenderDiff::Destroy { handle };
                            handles.contains(&handle) && ops.contains(&gone)
                        };
                        assert!(!coarse.is_empty() && coarse.iter().all(|one| gone(*one)));
                    }
                    RenderDiff::Create { handle, .. }
                    | RenderDiff::Destroy { handle }
                    | RenderDiff::ReplaceMeshPayload { handle, .. } => {
                        changed.insert(*handle);
                    }
                    _ => {}
                }
            }
            (named, changed)
        };
        assert_eq!(project(&scene, at(0.0, 0.0)).0, None);
        let (named, changed) = project(&scene, at(6.0, 0.0));
        assert!(!changed.is_empty());
        assert_eq!(named, Some(changed));
        let hole = [VoxelEdit::Clear {
            address: [12, 5, 0],
        }];
        VoxelEditService::apply(&mut scene, &hole).unwrap();
        let (named, changed) = project(&scene, at(6.0, 0.0));
        assert!(named.is_none() && !changed.is_empty());
    }

    #[test]
    fn a_projection_draws_the_pieces_and_drops_them_with_the_level_of_detail() {
        let scene = hills();
        let instances = [VoxelProjectionInstance {
            instance_id: "land".into(),
            asset_id: "land".into(),
            transform: Transform::IDENTITY,
            scene: &scene,
        }];
        let materials = BTreeMap::new();
        let mut projector = VoxelRenderProjector::new();
        let mut live = BTreeSet::new();
        let mut project = |projector: &mut VoxelRenderProjector| {
            let frame = projector.project(&instances, &materials).frame;
            for operation in &frame.ops {
                match operation {
                    RenderDiff::Create { handle, .. } => assert!(live.insert(*handle)),
                    RenderDiff::Destroy { handle } => assert!(live.remove(handle)),
                    _ => {}
                }
            }
            live.len()
        };
        let set = |projector: &mut VoxelRenderProjector, level| {
            projector.set_level_of_detail("land", level);
        };
        // Nobody has looked yet: all of it far.
        set(&mut projector, Some(VoxelLevelOfDetail::FAR));
        let far = project(&mut projector);
        assert!(!projector.level_of_detail_changed(&instances));
        set(&mut projector, Some(at(0.0, 0.0)));
        assert!(projector.level_of_detail_changed(&instances));
        let near = project(&mut projector);
        let sections = projector.coarse_chunk_count("land");
        assert!(far < near && sections > 0);
        assert!(!projector.level_of_detail_changed(&instances));
        set(&mut projector, None);
        assert!(projector.level_of_detail_changed(&instances));
        // The root and every chunk.
        assert_eq!(project(&mut projector), 1 + scene.mesh_chunks().len());
        assert!(near < 1 + scene.mesh_chunks().len());
        assert!(!projector.level_of_detail_changed(&instances));
        set(&mut projector, Some(at(0.0, 0.0)));
        assert_eq!(project(&mut projector), near);
    }

    #[test]
    fn fine_3cm_voxels_do_not_thrash_on_30cm_steps_and_apply_relief_incrementally() {
        const FINE_EDGE: u32 = 32;
        const FINE_VOXEL: f64 = 0.03125;
        const LONG: Duration = Duration::from_secs(30);
        // 4 x 2 x 2 chunks (each 1 m wide) with a 2-voxel thick wall of relief
        // material 1 along z = 0..2 and plain floor material 2.
        let mut voxels = Vec::new();
        for x in 0..128_i64 {
            for y in 0..16_i64 {
                for z in 0..2_i64 {
                    voxels.push(MaterialVoxel {
                        state: 0,
                        address: [x, y, z],
                        material_slot: 1,
                    });
                }
            }
            for z in 2..64_i64 {
                voxels.push(MaterialVoxel {
                    state: 0,
                    address: [x, 0, z],
                    material_slot: 2,
                });
            }
        }
        let mut scene =
            VoxelCollisionScene::from_material_voxels(FINE_VOXEL, FINE_EDGE, voxels).unwrap();
        scene.set_coarse_meshes(true);
        let cut = vec![true, false, false, false];
        let bricks = Arc::new(svc_mesh::CubeRelief::new(2, cut, 0, 0.0).unwrap());
        scene.set_reliefs(Arc::new(svc_mesh::Reliefs::of([(1, bricks)])));

        let level_at = |x: f64| VoxelLevelOfDetail {
            viewer: [x, 0.5, 0.5],
            coarse_distance: 40.0,
            relief_distance: 2.5,
            zoom: None,
        };
        let mut drawn = DrawnPieces::default();
        drawn.update(&scene, &level_at(1.0));
        let choices_after_init = drawn.full_choices;
        assert_eq!(choices_after_init, 1);

        // Wait for relief workers to finish while viewer stands still.
        let all_chunks: Vec<_> = scene.mesh_chunks().map(|chunk| chunk.chunk).collect();
        scene.await_relief(&all_chunks, LONG);
        assert_eq!(
            drawn.check(&scene, &level_at(1.0), true),
            PieceCheck::Change,
            "completed relief should signal an incremental update"
        );
        let relief_changes = drawn.update(&scene, &level_at(1.0));
        assert!(relief_changes.detail_alone);
        assert!(!relief_changes.pieces.is_empty());
        assert!(!drawn.relief.is_empty());
        assert_eq!(
            drawn.full_choices, choices_after_init,
            "relief completion must apply incrementally without a full octree Choice::of rebuild"
        );

        // Walk in 30 cm steps (0.30..1.50 m): must NOT trigger `may_change` or
        // any octree rebuild until crossing the metre-based hysteresis threshold.
        for step in 1..=5 {
            let moved = level_at(1.0 + 0.30 * f64::from(step));
            assert!(
                !drawn.may_change(&scene, &moved),
                "30 cm step {step} ({:.2} m) at 3.125 cm voxels must not thrash LOD",
                0.30 * f64::from(step)
            );
            assert_eq!(drawn.check(&scene, &moved, true), PieceCheck::Stay);
        }
        assert_eq!(drawn.full_choices, choices_after_init);

        // Crossing past 1.75 m triggers a single new choice.
        let far = level_at(1.0 + 2.0);
        assert!(drawn.may_change(&scene, &far));

        // Short coarse distances (5 m and 9 m) on fine 3.125 cm grids must
        // keep the same ~1.75 m minimum hysteresis and must not reselect on
        // 30 cm–1.5 m movement.
        for short_distance in [5.0, 9.0] {
            let short_at = |x: f64| VoxelLevelOfDetail {
                viewer: [x, 0.5, 0.5],
                coarse_distance: short_distance,
                relief_distance: 2.5,
                zoom: None,
            };
            let mut short_drawn = DrawnPieces::default();
            short_drawn.update(&scene, &short_at(1.0));
            let base_choices = short_drawn.full_choices;
            for step in 1..=5 {
                let moved = short_at(1.0 + 0.30 * f64::from(step));
                assert!(
                    !short_drawn.may_change(&scene, &moved),
                    "short coarse_distance={short_distance} m must not thrash at {:.2} m",
                    0.30 * f64::from(step)
                );
                assert_eq!(short_drawn.check(&scene, &moved, true), PieceCheck::Stay);
            }
            assert_eq!(short_drawn.full_choices, base_choices);
            assert!(short_drawn.may_change(&scene, &short_at(1.0 + 2.0)));
        }
    }
}
