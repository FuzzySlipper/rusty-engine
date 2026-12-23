use svc_heightfield::{intersect, triangle_material};

use super::*;

/// The page of `key`, on its coarser tile `parent`.
fn page(
    layout: &HeightfieldLayout,
    key: TileKey,
    surface: &TileSurface,
    parent: Option<&TileSurface>,
) -> Option<TilePage> {
    page_tile(layout, key, &Arc::new(surface.clone()), parent)
}

/// A page's ground and water as triangles.
struct Meshed {
    ground: TileMesh,
    water: Option<TileWater>,
}

impl std::ops::Deref for Meshed {
    type Target = TileMesh;
    fn deref(&self) -> &TileMesh {
        &self.ground
    }
}

/// That page expanded to triangles.
fn mesh_tile(
    layout: &HeightfieldLayout,
    key: TileKey,
    surface: &TileSurface,
    parent: Option<&TileSurface>,
) -> Option<Meshed> {
    let page = page(layout, key, surface, parent)?;
    let mesh = Meshed {
        ground: svc_heightfield::mesh(&page.view(), layout.origin(key)).unwrap(),
        water: svc_heightfield::water_mesh(&page.view(), layout.origin(key)),
    };
    // The page's bounds hold everything it draws and morphs through.
    for axis in 0..3 {
        assert!(page.min[axis] <= mesh.min[axis] && page.max[axis] >= mesh.max[axis]);
    }
    assert_eq!(page.water.is_some(), mesh.water.is_some());
    if let (Some((min, max)), Some(water)) = (page.water, &mesh.water) {
        for axis in 0..3 {
            assert!(min[axis] <= water.min[axis] && max[axis] >= water.max[axis]);
        }
    }
    // Every material it draws with is one it says it may.
    let drawn: Vec<u32> = mesh.groups.iter().map(|group| group.0).collect();
    assert!(drawn.iter().all(|index| page.materials().contains(index)));
    Some(mesh)
}

fn ground(x: f64, z: f64) -> f32 {
    (10.0 * (x / 37.0).sin() + 7.0 * (z / 23.0).cos() + 0.01 * x) as f32
}

/// Two rings of 16-cell tiles: 2 m cells within 100 m, 8 m within 600 m.
fn two_rings() -> HeightfieldLayout {
    HeightfieldLayout::new(
        16,
        &[
            HeightfieldRingSpec {
                cell_size: 2.0,
                reach: 100.0,
            },
            HeightfieldRingSpec {
                cell_size: 8.0,
                reach: 600.0,
            },
        ],
    )
    .unwrap()
}

fn sample(
    layout: &HeightfieldLayout,
    key: TileKey,
    height: impl Fn(f64, f64) -> f32,
) -> TileSamples<'static> {
    let cell = layout.rings[key.ring as usize].cell_size;
    let origin = layout.origin(key);
    let side = layout.height_side() as i64;
    let heights = (0..side * side)
        .map(|index| {
            let (i, j) = (index % side - 1, index / side - 1);
            height(origin[0] + i as f64 * cell, origin[1] + j as f64 * cell)
        })
        .collect();
    TileSamples {
        heights,
        ..TileSamples::default()
    }
}

fn surface(layout: &HeightfieldLayout, key: TileKey) -> TileSurface {
    TileSurface::new(layout, key.ring as usize, sample(layout, key, ground))
}

#[test]
fn a_layout_nests_its_rings_and_refuses_what_cannot_morph() {
    let layout = two_rings();
    assert_eq!(layout.rings[0].tile_size, 32.0);
    assert_eq!(layout.rings[0].per_parent, 4);
    // 100 m in 128 m region tiles: one each side.
    assert_eq!(layout.rings[0].reach_tiles, 1);
    assert_eq!(layout.rings[0].morph, Some((64.0, 128.0)));
    assert_eq!(layout.rings[1].morph, None);
    let spec = |cell_size, reach| HeightfieldRingSpec { cell_size, reach };
    assert_eq!(
        HeightfieldLayout::new(16, &[spec(2.0, 100.0), spec(5.0, 600.0)]),
        Err(HeightfieldLayoutError::NotNested(1))
    );
    assert_eq!(
        HeightfieldLayout::new(16, &[spec(2.0, 400.0), spec(8.0, 300.0)]),
        Err(HeightfieldLayoutError::ReachTooShort(1))
    );
    assert_eq!(
        HeightfieldLayout::new(0, &[spec(2.0, 100.0)]),
        Err(HeightfieldLayoutError::TileCells)
    );
    assert_eq!(
        HeightfieldLayout::new(16, &[spec(2.0, f64::NAN)]),
        Err(HeightfieldLayoutError::Ring(0))
    );
    // A tile's ratio need only be whole; cells need not divide evenly.
    assert!(HeightfieldLayout::new(64, &[spec(31.25, 4000.0), spec(250.0, 40_000.0)]).is_ok());
}

