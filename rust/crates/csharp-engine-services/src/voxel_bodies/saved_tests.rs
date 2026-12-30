//! A piece of a smooth scene made again from what the product read of it.

use super::*;

/// All a product reads of a body to save it.
struct Saved {
    stands: NativeVoxelBodyReadout,
    slots: Vec<u32>,
    states: Vec<u32>,
    support: Vec<NativeVoxelBodyRegion>,
    densities: Vec<f32>,
    crossings: Vec<NativeVoxelBodyCrossing>,
}

fn copied<T: Copy>(rows: *const T, len: usize) -> Vec<T> {
    // SAFETY: the rows a result lends until the next call.
    unsafe { borrowed_slice(rows, len, "saved rows") }
        .unwrap()
        .to_vec()
}

impl Saved {
    fn of(game: &Game, body: u64) -> Self {
        let bodies = game.bodies();
        let (context, body) = (bodies.context, NativeVoxelBodyReference { value: body });
        let mut stands = NativeVoxelBodyReadout::default();
        let mut cells = NativeVoxelBodyCellsResult {
            cells: null(),
            cells_len: 0,
        };
        let mut support = NativeVoxelBodySupportResult {
            regions: null(),
            regions_len: 0,
        };
        let mut surface = NativeVoxelBodySurfaceResult {
            densities: null(),
            densities_len: 0,
            crossings: null(),
            crossings_len: 0,
        };
        let code = unsafe { (bodies.read)(context, body, &mut stands, null_mut()) };
        assert_eq!(code, ABI_OK);
        let code = unsafe { (bodies.read_cells)(context, body, &mut cells, null_mut()) };
        assert_eq!(code, ABI_OK);
        let cells = copied(cells.cells, cells.cells_len);
        let code = unsafe { (bodies.read_support)(context, body, &mut support, null_mut()) };
        assert_eq!(code, ABI_OK);
        let support = copied(support.regions, support.regions_len);
        let code = unsafe { (bodies.read_surface)(context, body, &mut surface, null_mut()) };
        assert_eq!(code, ABI_OK);
        Self {
            stands,
            slots: cells.iter().map(|cell| cell.material_slot).collect(),
            states: cells.iter().map(|cell| cell.state).collect(),
            support,
            densities: copied(surface.densities, surface.densities_len),
            crossings: copied(surface.crossings, surface.crossings_len),
        }
    }

    /// Every crossing to the last bit.
    fn edges(&self) -> Vec<(NativeVoxelBodyCell, u32, [f32; 4])> {
        let edge = |crossing: &NativeVoxelBodyCrossing| {
            let NativeVec3 { x, y, z } = crossing.normal;
            (crossing.cell, crossing.axis, [x, y, z, crossing.at])
        };
        self.crossings.iter().map(edge).collect()
    }

    /// The body it was, or `None` when the Engine refuses to make it.
    fn made(&self, game: &Game, session: NativeSpatialSessionHandle) -> Option<u64> {
        let request = NativeVoxelBodyCreateRequest {
            size: self.stands.size,
            cell_size: self.stands.cell_size,
            transform: self.stands.transform,
            material_slots: self.slots.as_ptr(),
            material_slots_len: self.slots.len(),
            states: self.states.as_ptr(),
            states_len: self.states.len(),
            support_cells: self.support.as_ptr(),
            support_cells_len: self.support.len(),
            protected_cells: null(),
            protected_cells_len: 0,
            texture_origin: self.stands.texture_origin,
            surface_session: NativeOptionalSpatialSession { session },
            densities: self.densities.as_ptr(),
            densities_len: self.densities.len(),
            crossings: self.crossings.as_ptr(),
            crossings_len: self.crossings.len(),
        };
        let bodies = game.bodies();
        let mut body = NativeVoxelBodyHandle::default();
        let code = unsafe { (bodies.create)(bodies.context, &request, &mut body, null_mut()) };
        (code == ABI_OK).then_some(body.value)
    }
}

/// What a body is drawn with when it is shown in a call of its own.
fn drawn(
    game: &mut Game,
    presentation: NativeVoxelBodyPresentationHandle,
    body: u64,
) -> Vec<render_model::MeshPayloadDescriptor> {
    let (_, (early, late)) = game.call(|game| game.show(presentation, body, true));
    let meshes = early.into_iter().chain(late).filter_map(|op| match op {
        RenderDiff::ReplaceMeshPayload { payload, .. } => Some(payload),
        _ => None,
    });
    meshes.collect()
}

/// A row of the floor and the end cut off it: each has a face of fresh break,
/// and so crossings of its own.
#[test]
fn a_piece_made_again_from_what_was_read_has_the_same_mesh() {
    let mut game = Game::new();
    let ((session, scene, presentation), _) =
        game.call(|game| game.post(NativeVoxelSurfaceMode::DualContouring));
    let at = |x, y, z| NativeVoxelAddress { x, y, z };
    let (pieces, _) = game.call(|game| {
        let row = game.detach(session, scene, at(0, 0, 0), at(4, 1, 1)).value;
        let end = game.cut(row, 1.5 - 0.5 * CELL, 0..1)[0];
        [row, end]
    });
    for piece in pieces {
        let (made, _) = game.call(|game| {
            let saved = Saved::of(game, piece);
            assert_eq!(saved.densities.len(), saved.slots.len());
            assert!(!saved.crossings.is_empty());
            let made = saved.made(game, session).unwrap();
            let again = Saved::of(game, made);
            assert_eq!(again.densities, saved.densities);
            assert_eq!(again.edges(), saved.edges());
            assert_eq!(again.slots, saved.slots);
            assert_eq!(again.stands.texture_origin, saved.stands.texture_origin);
            made
        });
        let mesh = drawn(&mut game, presentation, piece);
        assert_eq!(mesh.len(), 1);
        assert_eq!(drawn(&mut game, presentation, made), mesh);
    }
}

