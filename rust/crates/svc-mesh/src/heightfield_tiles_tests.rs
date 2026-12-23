use std::collections::HashMap;

use super::*;
use crate::heightfield::HeightfieldRingSpec;

/// 4-cell tiles: 1 m cells within 10 m (4 m tiles, 16 m region tiles), 4 m
/// cells within 80 m (16 m tiles).
fn tiles() -> HeightfieldTiles {
    HeightfieldTiles::new(
        HeightfieldLayout::new(
            4,
            &[
                HeightfieldRingSpec {
                    cell_size: 1.0,
                    reach: 10.0,
                },
                HeightfieldRingSpec {
                    cell_size: 4.0,
                    reach: 80.0,
                },
            ],
        )
        .unwrap(),
    )
}

fn ground(x: f64, z: f64) -> f32 {
    (3.0 * (x / 11.0).sin() + 2.0 * (z / 7.0).cos()) as f32
}

fn samples(layout: &HeightfieldLayout, key: TileKey) -> TileSamples<'static> {
    let cell = layout.rings[key.ring as usize].cell_size;
    let origin = layout.origin(key);
    let side = layout.height_side() as i64;
    TileSamples {
        heights: (0..side * side)
            .map(|index| {
                let (i, j) = (index % side - 1, index / side - 1);
                ground(origin[0] + i as f64 * cell, origin[1] + j as f64 * cell)
            })
            .collect(),
        ..TileSamples::default()
    }
}

/// Answer every request (of `ring` alone, if given).
fn sample_all(heightfield: &mut HeightfieldTiles, ring: Option<u8>) {
    for request in heightfield.requests(0) {
        if ring.is_none_or(|ring| ring == request.key.ring) {
            let samples = samples(heightfield.layout(), request.key);
            assert!(heightfield.commit(request.key, request.revision, samples));
        }
    }
    heightfield.page();
}

/// How many drawn tiles cover each point of the coarsest ring's region, two
/// to a finest tile's side: every point exactly once means no overlap and no
/// gap.
fn coverage(heightfield: &HeightfieldTiles) -> BTreeMap<usize, usize> {
    let layout = heightfield.layout();
    let top = layout.rings.len() - 1;
    let region = layout.region(top, heightfield.focus().unwrap());
    let size = layout.rings[top].tile_size;
    let step = layout.rings[0].tile_size / 2.0;
    let mut counts = BTreeMap::new();
    let (lo, hi) = (
        region.min.map(|v| v as f64 * size),
        region.max.map(|v| (v + 1) as f64 * size),
    );
    let mut z = lo[1] + 0.25;
    while z < hi[1] {
        let mut x = lo[0] + 0.25;
        while x < hi[0] {
            let covering = heightfield
                .drawn()
                .filter(|key| {
                    let at = layout.origin(*key);
                    let s = layout.rings[key.ring as usize].tile_size;
                    (at[0]..at[0] + s).contains(&x) && (at[1]..at[1] + s).contains(&z)
                })
                .count();
            *counts.entry(covering).or_insert(0) += 1;
            x += step;
        }
        z += step;
    }
    counts
}

#[test]
fn rings_load_coarse_first_and_cover_their_region_exactly_once_at_every_stage() {
    let mut heightfield = tiles();
    heightfield.set_focus(Some([3.0, -5.0]));
    let requests = heightfield.requests(0);
    // 80 m in 16 m tiles: 5 each side, 11² coarse; 10 m in 16 m region tiles:
    // 1 each side, 3² region tiles of 4² fine tiles.
    assert_eq!(requests.len(), 121 + 144);
    assert!(requests[..121].iter().all(|request| request.key.ring == 1));
    assert!(!heightfield.settled());
    // The coarse ring alone covers everything.
    sample_all(&mut heightfield, Some(1));
    assert_eq!(
        coverage(&heightfield).keys().copied().collect::<Vec<_>>(),
        [1]
    );
    assert_eq!(heightfield.drawn().count(), 121);
    // Half the fine ring: a coarse tile gives way only when all 16 of its
    // fine tiles are meshed, so coverage stays exact.
    for request in heightfield.requests(70) {
        let samples = samples(heightfield.layout(), request.key);
        assert!(heightfield.commit(request.key, request.revision, samples));
    }
    heightfield.page();
    assert_eq!(
        coverage(&heightfield).keys().copied().collect::<Vec<_>>(),
        [1]
    );
    sample_all(&mut heightfield, None);
    assert_eq!(
        coverage(&heightfield).keys().copied().collect::<Vec<_>>(),
        [1]
    );
    assert_eq!(heightfield.drawn().count(), 121 - 9 + 144);
    assert!(heightfield.settled());
    let changes = heightfield.take_changes();
    assert_eq!(changes.paged.len(), 121 + 144);
    assert!(changes.evicted.is_empty());
}