/// Wherever the focus stands, a ring's region reaches at least its morph's
/// end from it, and the finer ring's region never reaches past the coarser
/// ring's morph start: tiles enter and leave fully morphed, and a finer
/// ring's edge meets its coarser ring unmorphed.
#[test]
fn every_focus_keeps_a_rings_edge_past_its_morph_and_inside_the_coarser_rings_whole_reach() {
    let spec = |cell_size, reach| HeightfieldRingSpec { cell_size, reach };
    let layout =
        HeightfieldLayout::new(16, &[spec(1.0, 40.0), spec(4.0, 300.0), spec(16.0, 3000.0)])
            .unwrap();
    for step in 0..400 {
        let focus = [step as f64 * 7.37 - 1400.0, step as f64 * -3.11 + 500.0];
        for ring in 0..layout.rings.len() {
            let region = layout.region(ring, focus);
            let size = layout.rings[ring].tile_size;
            let lo = region.min.map(|value| value as f64 * size);
            let hi = region.max.map(|value| (value + 1) as f64 * size);
            let nearest_edge = (0..2)
                .map(|axis| (focus[axis] - lo[axis]).min(hi[axis] - focus[axis]))
                .fold(f64::INFINITY, f64::min);
            let farthest_edge = (0..2)
                .map(|axis| (focus[axis] - lo[axis]).max(hi[axis] - focus[axis]))
                .fold(0.0, f64::max);
            if let Some((_, end)) = layout.rings[ring].morph {
                assert!(nearest_edge >= end - 1e-9, "ring {ring} at {focus:?}");
            }
            if let Some((start, _)) = layout.rings.get(ring + 1).and_then(|coarser| coarser.morph) {
                assert!(farthest_edge <= start + 1e-9, "ring {ring} at {focus:?}");
            }
            if let Some(coarser) = layout.rings.get(ring + 1) {
                let outer = layout.region(ring + 1, focus);
                let k = layout.rings[ring].per_parent;
                assert!(
                    outer.min[0] * k <= region.min[0] && region.max[0] < (outer.max[0] + 1) * k
                );
                assert_eq!(coarser.tile_size, size * k as f64);
            }
        }
    }
}

#[test]
fn neighbouring_tiles_share_their_edge_vertices_and_normals() {
    let layout = two_rings();
    let (left, right) = (
        TileKey {
            ring: 0,
            x: 3,
            z: -2,
        },
        TileKey {
            ring: 0,
            x: 4,
            z: -2,
        },
    );
    let mesh = |key| mesh_tile(&layout, key, &surface(&layout, key), None).unwrap();
    let (a, b) = (mesh(left), mesh(right));
    let side = layout.side();
    let at = |mesh: &TileMesh, key: TileKey, i: usize, j: usize| {
        let index = j * side + i;
        let origin = layout.origin(key);
        (
            [
                origin[0] + f64::from(mesh.positions[index * 3]),
                f64::from(mesh.positions[index * 3 + 1]),
                origin[1] + f64::from(mesh.positions[index * 3 + 2]),
            ],
            mesh.normals[index * 3..index * 3 + 3].to_vec(),
        )
    };
    for j in 0..side {
        assert_eq!(at(&a, left, side - 1, j), at(&b, right, 0, j));
    }
    assert_eq!(a.groups, vec![(0, 0, a.indices.len() as u32)]);
}

