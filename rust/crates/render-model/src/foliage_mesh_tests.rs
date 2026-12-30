use super::*;
use crate::{
    MeshAttribute, MeshAttributeKind, MeshAttributeName, MeshBufferLayout, MeshIndexWidth,
    MeshProvenance,
};

const BARK: u16 = 0;
const LEAVES: u16 = 1;
const CARD: f32 = 0.4;

/// A trunk of `rings` rings of `sides` sides with a seam in its uvs, and a
/// leaf card at each of `spots`.
fn plant(sides: u32, rings: u32, spots: &[[f32; 3]]) -> MeshPayloadDescriptor {
    let (mut positions, mut normals, mut uvs) = (Vec::new(), Vec::new(), Vec::new());
    let mut indices: Vec<u32> = Vec::new();
    for ring in 0..rings {
        for side in 0..=sides {
            // The seam's two columns stand at one place.
            let angle = (side % sides) as f32 / sides as f32 * std::f32::consts::TAU;
            positions.extend([angle.cos() * 0.3, ring as f32 * 0.5, angle.sin() * 0.3]);
            normals.extend([angle.cos(), 0.0, angle.sin()]);
            uvs.extend([side as f32 / sides as f32, ring as f32]);
        }
    }
    let row = sides + 1;
    for ring in 0..rings - 1 {
        for side in 0..sides {
            let a = ring * row + side;
            indices.extend([a, a + row + 1, a + 1, a, a + row, a + row + 1]);
        }
    }
    let bark = indices.len() as u32;
    for spot in spots {
        let first = positions.len() as u32 / 3;
        for (u, v) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)] {
            positions.extend([
                spot[0] + (u - 0.5) * CARD,
                spot[1] + (v - 0.5) * CARD,
                spot[2],
            ]);
            normals.extend([0.0, 0.0, 1.0]);
            uvs.extend([u, v]);
        }
        indices.extend([0, 1, 2, 0, 2, 3].map(|corner| first + corner));
    }
    let attribute = |name, components| MeshAttribute {
        name,
        components,
        kind: MeshAttributeKind::F32,
    };
    MeshPayloadDescriptor {
        texture_space: None,
        distance_field: None,
        layout: MeshBufferLayout {
            vertex_count: positions.len() as u32 / 3,
            index_count: indices.len() as u32,
            index_width: MeshIndexWidth::U32,
            attributes: vec![
                attribute(MeshAttributeName::Position, 3),
                attribute(MeshAttributeName::Normal, 3),
                attribute(MeshAttributeName::Uv, 2),
            ],
        },
        groups: vec![
            MeshGroupDescriptor {
                material_slot: BARK,
                start: 0,
                count: bark,
            },
            MeshGroupDescriptor {
                material_slot: LEAVES,
                start: bark,
                count: indices.len() as u32 - bark,
            },
        ],
        bounds: MeshBoundsDescriptor {
            min: [-9.0; 3],
            max: [9.0; 3],
        },
        provenance: MeshProvenance::StaticAsset,
        layer_weights: None,
        layer_palette: Default::default(),
        billboard: false,
        vertex_occlusion: false,
        morph: None,
        product_data: None,
        water_bed: None,
        closed_solid: None,
        source: MeshPayloadSource::Inline {
            positions: positions.into(),
            normals: normals.into(),
            uvs: Some(uvs.into()),
            colors: None,
            indices: indices.into(),
        },
    }
}

type Corners = [[f32; 3]; 3];

fn triangles(mesh: &MeshPayloadDescriptor, slot: u16) -> Vec<Corners> {
    let MeshPayloadSource::Inline {
        positions, indices, ..
    } = &mesh.source
    else {
        unreachable!()
    };
    (mesh.groups.iter())
        .filter(|group| group.material_slot == slot)
        .flat_map(|group| {
            indices[group.start as usize..(group.start + group.count) as usize]
                .as_chunks::<3>()
                .0
        })
        .map(|triangle| {
            triangle.map(|vertex| std::array::from_fn(|axis| positions[vertex as usize * 3 + axis]))
        })
        .collect()
}

fn covered(triangles: &[Corners]) -> f64 {
    (triangles.iter())
        .map(|corners| {
            let normal = facing(*corners);
            0.5 * dot(normal, normal).sqrt()
        })
        .sum()
}