#[test]
fn a_moving_focus_asks_only_for_new_tiles_and_lets_go_beyond_a_region_tile() {
    let mut heightfield = tiles();
    heightfield.set_focus(Some([3.0, -5.0]));
    sample_all(&mut heightfield, None);
    heightfield.take_changes();
    // Into the next 16 m column: one new column of coarse tiles and of fine
    // region tiles; nothing let go yet (kept a region tile beyond).
    heightfield.set_focus(Some([17.0, -5.0]));
    let requests = heightfield.requests(0);
    assert_eq!(requests.iter().filter(|r| r.key.ring == 1).count(), 11);
    assert_eq!(requests.iter().filter(|r| r.key.ring == 0).count(), 3 * 16);
    let changes = heightfield.take_changes();
    assert!(changes.evicted.is_empty());
    sample_all(&mut heightfield, None);
    assert_eq!(
        coverage(&heightfield).keys().copied().collect::<Vec<_>>(),
        [1]
    );
    // Two columns on, the first column's tiles go.
    heightfield.set_focus(Some([33.0, -5.0]));
    let changes = heightfield.take_changes();
    assert_eq!(
        changes.evicted.iter().filter(|key| key.ring == 1).count(),
        11
    );
    assert!(changes
        .evicted
        .iter()
        .all(|key| key.ring == 1 && key.x == -5 || key.ring == 0 && key.x < 0));
    // Back again: the tiles it let go are asked for afresh.
    heightfield.set_focus(Some([3.0, -5.0]));
    assert!(heightfield.requests(0).iter().any(|request| request.key
        == TileKey {
            ring: 1,
            x: -5,
            z: 0
        }));
}

#[test]
fn samples_worked_out_before_an_invalidation_or_an_eviction_are_ignored() {
    let mut heightfield = tiles();
    heightfield.set_focus(Some([3.0, -5.0]));
    let first = heightfield.requests(1)[0];
    let old = samples(heightfield.layout(), first.key);
    let at = heightfield.layout().origin(first.key);
    heightfield.invalidate([at[0] + 1.0, at[1] + 1.0], [at[0] + 2.0, at[1] + 2.0]);
    let renewed = heightfield
        .requests(0)
        .into_iter()
        .find(|request| request.key == first.key)
        .unwrap();
    assert_ne!(renewed.revision, first.revision);
    assert!(!heightfield.commit(first.key, first.revision, old.clone()));
    assert!(heightfield.commit(first.key, renewed.revision, old.clone()));
    // An invalidated drawn tile keeps drawing until its new samples land.
    sample_all(&mut heightfield, None);
    let tile = TileKey {
        ring: 1,
        x: 3,
        z: 3,
    };
    assert!(heightfield.is_drawn(tile));
    heightfield.invalidate([50.0, 50.0], [51.0, 51.0]);
    heightfield.page();
    assert!(heightfield.is_drawn(tile));
    let request = heightfield.requests(0)[0];
    assert_eq!(request.key, tile);
    // Gone and back: the old request is stale.
    heightfield.set_focus(Some([1000.0, -5.0]));
    heightfield.set_focus(Some([3.0, -5.0]));
    let fresh = heightfield
        .requests(0)
        .into_iter()
        .find(|r| r.key == tile)
        .unwrap();
    assert_ne!(fresh.revision, request.revision);
    assert!(!heightfield.commit(tile, request.revision, samples(heightfield.layout(), tile)));
    assert!(!heightfield.commit(
        TileKey {
            ring: 1,
            x: 99,
            z: 0
        },
        1,
        old
    ));
}

#[test]
fn a_pick_finds_the_nearest_drawn_tile_along_the_ray() {
    let mut heightfield = tiles();
    heightfield.set_focus(Some([3.0, -5.0]));
    sample_all(&mut heightfield, None);
    // Straight down onto the fine ring, then onto the coarse ring far out.
    for (x, z) in [(2.3, -4.1), (61.7, 40.2)] {
        let (key, hit) = heightfield.pick([x, 100.0, z], [0.0, -1.0, 0.0]).unwrap();
        assert!((hit.point[0] - x).abs() < 1e-9 && (hit.point[2] - z).abs() < 1e-9);
        assert!(
            (hit.point[1] - f64::from(ground(x, z))).abs() < 0.6,
            "{key:?} {hit:?}"
        );
    }
    // A slanting ray across many tiles stops at the first surface it meets.
    let (_, hit) = heightfield
        .pick([-60.0, 20.0, 0.0], [1.0, -0.2, 0.0])
        .unwrap();
    assert!(hit.point[1] > -6.0 && hit.point[1] < 6.0);
    assert!(heightfield
        .pick([0.0, 100.0, 0.0], [0.0, 1.0, 0.0])
        .is_none());
    let footprint = heightfield.footprint();
    assert!(footprint.vertices > 0 && footprint.sample_bytes == (121 + 144) * 49 * 4);
}