/// A fine tile's targets put every vertex on the coarser drawn surface, so
/// at its morph's end the fine ring's edge lies on the coarser ring's grid
/// lines exactly, between vertices as at them.
#[test]
fn targets_lie_on_the_coarser_surface_and_a_full_morph_meets_it_along_the_edge() {
    let layout = two_rings();
    let fine = TileKey {
        ring: 0,
        x: 7,
        z: -1,
    };
    let parent = layout.parent(fine).unwrap();
    assert_eq!(
        parent,
        TileKey {
            ring: 1,
            x: 1,
            z: -1
        }
    );
    let coarse = surface(&layout, parent);
    let at = layout.origin(parent);
    let mesh = mesh_tile(&layout, fine, &surface(&layout, fine), Some(&coarse)).unwrap();
    let morph = mesh.morph.as_ref().unwrap();
    let origin = layout.origin(fine);
    let side = layout.side();
    for index in 0..side * side {
        let vertex = index;
        let p = &mesh.positions[vertex * 3..vertex * 3 + 3];
        let (x, z) = (origin[0] + f64::from(p[0]), origin[1] + f64::from(p[2]));
        let (target, _) = coarse.surface(x - at[0], z - at[1]).unwrap();
        assert!((p[1] + morph[vertex * 3] - target).abs() < 1e-4);
    }
    // The fine tile's last column lies on the coarse tile's grid line x =
    // 32 m: along it, midway between fully morphed vertices, the fine edge
    // is the coarse surface.
    for j in 0..side - 1 {
        let morphed = |j: usize| {
            let vertex = j * side + side - 1;
            mesh.positions[vertex * 3 + 1] + morph[vertex * 3]
        };
        let z = origin[1] + (j as f64 + 0.5) * layout.rings[0].cell_size;
        let x = origin[0] + layout.rings[0].tile_size;
        let (coarse_height, _) = coarse.surface(x - at[0], z - at[1]).unwrap();
        assert!(((morphed(j) + morphed(j + 1)) / 2.0 - coarse_height).abs() < 1e-4);
    }
    assert!(
        mesh.max[1]
            >= mesh
                .positions
                .chunks(3)
                .map(|p| p[1])
                .fold(f32::MIN, f32::max)
    );
}

#[test]
fn holes_drop_their_cells_and_an_unsampled_tile_meshes_to_nothing() {
    let layout = two_rings();
    let key = TileKey {
        ring: 0,
        x: 0,
        z: 0,
    };
    let holed = sample(&layout, key, |x, _| {
        if x < 10.0 {
            f32::NAN
        } else {
            ground(x, 0.0)
        }
    });
    let mesh = mesh_tile(&layout, key, &TileSurface::new(&layout, 0, holed), None).unwrap();
    // x 0 to 8 m (five columns of vertices) are holes: 11 columns of 16 cells
    // remain, two triangles each.
    let skirts = mesh.indices.len() - 11 * 16 * 6;
    assert_eq!(skirts, (11 + 11 + 16) * 6);
    let empty = sample(&layout, key, |_, _| f32::NAN);
    assert!(mesh_tile(&layout, key, &TileSurface::new(&layout, 0, empty), None).is_none());
}

#[test]
fn materials_group_triangles_by_majority_and_samples_are_validated() {
    let layout = two_rings();
    let key = TileKey {
        ring: 0,
        x: 0,
        z: 0,
    };
    let side = layout.side();
    let mut samples = sample(&layout, key, |_, _| 0.0);
    // Water (2) where x > 16 m, ground (0) elsewhere.
    samples.materials = Some(
        (0..side * side)
            .map(|index| if index % side > 8 { 2 } else { 0 })
            .collect(),
    );
    samples.colors = Some(vec![[0.2, 0.5, 0.1, 1.0]; side * side]);
    assert_eq!(samples.validate(&layout), Ok(()));
    let mesh = mesh_tile(
        &layout,
        key,
        &TileSurface::new(&layout, 0, samples.clone()),
        None,
    )
    .unwrap();
    assert_eq!(
        mesh.groups.iter().map(|group| group.0).collect::<Vec<_>>(),
        [0, 2]
    );
    assert_eq!(
        mesh.colors.as_ref().unwrap().len(),
        mesh.positions.len() / 3 * 4
    );
    assert!(mesh.layer_weights.is_empty());
    assert_eq!(triangle_material([1, 3, 2]), 3);
    assert_eq!(triangle_material([1, 3, 3]), 3);
    // Colours tint layer weights: a tile may carry both.
    let mut both = samples.clone();
    let mut weights = vec![0.0; side * side * crate::MAX_TERRAIN_LAYERS];
    for vertex in weights.chunks_mut(crate::MAX_TERRAIN_LAYERS) {
        vertex[20] = 1.0;
    }
    both.layer_weights = Some(weights.into());
    assert_eq!(both.validate(&layout), Ok(()));
    let surface = TileSurface::new(&layout, 0, both);
    let mesh = mesh_tile(&layout, key, &surface, None).unwrap();
    let tile = page(&layout, key, &surface, None).unwrap();
    assert_eq!(tile.layer_palette(), [20]);
    // Skirt vertices carry their top vertex's weights as every other stream.
    assert_eq!(
        mesh.layer_weights.len(),
        mesh.positions.len() / 3 * crate::CHUNK_TERRAIN_LAYERS
    );
    assert_eq!(
        mesh.colors.as_ref().unwrap().len(),
        mesh.positions.len() / 3 * 4
    );
    assert!(mesh
        .layer_weights
        .chunks(crate::CHUNK_TERRAIN_LAYERS)
        .all(|weights| weights[0] == 255 && weights[1..].iter().all(|weight| *weight == 0)));
    let mut short_weights = samples.clone();
    short_weights.layer_weights =
        Some(vec![0.0; side * side * crate::MAX_TERRAIN_LAYERS - 1].into());
    assert!(matches!(
        short_weights.validate(&layout),
        Err(TileSamplesError::StreamCount { .. })
    ));
    let mut short = samples;
    short.heights.pop();
    assert!(matches!(
        short.validate(&layout),
        Err(TileSamplesError::HeightCount { .. })
    ));
}