/// Sixteen cards close together, and one far off by itself.
fn crown() -> Vec<[f32; 3]> {
    let mut spots: Vec<[f32; 3]> = (0..16)
        .map(|spot| [2.1 + 0.05 * spot as f32, 2.4, 0.1])
        .collect();
    spots.push([-3.5, 2.4, 0.1]);
    spots
}

#[test]
fn fewer_leaf_cards_cover_what_all_did_and_a_lone_one_stays() {
    let mesh = plant(8, 5, &crown());
    let lighter = LighterFoliage {
        leaves: 0.25,
        branches: 1.0,
        cover: 0.0,
    };
    let light = lighter_foliage(&mesh, &[LEAVES], lighter).unwrap();
    assert_eq!(triangles(&light, BARK), triangles(&mesh, BARK));
    let (all, kept) = (triangles(&mesh, LEAVES), triangles(&light, LEAVES));
    assert!(
        kept.len() * 3 < all.len(),
        "{} of {} leaf triangles",
        kept.len(),
        all.len()
    );
    assert!((covered(&kept) / covered(&all) - 1.0).abs() < 0.01);
    let lone: Vec<_> = (kept.iter().flatten()).filter(|at| at[0] < -3.0).collect();
    assert_eq!(lone.len(), 6);
    assert!(
        lone.iter().all(|at| (at[0] + 3.5).abs() < CARD * 0.51),
        "at its own size"
    );
    assert!(light.bounds.min[0] > -4.0, "its bounds are its own");
    light.validate().expect("a mesh as any other");
}

#[test]
fn an_opaque_stand_in_shrinks_its_leaves_to_what_they_cover_in_one_group() {
    let mesh = plant(8, 5, &crown());
    let lighter = LighterFoliage {
        leaves: 0.25,
        branches: 1.0,
        cover: 0.5,
    };
    let caster = lighter_foliage(&mesh, &[LEAVES], lighter).unwrap();
    assert_eq!(caster.groups.len(), 1);
    assert_eq!(caster.groups[0].material_slot, BARK);
    let bark = covered(&triangles(&mesh, BARK));
    let leaves = covered(&triangles(&caster, BARK)) - bark;
    let all = covered(&triangles(&mesh, LEAVES));
    assert!((leaves / all - 0.5).abs() < 0.01, "{leaves} of {all}");
}

/// The trunk of a plant `rings` rings high, keeping `branches` of it.
fn lighter_trunk(rings: u32, branches: f32) -> (Vec<Corners>, Vec<Corners>) {
    let mesh = plant(8, rings, &[[2.0, 2.0, 0.0]]);
    let lighter = LighterFoliage {
        leaves: 1.0,
        branches,
        cover: 0.0,
    };
    let light = lighter_foliage(&mesh, &[LEAVES], lighter).unwrap();
    (triangles(&mesh, BARK), triangles(&light, BARK))
}

#[test]
fn a_trunk_loses_its_joints_and_keeps_its_girth() {
    // Its seven inner rings lie on its sides: they go without a trace, and
    // its sides stay, whatever is asked, for a tree as high as this shows
    // them.
    for branches in [0.125, 0.0] {
        let (whole, light) = lighter_trunk(9, branches);
        assert_eq!(light.len(), whole.len() / 8);
        assert!((covered(&light) / covered(&whole) - 1.0).abs() < 1e-3);
    }
}

#[test]
fn a_twig_loses_its_sides_and_stays_a_closed_tube() {
    // As thick as that trunk, on a plant fifty times as high.
    let (_, least) = lighter_trunk(401, 0.0);
    assert!((6..16).contains(&least.len()), "{} triangles", least.len());
    let heights = least.iter().flatten().map(|at| at[1]);
    let (low, high) = heights.fold((f32::MAX, f32::MIN), |(low, high), y| {
        (low.min(y), high.max(y))
    });
    assert_eq!((low, high), (0.0, 200.0));
    let mut edges: HashMap<_, i32> = HashMap::new();
    for corners in &least {
        for side in 0..3 {
            let place = |at: [f32; 3]| at.map(f32::to_bits);
            let (a, b) = (place(corners[side]), place(corners[(side + 1) % 3]));
            *edges.entry((a.min(b), a.max(b))).or_default() += 1;
        }
    }
    assert!(edges.values().all(|uses| *uses <= 2));
}