#[test]
fn with_three_rings_tiles_landing_in_any_order_cover_the_region_exactly_once() {
    let spec = |cell_size, reach| HeightfieldRingSpec { cell_size, reach };
    let layout =
        HeightfieldLayout::new(4, &[spec(1.0, 6.0), spec(4.0, 24.0), spec(16.0, 80.0)]).unwrap();
    let mut heightfield = HeightfieldTiles::new(layout);
    heightfield.set_focus(Some([3.0, 3.0]));
    sample_all(&mut heightfield, Some(2));
    assert_eq!(
        coverage(&heightfield).keys().copied().collect::<Vec<_>>(),
        [1]
    );
    // A middle tile and all its fine tiles land before the middle tile's
    // siblings: the coarse tile above them still draws, so they wait.
    let middle = TileKey {
        ring: 1,
        x: 0,
        z: 0,
    };
    let first: Vec<TileKey> = std::iter::once(middle)
        .chain(heightfield.layout().children(middle))
        .collect();
    for request in heightfield.requests(0) {
        if first.contains(&request.key) {
            let samples = samples(heightfield.layout(), request.key);
            assert!(heightfield.commit(request.key, request.revision, samples));
        }
    }
    heightfield.page();
    assert!(!heightfield.is_drawn(middle) && first.iter().all(|key| !heightfield.is_drawn(*key)));
    assert_eq!(
        coverage(&heightfield).keys().copied().collect::<Vec<_>>(),
        [1]
    );
    // The rest land scrambled, a few at a time.
    let mut rest = heightfield.requests(0);
    rest.sort_by_key(|request| {
        (request.key.x * 7919 + request.key.z * 104_729 + i64::from(request.key.ring) * 31)
            .rem_euclid(97)
    });
    for batch in rest.chunks(5) {
        for request in batch {
            let samples = samples(heightfield.layout(), request.key);
            assert!(heightfield.commit(request.key, request.revision, samples));
        }
        heightfield.page();
        assert_eq!(
            coverage(&heightfield).keys().copied().collect::<Vec<_>>(),
            [1]
        );
    }
    assert!(heightfield.settled() && heightfield.is_drawn(first[1]));
}

#[test]
fn an_invalidated_tile_is_remeshed_once_when_its_own_and_its_coarser_tiles_samples_have_landed() {
    let mut heightfield = tiles();
    heightfield.set_focus(Some([3.0, -5.0]));
    sample_all(&mut heightfield, None);
    heightfield.take_changes();
    let whole = coverage(&heightfield);
    assert_eq!(whole.keys().copied().collect::<Vec<_>>(), [1]);
    // Ground changes under a coarse tile and the finer tiles within it.
    heightfield.invalidate([0.5, -7.5], [3.5, -4.5]);
    let renewed: BTreeSet<TileKey> = heightfield
        .requests(0)
        .iter()
        .map(|request| request.key)
        .collect();
    assert!(renewed.iter().any(|key| key.ring == 1) && renewed.iter().any(|key| key.ring == 0));
    let mut meshed: BTreeMap<TileKey, usize> = BTreeMap::new();
    // The coarse samples land first, the finer ones later, as requests go.
    for ring in [1, 0] {
        sample_all(&mut heightfield, Some(ring));
        for key in heightfield.take_changes().paged {
            *meshed.entry(key).or_default() += 1;
        }
        // Old meshes keep drawing meanwhile: nothing goes missing.
        assert_eq!(coverage(&heightfield), whole);
    }
    assert!(
        renewed.iter().all(|key| meshed.get(key) == Some(&1)),
        "{meshed:?}"
    );
    assert!(meshed.values().all(|times| *times == 1), "{meshed:?}");
    assert!(heightfield.settled());
}