#[test]
fn a_pick_meets_the_drawn_surface_with_its_morph_applied() {
    let layout = two_rings();
    let fine = TileKey {
        ring: 0,
        x: 0,
        z: 0,
    };
    let parent = layout.parent(fine).unwrap();
    let coarse = TileSurface::new(&layout, 1, sample(&layout, parent, |_, _| 5.0));
    let tile = page(
        &layout,
        fine,
        &TileSurface::new(&layout, 0, sample(&layout, fine, |_, _| 1.0)),
        Some(&coarse),
    )
    .unwrap();
    let down = [0.0, -1.0, 0.0];
    let hit = tile
        .view()
        .pick([10.3, 50.0, 7.9], down, |_, _| 0.0)
        .unwrap();
    assert!((hit.point[1] - 1.0).abs() < 1e-9 && (hit.distance - 49.0).abs() < 1e-9);
    assert!((hit.normal[1] - 1.0).abs() < 1e-9);
    let morphed = tile
        .view()
        .pick([10.3, 50.0, 7.9], down, |_, _| 0.5)
        .unwrap();
    assert!((morphed.point[1] - 3.0).abs() < 1e-6);
    // A slanting ray from outside the tile meets the surface inside it.
    let slant = tile
        .view()
        .pick([-20.0, 21.0, 10.0], [1.0, -1.0, 0.0], |_, _| 0.0)
        .unwrap();
    assert!((slant.point[0] - 0.0).abs() < 1e-9 && (slant.point[1] - 1.0).abs() < 1e-9);
    // Upward and outside rays miss.
    assert!(tile
        .view()
        .pick([10.0, -5.0, 10.0], [0.0, 1.0, 0.0], |_, _| 0.0)
        .is_none());
    assert!(tile
        .view()
        .pick([100.0, 50.0, 10.0], down, |_, _| 0.0)
        .is_none());
}