#[test]
fn a_surface_takes_the_session_that_draws_it_and_air_around_its_cells() {
    let mut game = Game::new();
    game.call(|game| {
        let (smooth, scene, _) = game.post(NativeVoxelSurfaceMode::DualContouring);
        let (cubes, ..) = game.post(NativeVoxelSurfaceMode::GreedyCubes);
        let none = NativeSpatialSessionHandle::default();
        let at = |x, y, z| NativeVoxelAddress { x, y, z };
        let post = game.detach(smooth, scene, at(1, 1, 1), at(2, TOP, 2)).value;
        let mut saved = Saved::of(game, post);
        assert_eq!(saved.made(game, none), None);

        // Where its slots are drawn as cubes it is a body of cubes.
        let boxy = saved.made(game, cubes).unwrap();
        assert!(Saved::of(game, boxy).densities.is_empty());

        // Without densities the surface lies on the cells' faces.
        let densities = std::mem::take(&mut saved.densities);
        let plain = Saved::of(game, saved.made(game, smooth).unwrap());
        assert!(plain.densities.iter().all(|density| density.abs() == 0.5));
        assert_eq!(plain.edges(), saved.edges());
        saved.densities = densities;

        // The cell past the last along x.
        let size = saved.stands.size;
        saved.crossings[0].cell.x = size.x - 1;
        saved.crossings[0].axis = 0;
        assert_eq!(saved.made(game, smooth), None);
        saved.crossings.clear();
        assert!(saved.made(game, smooth).is_some());
        saved.slots[0] = WOOD;
        assert_eq!(saved.made(game, smooth), None);
    });
}

/// What holds a body is read as the fewest boxes, and holds it when it is made
/// again.
#[test]
fn a_body_made_again_is_held_by_the_cells_that_held_it() {
    let mut game = Game::new();
    game.call(|game| {
        let (session, scene, _) = game.post(NativeVoxelSurfaceMode::GreedyCubes);
        let at = |x, y, z| NativeVoxelAddress { x, y, z };
        let floor = game.detach(session, scene, at(0, 0, 0), at(4, 1, 4)).value;
        let mut saved = Saved::of(game, floor);
        assert!(saved.support.is_empty());
        let cell = |x, y, z| NativeVoxelBodyCell { x, y, z };
        let region = |min, max| NativeVoxelBodyRegion { min, max };
        let half = region(cell(0, 0, 0), cell(4, 1, 2));
        let nail = region(cell(1, 0, 3), cell(2, 1, 4));
        saved.support = vec![half, nail];
        let held = Saved::of(game, saved.made(game, session).unwrap());
        assert_eq!(held.stands.state.support_count, 9);
        assert_eq!(held.support, saved.support);
    });
}

/// Reading one cell returns its exact slot/state and returns slot 0 when out of
/// bounds or for an absent body, without copying the full cell grid.
#[test]
fn read_cell_matches_read_cells_and_handles_missing_and_out_of_bounds() {
    let mut game = Game::new();
    game.call(|game| {
        let (session, scene, _) = game.post(NativeVoxelSurfaceMode::GreedyCubes);
        let at = |x, y, z| NativeVoxelAddress { x, y, z };
        let body = game.detach(session, scene, at(0, 0, 0), at(4, 1, 4)).value;
        let saved = Saved::of(game, body);
        let bodies = game.bodies();
        let read_one = |id, x, y, z| {
            let mut out = NativeVoxelBodyCellValue::default();
            let req = NativeVoxelBodyCellReadRequest {
                body: NativeVoxelBodyReference { value: id },
                cell: NativeVoxelBodyCell { x, y, z },
            };
            let code = unsafe { (bodies.read_cell)(bodies.context, req, &mut out, null_mut()) };
            assert_eq!(code, ABI_OK);
            out
        };
        let size = saved.stands.size;
        for z in 0..size.z {
            for y in 0..size.y {
                for x in 0..size.x {
                    let idx = (x + size.x * (y + size.y * z)) as usize;
                    let cell = read_one(body, x, y, z);
                    assert_eq!(cell.material_slot, saved.slots[idx]);
                    assert_eq!(cell.state, saved.states[idx]);
                }
            }
        }
        assert_eq!(
            read_one(body, size.x, 0, 0),
            NativeVoxelBodyCellValue::default()
        );
        // Never-issued handle is refused just like `read` / `read_cells`.
        let mut ignored = NativeVoxelBodyCellValue::default();
        let bad = NativeVoxelBodyCellReadRequest {
            body: NativeVoxelBodyReference { value: 999_999 },
            cell: NativeVoxelBodyCell { x: 0, y: 0, z: 0 },
        };
        assert_ne!(
            unsafe { (bodies.read_cell)(bodies.context, bad, &mut ignored, null_mut()) },
            ABI_OK
        );
        // Destroyed (formerly issued) handle reads as absent/empty.
        let destroy = unsafe {
            (bodies.destroy)(
                bodies.context,
                NativeVoxelBodyHandle { value: body },
                null_mut(),
            )
        };
        assert_eq!(destroy, ABI_OK);
        assert_eq!(read_one(body, 0, 0, 0), NativeVoxelBodyCellValue::default());
    });
}