/// Three rings of 8-cell tiles whose ground is a plain (a steep one, to the
/// west), then hills, then a mesa's cliffs: flat and rough beside each other.
fn varied(x: f64, z: f64) -> f32 {
    let plain = if x < -60.0 {
        0.8 * x + 0.1 * z
    } else {
        -48.0 + 0.1 * z
    };
    let hills = ((x - 20.0) / 40.0).clamp(0.0, 1.0)
        * (9.0 * (x / 13.0).sin() * (z / 17.0).cos() + 2.0 * (x / 3.1).cos());
    let mesa = if z > 90.0 && x < 0.0 { 30.0 } else { 0.0 };
    (plain + hills + mesa) as f32
}

fn varied_tiles() -> HeightfieldTiles {
    let spec = |cell_size, reach| HeightfieldRingSpec { cell_size, reach };
    HeightfieldTiles::new(
        HeightfieldLayout::new(8, &[spec(1.0, 30.0), spec(2.0, 90.0), spec(8.0, 200.0)]).unwrap(),
    )
}

fn sample_varied(heightfield: &mut HeightfieldTiles) {
    for request in heightfield.requests(0) {
        let layout = heightfield.layout();
        let cell = layout.rings[request.key.ring as usize].cell_size;
        let origin = layout.origin(request.key);
        let side = layout.height_side() as i64;
        let heights = (0..side * side)
            .map(|index| {
                let (i, j) = (index % side - 1, index / side - 1);
                varied(origin[0] + i as f64 * cell, origin[1] + j as f64 * cell)
            })
            .collect();
        let samples = TileSamples {
            heights,
            ..TileSamples::default()
        };
        assert!(heightfield.commit(request.key, request.revision, samples));
    }
    heightfield.page();
}

/// The height a drawn tile's edge is drawn at, at (x, z) on it: between its
/// morphed vertices either side.
fn edge_height(heightfield: &HeightfieldTiles, key: TileKey, x: f64, z: f64) -> f64 {
    let layout = heightfield.layout();
    let cell = layout.rings[key.ring as usize].cell_size;
    let at = layout.origin(key);
    let page = heightfield.page_of(key).unwrap();
    let level = heightfield.level(key);
    let vertex = |i: usize, j: usize| {
        let share = level.share(i as f64 * cell, j as f64 * cell);
        f64::from(page.view().ground.height(i, j)) + f64::from(page.view().target(i, j).0) * share
    };
    let (u, v) = ((x - at[0]) / cell, (z - at[1]) / cell);
    let cells = layout.tile_cells as usize;
    let (i, j) = (
        (u.floor() as usize).min(cells - 1),
        (v.floor() as usize).min(cells - 1),
    );
    let (fu, fv) = (u - i as f64, v - j as f64);
    if fu.min(1.0 - fu) < 1e-9 {
        let i = i + fu.round() as usize;
        vertex(i, j) * (1.0 - fv) + vertex(i, j + 1) * fv
    } else {
        let j = j + fv.round() as usize;
        vertex(i, j) * (1.0 - fu) + vertex(i + 1, j) * fu
    }
}

/// The widest any two drawn tiles part along the edge between them.
fn widest_crack(heightfield: &HeightfieldTiles) -> f64 {
    let layout = heightfield.layout();
    let step = layout.rings[0].cell_size;
    let mut heights: HashMap<(i64, i64), (f64, f64)> = HashMap::new();
    for key in heightfield.drawn() {
        let at = layout.origin(key);
        let size = layout.rings[key.ring as usize].tile_size;
        let steps = (size / step).round() as i64;
        for index in 0..=steps {
            let along = index as f64 * step;
            for (x, z) in [
                (at[0] + along, at[1]),
                (at[0] + along, at[1] + size),
                (at[0], at[1] + along),
                (at[0] + size, at[1] + along),
            ] {
                let height = edge_height(heightfield, key, x, z);
                let place = ((x / step).round() as i64, (z / step).round() as i64);
                let (low, high) = heights.entry(place).or_insert((height, height));
                *low = low.min(height);
                *high = high.max(height);
            }
        }
    }
    heights
        .values()
        .map(|(low, high)| high - low)
        .fold(0.0, f64::max)
}