#[test]
fn a_pick_keeps_the_drawn_diagonal_when_a_morph_would_prefer_the_other() {
    let layout = two_rings();
    let rough = |x: f64, z: f64| (8.0 * (x * 0.7).sin() * (z * 0.5).cos()) as f32;
    let fine = TileKey {
        ring: 0,
        x: -3,
        z: -3,
    };
    let parent = layout.parent(fine).unwrap();
    let coarse = TileSurface::new(&layout, 1, sample(&layout, parent, rough));
    let surface = TileSurface::new(&layout, 0, sample(&layout, fine, rough));
    let tile = page(&layout, fine, &surface, Some(&coarse)).unwrap();
    let mesh = mesh_tile(&layout, fine, &surface, Some(&coarse)).unwrap();
    let morph = mesh.morph.as_ref().unwrap();
    let morphed = |index: u32| {
        let k = index as usize * 3;
        let p = &mesh.positions[k..k + 3];
        [f64::from(p[0]), f64::from(p[1] + morph[k]), f64::from(p[2])]
    };
    let down = [0.0, -1.0, 0.0];
    let mut flipped = 0;
    let cells = layout.tile_cells as usize;
    for j in 0..cells {
        for i in 0..cells {
            let corner = |di: usize, dj: usize| (j + dj) * (cells + 1) + i + di;
            let height = |at: usize| mesh.positions[at * 3 + 1];
            let target = |at: usize| height(at) + morph[at * 3];
            let [a, b, c, d] = [corner(0, 0), corner(1, 0), corner(0, 1), corner(1, 1)];
            let falls = |h: &dyn Fn(usize) -> f32| (h(a) - h(d)).abs() <= (h(b) - h(c)).abs();
            if falls(&height) != falls(&target) {
                flipped += 1;
            }
            let origin = [(i as f64 + 0.5) * 2.0, 100.0, (j as f64 + 0.5) * 2.0];
            // What the renderer draws: the mesh's own triangles, morphed.
            let drawn = mesh
                .indices
                .as_chunks::<3>()
                .0
                .iter()
                .filter_map(|t| intersect(origin, down, &t.map(morphed)))
                .min_by(|x, y| x.distance.total_cmp(&y.distance))
                .unwrap();
            let picked = tile.view().pick(origin, down, |_, _| 1.0).unwrap();
            assert!(
                (picked.point[1] - drawn.point[1]).abs() < 1e-5,
                "cell {i},{j}: picked {} drawn {}",
                picked.point[1],
                drawn.point[1]
            );
        }
    }
    assert!(
        flipped > 0,
        "no cell's preferred diagonal changes in the morph"
    );
}

/// `samples` with water at `level(x, z)` over each height sample.
fn with_water(
    layout: &HeightfieldLayout,
    key: TileKey,
    mut samples: TileSamples<'static>,
    level: impl Fn(f64, f64) -> f32,
) -> TileSamples<'static> {
    let water = sample(layout, key, level).heights;
    samples.water_heights = Some(water);
    samples
}

/// Each triangle's corners as grid places, from a tile's vertex positions.
fn grid_triangles(
    positions: &[f32],
    indices: &[u32],
    cell: f64,
) -> std::collections::BTreeSet<[(i64, i64); 3]> {
    let place = |vertex: u32| {
        let p = &positions[vertex as usize * 3..vertex as usize * 3 + 3];
        (
            (f64::from(p[0]) / cell).round() as i64,
            (f64::from(p[2]) / cell).round() as i64,
        )
    };
    indices
        .chunks(3)
        .map(|triangle| {
            let mut corners = [place(triangle[0]), place(triangle[1]), place(triangle[2])];
            corners.sort();
            corners
        })
        .collect()
}