#[test]
fn a_crown_of_tiny_leaves_thins_to_its_share_and_covers_as_much() {
    // A thousand leaves a twentieth of a usual card wide in a crown two metres
    // across: cells of a leaf's width would each keep theirs.
    let spots: Vec<[f32; 3]> = (0..1000)
        .map(|at| [at % 10, at / 10 % 10, at / 100].map(|step| step as f32 * 0.2 + 8.0))
        .collect();
    let mut small = plant(3, 40, &spots);
    if let MeshPayloadSource::Inline { positions, .. } = &mut small.source {
        let mut points = positions.to_vec();
        let leaves = points.len() - spots.len() * 12;
        for (at, value) in points[leaves..].iter_mut().enumerate() {
            let middle = spots[at / 12][at % 3];
            *value = middle + (*value - middle) * 0.05;
        }
        *positions = points.into();
    }
    let light = LighterFoliage {
        leaves: 0.02,
        branches: 1.0,
        cover: 0.0,
    };
    let lighter = lighter_foliage(&small, &[LEAVES], light).expect("a lighter crown");
    let leaves = |mesh: &MeshPayloadDescriptor| {
        let group = (mesh.groups.iter())
            .find(|group| group.material_slot == LEAVES)
            .expect("leaves");
        let MeshPayloadSource::Inline {
            positions, indices, ..
        } = &mesh.source
        else {
            unreachable!()
        };
        let triangles = &indices[group.start as usize..(group.start + group.count) as usize];
        let at = |vertex: u32| std::array::from_fn(|axis| positions[vertex as usize * 3 + axis]);
        let triangles = triangles.as_chunks::<3>().0;
        (triangles.len(), area(triangles, &at))
    };
    let ((whole, covered), (kept, still)) = (leaves(&small), leaves(&lighter));
    assert!(kept < whole / 25, "{kept} of {whole} triangles");
    assert!((still / covered - 1.0).abs() < 0.1, "{still} of {covered}");
}

#[test]
fn pieces_of_wood_share_what_goes_cheapest_first() {
    // A straight trunk, whose joints go without a trace, beside twelve bent
    // twigs, which lose their shape with their first one.
    let mut mesh = plant(8, 40, &[[2.0, 2.0, 0.0]]);
    let MeshPayloadSource::Inline {
        positions,
        normals,
        uvs,
        indices,
        ..
    } = &mut mesh.source
    else {
        unreachable!()
    };
    let (trunk, wood) = (positions.len() / 3 - 4, mesh.groups[0].count as usize);
    let (mut points, mut turned) = (positions.to_vec(), normals.to_vec());
    let (mut tiles, whole) = (uvs.as_ref().unwrap().to_vec(), indices.to_vec());
    let mut corners = whole[..wood].to_vec();
    for twig in 1..=12 {
        let first = points.len() as u32 / 3;
        for vertex in 0..trunk {
            let [x, y, z] = std::array::from_fn(|axis| points[vertex * 3 + axis]);
            let bend = (y * 2.0).sin();
            points.extend([x + 3.0 * twig as f32 + bend, y, z]);
            turned.extend_from_within(vertex * 3..vertex * 3 + 3);
            tiles.extend_from_within(vertex * 2..vertex * 2 + 2);
        }
        corners.extend(whole[..wood].iter().map(|vertex| first + vertex));
    }
    let count = corners.len() as u32;
    corners.extend(&whole[wood..]);
    (mesh.groups[0].count, mesh.groups[1].start) = (count, count);
    mesh.layout.vertex_count = points.len() as u32 / 3;
    mesh.layout.index_count = corners.len() as u32;
    (*positions, *normals) = (points.into(), turned.into());
    (*uvs, *indices) = (Some(tiles.into()), corners.into());
    // No more than the trunk alone can spare.
    let light = LighterFoliage {
        leaves: 1.0,
        branches: 1.0 - 0.8 / 13.0,
        cover: 0.0,
    };
    let lighter = lighter_foliage(&mesh, &[LEAVES], light).unwrap();
    let left = triangles(&lighter, BARK);
    let trunk = (left.iter().flatten()).filter(|at| at[0] < 1.0).count() / 3;
    assert!(trunk <= wood / 3 / 5, "{trunk} of the trunk's {}", wood / 3);
    assert_eq!(left.len() - trunk, wood / 3 * 12, "the twigs are whole");
    let half = LighterFoliage {
        branches: 0.3,
        ..light
    };
    let alone = lighter_foliage(&mesh, &[LEAVES], half).unwrap();
    assert!(triangles(&alone, BARK).len() < left.len());
}