/// Wherever the focus and the eye go, the ground is covered exactly once, no
/// two tiles part along an edge, and the drawn ground is a function of where
/// they stand and what is held, not of how they came there.
#[test]
fn the_level_leaves_no_crack_and_depends_on_nothing_but_the_focus_and_the_pages() {
    let mut heightfield = varied_tiles();
    let mut fewest = usize::MAX;
    let mut most = 0;
    for step in 0..24 {
        let t = f64::from(step);
        let focus = [
            120.0 * (t * 0.79).sin() - 20.0,
            90.0 * (t * 0.43).cos() + 20.0,
        ];
        // On the ground, climbing past every ring, and no eye at all.
        let eye = match step % 6 {
            0 => None,
            climb => Some(
                f64::from(varied(focus[0], focus[1])) + 1.7 + f64::from(climb - 1).powi(3) * 4.0,
            ),
        };
        heightfield.set_focus(Some(focus));
        heightfield.set_eye(eye);
        sample_varied(&mut heightfield);
        assert_eq!(
            coverage(&heightfield).keys().copied().collect::<Vec<_>>(),
            [1],
            "{focus:?} {eye:?}"
        );
        let crack = widest_crack(&heightfield);
        assert!(crack < 0.002, "{crack} at {focus:?} {eye:?}");
        fewest = fewest.min(heightfield.drawn().count());
        most = most.max(heightfield.drawn().count());
        if step % 4 != 0 {
            continue;
        }
        let mut fresh = varied_tiles();
        fresh.set_eye(eye);
        fresh.set_focus(Some(focus));
        sample_varied(&mut fresh);
        assert!(fresh.drawn().eq(heightfield.drawn()), "{focus:?} {eye:?}");
        for key in fresh.drawn() {
            assert_eq!(fresh.level(key), heightfield.level(key), "{key:?}");
        }
    }
    // The eye's height takes the finer rings away.
    assert!(fewest * 2 < most, "{fewest} of {most}");
}

/// The coarser tile stays where the finer ones would look the same: a plain,
/// however steep, and not a hill.
#[test]
fn a_plain_draws_coarse_under_the_focus_and_a_hill_does_not() {
    let mut heightfield = varied_tiles();
    let finest_near = |heightfield: &HeightfieldTiles, x: f64, z: f64| {
        heightfield
            .pick([x, 200.0, z], [0.0, -1.0, 0.0])
            .map(|(key, hit)| (key.ring, hit.point[1] - f64::from(varied(x, z))))
            .unwrap()
    };
    // On the steep plain: 0.8 up for each across.
    heightfield.set_focus(Some([-420.0, -140.0]));
    sample_varied(&mut heightfield);
    let (ring, error) = finest_near(&heightfield, -420.3, -140.2);
    assert!(ring == 2 && error.abs() < 0.001, "ring {ring}, {error}");
    // Among the hills.
    heightfield.set_focus(Some([90.0, -40.0]));
    sample_varied(&mut heightfield);
    assert_eq!(finest_near(&heightfield, 90.3, -40.2).0, 0);
    // The levels told to the renderer are the ones a pick used.
    let mut told: BTreeMap<TileKey, [u32; 4]> = BTreeMap::new();
    for (key, floors) in heightfield.take_changes().levelled {
        told.insert(key, floors);
    }
    for key in heightfield.drawn() {
        let floors = told.get(&key).copied().unwrap_or_default();
        assert_eq!(heightfield.level(key).floors, floors, "{key:?}");
    }
}

/// While a neighbour's finer tiles are still to come, a tile that draws its
/// own lies on the coarser surface along the edge between them.
#[test]
fn finer_tiles_meet_a_neighbour_still_waiting_for_its_own() {
    let mut heightfield = varied_tiles();
    let focus = [70.0, -20.0];
    heightfield.set_focus(Some(focus));
    let requests = heightfield.requests(0);
    let layout = heightfield.layout().clone();
    // Ring 0 lands a few at a time, as asked for, over whole coarser rings.
    let (finest, coarser): (Vec<_>, Vec<_>) = requests
        .into_iter()
        .partition(|request| request.key.ring == 0);
    let commit = |heightfield: &mut HeightfieldTiles, request: &HeightfieldRequest| {
        let cell = layout.rings[request.key.ring as usize].cell_size;
        let origin = layout.origin(request.key);
        let side = layout.height_side() as i64;
        let heights = (0..side * side)
            .map(|index| {
                let (i, j) = (index % side - 1, index / side - 1);
                varied(origin[0] + i as f64 * cell, origin[1] + j as f64 * cell)
            })
            .collect();
        let samples = TileSamples {
            heights,
            ..TileSamples::default()
        };
        assert!(heightfield.commit(request.key, request.revision, samples));
    };
    for request in &coarser {
        commit(&mut heightfield, request);
    }
    heightfield.page();
    let mut partly = 0;
    for batch in finest.chunks(6) {
        for request in batch {
            commit(&mut heightfield, request);
        }
        heightfield.page();
        let fine = heightfield.drawn().filter(|key| key.ring == 0).count();
        partly += usize::from(fine > 0 && !heightfield.settled());
        let crack = widest_crack(&heightfield);
        assert!(crack < 0.002, "{crack} with {fine} fine tiles");
    }
    assert!(partly > 3, "the fine ring came in at once");
}