#[test]
fn water_draws_only_cells_wet_at_every_corner_on_the_grounds_diagonals() {
    let layout = two_rings();
    let key = TileKey {
        ring: 0,
        x: 0,
        z: 0,
    };
    let side = layout.side();
    // Water at 5 m where x < 20 m: vertex columns 0 to 9 are wet, so the
    // nine cells between them in every row draw water and the cells
    // reaching column 10 do not.
    let mut samples = with_water(&layout, key, sample(&layout, key, ground), |x, _| {
        if x < 20.0 {
            5.0
        } else {
            f32::NAN
        }
    });
    samples.water_data = Some(
        (0..side * side)
            .map(|index| [(index % side) as f32, (index / side) as f32, 0.0, 1.0])
            .collect(),
    );
    assert_eq!(samples.validate(&layout), Ok(()));
    let surface = TileSurface::new(&layout, 0, samples.clone());
    let mesh = mesh_tile(&layout, key, &surface, None).unwrap();
    let water = mesh.water.as_ref().unwrap();
    assert_eq!(water.indices.len(), 9 * 16 * 6);
    assert_eq!(water.positions.len() / 3, 10 * 17);
    assert!(water.morph.is_none());
    // Every water triangle is a ground triangle: the same corners, so the
    // bed depth is linear where the ground is.
    let cell = layout.rings[0].cell_size;
    let ground_triangles = grid_triangles(&mesh.positions, &mesh.indices, cell);
    let water_triangles = grid_triangles(&water.positions, &water.indices, cell);
    assert!(water_triangles.is_subset(&ground_triangles));
    let data = water.data.as_ref().unwrap();
    for vertex in 0..water.positions.len() / 3 {
        let p = &water.positions[vertex * 3..vertex * 3 + 3];
        let (i, j) = (
            (f64::from(p[0]) / cell).round() as usize,
            (f64::from(p[2]) / cell).round() as usize,
        );
        assert_eq!(p[1], 5.0);
        assert_eq!(water.bed[vertex * 2], 5.0 - surface.ground().height(i, j));
        assert_eq!(water.bed[vertex * 2 + 1], 0.0);
        assert_eq!(data[vertex * 4..vertex * 4 + 2], [i as f32, j as f32]);
        assert_eq!(
            water.uvs[vertex * 2..vertex * 2 + 2],
            [p[0] + layout.origin(key)[0] as f32, p[2]]
        );
    }
    // The drawn water answers where its cells are, and not past them.
    assert_eq!(surface.water_surface(17.0, 3.0).map(|(h, _)| h), Some(5.0));
    assert_eq!(surface.water_surface(19.0, 3.0), None);
    // A dry tile, or one without water heights, meshes no water.
    let dry = with_water(&layout, key, sample(&layout, key, ground), |_, _| f32::NAN);
    assert!(
        mesh_tile(&layout, key, &TileSurface::new(&layout, 0, dry), None)
            .unwrap()
            .water
            .is_none()
    );
    // Lengths are checked, values are not.
    let mut short = samples.clone();
    short.water_heights.as_mut().unwrap().pop();
    assert!(matches!(
        short.validate(&layout),
        Err(TileSamplesError::WaterHeightCount { .. })
    ));
    let mut short_data = samples.clone();
    short_data.water_data.as_mut().unwrap().pop();
    assert!(matches!(
        short_data.validate(&layout),
        Err(TileSamplesError::StreamCount { .. })
    ));
    let mut infinite = samples;
    infinite.water_heights.as_mut().unwrap()[0] = f32::INFINITY;
    assert_eq!(infinite.validate(&layout), Ok(()));
}

#[test]
fn water_morphs_onto_the_coarser_water_and_its_bed_follows_both_surfaces() {
    let layout = two_rings();
    let fine = TileKey {
        ring: 0,
        x: 7,
        z: -1,
    };
    let parent = layout.parent(fine).unwrap();
    let level = |x: f64, z: f64| 12.0 + (0.002 * x + 0.003 * z) as f32;
    let fine_surface = TileSurface::new(
        &layout,
        0,
        with_water(&layout, fine, sample(&layout, fine, ground), level),
    );
    let at = layout.origin(parent);
    let origin = layout.origin(fine);
    let cell = layout.rings[0].cell_size;
    for coarse_wet in [true, false] {
        let coarse_samples = sample(&layout, parent, ground);
        let coarse = TileSurface::new(
            &layout,
            1,
            if coarse_wet {
                with_water(&layout, parent, coarse_samples, level)
            } else {
                coarse_samples
            },
        );
        let mesh = mesh_tile(&layout, fine, &fine_surface, Some(&coarse)).unwrap();
        let water = mesh.water.as_ref().unwrap();
        let morph = water.morph.as_ref().unwrap();
        for vertex in 0..water.positions.len() / 3 {
            let p = &water.positions[vertex * 3..vertex * 3 + 3];
            let (x, z) = (origin[0] + f64::from(p[0]), origin[1] + f64::from(p[2]));
            let (i, j) = (
                (f64::from(p[0]) / cell).round() as usize,
                (f64::from(p[2]) / cell).round() as usize,
            );
            let rise = morph[vertex * 3];
            let morphed = p[1] + rise;
            if coarse_wet {
                let (target, _) = coarse.water_surface(x - at[0], z - at[1]).unwrap();
                assert!((morphed - target).abs() < 1e-4);
            } else {
                // Without coarser water there, the water stays put.
                assert_eq!(rise, 0.0);
            }
            // The bed at the morph's end is the morphed water over the
            // coarser ground.
            let (ground_target, _) = coarse.surface(x - at[0], z - at[1]).unwrap();
            let bed = &water.bed[vertex * 2..vertex * 2 + 2];
            assert!((bed[0] - (p[1] - fine_surface.ground().height(i, j))).abs() < 1e-5);
            assert!((bed[0] + bed[1] - (morphed - ground_target)).abs() < 1e-4);
            assert!(water.min[1] <= p[1].min(morphed) && water.max[1] >= p[1].max(morphed));
        }
    }
}
