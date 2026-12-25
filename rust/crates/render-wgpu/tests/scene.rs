//! Scene family fixtures (#8784): voxel scene chunks with voxel surface
//! materials, batched and culled static instances, and requested shadows. Same harness, tolerance and blessing as
//! `tests/screenshots.rs` (`RENDER_WGPU_BLESS=1` rewrites the references).

mod support;
#[path = "support/voxels.rs"]
mod voxels;

use std::collections::{BTreeMap, BTreeSet};

use engine_spatial::{
    MaterialVoxel, SurfaceMeshOptions, VoxelCollisionScene, VoxelEdit, VoxelEditService,
};
use render_model::RendererSettingsDescriptor;
use render_model::*;
use render_projection::VoxelRenderProjector;
use render_wgpu::RendererOptions;
use support::*;
use voxels::project;

const CHUNK_CELLS: u32 = 8;

/// An RGBA image of `width`×`height` filled by `pixel(x, y)`.
fn image(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
    (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .flat_map(|(x, y)| pixel(x, y))
        .collect()
}

fn voxel_material(
    slot: u16,
    color: [f32; 4],
    texture: Option<&TextureDescriptor>,
    mapping: Option<VoxelSurfaceMappingDescriptor>,
) -> RenderMaterialDescriptor {
    let mut descriptor = material(
        &format!("voxel-material/{slot}"),
        color,
        texture.map(|texture| texture.id.as_str()),
    );
    descriptor.roughness = 1.0;
    descriptor.voxel_surface = mapping.map(|mapping| VoxelSurfaceDescriptor {
        schema_version: 1,
        filter: TextureFilter::Nearest,
        wrap: match mapping {
            VoxelSurfaceMappingDescriptor::Repeat { .. } => TextureWrap::Repeat,
            VoxelSurfaceMappingDescriptor::Atlas { .. } => TextureWrap::Clamp,
        },
        alpha_mode: VoxelSurfaceAlphaModeDescriptor::Opaque,
        mapping,
    });
    descriptor
}

/// A floor of repeat-mapped stone, a wall of atlas-mapped brick and a flat
/// pillar, across several 8³ chunks.
fn voxel_room() -> VoxelCollisionScene {
    let mut voxels = Vec::new();
    for x in -6..6 {
        for z in -6..6 {
            voxels.push(MaterialVoxel {
                state: 0,
                address: [x, -1, z],
                material_slot: 1,
            });
        }
        for y in 0..4 {
            voxels.push(MaterialVoxel {
                state: 0,
                address: [x, y, -6],
                material_slot: 2,
            });
        }
    }
    for y in 0..3 {
        voxels.push(MaterialVoxel {
            state: 0,
            address: [2, y, -2],
            material_slot: 3,
        });
    }
    VoxelCollisionScene::from_material_voxels_with_mesh_options(
        1.0,
        CHUNK_CELLS,
        voxels,
        SurfaceMeshOptions::default(),
    )
    .expect("voxel room")
}

/// A page of the shadow atlas, 2048 texels square at four bytes.
const PAGE_BYTES: u64 = 2048 * 2048 * 4;

#[test]
fn voxel_scene_chunks_sample_repeat_and_atlas_surfaces_and_replace_only_changed_chunks() {
    let mut harness = Harness::new(RendererOptions::default());
    // Stone: an 8×8 two-tone checker, repeated every 2 cells from the origin.
    let stone = harness.resources.texture(
        "texture/stone",
        8,
        8,
        &checker(8, [150, 150, 140, 255], [90, 90, 85, 255]),
        TextureWrap::Repeat,
    );
    // Atlas: a blue left region and a brick right region with a magenta
    // one-texel padding that half-texel inset sampling never reaches.
    let atlas = harness.resources.texture(
        "texture/atlas",
        32,
        16,
        &image(32, 16, |x, y| {
            if x < 16 {
                [40, 60, 200, 255]
            } else if x == 16 || x == 31 || y == 0 || y == 15 {
                [255, 0, 255, 255]
            } else if y % 5 == 0 || (x + if (y / 5) % 2 == 0 { 0 } else { 3 }) % 7 == 0 {
                [70, 40, 30, 255]
            } else {
                [180, 90, 50, 255]
            }
        }),
        TextureWrap::Clamp,
    );
    let materials = BTreeMap::from([
        (
            1,
            voxel_material(
                1,
                [1.0; 4],
                Some(&stone),
                Some(VoxelSurfaceMappingDescriptor::Repeat {
                    texture: stone.id.clone(),
                    texture_version: stone.version,
                    texture_identity: stone.identity.clone().unwrap(),
                    tile_scale_cells: [2.0, 2.0],
                    tile_origin_cells: [0.0, 0.0],
                }),
            ),
        ),
        (
            2,
            voxel_material(
                2,
                [1.0; 4],
                Some(&atlas),
                Some(VoxelSurfaceMappingDescriptor::Atlas {
                    atlas: "sprite-sheet/voxel-atlas".to_owned(),
                    atlas_version: 1,
                    atlas_identity: "atlas-fixture".to_owned(),
                    texture: atlas.id.clone(),
                    texture_version: atlas.version,
                    texture_identity: atlas.identity.clone().unwrap(),
                    region: VoxelAtlasRegionDescriptor {
                        id: "brick".to_owned(),
                        content_min: [17, 1],
                        content_extent: [14, 14],
                        padding: VoxelAtlasPaddingDescriptor {
                            left: 1,
                            right: 1,
                            bottom: 1,
                            top: 1,
                        },
                        inset: "halfTexel".to_owned(),
                    },
                    tile_scale_cells: [2.0, 2.0],
                    tile_origin_cells: [0.0, 0.0],
                }),
            ),
        ),
        (3, voxel_material(3, [0.2, 0.7, 0.35, 1.0], None, None)),
    ]);
    let mut scene = voxel_room();
    let mut projector = VoxelRenderProjector::new();
    let mut ops = vec![
        RenderDiff::DefineTexture {
            texture: stone.clone(),
        },
        RenderDiff::DefineTexture {
            texture: atlas.clone(),
        },
    ];
    ops.extend(project(&mut projector, &scene, &materials));
    let chunks = ops
        .iter()
        .filter(|op| matches!(op, RenderDiff::ReplaceMeshPayload { .. }))
        .count();
    assert!(chunks > 2, "the room spans several chunks ({chunks})");
    harness.apply(ops);
    let view = camera([3.5, 3.0, 4.5], 30.0, -25.0);
    let (first, _) = harness.render(&view);
    assert!(first.draws > 0);

    // Clear the pillar's top cell: only its chunk is republished.
    VoxelEditService::apply(
        &mut scene,
        &[VoxelEdit::Clear {
            address: [2, 2, -2],
        }],
    )
    .expect("edit one cell");
    let delta = harness.apply(project(&mut projector, &scene, &materials));
    let replaced: Vec<usize> = delta
        .ops
        .iter()
        .filter_map(|op| match op {
            RenderDiff::ReplaceMeshPayload { payload, .. } => Some(payload.groups.len()),
            _ => None,
        })
        .collect();
    assert_eq!(replaced.len(), 1, "one chunk changed of {chunks}");
    let (edited, pixels) = harness.render(&view);
    assert_eq!(
        edited.parts_uploaded as usize, replaced[0],
        "only the replaced chunk's groups upload"
    );
    assert_screenshot("voxel-surfaces", &pixels);
}

#[test]
fn static_instances_batch_cull_and_keep_the_instance_list_while_nothing_changes() {
    let mut harness = Harness::new(RendererOptions::default());
    let crate_texture = harness.resources.texture(
        "texture/crate",
        4,
        4,
        &image(4, 4, |x, _| {
            [60 + 60 * x as u8, 120, 200 - 40 * x as u8, 255]
        }),
        TextureWrap::Clamp,
    );
    let mut ops = vec![
        RenderDiff::DefineTexture {
            texture: crate_texture,
        },
        RenderDiff::DefineMaterial {
            material: material("material/crate", [1.0; 4], Some("texture/crate")),
        },
        RenderDiff::DefineMaterial {
            material: material("material/floor", [0.35, 0.38, 0.35, 1.0], None),
        },
        static_mesh(
            "mesh/crate",
            box_mesh([-0.4, 0.0, -0.4], [0.4, 0.8, 0.4], |_| 0),
            "material/crate",
        ),
        static_mesh(
            "mesh/floor",
            box_mesh([-12.0, -0.1, -12.0], [12.0, 0.0, 12.0], |_| 0),
            "material/floor",
        ),
        instance(1, None, "mesh/floor", Transform::IDENTITY),
    ];
    let mut handle = 100;
    for x in -5..5 {
        for z in -5..5 {
            ops.push(instance(
                handle,
                None,
                "mesh/crate",
                transform(
                    [x as f32 * 2.0 + 1.0, 0.0, z as f32 * 2.0 + 1.0],
                    0.0,
                    [1.0; 3],
                ),
            ));
            handle += 1;
        }
    }
    // A mirrored crate: faces wind the other way and must still face out.
    ops.push(instance(
        handle,
        None,
        "mesh/crate",
        transform([0.0, 1.2, -3.0], 30.0, [-1.5, 1.5, 1.5]),
    ));
    harness.apply(ops);

    let view = camera([0.0, 3.0, 9.0], 0.0, -20.0);
    let (first, pixels) = harness.render(&view);
    // Floor, the crate batch and the mirrored crate; crates outside the
    // frustum are culled.
    assert_eq!(first.draws, 3);
    assert!(first.instances < 102, "culled to {}", first.instances);
    assert_screenshot("static-batching", &pixels);

    let (again, _) = harness.render(&view);
    assert_eq!(
        (again.parts_uploaded, again.instances_uploaded),
        (0, 0),
        "nothing changed: no row or instance upload"
    );

    // Moving one crate rewrites its row only; the drawn set is the same.
    harness.apply(vec![RenderDiff::Update {
        handle: RenderHandle::new(155),
        transform: Some(transform([1.0, 0.3, 1.0], 20.0, [1.0; 3])),
        material: None,
        visible: None,
        metadata: None,
    }]);
    let (moved, _) = harness.render(&view);
    // The drawn set is unchanged, so no instance ids upload (review of
    // fcdbeb388).
    assert_eq!(
        (moved.parts_uploaded, moved.draws, moved.instances_uploaded),
        (1, 3, 0)
    );

    // Turning away culls a different set.
    let (turned, _) = harness.render(&camera([0.0, 3.0, 9.0], 60.0, -20.0));
    assert!(turned.instances_uploaded > 0 && turned.instances != first.instances);
}

fn shadow_scene(harness: &mut Harness) {
    harness.apply(vec![
        RenderDiff::DefineMaterial {
            material: material("material/floor", [0.75, 0.75, 0.72, 1.0], None),
        },
        RenderDiff::DefineMaterial {
            material: material("material/crate", [0.7, 0.45, 0.3, 1.0], None),
        },
        static_mesh(
            "mesh/floor",
            box_mesh([-8.0, -0.1, -8.0], [8.0, 0.0, 8.0], |_| 0),
            "material/floor",
        ),
        static_mesh(
            "mesh/crate",
            box_mesh([-0.5, 0.0, -0.5], [0.5, 1.0, 0.5], |_| 0),
            "material/crate",
        ),
        instance(1, None, "mesh/floor", Transform::IDENTITY),
        instance(
            2,
            None,
            "mesh/crate",
            transform([-1.5, 0.0, -1.0], 20.0, [1.0; 3]),
        ),
        instance(
            3,
            None,
            "mesh/crate",
            transform([1.2, 0.0, 0.5], -15.0, [1.0, 1.6, 1.0]),
        ),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(10),
            parent: None,
            light: LightDescriptor::Directional {
                color: [1.0, 0.95, 0.85],
                intensity: 2.0,
                enabled: true,
                direction: [-0.9, -0.8, 0.6],
                range: None,
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(11),
            parent: None,
            light: LightDescriptor::Spot {
                color: [0.4, 0.6, 1.0],
                intensity: 30.0,
                enabled: true,
                position: [3.0, 4.0, 3.0],
                direction: [-0.6, -1.0, -0.6],
                range: Some(14.0),
                decay: 2.0,
                outer_angle_radians: 0.6,
                penumbra: 0.2,
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(12),
            parent: None,
            light: LightDescriptor::Point {
                color: [1.0, 0.55, 0.2],
                intensity: 8.0,
                enabled: true,
                position: [-0.2, 1.4, -2.6],
                range: Some(8.0),
                decay: 2.0,
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(13),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [1.0; 3],
                intensity: 0.4,
                enabled: true,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
                range: None,
            },
        },
    ]);
}

#[test]
fn requested_shadows_render_per_light_layers_only_when_the_scene_changes() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    shadow_scene(&mut harness);
    let view = camera([0.0, 4.5, 6.5], 0.0, -32.0);
    let (first, pixels) = harness.render(&view);
    // The directional light takes four cascades, the spot light one layer
    // and the point light six.
    assert_eq!(harness.renderer.table_counts().shadow_layers, 11);
    assert_eq!(first.shadow_layers, 11, "every layer rendered once");
    assert_screenshot("shadows", &pixels);

    let (again, _) = harness.render(&view);
    assert_eq!(again.shadow_layers, 0, "an unchanged scene reuses the maps");
    let (moved, _) = harness.render(&camera([0.5, 4.5, 6.5], 4.0, -32.0));
    assert!(
        (1..=4).contains(&moved.shadow_layers),
        "camera motion re-renders cascades only: {moved:?}"
    );

    // A new object casts at once, with no per-object setup. Only the layers
    // that see it render again, and the result is what a fresh renderer
    // draws.
    let crate_at = |at| {
        vec![instance(
            4,
            None,
            "mesh/crate",
            transform(at, 0.0, [1.0; 3]),
        )]
    };
    harness.apply(crate_at([0.0, 0.0, 2.0]));
    let (added, pixels) = harness.render(&view);
    assert!(
        0 < added.shadow_layers && added.shadow_layers < 8,
        "{added:?}"
    );
    let mut fresh = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    shadow_scene(&mut fresh);
    fresh.apply(crate_at([0.0, 0.0, 2.0]));
    assert_eq!(pixels, fresh.render(&view).1);

    // Moving it out of every light's view re-renders the layers it left.
    harness.apply(vec![RenderDiff::Update {
        handle: RenderHandle::new(4),
        transform: Some(transform([0.0, 0.0, 40.0], 0.0, [1.0; 3])),
        material: None,
        visible: None,
        metadata: None,
    }]);
    let (left, pixels) = harness.render(&view);
    assert_eq!(left.shadow_layers, added.shadow_layers, "{left:?}");
    let mut fresh = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    shadow_scene(&mut fresh);
    fresh.apply(crate_at([0.0, 0.0, 40.0]));
    assert_eq!(pixels, fresh.render(&view).1);
}

#[test]
fn a_light_changing_intensity_renders_no_shadow_layer() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    shadow_scene(&mut harness);
    let view = camera([0.0, 4.5, 6.5], 0.0, -32.0);
    harness.render(&view);
    let point = |intensity| LightDescriptor::Point {
        color: [1.0, 0.55, 0.2],
        intensity,
        enabled: true,
        position: [-0.2, 1.4, -2.6],
        range: Some(8.0),
        decay: 2.0,
        shadow_intent: LightShadowIntent::Requested,
        shadow: Default::default(),
    };
    // A flickering lamp.
    harness.apply(vec![RenderDiff::UpdateLight {
        handle: RenderHandle::new(12),
        light: point(5.0),
    }]);
    let (dimmed, _) = harness.render(&view);
    assert_eq!((dimmed.shadow_layers, dimmed.shadow_draws), (0, 0));
    // Moving it re-renders its six faces only.
    let mut moved = point(5.0);
    if let LightDescriptor::Point { position, .. } = &mut moved {
        *position = [0.2, 1.4, -2.6];
    }
    harness.apply(vec![RenderDiff::UpdateLight {
        handle: RenderHandle::new(12),
        light: moved,
    }]);
    assert_eq!(harness.render(&view).0.shadow_layers, 6);
    // A turning sun re-renders its four cascades only.
    harness.apply(vec![RenderDiff::UpdateLight {
        handle: RenderHandle::new(10),
        light: LightDescriptor::Directional {
            color: [1.0, 0.95, 0.85],
            intensity: 2.0,
            enabled: true,
            direction: [-0.85, -0.85, 0.6],
            range: None,
            shadow_intent: LightShadowIntent::Requested,
            shadow: Default::default(),
        },
    }]);
    assert_eq!(harness.render(&view).0.shadow_layers, 4);
}

#[test]
fn a_light_with_a_range_draws_only_the_casters_it_reaches() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    let mut ops = vec![
        RenderDiff::DefineMaterial {
            material: material("material/crate", [0.7, 0.45, 0.3, 1.0], None),
        },
        static_mesh(
            "mesh/crate",
            box_mesh([-0.5, 0.0, -0.5], [0.5, 1.0, 0.5], |_| 0),
            "material/crate",
        ),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(100),
            parent: None,
            light: LightDescriptor::Point {
                color: [1.0; 3],
                intensity: 8.0,
                enabled: true,
                position: [0.0, 0.5, 0.0],
                range: Some(3.0),
                decay: 2.0,
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        },
    ];
    // One crate beside the light, on its +X side; a row of twenty beyond
    // its range.
    ops.push(instance(
        1,
        None,
        "mesh/crate",
        transform([1.5, 0.0, 0.0], 0.0, [1.0; 3]),
    ));
    for index in 0..20 {
        let x = 5.0 + index as f32;
        ops.push(instance(
            2 + index,
            None,
            "mesh/crate",
            transform([x, 0.0, 0.0], 0.0, [1.0; 3]),
        ));
    }
    harness.apply(ops);
    let (stats, _) = harness.render(&camera([0.0, 3.0, 6.0], 0.0, -25.0));
    assert_eq!(stats.shadow_layers, 6);
    // The near crate reaches the +X face (and no face sees the far row);
    // its bounds may touch the faces beside it, never the -X face.
    assert!(
        (1..=5).contains(&stats.shadow_casters),
        "{} casters",
        stats.shadow_casters
    );
}

#[test]
fn shadow_requests_are_ignored_unless_the_host_enables_shadows() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    shadow_scene(&mut harness);
    let (stats, _) = harness.render(&camera([0.0, 4.5, 6.5], 0.0, -32.0));
    assert_eq!(
        (
            stats.shadow_draws,
            harness.renderer.table_counts().shadow_layers
        ),
        (0, 0)
    );
}

/// Give an inline payload one RGBA colour per vertex.
/// `payload` with terrain layer weights: four per vertex from `weights`,
/// for the first four layers of `palette` (layers 0 to 3 when empty).
fn with_layer_weights(
    mut payload: MeshPayloadDescriptor,
    weights: impl Fn([f32; 3]) -> [f32; 4],
    palette: &[u8],
) -> MeshPayloadDescriptor {
    let MeshPayloadSource::Inline { positions, .. } = &payload.source else {
        unreachable!("fixture payloads are inline")
    };
    let stream: Vec<u8> = positions
        .as_chunks::<3>()
        .0
        .iter()
        .flat_map(|p| {
            let mut row = [0u8; LAYER_WEIGHTS_PER_VERTEX];
            for (slot, weight) in weights([p[0], p[1], p[2]]).into_iter().enumerate() {
                row[slot] = (weight.clamp(0.0, 1.0) * 255.0).round() as u8;
            }
            row
        })
        .collect();
    payload.layer_weights = Some(stream.into());
    payload.layer_palette = palette.to_vec();
    payload
}

fn with_colors(
    mut payload: MeshPayloadDescriptor,
    color: impl Fn([f32; 3]) -> [f32; 4],
) -> MeshPayloadDescriptor {
    let MeshPayloadSource::Inline {
        positions, colors, ..
    } = &mut payload.source
    else {
        unreachable!("fixture payloads are inline")
    };
    *colors = Some(
        positions
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| color([p[0], p[1], p[2]]))
            .collect(),
    );
    payload.layout.attributes.push(MeshAttribute {
        name: MeshAttributeName::Color,
        components: 4,
        kind: MeshAttributeKind::F32,
    });
    payload
}

/// A strip of ground seen from its side, its colour changing along it far
/// faster than the pixels do: each pixel an edge goes through takes a colour
/// from within the triangle that covers a part of it (#12720).
#[test]
fn a_strip_seen_from_its_side_keeps_within_its_colours() {
    const DARK: f32 = 0.05;
    const LIGHT: f32 = 0.2;
    const ROWS: u32 = 60;
    let (mut positions, mut indices) = (Vec::new(), Vec::new());
    for row in 0..=ROWS {
        let z = -2.0 - 0.5 * row as f32;
        // Ridges, so that edges lie before what is behind them.
        let y = if row % 4 < 2 { 0.0 } else { 0.03 };
        positions.extend([-9.0, y, z, 9.0, y, z]);
        if row < ROWS {
            let at = row * 2;
            indices.extend([at, at + 1, at + 3, at, at + 3, at + 2]);
        }
    }
    let normals = [0.0, 1.0, 0.0].repeat(positions.len() / 3);
    let strip = with_colors(plain_payload(positions, normals, indices), |p| {
        let row = ((-2.0 - p[2]) / 0.5).round() as u32;
        let shade = if row.is_multiple_of(2) { DARK } else { LIGHT };
        [shade, shade, shade, 1.0]
    });
    let mut unlit = material("material/strip", [1.0; 4], None);
    unlit.unlit = true;
    unlit.double_sided = true;
    let mut harness = Harness::new(RendererOptions::default());
    harness.apply(vec![
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [0.0, 0.0, 0.0, 1.0],
        }),
        RenderDiff::DefineMaterial { material: unlit },
        static_mesh("mesh/strip", strip, "material/strip"),
        instance(1, None, "mesh/strip", Transform::IDENTITY),
    ]);
    let brightest = |harness: &mut Harness, height: f64, pitch: f64| {
        let frame = harness.render(&camera([0.0, height, 0.0], 3.0, pitch)).1;
        (frame.as_chunks::<4>().0.iter())
            .map(|pixel| pixel[0])
            .max()
            .unwrap()
    };
    let from_above = brightest(&mut harness, 3.0, -45.0);
    let from_its_side = brightest(&mut harness, 0.08, 0.0);
    assert!(from_above > 40, "the strip is seen: {from_above}");
    assert!(
        from_its_side <= from_above + 2,
        "no pixel is lighter than the strip's lightest: {from_its_side} against {from_above}"
    );
}

#[test]
fn vertex_colours_multiply_the_material_of_static_meshes_and_payloads() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let flat = material("material/flat", [1.0; 4], None);
    let panel = |x0: f32| box_mesh([x0, -0.8, -3.0], [x0 + 1.0, 0.8, -2.9], |_| 0);
    // Red to the left of the panel's centre, blue to the right.
    let colored = with_colors(panel(-1.2), |p| {
        if p[0] < -0.7 {
            [1.0, 0.0, 0.0, 1.0]
        } else {
            [0.0, 0.0, 1.0, 1.0]
        }
    });
    harness.apply(vec![
        RenderDiff::DefineMaterial { material: flat },
        static_mesh("mesh/colored", colored, "material/flat"),
        instance(1, None, "mesh/colored", Transform::IDENTITY),
        RenderDiff::DefineMaterial {
            material: voxel_material(0, [1.0; 4], None, None),
        },
        group(2, None, Transform::IDENTITY),
        // Ambient π: a lit surface shows exactly its base colour.
        RenderDiff::CreateLight {
            handle: RenderHandle::new(4),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [1.0; 3],
                intensity: std::f32::consts::PI,
                enabled: true,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
                range: None,
            },
        },
    ]);
    // An uploaded payload's do as well.
    let payload = with_colors(panel(0.2), |_| [1.0, 0.0, 0.0, 1.0]);
    let mut node = RenderNode::new(Geometry::Cube);
    node.material = Material {
        color: [1.0; 4],
        wireframe: false,
    };
    harness.apply(vec![
        RenderDiff::Create {
            handle: RenderHandle::new(3),
            parent: None,
            node,
        },
        RenderDiff::ReplaceMeshPayload {
            handle: RenderHandle::new(3),
            payload,
        },
    ]);
    let (_, pixels) = harness.render(&camera([0.0, 0.0, 0.0], 0.0, 0.0));
    let pixel = |x: u32, y: u32| {
        let at = ((y * WIDTH + x) * 4) as usize;
        [pixels[at], pixels[at + 1], pixels[at + 2]]
    };
    let project = |x: f32| {
        (WIDTH as f32 * 0.5 + x / 2.9 * (HEIGHT as f32 * 0.5) / (30f32.to_radians().tan())) as u32
    };
    // Colours interpolate across the face: sample near each edge.
    let (red, blue, payload) = (
        pixel(project(-1.15), HEIGHT / 2),
        pixel(project(-0.25), HEIGHT / 2),
        pixel(project(0.7), HEIGHT / 2),
    );
    assert!(
        red[0] > 200 && red[2] < 100 && red[1] < 20,
        "left edge is red: {red:?}"
    );
    assert!(
        blue[2] > 200 && blue[0] < 100 && blue[1] < 20,
        "right edge is blue: {blue:?}"
    );
    assert!(
        payload[0] > 200 && payload[1] < 20 && payload[2] < 20,
        "the payload is red: {payload:?}"
    );
}

/// A terrain layer material of six flat colours, one per layer, and the
/// operations defining it as `id`, in a world of ambient π where a surface
/// shows exactly its texture.
fn six_layers(harness: &mut Harness, id: &str, colors: [[u8; 4]; 6]) -> Vec<RenderDiff> {
    layered_material(harness, id, &colors, |_| 4)
}

/// A terrain layer material of a plain texture per colour, layer `index`'s
/// `side(index)` texels square.
fn layered_material(
    harness: &mut Harness,
    id: &str,
    colors: &[[u8; 4]],
    side: impl Fn(usize) -> u32,
) -> Vec<RenderDiff> {
    let mut ops = Vec::new();
    let mut surfaces = Vec::new();
    for (index, color) in colors.iter().enumerate() {
        let side = side(index);
        let texture = harness.resources.texture(
            &format!("texture/{id}-{index}"),
            side,
            side,
            &image(side, side, |_, _| *color),
            TextureWrap::Repeat,
        );
        let mapping = VoxelSurfaceMappingDescriptor::Repeat {
            texture: texture.id.clone(),
            texture_version: texture.version,
            texture_identity: texture.identity.clone().unwrap(),
            tile_scale_cells: [1.0, 1.0],
            tile_origin_cells: [0.0, 0.0],
        };
        surfaces.push(voxel_material(0, [1.0; 4], Some(&texture), Some(mapping)));
        ops.push(RenderDiff::DefineTexture { texture });
    }
    let mut ground = surfaces.remove(0);
    ground.id = id.to_owned();
    ground.terrain_layers = Some(MaterialTerrainLayersDescriptor {
        layers: surfaces
            .into_iter()
            .map(|layer| MaterialTerrainLayerDescriptor {
                voxel_surface: layer.voxel_surface.unwrap(),
                normal_map: None,
                color: None,
                roughness: None,
            })
            .collect(),
        contrast: 1.0,
    });
    ops.push(RenderDiff::DefineMaterial { material: ground });
    ops
}

const SIX: [[u8; 4]; 6] = [
    [220, 40, 40, 255],
    [40, 220, 40, 255],
    [40, 40, 220, 255],
    [220, 220, 40, 255],
    [40, 220, 220, 255],
    [220, 40, 220, 255],
];

/// A panel from `left` to `right` metres across at 2.9 m, its weights moving
/// from all of the first toward all of the second, on `palette`.
fn palette_panel(left: f32, right: f32, palette: &[u8]) -> MeshPayloadDescriptor {
    with_layer_weights(
        box_mesh([left, -0.8, -3.0], [right, 0.8, -2.9], |_| 0),
        |p| {
            let along = (p[0] - left) / (right - left);
            [1.0 - along, along, 0.0, 0.0]
        },
        palette,
    )
}

fn ambient_pi() -> RenderDiff {
    RenderDiff::CreateLight {
        handle: RenderHandle::new(40),
        parent: None,
        light: LightDescriptor::Ambient {
            color: [1.0; 3],
            intensity: std::f32::consts::PI,
            enabled: true,
            shadow_intent: LightShadowIntent::Disabled,
            shadow: Default::default(),
            range: None,
        },
    }
}

/// The middle row's pixel `x` metres across at the panels' distance.
fn panel_pixel(pixels: &[u8], x: f32) -> [u8; 3] {
    let column =
        (WIDTH as f32 * 0.5 + x / 2.9 * (HEIGHT as f32 * 0.5) / 30f32.to_radians().tan()) as u32;
    let at = ((HEIGHT / 2 * WIDTH + column) * 4) as usize;
    [pixels[at], pixels[at + 1], pixels[at + 2]]
}

fn near(a: [u8; 3], b: [u8; 4], what: &str) {
    for channel in 0..3 {
        assert!(
            a[channel].abs_diff(b[channel]) <= 14,
            "{what}: {a:?} against {b:?}"
        );
    }
}

/// Two adjacent product meshes on different palettes of one material each
/// draw their own layers, and match along the shared edge, where both weigh
/// the same layer; a mesh with no palette draws layers 0 to 15.
#[test]
fn product_meshes_draw_the_palettes_they_name_and_match_where_their_weights_agree() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let mut ops = six_layers(&mut harness, "material/ground", SIX);
    ops.extend([
        ambient_pi(),
        static_mesh(
            "mesh/left",
            palette_panel(-1.0, 0.0, &[1, 4]),
            "material/ground",
        ),
        static_mesh(
            "mesh/right",
            palette_panel(0.0, 1.0, &[4, 5]),
            "material/ground",
        ),
        instance(1, None, "mesh/left", Transform::IDENTITY),
        instance(2, None, "mesh/right", Transform::IDENTITY),
    ]);
    harness.apply(ops);
    let (stats, pixels) = harness.render(&camera([0.0, 0.0, 0.0], 0.0, 0.0));
    assert_eq!(
        (stats.draws, stats.draw_calls),
        (2, 1),
        "layered meshes share buffers, their weights' too (`arena.rs`)"
    );
    near(
        panel_pixel(&pixels, -0.98),
        SIX[1],
        "the left mesh's first layer",
    );
    near(
        panel_pixel(&pixels, 0.98),
        SIX[5],
        "the right mesh's last layer",
    );
    let (edge_left, edge_right) = (panel_pixel(&pixels, -0.01), panel_pixel(&pixels, 0.01));
    near(edge_left, SIX[4], "left of the shared edge");
    near(edge_right, SIX[4], "right of the shared edge");

    // No palette: the same weights are layers 0 and 1.
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let mut ops = six_layers(&mut harness, "material/ground", SIX);
    ops.extend([
        ambient_pi(),
        static_mesh(
            "mesh/plain",
            palette_panel(-1.0, 1.0, &[]),
            "material/ground",
        ),
        instance(1, None, "mesh/plain", Transform::IDENTITY),
    ]);
    harness.apply(ops);
    let (_, pixels) = harness.render(&camera([0.0, 0.0, 0.0], 0.0, 0.0));
    near(panel_pixel(&pixels, -0.98), SIX[0], "layer 0");
    near(panel_pixel(&pixels, 0.98), SIX[1], "layer 1");
}

/// A palette follows the material: redefining it redraws the mesh with the
/// new layers, and an instance overriding its slot with another terrain
/// layer material draws that material by the same palette.
#[test]
fn a_mesh_palette_follows_its_material_and_an_override() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let mut ops = six_layers(&mut harness, "material/ground", SIX);
    ops.extend([
        ambient_pi(),
        static_mesh(
            "mesh/panel",
            palette_panel(-1.0, 1.0, &[3, 5]),
            "material/ground",
        ),
        instance(1, None, "mesh/panel", Transform::IDENTITY),
    ]);
    harness.apply(ops);
    let (_, pixels) = harness.render(&camera([0.0, 0.0, 0.0], 0.0, 0.0));
    near(panel_pixel(&pixels, -0.98), SIX[3], "layer 3 before");

    let mut changed = SIX;
    changed[3] = [120, 120, 120, 255];
    let ops = six_layers(&mut harness, "material/ground", changed);
    harness.apply(ops);
    let (_, pixels) = harness.render(&camera([0.0, 0.0, 0.0], 0.0, 0.0));
    near(panel_pixel(&pixels, -0.98), changed[3], "layer 3 redefined");

    let mut other = SIX;
    other.reverse();
    let mut ops = six_layers(&mut harness, "material/other", other);
    let RenderDiff::CreateStaticMeshInstance { mut instance, .. } =
        instance(2, None, "mesh/panel", Transform::IDENTITY)
    else {
        unreachable!("an instance");
    };
    instance.material_overrides = vec![MeshMaterialSlot {
        slot: 0,
        material: "material/other".to_owned(),
    }];
    ops.extend([
        RenderDiff::Destroy {
            handle: RenderHandle::new(1),
        },
        RenderDiff::CreateStaticMeshInstance {
            handle: RenderHandle::new(2),
            parent: None,
            instance,
        },
    ]);
    harness.apply(ops);
    let (_, pixels) = harness.render(&camera([0.0, 0.0, 0.0], 0.0, 0.0));
    near(
        panel_pixel(&pixels, -0.98),
        other[3],
        "the override's layer 3",
    );
    near(
        panel_pixel(&pixels, 0.98),
        other[5],
        "the override's layer 5",
    );
}

/// A material of 32 layers, their textures of two sizes: a mesh naming
/// layers 20 and 31 draws them, each at its own colour though the arrays
/// hold them at the larger size; one naming a layer a six-layer material
/// lacks draws that material's layer 0 there.
#[test]
fn a_mesh_draws_the_highest_of_thirty_two_layers_and_a_missing_layer_as_layer_0() {
    let colors: Vec<[u8; 4]> = (0..MAX_TERRAIN_LAYERS as u32)
        .map(|layer| [layer * 8, 250 - layer * 7, (layer * 37) % 200 + 20, 255].map(|c| c as u8))
        .collect();
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let mut ops = layered_material(&mut harness, "material/ground", &colors, |layer| {
        if layer % 2 == 0 {
            4
        } else {
            16
        }
    });
    let mut six = SIX;
    six[0] = [200, 200, 200, 255];
    ops.extend(six_layers(&mut harness, "material/six", six));
    ops.extend([
        ambient_pi(),
        static_mesh(
            "mesh/high",
            palette_panel(-1.0, 0.0, &[20, 31]),
            "material/ground",
        ),
        static_mesh(
            "mesh/missing",
            palette_panel(0.0, 1.0, &[1, 31]),
            "material/six",
        ),
        instance(1, None, "mesh/high", Transform::IDENTITY),
        instance(2, None, "mesh/missing", Transform::IDENTITY),
    ]);
    harness.apply(ops);
    let (_, pixels) = harness.render(&camera([0.0, 0.0, 0.0], 0.0, 0.0));
    near(panel_pixel(&pixels, -0.98), colors[20], "layer 20");
    near(panel_pixel(&pixels, -0.02), colors[31], "layer 31");
    near(
        panel_pixel(&pixels, 0.02),
        six[1],
        "the six-layer mesh's layer 1",
    );
    near(
        panel_pixel(&pixels, 0.98),
        six[0],
        "a missing layer as layer 0",
    );
}

#[test]
fn static_mesh_layer_weights_blend_a_terrain_layer_material_across_the_mesh() {
    const SAND: [u8; 4] = [230, 200, 80, 255];
    const ROCK: [u8; 4] = [70, 80, 110, 255];
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let mut plain = |id: &str, color: [u8; 4]| {
        harness
            .resources
            .texture(id, 4, 4, &image(4, 4, |_, _| color), TextureWrap::Repeat)
    };
    let (sand, rock) = (plain("texture/sand", SAND), plain("texture/rock", ROCK));
    let repeat = |texture: &TextureDescriptor| VoxelSurfaceMappingDescriptor::Repeat {
        texture: texture.id.clone(),
        texture_version: texture.version,
        texture_identity: texture.identity.clone().unwrap(),
        tile_scale_cells: [1.0, 1.0],
        tile_origin_cells: [0.0, 0.0],
    };
    let rock_layer = voxel_material(0, [1.0; 4], Some(&rock), Some(repeat(&rock)));
    let mut ground = voxel_material(0, [1.0; 4], Some(&sand), Some(repeat(&sand)));
    ground.id = "material/ground".to_owned();
    ground.terrain_layers = Some(MaterialTerrainLayersDescriptor {
        layers: vec![MaterialTerrainLayerDescriptor {
            voxel_surface: rock_layer.voxel_surface.unwrap(),
            normal_map: None,
            color: None,
            roughness: None,
        }],
        contrast: 1.0,
    });
    // All sand at the panel's left edge, all rock at its right.
    let panel = with_layer_weights(
        box_mesh([-1.0, -0.8, -3.0], [1.0, 0.8, -2.9], |_| 0),
        |p| {
            let rock = (p[0] + 1.0) / 2.0;
            [1.0 - rock, rock, 0.0, 0.0]
        },
        &[],
    );
    harness.apply(vec![
        RenderDiff::DefineTexture { texture: sand },
        RenderDiff::DefineTexture { texture: rock },
        RenderDiff::DefineMaterial { material: ground },
        static_mesh("mesh/ground", panel, "material/ground"),
        instance(1, None, "mesh/ground", Transform::IDENTITY),
        // Ambient π: the surface shows exactly its texture.
        RenderDiff::CreateLight {
            handle: RenderHandle::new(4),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [1.0; 3],
                intensity: std::f32::consts::PI,
                enabled: true,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
                range: None,
            },
        },
    ]);
    let (_, pixels) = harness.render(&camera([0.0, 0.0, 0.0], 0.0, 0.0));
    let project = |x: f32| {
        (WIDTH as f32 * 0.5 + x / 2.9 * (HEIGHT as f32 * 0.5) / (30f32.to_radians().tan())) as u32
    };
    // How far a pixel of the middle row is from sand toward rock.
    let toward_rock = |x: f32| {
        let at = ((HEIGHT / 2 * WIDTH + project(x)) * 4) as usize;
        let (along, length) = (0..3).fold((0.0, 0.0), |(along, length), c| {
            let span = f32::from(ROCK[c]) - f32::from(SAND[c]);
            (
                along + (f32::from(pixels[at + c]) - f32::from(SAND[c])) * span,
                length + span * span,
            )
        });
        along / length
    };
    let (left, middle, right) = (toward_rock(-0.9), toward_rock(0.0), toward_rock(0.9));
    assert!(left < 0.15, "the left edge is sand: {left}");
    assert!(right > 0.85, "the right edge is rock: {right}");
    assert!(
        (0.3..0.7).contains(&middle),
        "the middle blends the two: {middle}"
    );
}

#[test]
fn materials_share_a_pipeline_per_feature_set_made_before_a_part_draws_with_it() {
    let mut harness = Harness::new(RendererOptions::default());
    let masked = |id: &str, color| RenderMaterialDescriptor {
        alpha_mode: MaterialAlphaModeDescriptor::Mask { cutoff: 0.5 },
        ..material(id, color, None)
    };
    let mut ops = vec![
        RenderDiff::DefineMaterial {
            material: material("material/red", [0.8, 0.2, 0.2, 1.0], None),
        },
        RenderDiff::DefineMaterial {
            material: material("material/green", [0.2, 0.8, 0.2, 1.0], None),
        },
        RenderDiff::DefineMaterial {
            material: masked("material/blue", [0.2, 0.2, 0.8, 1.0]),
        },
    ];
    for (handle, (asset, material)) in [
        ("mesh/red", "material/red"),
        ("mesh/blue", "material/blue"),
        ("mesh/green", "material/green"),
    ]
    .into_iter()
    .enumerate()
    {
        ops.push(static_mesh(
            asset,
            box_mesh([-0.4, 0.0, -0.4], [0.4, 0.8, 0.4], |_| 0),
            material,
        ));
        let x = handle as f32 * 1.2 - 1.2;
        ops.push(instance(
            handle as u64 + 1,
            None,
            asset,
            transform([x, 0.0, 0.0], 0.0, [1.0; 3]),
        ));
    }
    harness.apply(ops);
    let view = camera([0.0, 1.5, 4.0], 0.0, -15.0);

    // Red and green compile no features and share one pipeline; blue's alpha
    // mask is a second. Nobody named the target (`SceneDriver` does), so
    // both are made as it first draws, each for mirrored parts too.
    let (first, _) = harness.render(&view);
    assert_eq!(
        (first.draws, first.pipeline_binds, first.pipelines_created),
        (3, 2, 4)
    );

    // Another masked material reuses blue's pipeline; a voxel surface is a
    // new feature set, compiled as its part is applied rather than when
    // drawn.
    harness.apply(vec![
        RenderDiff::DefineMaterial {
            material: masked("material/yellow", [0.8, 0.8, 0.2, 1.0]),
        },
        RenderDiff::DefineMaterial {
            material: voxel_material(
                9,
                [0.6, 0.6, 0.6, 1.0],
                None,
                Some(VoxelSurfaceMappingDescriptor::Repeat {
                    texture: String::new(),
                    texture_version: 0,
                    texture_identity: String::new(),
                    tile_scale_cells: [1.0, 1.0],
                    tile_origin_cells: [0.0, 0.0],
                }),
            ),
        },
        static_mesh(
            "mesh/yellow",
            box_mesh([-0.4, 0.0, -0.4], [0.4, 0.8, 0.4], |_| 0),
            "material/yellow",
        ),
        static_mesh(
            "mesh/stone",
            box_mesh([-0.4, 0.0, -0.4], [0.4, 0.8, 0.4], |_| 0),
            "voxel-material/9",
        ),
        instance(
            10,
            None,
            "mesh/yellow",
            transform([0.0, 1.0, 0.0], 0.0, [1.0; 3]),
        ),
        instance(
            11,
            None,
            "mesh/stone",
            transform([0.0, -1.0, 0.0], 0.0, [1.0; 3]),
        ),
    ]);
    let (second, _) = harness.render(&view);
    assert_eq!(
        (
            second.draws,
            second.pipeline_binds,
            second.pipelines_created
        ),
        (5, 3, 0)
    );
}

#[test]
fn metal_materials_lose_their_diffuse_and_tint_their_specular() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let gold = [1.0, 0.75, 0.3, 1.0];
    let mut ops = vec![
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [0.1, 0.1, 0.12, 1.0],
        }),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(90),
            parent: None,
            light: LightDescriptor::Directional {
                color: [1.0, 1.0, 1.0],
                intensity: 3.0,
                enabled: true,
                direction: [0.4, -0.6, -1.0],
                range: None,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(91),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [0.6, 0.7, 0.9],
                intensity: 0.8,
                enabled: true,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
                range: None,
            },
        },
    ];
    for (index, metalness) in [0.0, 1.0].into_iter().enumerate() {
        let id = format!("material/gold-{index}");
        let mesh = format!("mesh/gold-{index}");
        ops.push(RenderDiff::DefineMaterial {
            material: RenderMaterialDescriptor {
                metalness,
                roughness: 0.35,
                ..material(&id, gold, None)
            },
        });
        ops.push(static_mesh(
            &mesh,
            box_mesh([-0.6, -0.6, -0.6], [0.6, 0.6, 0.6], |_| 0),
            &id,
        ));
        let x = if index == 0 { -0.9 } else { 0.9 };
        ops.push(instance(
            index as u64 + 1,
            None,
            &mesh,
            transform([x, 0.0, -4.0], 35.0, [1.0; 3]),
        ));
    }
    harness.apply(ops);
    let (_, rgba) = harness.render(&camera([0.0, 0.0, 0.0], 0.0, 0.0));
    assert_screenshot("metalness", &rgba);

    // The two boxes' front faces: the metal one has no diffuse. Away from
    // the sun's highlight it shows the ambient light reflected and tinted
    // gold, darker here than the dielectric's diffuse.
    let at = |x: usize| {
        let offset = (HEIGHT as usize / 2 * WIDTH as usize + x) * 4;
        [rgba[offset], rgba[offset + 1], rgba[offset + 2]].map(f32::from)
    };
    let quarter = WIDTH as usize / 4;
    let (dielectric, metal) = (at(quarter + 20), at(3 * quarter - 10));
    let luminance = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    assert!(
        luminance(metal) < luminance(dielectric),
        "metal {metal:?} dielectric {dielectric:?}"
    );
    assert!(
        metal[0] > metal[2],
        "metal reflection keeps the gold tint: {metal:?}"
    );
}

#[test]
fn mipmapped_textures_settle_a_receding_floor_and_nearest_ones_stay_crisp_up_close() {
    // A one-texel black and white checker tiled 200 times over a 100 m
    // floor, seen at a grazing angle and from just above.
    let checker: Vec<u8> = (0..64)
        .flat_map(|texel| {
            let white = (texel % 8 + texel / 8) % 2 == 0;
            if white {
                [255, 255, 255, 255]
            } else {
                [0, 0, 0, 255]
            }
        })
        .collect();
    let floor = payload(
        vec![
            -50.0, 0.0, -50.0, 50.0, 0.0, -50.0, 50.0, 0.0, 50.0, -50.0, 0.0, 50.0,
        ],
        vec![0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0],
        vec![0.0, 0.0, 200.0, 0.0, 200.0, 200.0, 0.0, 200.0],
        vec![0, 2, 1, 0, 3, 2],
        &[(0, 6)],
    );
    let mut harness = Harness::new(RendererOptions::default());
    let mut render = |filter: TextureFilter, (eye, pitch): ([f64; 3], f64)| {
        harness.clear();
        let mut texture =
            harness
                .resources
                .texture("texture/checker", 8, 8, &checker, TextureWrap::Repeat);
        texture.filter = filter;
        harness.apply(vec![
            RenderDiff::DefineTexture { texture },
            RenderDiff::DefineMaterial {
                material: material("material/checker", [1.0; 4], Some("texture/checker")),
            },
            static_mesh("mesh/floor", floor.clone(), "material/checker"),
            instance(1, None, "mesh/floor", Transform::IDENTITY),
        ]);
        harness.render(&camera(eye, 0.0, pitch)).1
    };
    let receding = ([0.0, 1.5, 0.0], -8.0);
    let close = ([0.0, 0.2, 0.0], -89.0);
    // Luminance spread along rows just below the horizon, where each pixel
    // covers many texels.
    let far_spread = |rgba: &[u8]| {
        let rows = HEIGHT as usize / 2 + 8..HEIGHT as usize / 2 + 24;
        let mut spread = 0.0;
        for y in rows.clone() {
            let row: Vec<f32> = (40..WIDTH as usize - 40)
                .map(|x| f32::from(rgba[(y * WIDTH as usize + x) * 4 + 1]))
                .collect();
            let mean = row.iter().sum::<f32>() / row.len() as f32;
            spread +=
                (row.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / row.len() as f32).sqrt();
        }
        spread / rows.len() as f32
    };
    // No reference image: anisotropic filtering is implementation-defined,
    // and llvmpipe and RADV differ on this checker near the Nyquist limit.
    let aliased = far_spread(&render(TextureFilter::Nearest, receding));
    for filter in [TextureFilter::Linear, TextureFilter::NearestMipmapped] {
        let smooth = far_spread(&render(filter, receding));
        assert!(
            smooth * 4.0 < aliased,
            "far {filter:?} texels average to grey with mips: spread {smooth} against \
             {aliased} unmipmapped"
        );
    }
    // Up close a texel spans many pixels and is magnified: nearest, as
    // `Nearest` draws it, not blended across its edges as `Linear` is.
    let unlike = |a: &[u8], b: &[u8]| {
        let (a, b) = (a.as_chunks::<4>().0, b.as_chunks::<4>().0);
        let differing = a
            .iter()
            .zip(b)
            .filter(|(a, b)| a[1].abs_diff(b[1]) > 8)
            .count();
        differing as f32 / a.len() as f32
    };
    let nearest = render(TextureFilter::Nearest, close);
    let crisp = unlike(&render(TextureFilter::NearestMipmapped, close), &nearest);
    let soft = unlike(&render(TextureFilter::Linear, close), &nearest);
    assert!(
        crisp < 0.01 && soft > 0.2,
        "close texels magnify nearest: {crisp} of pixels unlike Nearest's, {soft} linear"
    );
}

/// A normal map texture tilted toward tangent-space +X, opened as linear
/// data as a product opens one.
fn tilted_normal_map(harness: &mut Harness, id: &str, wrap: TextureWrap) -> TextureDescriptor {
    let texel = [
        ((0.6_f32 * 0.5 + 0.5) * 255.0).round() as u8,
        128,
        ((0.8_f32 * 0.5 + 0.5) * 255.0).round() as u8,
        255,
    ];
    let mut texture = harness.resources.texture(id, 2, 2, &texel.repeat(4), wrap);
    if let Some(payload) = texture.payload.as_mut() {
        payload.color_space = TextureColorSpace::Linear;
    }
    texture
}

fn sun(direction: [f32; 3]) -> RenderDiff {
    RenderDiff::CreateLight {
        handle: RenderHandle::new(90),
        parent: None,
        light: LightDescriptor::Directional {
            color: [1.0; 3],
            intensity: 2.5,
            enabled: true,
            direction,
            range: None,
            shadow_intent: LightShadowIntent::Disabled,
            shadow: Default::default(),
        },
    }
}

#[test]
fn an_engine_material_normal_map_turns_shading_as_the_light_moves() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let mut render = |normal_map: bool, direction: [f32; 3]| {
        harness.clear();
        let map = tilted_normal_map(&mut harness, "texture/normal", TextureWrap::Clamp);
        let mut descriptor = material("material/wall", [0.8, 0.8, 0.8, 1.0], None);
        descriptor.normal_map = normal_map.then(|| MaterialNormalMapDescriptor {
            texture: map.id.clone(),
            scale: 1.0,
        });
        harness.apply(vec![
            RenderDiff::DefineTexture { texture: map },
            RenderDiff::DefineMaterial {
                material: descriptor,
            },
            static_mesh(
                "mesh/wall",
                box_mesh([-1.0, -1.0, -0.1], [1.0, 1.0, 0.1], |_| 0),
                "material/wall",
            ),
            instance(1, None, "mesh/wall", Transform::IDENTITY),
            sun(direction),
        ]);
        let (_, rgba) = harness.render(&camera([0.0, 0.0, 3.0], 0.0, 0.0));
        let at = (HEIGHT as usize / 2 * WIDTH as usize + WIDTH as usize / 2) * 4;
        u32::from(rgba[at]) + u32::from(rgba[at + 1]) + u32::from(rgba[at + 2])
    };
    // The face's +u runs along +X, so the map turns it toward +X.
    let from_right = render(true, [-1.0, 0.0, -1.0]);
    let from_left = render(true, [1.0, 0.0, -1.0]);
    assert!(
        from_right > from_left + 60,
        "lit from +X {from_right}, from -X {from_left}"
    );
    // Without the map the face is lit alike from either side.
    let (plain_right, plain_left) = (
        render(false, [-1.0, 0.0, -1.0]),
        render(false, [1.0, 0.0, -1.0]),
    );
    assert!(
        plain_right.abs_diff(plain_left) < 6,
        "{plain_right} {plain_left}"
    );
}

#[test]
fn a_voxel_surface_normal_map_follows_its_tiles_without_seams() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let mut render = |direction: [f32; 3]| {
        harness.clear();
        let stone = harness.resources.texture(
            "texture/stone",
            2,
            2,
            &[200, 200, 200, 255].repeat(4),
            TextureWrap::Repeat,
        );
        let map = tilted_normal_map(&mut harness, "texture/stone-normal", TextureWrap::Repeat);
        let mut floor = voxel_material(
            1,
            [1.0; 4],
            Some(&stone),
            Some(VoxelSurfaceMappingDescriptor::Repeat {
                texture: stone.id.clone(),
                texture_version: stone.version,
                texture_identity: stone.identity.clone().unwrap(),
                tile_scale_cells: [1.0, 1.0],
                tile_origin_cells: [0.0, 0.0],
            }),
        );
        floor.normal_map = Some(MaterialNormalMapDescriptor {
            texture: map.id.clone(),
            scale: 1.0,
        });
        let materials = BTreeMap::from([(1, floor)]);
        let floor_only = VoxelCollisionScene::from_material_voxels_with_mesh_options(
            1.0,
            CHUNK_CELLS,
            (-6..6).flat_map(|x| {
                (-12..2).map(move |z| MaterialVoxel {
                    state: 0,
                    address: [x, -1, z],
                    material_slot: 1,
                })
            }),
            SurfaceMeshOptions::default(),
        )
        .unwrap();
        let mut projector = VoxelRenderProjector::new();
        let mut ops = vec![
            RenderDiff::DefineTexture { texture: stone },
            RenderDiff::DefineTexture { texture: map },
            sun(direction),
        ];
        ops.extend(project(&mut projector, &floor_only, &materials));
        harness.apply(ops);
        harness.render(&camera([0.0, 1.5, -11.0], 180.0, -35.0)).1
    };
    // A floor tile's +u runs along -Z, so the map tilts the floor toward -Z.
    let lit = render([0.0, -0.6, 1.0]);
    let dim = render([0.0, -0.6, -1.0]);
    // A block of floor spanning several tile seams in each direction.
    let block = |rgba: &[u8]| -> Vec<u32> {
        (HEIGHT as usize / 3..HEIGHT as usize)
            .flat_map(|y| (WIDTH as usize / 4..WIDTH as usize * 3 / 4).map(move |x| (x, y)))
            .map(|(x, y)| {
                let at = (y * WIDTH as usize + x) * 4;
                u32::from(rgba[at]) + u32::from(rgba[at + 1]) + u32::from(rgba[at + 2])
            })
            .collect()
    };
    let (lit, dim) = (block(&lit), block(&dim));
    let mean = |values: &[u32]| values.iter().sum::<u32>() / values.len() as u32;
    assert!(
        mean(&lit) > mean(&dim) + 30,
        "tilted relief: {} against {}",
        mean(&lit),
        mean(&dim)
    );
    // Uniform tiles: no darker line where one tile meets the next, as a
    // frame from the wrapped uv would draw.
    let (low, high) = (lit.iter().min().unwrap(), lit.iter().max().unwrap());
    assert!(
        high - low < 12,
        "seam lines across the floor: {low}..{high}"
    );
}

/// Blocks across several chunks, on both sides of the origin: a floor, a
/// wall facing +Z, and a pillar showing its ±X faces.
fn block_faces() -> VoxelCollisionScene {
    let mut voxels = Vec::new();
    for x in -10..6 {
        for z in -12..2 {
            voxels.push(MaterialVoxel {
                state: 0,
                address: [x, -1, z],
                material_slot: 1,
            });
        }
        for y in 0..5 {
            voxels.push(MaterialVoxel {
                state: 0,
                address: [x, y, -12],
                material_slot: 1,
            });
        }
    }
    for y in 0..4 {
        voxels.push(MaterialVoxel {
            state: 0,
            address: [-3, y, -6],
            material_slot: 1,
        });
    }
    VoxelCollisionScene::from_material_voxels_with_mesh_options(
        1.0,
        CHUNK_CELLS,
        voxels,
        SurfaceMeshOptions::default(),
    )
    .expect("block faces")
}

#[test]
fn a_triplanar_material_keeps_block_faces_as_box_projection_draws_them() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let mut render = |triplanar: bool| {
        harness.clear();
        let stone = harness.resources.texture(
            "texture/stone",
            8,
            8,
            &image(8, 8, |x, y| {
                [40 + 25 * x as u8, 40 + 25 * y as u8, 120, 255]
            }),
            TextureWrap::Repeat,
        );
        let map = tilted_normal_map(&mut harness, "texture/stone-normal", TextureWrap::Repeat);
        let mut stone_material = voxel_material(
            1,
            [1.0; 4],
            Some(&stone),
            Some(VoxelSurfaceMappingDescriptor::Repeat {
                texture: stone.id.clone(),
                texture_version: stone.version,
                texture_identity: stone.identity.clone().unwrap(),
                tile_scale_cells: [2.0, 2.0],
                tile_origin_cells: [0.5, 0.0],
            }),
        );
        stone_material.normal_map = Some(MaterialNormalMapDescriptor {
            texture: map.id.clone(),
            scale: 1.0,
        });
        stone_material.triplanar =
            triplanar.then_some(MaterialTriplanarDescriptor { sharpness: 4.0 });
        let materials = BTreeMap::from([(1, stone_material)]);
        let mut projector = VoxelRenderProjector::new();
        let mut ops = vec![
            RenderDiff::DefineTexture { texture: stone },
            RenderDiff::DefineTexture { texture: map },
            sun([0.4, -0.6, -0.7]),
        ];
        ops.extend(project(&mut projector, &block_faces(), &materials));
        harness.apply(ops);
        harness.render(&camera([3.0, 2.5, 3.0], 20.0, -15.0)).1
    };
    let (boxed, triplanar) = (render(false), render(true));
    // An axis-aligned face takes its one plane whole, in its face's texture
    // basis, so texels and the normal map's frame land where the tile
    // coordinates put them.
    let differing = boxed
        .as_chunks::<4>()
        .0
        .iter()
        .zip(triplanar.as_chunks::<4>().0)
        .filter(|(a, b)| a.iter().zip(b.iter()).any(|(a, b)| a.abs_diff(*b) > 2))
        .count();
    assert!(
        differing * 1000 < boxed.len() / 4,
        "{differing} pixels differ from box projection"
    );
}

#[test]
fn a_triplanar_material_draws_a_dual_contoured_mound_without_chart_seams() {
    let mound = VoxelCollisionScene::from_material_voxels_with_mesh_options(
        1.0,
        CHUNK_CELLS,
        (-7..=7).flat_map(|x| {
            (0..=7).flat_map(move |y| {
                (-7..=7).filter_map(move |z| {
                    (x * x + y * y + z * z <= 42).then_some(MaterialVoxel {
                        state: 0,
                        address: [x, y - 1, z - 10],
                        material_slot: 1,
                    })
                })
            })
        }),
        // Smooth placement, shaded smooth: a rounded rock, whose dominant
        // axis turns continuously.
        SurfaceMeshOptions {
            materials: engine_spatial::SurfaceMaterials::new([(
                1,
                engine_spatial::MaterialSurface {
                    mode: engine_spatial::SurfaceMode::DualContouring,
                    character: engine_spatial::SurfaceCharacter {
                        placement: engine_spatial::VertexPlacement::Smooth,
                        crease_angle_degrees: 180.0,
                        roughness: 0.0,
                    },
                },
            )])
            .unwrap(),
            ..SurfaceMeshOptions::default()
        },
    )
    .expect("dual-contoured mound");
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let mut render = |triplanar: Option<bool>| {
        harness.clear();
        // Smooth and periodic in both directions, so only a chart switch can
        // make a sharp step in it.
        let wave =
            |at: u32| (128.0 + 100.0 * (at as f32 * std::f32::consts::TAU / 16.0).cos()) as u8;
        let mut rock = harness.resources.texture(
            "texture/rock",
            16,
            16,
            &image(16, 16, |x, y| [wave(x), wave(y), 128, 255]),
            TextureWrap::Repeat,
        );
        let mut rock_material = voxel_material(
            1,
            [1.0; 4],
            Some(&rock),
            Some(VoxelSurfaceMappingDescriptor::Repeat {
                texture: rock.id.clone(),
                texture_version: rock.version,
                texture_identity: rock.identity.clone().unwrap(),
                tile_scale_cells: [4.0, 4.0],
                tile_origin_cells: [0.0, 0.0],
            }),
        );
        rock.filter = TextureFilter::Linear;
        if let Some(surface) = rock_material.voxel_surface.as_mut() {
            surface.filter = TextureFilter::Linear;
        }
        rock_material.triplanar =
            (triplanar == Some(true)).then_some(MaterialTriplanarDescriptor { sharpness: 4.0 });
        // Ambient π: the surface shows exactly its texture.
        let mut ops = vec![
            RenderDiff::DefineTexture { texture: rock },
            RenderDiff::CreateLight {
                handle: RenderHandle::new(90),
                parent: None,
                light: LightDescriptor::Ambient {
                    color: [1.0; 3],
                    intensity: std::f32::consts::PI,
                    enabled: true,
                    shadow_intent: LightShadowIntent::Disabled,
                    shadow: Default::default(),
                    range: None,
                },
            },
        ];
        if triplanar.is_some() {
            let mut projector = VoxelRenderProjector::new();
            ops.extend(project(
                &mut projector,
                &mound,
                &BTreeMap::from([(1, rock_material)]),
            ));
        }
        harness.apply(ops);
        harness.render(&camera([0.0, 6.0, 2.0], 0.0, -30.0)).1
    };
    let background = render(None);
    let (boxed, triplanar) = (render(Some(false)), render(Some(true)));
    // Steps between neighbouring pixels sharper than the texture's own
    // gradient draws, across the mound's middle (its sides fold behind
    // themselves, which steps too).
    let seam_steps = |rgba: &[u8]| {
        let at = |x: usize, y: usize| &rgba[(y * WIDTH as usize + x) * 4..][..3];
        let inside = |x: usize, y: usize| {
            (x - 2..=x + 2).all(|x| {
                (y - 2..=y + 2)
                    .all(|y| at(x, y) != &background[(y * WIDTH as usize + x) * 4..][..3])
            })
        };
        let (mut steps, mut pixels) = (0, 0);
        for y in 2..HEIGHT as usize - 3 {
            for x in WIDTH as usize * 3 / 10..WIDTH as usize * 7 / 10 {
                if !inside(x, y) || !inside(x + 1, y) || !inside(x, y + 1) {
                    continue;
                }
                pixels += 1;
                for (nx, ny) in [(x + 1, y), (x, y + 1)] {
                    if (0..3).any(|channel| at(x, y)[channel].abs_diff(at(nx, ny)[channel]) > 60) {
                        steps += 1;
                    }
                }
            }
        }
        assert!(pixels > 10_000, "the mound covers {pixels} pixels");
        steps
    };
    let (box_steps, triplanar_steps) = (seam_steps(&boxed), seam_steps(&triplanar));
    assert!(
        box_steps > 200,
        "box projection's chart seams step {box_steps} times"
    );
    assert_eq!(triplanar_steps, 0, "triplanar seams");
    assert_screenshot("scene_triplanar_dual_contoured_mound", &triplanar);
}

/// Open ground in front of a hill with a tunnel driven into it.
fn cave_mouth() -> VoxelCollisionScene {
    let mut voxels = Vec::new();
    for x in -14..14 {
        for z in -24..6 {
            voxels.push(MaterialVoxel {
                state: 0,
                address: [x, -1, z],
                material_slot: 1,
            });
            let hill = (-6..6).contains(&x) && (-22..-8).contains(&z);
            let tunnel = (-2..2).contains(&x) && z >= -18;
            for y in 0..6 {
                if hill && !(tunnel && y < 3) {
                    voxels.push(MaterialVoxel {
                        state: 0,
                        address: [x, y, z],
                        material_slot: 1,
                    });
                }
            }
        }
    }
    VoxelCollisionScene::from_material_voxels_with_mesh_options(
        1.0,
        CHUNK_CELLS,
        voxels,
        SurfaceMeshOptions::default(),
    )
    .expect("cave mouth")
}

#[test]
fn an_ambient_light_requesting_shadows_leaves_a_cave_darker_than_open_ground() {
    let scene = cave_mouth();
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    let mut render = |shadow_intent| {
        harness.clear();
        let materials = BTreeMap::from([(1, voxel_material(1, [0.6, 0.55, 0.5, 1.0], None, None))]);
        let mut projector = VoxelRenderProjector::new();
        let mut ops = vec![RenderDiff::CreateLight {
            handle: RenderHandle::new(90),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [1.0; 3],
                intensity: std::f32::consts::PI,
                enabled: true,
                shadow_intent,
                shadow: Default::default(),
                range: None,
            },
        }];
        ops.extend(project(&mut projector, &scene, &materials));
        harness.apply(ops);
        harness.render(&camera([0.5, 1.6, 2.0], 0.0, -5.0)).1
    };
    let open = render(LightShadowIntent::Disabled);
    let sky = render(LightShadowIntent::Requested);
    let luminance = |rgba: &[u8], x: u32, y: u32| {
        let at = ((y * WIDTH + x) * 4) as usize;
        rgba[at..at + 3]
            .iter()
            .map(|value| u32::from(*value))
            .sum::<u32>()
    };
    // Unshadowed, the ambient light draws every surface alike: the open
    // ground below the horizon and the tunnel in the middle.
    let (centre, ground) = ((WIDTH / 2, HEIGHT / 2), (WIDTH / 2, HEIGHT - 4));
    assert_eq!(
        luminance(&open, centre.0, centre.1),
        luminance(&open, ground.0, ground.1)
    );
    // Under its sky layer, the open ground keeps its light and the tunnel
    // loses it.
    assert_eq!(
        luminance(&sky, ground.0, ground.1),
        luminance(&open, ground.0, ground.1)
    );
    assert!(
        luminance(&sky, centre.0, centre.1) * 4 < luminance(&open, centre.0, centre.1),
        "tunnel {} against open {}",
        luminance(&sky, centre.0, centre.1),
        luminance(&open, centre.0, centre.1)
    );
    assert_screenshot("scene_ambient_sky_cave_mouth", &sky);
}

/// Sand (slot 1) west of x = 0 and rock (slot 2) east of it on a gentle
/// dual-contoured slope, with a strip of stone (slot 3) outside the layer set
/// along its near edge.
fn sand_and_rock(transition_cells: Option<u8>) -> VoxelCollisionScene {
    sand_and_rock_layers(transition_cells.map(|cells| (vec![1, 2], cells)))
}

/// [`sand_and_rock`] with its terrain layers' slots and transition.
fn sand_and_rock_layers(layers: Option<(Vec<u16>, u8)>) -> VoxelCollisionScene {
    sand_and_rock_scene(
        layers.map(|(slots, cells)| engine_spatial::TerrainLayers::new(slots, cells).unwrap()),
        false,
    )
}

/// [`sand_and_rock`] with every odd column of sand made dirt (slot 4) and of
/// rock gravel (slot 5), mapped onto the sand and rock layers.
fn sand_and_rock_aliased(transition_cells: Option<u8>) -> VoxelCollisionScene {
    sand_and_rock_scene(
        transition_cells.map(|cells| {
            engine_spatial::TerrainLayers::mapped(vec![1, 4, 2, 5], vec![0, 0, 1, 1], cells)
                .unwrap()
        }),
        true,
    )
}

fn sand_and_rock_scene(
    terrain_layers: Option<engine_spatial::TerrainLayers>,
    aliased: bool,
) -> VoxelCollisionScene {
    let voxels = (-12..12).flat_map(|x: i64| {
        let alias = if aliased && x % 2 != 0 { 3 } else { 0 };
        (-16..-2).flat_map(move |z: i64| {
            (-3..(x + 12) / 8 - 1).map(move |y| MaterialVoxel {
                state: 0,
                address: [x, y, z],
                material_slot: if z == -3 {
                    3
                } else if x < 0 {
                    1 + alias
                } else {
                    2 + alias
                },
            })
        })
    });
    VoxelCollisionScene::from_material_voxels_with_mesh_options(
        1.0,
        CHUNK_CELLS,
        voxels,
        SurfaceMeshOptions {
            terrain_layers,
            ..SurfaceMeshOptions::with_mode(engine_spatial::SurfaceMode::DualContouring)
        },
    )
    .expect("sand and rock slope")
}

#[test]
fn terrain_layers_blend_sand_into_rock_over_the_chosen_width() {
    const SAND: [u8; 4] = [230, 200, 80, 255];
    const ROCK: [u8; 4] = [70, 80, 110, 255];
    const STONE: [u8; 4] = [255, 255, 255, 255];
    // `mapped`: triplanar planes and flat normal maps on every layer, which
    // must draw as the plain surface does; `lit`: a raking sun as well, which
    // shows any normal change.
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let mut render_scene =
        |transition_cells: Option<u8>, contrast: f32, mapped: bool, lit: bool, aliased: bool| {
            harness.clear();
            let mut plain = |id: &str, color: [u8; 4]| {
                harness
                    .resources
                    .texture(id, 4, 4, &image(4, 4, |_, _| color), TextureWrap::Repeat)
            };
            let (sand, rock, stone) = (
                plain("texture/sand", SAND),
                plain("texture/rock", ROCK),
                plain("texture/stone", STONE),
            );
            let mut flat = plain("texture/flat", [128, 128, 255, 255]);
            if let Some(payload) = flat.payload.as_mut() {
                payload.color_space = TextureColorSpace::Linear;
            }
            let flat_map = mapped.then(|| MaterialNormalMapDescriptor {
                texture: flat.id.clone(),
                scale: 1.0,
            });
            let repeat = |texture: &TextureDescriptor| VoxelSurfaceMappingDescriptor::Repeat {
                texture: texture.id.clone(),
                texture_version: texture.version,
                texture_identity: texture.identity.clone().unwrap(),
                tile_scale_cells: [2.0, 2.0],
                tile_origin_cells: [0.0, 0.0],
            };
            let surface = |slot: u16, texture: &TextureDescriptor| {
                voxel_material(slot, [1.0; 4], Some(texture), Some(repeat(texture)))
            };
            let mut materials = BTreeMap::from([
                (1, surface(1, &sand)),
                (2, surface(2, &rock)),
                (3, surface(3, &stone)),
                (4, surface(4, &sand)),
                (5, surface(5, &rock)),
            ]);
            if transition_cells.is_some() {
                // Every layer slot draws one blend: sand, then rock.
                let rock_layer = MaterialTerrainLayerDescriptor {
                    voxel_surface: materials[&2].voxel_surface.clone().unwrap(),
                    normal_map: flat_map.clone(),
                    color: None,
                    roughness: None,
                };
                for slot in [1, 2, 4, 5] {
                    let mut blend = surface(slot, &sand);
                    blend.terrain_layers = Some(MaterialTerrainLayersDescriptor {
                        layers: vec![rock_layer.clone()],
                        contrast,
                    });
                    blend.normal_map = flat_map.clone();
                    blend.triplanar =
                        mapped.then_some(MaterialTriplanarDescriptor { sharpness: 4.0 });
                    materials.insert(slot, blend);
                }
            }
            let mut ops = vec![
                RenderDiff::DefineTexture { texture: flat },
                RenderDiff::DefineTexture { texture: sand },
                RenderDiff::DefineTexture { texture: rock },
                RenderDiff::DefineTexture { texture: stone },
                // Ambient π: the surface shows exactly its texture.
                RenderDiff::CreateLight {
                    handle: RenderHandle::new(90),
                    parent: None,
                    light: LightDescriptor::Ambient {
                        color: [1.0; 3],
                        intensity: std::f32::consts::PI,
                        enabled: true,
                        shadow_intent: LightShadowIntent::Disabled,
                        shadow: Default::default(),
                        range: None,
                    },
                },
            ];
            if lit {
                ops.push(RenderDiff::CreateLight {
                    handle: RenderHandle::new(91),
                    parent: None,
                    light: LightDescriptor::Directional {
                        color: [1.0; 3],
                        intensity: 3.0,
                        enabled: true,
                        direction: [-0.8, -0.4, 0.3],
                        range: None,
                        shadow_intent: LightShadowIntent::Disabled,
                        shadow: Default::default(),
                    },
                });
            }
            let mut projector = VoxelRenderProjector::new();
            let scene = if aliased {
                sand_and_rock_aliased(transition_cells)
            } else {
                sand_and_rock(transition_cells)
            };
            ops.extend(project(&mut projector, &scene, &materials));
            harness.apply(ops);
            harness.render(&camera([0.0, 9.0, 1.0], 0.0, -55.0)).1
        };
    let pixel = |rgba: &[u8], x: u32, y: u32| -> [u8; 4] {
        rgba[((y * WIDTH + x) * 4) as usize..][..4]
            .try_into()
            .unwrap()
    };
    // How far each pixel of the middle row is from sand toward rock.
    let row = |rgba: &[u8]| -> Vec<f32> {
        (0..WIDTH)
            .map(|x| {
                let p = pixel(rgba, x, HEIGHT / 2);
                let along = (0..3)
                    .map(|c| {
                        (f32::from(p[c]) - f32::from(SAND[c]))
                            * (f32::from(ROCK[c]) - f32::from(SAND[c]))
                    })
                    .sum::<f32>();
                let length = (0..3)
                    .map(|c| (f32::from(ROCK[c]) - f32::from(SAND[c])).powi(2))
                    .sum::<f32>();
                along / length
            })
            .collect()
    };
    let mixed = |rgba: &[u8]| row(rgba).iter().filter(|t| **t > 0.1 && **t < 0.9).count();
    let hard = render_scene(None, 1.0, false, false, false);
    let narrow = render_scene(Some(1), 1.0, false, false, false);
    let broad = render_scene(Some(3), 1.0, false, false, false);
    let sharpened = render_scene(Some(3), 8.0, false, false, false);
    let (hard_mixed, narrow_mixed, broad_mixed, sharpened_mixed) = (
        mixed(&hard),
        mixed(&narrow),
        mixed(&broad),
        mixed(&sharpened),
    );
    // Both ends of the row stay pure sand and pure rock.
    for rgba in [&hard, &narrow, &broad, &sharpened] {
        let t = row(rgba);
        assert!(
            t[WIDTH as usize / 10].abs() < 0.05,
            "sand end {}",
            t[WIDTH as usize / 10]
        );
        assert!((t[WIDTH as usize * 9 / 10] - 1.0).abs() < 0.05, "rock end");
    }
    assert!(
        hard_mixed <= 2,
        "unlayered materials meet at an edge: {hard_mixed}"
    );
    assert!(narrow_mixed > hard_mixed, "{narrow_mixed}");
    assert!(
        broad_mixed > 2 * narrow_mixed,
        "{broad_mixed} vs {narrow_mixed}"
    );
    assert!(
        sharpened_mixed < broad_mixed,
        "contrast narrows a transition: {sharpened_mixed} vs {broad_mixed}"
    );
    assert_screenshot("scene_terrain_layers_broad", &broad);
    // Dirt and gravel columns mapped onto the sand and rock layers draw the
    // same blend as plain sand and rock: the weights count every slot of a
    // layer as that layer.
    let aliased = render_scene(Some(3), 1.0, false, false, true);
    let differing = broad
        .chunks(4)
        .zip(aliased.chunks(4))
        .filter(|(a, b)| (0..3).any(|c| a[c].abs_diff(b[c]) > 2))
        .count();
    assert_eq!(differing, 0, "aliased slots blend as their layers");
    // The stone strip outside the set is untinted by its layer weights.
    let near = (0..WIDTH)
        .map(|x| pixel(&broad, x, HEIGHT * 3 / 4))
        .filter(|p| p[..3] == STONE[..3])
        .count();
    assert!(near > WIDTH as usize / 2, "stone keeps its colour: {near}");
    // Flat normal maps leave the blend's shading as it was, and triplanar
    // planes of a uniform texture sample the same colours.
    let (plain_lit, mapped) = (
        render_scene(Some(3), 1.0, false, true, false),
        render_scene(Some(3), 1.0, true, true, false),
    );
    assert_ne!(plain_lit, broad, "the sun shades the slope");
    let differing = plain_lit
        .chunks(4)
        .zip(mapped.chunks(4))
        .filter(|(a, b)| (0..3).any(|c| a[c].abs_diff(b[c]) > 6))
        .count();
    assert!(
        differing < (WIDTH * HEIGHT / 200) as usize,
        "{differing} pixels differ with normal maps and triplanar planes"
    );
}

#[test]
fn a_terrain_layer_normal_map_shades_its_layer_as_its_own_material_does() {
    // White surfaces lit by a raking sun; only rock has a tilted normal map.
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let mut render = |layered: bool| {
        harness.clear();
        let white = harness.resources.texture(
            "texture/white",
            4,
            4,
            &image(4, 4, |_, _| [255; 4]),
            TextureWrap::Repeat,
        );
        let tilted = tilted_normal_map(&mut harness, "texture/tilted", TextureWrap::Repeat);
        let repeat = VoxelSurfaceMappingDescriptor::Repeat {
            texture: white.id.clone(),
            texture_version: white.version,
            texture_identity: white.identity.clone().unwrap(),
            tile_scale_cells: [2.0, 2.0],
            tile_origin_cells: [0.0, 0.0],
        };
        let surface =
            |slot: u16| voxel_material(slot, [1.0; 4], Some(&white), Some(repeat.clone()));
        let tilt = MaterialNormalMapDescriptor {
            texture: tilted.id.clone(),
            scale: 1.0,
        };
        let mut rock = surface(2);
        rock.normal_map = Some(tilt.clone());
        let mut materials = BTreeMap::from([(1, surface(1)), (2, rock), (3, surface(3))]);
        if layered {
            for slot in [1, 2] {
                let mut blend = surface(slot);
                blend.terrain_layers = Some(MaterialTerrainLayersDescriptor {
                    layers: vec![MaterialTerrainLayerDescriptor {
                        voxel_surface: blend.voxel_surface.clone().unwrap(),
                        normal_map: Some(tilt.clone()),
                        color: None,
                        roughness: None,
                    }],
                    contrast: 8.0,
                });
                materials.insert(slot, blend);
            }
        }
        let mut ops = vec![
            RenderDiff::DefineTexture { texture: white },
            RenderDiff::DefineTexture { texture: tilted },
            sun([-0.8, -0.4, 0.3]),
        ];
        let mut projector = VoxelRenderProjector::new();
        ops.extend(project(
            &mut projector,
            &sand_and_rock(layered.then_some(1)),
            &materials,
        ));
        harness.apply(ops);
        harness.render(&camera([0.0, 9.0, 1.0], 0.0, -55.0)).1
    };
    let (separate, layered) = (render(false), render(true));
    let luminance = |rgba: &[u8], x: u32| {
        let at = ((HEIGHT / 2 * WIDTH + x) * 4) as usize;
        u32::from(rgba[at]) + u32::from(rgba[at + 1]) + u32::from(rgba[at + 2])
    };
    let (sand_x, rock_x) = (WIDTH / 10, WIDTH * 9 / 10);
    assert!(
        luminance(&separate, sand_x).abs_diff(luminance(&separate, rock_x)) > 30,
        "the tilted map shades rock differently from flat sand"
    );
    for x in [sand_x, rock_x] {
        assert!(
            luminance(&separate, x).abs_diff(luminance(&layered, x)) <= 9,
            "layered shading at {x}: {} vs {}",
            luminance(&layered, x),
            luminance(&separate, x)
        );
    }
}

#[test]
fn a_terrain_layer_keeps_its_materials_own_colour_and_roughness() {
    // One white picture for both grounds; the sun stands ahead, so ground as
    // glossy as wet sand throws it back at the camera. The dry ground, the
    // base, has no blue at all; the wet one does.
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let (dry, wet) = (([0.8, 0.5, 0.0], 0.9), ([0.2, 0.3, 0.1], 0.25));
    let mut render = |layered: bool, named: bool| {
        harness.clear();
        let white = harness.resources.texture(
            "texture/white",
            4,
            4,
            &image(4, 4, |_, _| [255; 4]),
            TextureWrap::Repeat,
        );
        let repeat = VoxelSurfaceMappingDescriptor::Repeat {
            texture: white.id.clone(),
            texture_version: white.version,
            texture_identity: white.identity.clone().unwrap(),
            tile_scale_cells: [2.0, 2.0],
            tile_origin_cells: [0.0, 0.0],
        };
        let surface = |slot: u16, (color, roughness): ([f32; 3], f32)| {
            let [r, g, b] = color;
            let mut material =
                voxel_material(slot, [r, g, b, 1.0], Some(&white), Some(repeat.clone()));
            material.roughness = roughness;
            material
        };
        let mut materials = BTreeMap::from([
            (1, surface(1, dry)),
            (2, surface(2, wet)),
            (3, surface(3, dry)),
        ]);
        if layered {
            for slot in [1, 2] {
                let mut blend = surface(slot, dry);
                blend.terrain_layers = Some(MaterialTerrainLayersDescriptor {
                    layers: vec![MaterialTerrainLayerDescriptor {
                        voxel_surface: blend.voxel_surface.clone().unwrap(),
                        normal_map: None,
                        color: named.then_some(wet.0),
                        roughness: named.then_some(wet.1),
                    }],
                    contrast: 8.0,
                });
                materials.insert(slot, blend);
            }
        }
        let mut ops = vec![
            RenderDiff::DefineTexture { texture: white },
            sun([0.0, -0.8, 0.6]),
        ];
        let mut projector = VoxelRenderProjector::new();
        ops.extend(project(
            &mut projector,
            &sand_and_rock(layered.then_some(1)),
            &materials,
        ));
        harness.apply(ops);
        harness.render(&camera([0.0, 9.0, 1.0], 0.0, -55.0)).1
    };
    let (separate, layered, unnamed) =
        (render(false, true), render(true, true), render(true, false));
    let (dry_x, wet_x) = (WIDTH / 10, WIDTH * 9 / 10);
    let column = |rgba: &[u8], x: u32| -> Vec<u8> {
        (HEIGHT / 4..HEIGHT * 3 / 4)
            .flat_map(|y| {
                let at = ((y * WIDTH + x) * 4) as usize;
                rgba[at..at + 3].to_vec()
            })
            .collect()
    };
    let apart = |a: &[u8], b: &[u8]| a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
    for x in [dry_x, wet_x] {
        let off = apart(&column(&separate, x), &column(&layered, x));
        assert!(
            off <= 3,
            "the layers at {x} are {off} levels off their materials"
        );
    }
    // A layer that names neither draws in the base's.
    let off = apart(&column(&unnamed, wet_x), &column(&separate, wet_x));
    assert!(off > 60, "wet ground shows no colour of its own: {off}");
    let spread = |rgba: &[u8], x: u32| {
        let column = column(rgba, x);
        column.iter().skip(1).step_by(3).max().unwrap()
            - column.iter().skip(1).step_by(3).min().unwrap()
    };
    assert!(
        spread(&layered, wet_x) > spread(&layered, dry_x) + 20,
        "wet ground glistens: {} against {}",
        spread(&layered, wet_x),
        spread(&layered, dry_x)
    );
}

#[test]
fn a_high_contrast_keeps_a_blend_between_non_base_layers() {
    // Layer 0 is a red slot no voxel uses; sand and rock are layers 1 and 2.
    const SAND: [u8; 4] = [230, 200, 80, 255];
    const ROCK: [u8; 4] = [70, 80, 110, 255];
    const RED: [u8; 4] = [255, 0, 0, 255];
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let mut render = |contrast: f32| {
        harness.clear();
        let mut plain = |id: &str, color: [u8; 4]| {
            harness
                .resources
                .texture(id, 4, 4, &image(4, 4, |_, _| color), TextureWrap::Repeat)
        };
        let (red, sand, rock) = (
            plain("texture/red", RED),
            plain("texture/sand", SAND),
            plain("texture/rock", ROCK),
        );
        let repeat = |texture: &TextureDescriptor| VoxelSurfaceMappingDescriptor::Repeat {
            texture: texture.id.clone(),
            texture_version: texture.version,
            texture_identity: texture.identity.clone().unwrap(),
            tile_scale_cells: [2.0, 2.0],
            tile_origin_cells: [0.0, 0.0],
        };
        let layer = |texture: &TextureDescriptor| MaterialTerrainLayerDescriptor {
            voxel_surface: voxel_material(0, [1.0; 4], Some(texture), Some(repeat(texture)))
                .voxel_surface
                .unwrap(),
            normal_map: None,
            color: None,
            roughness: None,
        };
        let mut materials = BTreeMap::new();
        for slot in [1, 2, 3] {
            let mut blend = voxel_material(slot, [1.0; 4], Some(&red), Some(repeat(&red)));
            blend.terrain_layers = Some(MaterialTerrainLayersDescriptor {
                layers: vec![layer(&sand), layer(&rock)],
                contrast,
            });
            materials.insert(slot, blend);
        }
        let mut ops = vec![
            RenderDiff::DefineTexture { texture: red },
            RenderDiff::DefineTexture { texture: sand },
            RenderDiff::DefineTexture { texture: rock },
            RenderDiff::CreateLight {
                handle: RenderHandle::new(90),
                parent: None,
                light: LightDescriptor::Ambient {
                    color: [1.0; 3],
                    intensity: std::f32::consts::PI,
                    enabled: true,
                    shadow_intent: LightShadowIntent::Disabled,
                    shadow: Default::default(),
                    range: None,
                },
            },
        ];
        let mut projector = VoxelRenderProjector::new();
        ops.extend(project(
            &mut projector,
            &sand_and_rock_layers(Some((vec![9, 1, 2], 3))),
            &materials,
        ));
        harness.apply(ops);
        harness.render(&camera([0.0, 9.0, 1.0], 0.0, -55.0)).1
    };
    let row = |rgba: &[u8]| -> Vec<[u8; 4]> {
        (0..WIDTH)
            .map(|x| {
                rgba[((HEIGHT / 2 * WIDTH + x) * 4) as usize..][..4]
                    .try_into()
                    .unwrap()
            })
            .collect()
    };
    let reddish = |pixels: &[[u8; 4]]| {
        pixels
            .iter()
            .filter(|p| p[0] > 200 && p[1] < 100 && p[2] < 100)
            .count()
    };
    let mixed = |pixels: &[[u8; 4]]| {
        pixels
            .iter()
            .filter(|p| {
                let along = (0..3)
                    .map(|c| {
                        (f32::from(p[c]) - f32::from(SAND[c]))
                            * (f32::from(ROCK[c]) - f32::from(SAND[c]))
                    })
                    .sum::<f32>()
                    / (0..3)
                        .map(|c| (f32::from(ROCK[c]) - f32::from(SAND[c])).powi(2))
                        .sum::<f32>();
                along > 0.1 && along < 0.9
            })
            .count()
    };
    let (gentle, sharp) = (row(&render(1.0)), row(&render(32.0)));
    assert_eq!(reddish(&gentle), 0, "an absent layer shows at contrast 1");
    assert_eq!(reddish(&sharp), 0, "an absent layer shows at contrast 32");
    assert!(mixed(&gentle) > 0);
    assert!(
        mixed(&sharp) < mixed(&gentle),
        "contrast narrows the sand-rock transition: {} vs {}",
        mixed(&sharp),
        mixed(&gentle)
    );
}

#[test]
fn a_session_of_six_terrain_layers_draws_each_chunk_as_the_layers_it_weighs() {
    // Sand and rock are layers 4 and 5 of six; layers 0 to 3 are colours no
    // voxel uses. Each chunk draws the material narrowed to its palette, so
    // the slope looks as it does under a plain two-layer sand-rock set.
    const SAND: [u8; 4] = [230, 200, 80, 255];
    const ROCK: [u8; 4] = [70, 80, 110, 255];
    const UNUSED: [[u8; 4]; 4] = [
        [255, 0, 0, 255],
        [0, 255, 0, 255],
        [0, 0, 255, 255],
        [255, 255, 255, 255],
    ];
    struct Setup {
        textures: Vec<TextureDescriptor>,
        layer: Box<dyn Fn(usize) -> MaterialTerrainLayerDescriptor>,
        base: Box<dyn Fn(u16, usize) -> RenderMaterialDescriptor>,
    }
    let setup = |harness: &mut Harness| {
        let colours = [UNUSED[0], UNUSED[1], UNUSED[2], UNUSED[3], SAND, ROCK];
        let textures: Vec<TextureDescriptor> = colours
            .iter()
            .enumerate()
            .map(|(index, color)| {
                harness.resources.texture(
                    &format!("texture/layer-{index}"),
                    4,
                    4,
                    &image(4, 4, |_, _| *color),
                    TextureWrap::Repeat,
                )
            })
            .collect();
        let repeat = |texture: &TextureDescriptor| VoxelSurfaceMappingDescriptor::Repeat {
            texture: texture.id.clone(),
            texture_version: texture.version,
            texture_identity: texture.identity.clone().unwrap(),
            tile_scale_cells: [2.0, 2.0],
            tile_origin_cells: [0.0, 0.0],
        };
        let surfaces: Vec<RenderMaterialDescriptor> = textures
            .iter()
            .map(|texture| voxel_material(0, [1.0; 4], Some(texture), Some(repeat(texture))))
            .collect();
        let layers = surfaces.clone();
        let bases = surfaces;
        Setup {
            textures,
            layer: Box::new(move |index| MaterialTerrainLayerDescriptor {
                voxel_surface: layers[index].voxel_surface.clone().unwrap(),
                normal_map: None,
                color: None,
                roughness: None,
            }),
            base: Box::new(move |slot, index| RenderMaterialDescriptor {
                id: render_projection::voxel_material_id(slot),
                ..bases[index].clone()
            }),
        }
    };
    let ambient = RenderDiff::CreateLight {
        handle: RenderHandle::new(90),
        parent: None,
        light: LightDescriptor::Ambient {
            color: [1.0; 3],
            intensity: std::f32::consts::PI,
            enabled: true,
            shadow_intent: LightShadowIntent::Disabled,
            shadow: Default::default(),
            range: None,
        },
    };
    let view = camera([0.0, 9.0, 1.0], 0.0, -55.0);
    let start = |setup: &Setup,
                 scene: &VoxelCollisionScene,
                 materials: &BTreeMap<u16, RenderMaterialDescriptor>| {
        let mut ops: Vec<RenderDiff> = setup
            .textures
            .iter()
            .map(|texture| RenderDiff::DefineTexture {
                texture: texture.clone(),
            })
            .collect();
        ops.push(ambient.clone());
        ops.extend(project(&mut VoxelRenderProjector::new(), scene, materials));
        ops
    };

    // Two layers: sand over rock.
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let two = setup(&mut harness);
    let mut materials = BTreeMap::new();
    for slot in [1, 2] {
        let mut blend = (two.base)(slot, 4);
        blend.terrain_layers = Some(MaterialTerrainLayersDescriptor {
            layers: vec![(two.layer)(5)],
            contrast: 1.0,
        });
        materials.insert(slot, blend);
    }
    materials.insert(3, (two.base)(3, 3));
    harness.apply(start(&two, &sand_and_rock(Some(3)), &materials));
    let expected = harness.render(&view).1;

    // Six layers, sand and rock the last two.
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let six = setup(&mut harness);
    let scene = sand_and_rock_scene(
        Some(
            engine_spatial::TerrainLayers::mapped(
                vec![10, 11, 12, 13, 1, 2],
                vec![0, 1, 2, 3, 4, 5],
                3,
            )
            .unwrap(),
        ),
        false,
    );
    let palettes: BTreeSet<Vec<u8>> = scene
        .mesh_chunks()
        .map(|chunk| chunk.layer_palette.to_vec())
        .collect();
    assert!(
        palettes.iter().all(
            |palette| !palette.is_empty() && palette.iter().all(|layer| [4, 5].contains(layer))
        ),
        "chunks weigh only sand and rock: {palettes:?}"
    );
    let six_layers = |sand: usize, rock: usize| {
        let mut materials = BTreeMap::new();
        for slot in [1, 2] {
            let mut blend = (six.base)(slot, 0);
            blend.terrain_layers = Some(MaterialTerrainLayersDescriptor {
                layers: (1..6)
                    .map(|layer| match layer {
                        4 => (six.layer)(sand),
                        5 => (six.layer)(rock),
                        other => (six.layer)(other),
                    })
                    .collect(),
                contrast: 1.0,
            });
            materials.insert(slot, blend);
        }
        materials.insert(3, (six.base)(3, 3));
        materials
    };
    harness.apply(start(&six, &scene, &six_layers(4, 5)));
    let narrowed = harness.render(&view).1;
    let differing = expected
        .chunks(4)
        .zip(narrowed.chunks(4))
        .filter(|(a, b)| (0..3).any(|c| a[c].abs_diff(b[c]) > 2))
        .count();
    assert_eq!(differing, 0, "six layers draw as the two each chunk weighs");

    // Redefining the material redraws its narrowed chunks: sand and rock
    // swapped put rock at the west end.
    harness.apply(
        six_layers(5, 4)
            .into_values()
            .map(|material| RenderDiff::DefineMaterial { material })
            .collect(),
    );
    let swapped = harness.render(&view).1;
    let west = (((HEIGHT / 2) * WIDTH + WIDTH / 10) * 4) as usize;
    assert_eq!(expected[west..west + 3], SAND[..3]);
    assert_eq!(swapped[west..west + 3], ROCK[..3]);

    // Without replacing the chunks, the slots turning ordinary draw them with
    // the plain material, and turning layered again draws them through their
    // palettes once more.
    harness.apply(
        [1, 2]
            .map(|slot| RenderDiff::DefineMaterial {
                material: (six.base)(slot, 0),
            })
            .into(),
    );
    let ordinary = harness.render(&view).1;
    let east = (((HEIGHT / 2) * WIDTH + WIDTH * 9 / 10) * 4) as usize;
    assert_eq!(ordinary[west..west + 3], UNUSED[0][..3]);
    assert_eq!(ordinary[east..east + 3], UNUSED[0][..3]);
    harness.apply(
        six_layers(4, 5)
            .into_values()
            .map(|material| RenderDiff::DefineMaterial { material })
            .collect(),
    );
    let layered_again = harness.render(&view).1;
    let differing = expected
        .chunks(4)
        .zip(layered_again.chunks(4))
        .filter(|(a, b)| (0..3).any(|c| a[c].abs_diff(b[c]) > 2))
        .count();
    assert_eq!(
        differing, 0,
        "layered again, the chunks draw their palettes"
    );

    // Released with their narrowed variants, the layered materials leave
    // their chunks to the fallback, as a new renderer draws them.
    harness.apply(
        [1, 2]
            .map(|slot| RenderDiff::ReleaseMaterial {
                id: render_projection::voxel_material_id(slot),
            })
            .into(),
    );
    let released = harness.render(&view).1;
    let fresh = harness.render_fresh(&view).1;
    let differing = fresh
        .chunks(4)
        .zip(released.chunks(4))
        .filter(|(a, b)| (0..3).any(|c| a[c].abs_diff(b[c]) > 2))
        .count();
    assert_eq!(differing, 0, "released, as a new renderer draws them");
    assert_ne!(released, layered_again);
}

/// The six ground materials of [`six_grounds`], west to east in their
/// layer order: slot, layer and colour.
const GROUNDS: [(u16, &str, [u8; 3]); 6] = [
    (21, "meadow", [80, 150, 60]),
    (22, "earth", [125, 88, 52]),
    (23, "rock", [105, 105, 112]),
    (24, "gravel", [165, 152, 132]),
    (25, "sand", [226, 200, 130]),
    (26, "snow", [244, 246, 250]),
];

/// A dual-contoured hillside 48 voxels square: sand along the low ground,
/// meadow over earth, a bare earth path across it, gravel and rock up the
/// slopes and snow on the tops.
fn six_grounds(terrain_layers: engine_spatial::TerrainLayers) -> VoxelCollisionScene {
    let [meadow, earth, rock, gravel, sand, snow] = GROUNDS.map(|(slot, _, _)| slot);
    let height = |x: i64, z: i64| {
        let (x, z) = (x as f64, z as f64);
        (3.0 + 3.5 * (x / 7.0).sin() * (z / 9.0).cos() + x * 0.12).round() as i64
    };
    let voxels = (-24..24).flat_map(move |x: i64| {
        (-48..0).flat_map(move |z: i64| {
            let top = height(x, z);
            (-4..=top).map(move |y| {
                let surface = y == top;
                let slot = if top <= 0 {
                    sand
                } else if top >= 7 {
                    if surface {
                        snow
                    } else {
                        rock
                    }
                } else if top >= 5 {
                    rock
                } else if top >= 4 {
                    gravel
                } else if (z + 20).abs() <= 1 || !surface {
                    earth
                } else {
                    meadow
                };
                MaterialVoxel {
                    state: 0,
                    address: [x, y, z],
                    material_slot: slot,
                }
            })
        })
    });
    VoxelCollisionScene::from_material_voxels_with_mesh_options(
        1.0,
        CHUNK_CELLS,
        voxels,
        SurfaceMeshOptions {
            terrain_layers: Some(terrain_layers),
            ..SurfaceMeshOptions::with_mode(engine_spatial::SurfaceMode::DualContouring)
        },
    )
    .expect("six-ground hillside")
}

#[test]
fn six_ground_materials_blend_on_one_dual_contoured_session() {
    let scene = six_grounds(
        engine_spatial::TerrainLayers::new(GROUNDS.map(|(slot, _, _)| slot).to_vec(), 2).unwrap(),
    );
    // Each chunk draws the layers it weighs; together they draw all six, in
    // several palettes.
    let palettes: BTreeSet<Vec<u8>> = scene
        .mesh_chunks()
        .filter(|chunk| !chunk.layer_weights.is_empty())
        .map(|chunk| chunk.layer_palette.to_vec())
        .collect();
    assert!(palettes.len() > 2, "{palettes:?}");
    assert!(palettes
        .iter()
        .all(|palette| (1..=6).contains(&palette.len())));
    let drawn: BTreeSet<u8> = palettes.iter().flatten().copied().collect();
    assert_eq!(drawn, (0..6).collect(), "{palettes:?}");

    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let mut render = |lit: bool| {
        harness.clear();
        let mut ops = Vec::new();
        let mut layers = Vec::new();
        for (index, (_, name, color)) in GROUNDS.iter().enumerate() {
            // Two shades in a checker, so the tiling shows.
            let dark = color.map(|channel| (f32::from(channel) * 0.88) as u8);
            let texture = harness.resources.texture(
                &format!("texture/{name}"),
                4,
                4,
                &image(4, 4, |x, y| {
                    let [r, g, b] = if (x + y) % 2 == 0 { *color } else { dark };
                    [r, g, b, 255]
                }),
                TextureWrap::Repeat,
            );
            let mapping = VoxelSurfaceMappingDescriptor::Repeat {
                texture: texture.id.clone(),
                texture_version: texture.version,
                texture_identity: texture.identity.clone().unwrap(),
                tile_scale_cells: [2.0, 2.0],
                tile_origin_cells: [0.0, 0.0],
            };
            layers.push(
                voxel_material(index as u16, [1.0; 4], Some(&texture), Some(mapping))
                    .voxel_surface
                    .unwrap(),
            );
            ops.push(RenderDiff::DefineTexture { texture });
        }
        // One six-layer material, meadow its own layer, on every slot.
        let mut materials = BTreeMap::new();
        for (slot, _, _) in GROUNDS {
            let mut blend = voxel_material(slot, [1.0; 4], None, None);
            blend.texture = Some(layers[0].texture().to_owned());
            blend.voxel_surface = Some(layers[0].clone());
            blend.terrain_layers = Some(MaterialTerrainLayersDescriptor {
                layers: layers[1..]
                    .iter()
                    .map(|surface| MaterialTerrainLayerDescriptor {
                        voxel_surface: surface.clone(),
                        normal_map: None,
                        color: None,
                        roughness: None,
                    })
                    .collect(),
                contrast: 2.0,
            });
            materials.insert(slot, blend);
        }
        ops.push(RenderDiff::CreateLight {
            handle: RenderHandle::new(91),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [1.0; 3],
                intensity: if lit { 1.2 } else { std::f32::consts::PI },
                enabled: true,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
                range: None,
            },
        });
        if lit {
            ops.push(sun([-0.5, -0.8, -0.3]));
        }
        ops.extend(project(
            &mut VoxelRenderProjector::new(),
            &scene,
            &materials,
        ));
        harness.apply(ops);
        harness.render(&camera([0.0, 20.0, 8.0], 0.0, -38.0)).1
    };
    // Under ambient light alone each ground shows its own colours, and
    // pixels between them blend.
    let flat = render(false);
    let near = |pixel: &[u8], color: [u8; 3]| {
        (0..3).all(|channel| {
            let dark = (f32::from(color[channel]) * 0.88) as u8;
            pixel[channel].abs_diff(color[channel]) <= 3 || pixel[channel].abs_diff(dark) <= 3
        })
    };
    for (_, name, color) in GROUNDS {
        let shown = flat.chunks(4).filter(|pixel| near(pixel, color)).count();
        assert!(shown > 100, "{name} shows on {shown} pixels");
    }
    let blended = flat
        .chunks(4)
        .filter(|pixel| GROUNDS.iter().all(|(_, _, color)| !near(pixel, *color)))
        .count();
    assert!(blended > 500, "{blended} pixels blend two grounds");
    assert_screenshot("scene_terrain_layers_six_grounds", &render(true));
}

/// Quads in the z = 0 plane facing +Z, one per material slot, each `width`
/// wide and side by side from x = `-width × count / 2`; uv 0..1 across each.
fn facing_quads(count: u16, width: f32, height: f32) -> MeshPayloadDescriptor {
    let (mut positions, mut normals, mut uvs, mut indices) = (vec![], vec![], vec![], vec![]);
    let left = -width * f32::from(count) / 2.0;
    for quad in 0..count {
        let x = left + width * f32::from(quad);
        let base = (positions.len() / 3) as u32;
        positions.extend_from_slice(&[
            x,
            -height / 2.0,
            0.0,
            x + width,
            -height / 2.0,
            0.0,
            x + width,
            height / 2.0,
            0.0,
            x,
            height / 2.0,
            0.0,
        ]);
        normals.extend_from_slice(&[0.0, 0.0, 1.0].repeat(4));
        uvs.extend_from_slice(&[0.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0]);
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    let groups: Vec<(u16, u32)> = (0..count).map(|slot| (slot, 6)).collect();
    payload(positions, normals, uvs, indices, &groups)
}

/// A static mesh asset binding slot `n` to `materials[n]`.
fn multi_material_mesh(
    asset: &str,
    payload: MeshPayloadDescriptor,
    materials: &[&str],
) -> RenderDiff {
    RenderDiff::DefineStaticMesh {
        asset: StaticMeshAsset {
            asset: asset.to_owned(),
            payload,
            material_slots: materials
                .iter()
                .enumerate()
                .map(|(slot, material)| MeshMaterialSlot {
                    slot: slot as u16,
                    material: (*material).to_owned(),
                })
                .collect(),
            collision: MeshCollisionPolicy::VisualOnly,
            deferred: false,
        },
    }
}

/// Bright/dark changes along the middle row between pixel columns `from`
/// and `to`.
fn row_transitions(rgba: &[u8], from: usize, to: usize) -> usize {
    let y = HEIGHT as usize / 2;
    let bright: Vec<bool> = (from..to)
        .map(|x| rgba[(y * WIDTH as usize + x) * 4 + 1] > 100)
        .collect();
    bright.windows(2).filter(|pair| pair[0] != pair[1]).count()
}

#[test]
fn texture_transforms_set_each_materials_repeat_on_one_mesh_at_unit_scale() {
    let mut harness = Harness::new(RendererOptions::default());
    let checker = harness.resources.texture(
        "texture/checker",
        2,
        2,
        &checker(2, [240, 240, 240, 255], [10, 10, 10, 255]),
        TextureWrap::Repeat,
    );
    let textured = |id: &str, scale: f32, triplanar: bool| {
        let mut descriptor = material(id, [1.0; 4], Some("texture/checker"));
        descriptor.texture_transform = Some(MaterialTextureTransformDescriptor {
            scale: [scale, scale],
            offset: [0.25, 0.0],
        });
        descriptor.triplanar = triplanar.then_some(MaterialTriplanarDescriptor { sharpness: 4.0 });
        RenderDiff::DefineMaterial {
            material: descriptor,
        }
    };
    // Two triplanar materials, 2 and 0.5 repeats per metre, and a uv-mapped
    // one repeating 3 times across its quad, on 2 m quads of one mesh.
    harness.apply(vec![
        RenderDiff::DefineTexture { texture: checker },
        textured("material/fine", 2.0, true),
        textured("material/coarse", 0.5, true),
        textured("material/uv", 3.0, false),
        multi_material_mesh(
            "mesh/wall",
            facing_quads(3, 2.0, 2.0),
            &["material/fine", "material/coarse", "material/uv"],
        ),
        instance(1, None, "mesh/wall", Transform::IDENTITY),
    ]);
    let (_, rgba) = harness.render(&camera([0.0, 0.0, 4.0], 0.0, 0.0));
    // 39 pixels per metre at 4 m: each quad spans about 78 columns.
    let quad = |index: usize| {
        let left = WIDTH as usize / 2 - 117 + 78 * index;
        row_transitions(&rgba, left + 4, left + 74)
    };
    // A checker repeat has two cells: 2 m at 2 repeats per metre is 8
    // cells, at 0.5 is 2, and 3 uv repeats are 6. The quarter-repeat offset
    // moves every cell edge half a cell off the quad's edges, so each quad
    // shows as many edges as cells.
    assert_eq!(
        [quad(0), quad(1), quad(2)],
        [8, 2, 6],
        "cell edges inside each quad"
    );
    assert_screenshot("scene_texture_transforms", &rgba);
}

/// A smooth periodic height field over one texture repeat (u, v in 0..1),
/// and its slopes along u and v.
fn bumps(u: f32, v: f32) -> (f32, f32, f32) {
    use std::f32::consts::TAU;
    let waves = [(2.0, 1.0, 0.3), (1.0, -3.0, 1.7), (3.0, 2.0, 4.1)];
    let mut height = 0.5;
    let (mut along_u, mut along_v) = (0.0, 0.0);
    for (fu, fv, phase) in waves {
        let angle = TAU * (fu * u + fv * v) + phase;
        height += 0.15 * angle.sin();
        along_u += 0.15 * TAU * fu * angle.cos();
        along_v += 0.15 * TAU * fv * angle.cos();
    }
    (height, along_u, along_v)
}

/// Pearson correlation of two equal-length series.
fn correlation(a: &[f32], b: &[f32]) -> f32 {
    let mean = |s: &[f32]| s.iter().sum::<f32>() / s.len() as f32;
    let (ma, mb) = (mean(a), mean(b));
    let (mut ab, mut aa, mut bb) = (0.0, 0.0, 0.0);
    for (x, y) in a.iter().zip(b) {
        ab += (x - ma) * (y - mb);
        aa += (x - ma) * (x - ma);
        bb += (y - mb) * (y - mb);
    }
    ab / (aa * bb).sqrt()
}

#[test]
fn stochastic_tiling_hides_a_repeat_without_seams_and_keeps_its_normal_map_with_its_colour() {
    const SIZE: u32 = 64;
    // 2 m per repeat at about 39 pixels per metre.
    const PERIOD_PIXELS: usize = 78;
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let mut render = |triplanar: bool, stochastic: bool, normal_map: bool| {
        harness.clear();
        let texel = |x: u32, y: u32| {
            bumps(
                (x as f32 + 0.5) / SIZE as f32,
                (y as f32 + 0.5) / SIZE as f32,
            )
        };
        let mut base = harness.resources.texture(
            "texture/bumps",
            SIZE,
            SIZE,
            &image(SIZE, SIZE, |x, y| {
                let grey = (texel(x, y).0 * 255.0) as u8;
                [grey, grey, grey, 255]
            }),
            TextureWrap::Repeat,
        );
        base.filter = TextureFilter::Linear;
        // Tangent space: x along +u, y up the image (-v); the slopes are per
        // repeat, so a tenth of them keeps the tilt moderate.
        let mut normals = harness.resources.texture(
            "texture/bumps-normal",
            SIZE,
            SIZE,
            &image(SIZE, SIZE, |x, y| {
                let (_, along_u, along_v) = texel(x, y);
                let tilt = [-along_u * 0.1, along_v * 0.1, 1.0];
                let length = tilt.iter().map(|c| c * c).sum::<f32>().sqrt();
                let encode = |c: f32| ((c / length * 0.5 + 0.5) * 255.0).round() as u8;
                [encode(tilt[0]), encode(tilt[1]), encode(tilt[2]), 255]
            }),
            TextureWrap::Repeat,
        );
        normals.filter = TextureFilter::Linear;
        if let Some(payload) = normals.payload.as_mut() {
            payload.color_space = TextureColorSpace::Linear;
        }
        let mut descriptor = material("material/bumps", [1.0; 4], Some("texture/bumps"));
        descriptor.roughness = 1.0;
        descriptor.normal_map = normal_map.then(|| MaterialNormalMapDescriptor {
            texture: normals.id.clone(),
            scale: 1.0,
        });
        // A repeat every 2 m of the 12 × 8 m wall: through its uv, or the
        // triplanar planes' metres.
        descriptor.texture_transform = Some(MaterialTextureTransformDescriptor {
            scale: if triplanar { [0.5, 0.5] } else { [6.0, 4.0] },
            offset: [0.0, 0.0],
        });
        descriptor.triplanar = triplanar.then_some(MaterialTriplanarDescriptor { sharpness: 4.0 });
        descriptor.stochastic_tiling =
            stochastic.then_some(MaterialStochasticTilingDescriptor { contrast: 4.0 });
        harness.apply(vec![
            RenderDiff::DefineTexture { texture: base },
            RenderDiff::DefineTexture { texture: normals },
            RenderDiff::DefineMaterial {
                material: descriptor,
            },
            // A wall wider and taller than the view.
            static_mesh("mesh/wall", facing_quads(1, 12.0, 8.0), "material/bumps"),
            instance(1, None, "mesh/wall", Transform::IDENTITY),
            // From +X, so tilts toward +X brighten.
            sun([-1.0, 0.0, -1.0]),
        ]);
        harness.render(&camera([0.0, 0.0, 4.0], 0.0, 0.0)).1
    };
    let green = |rgba: &[u8], x: usize, y: usize| f32::from(rgba[(y * WIDTH as usize + x) * 4 + 1]);
    let rows = 20..HEIGHT as usize - 20;
    // Repetition: each pixel against the one a repeat to its right.
    let repetition = |rgba: &[u8]| {
        let (mut here, mut there) = (vec![], vec![]);
        for y in rows.clone() {
            for x in 4..WIDTH as usize - PERIOD_PIXELS - 4 {
                here.push(green(rgba, x, y));
                there.push(green(rgba, x + PERIOD_PIXELS, y));
            }
        }
        correlation(&here, &there)
    };
    // Seams: the largest step between neighbouring pixels.
    let largest_step = |rgba: &[u8]| {
        let mut largest = 0.0f32;
        for y in rows.clone() {
            for x in 4..WIDTH as usize - 5 {
                largest = largest
                    .max((green(rgba, x + 1, y) - green(rgba, x, y)).abs())
                    .max((green(rgba, x, y + 1) - green(rgba, x, y)).abs());
            }
        }
        largest
    };
    // Normal map against colour: the shading the map adds should follow the
    // height's slope toward the light, which the colour's own x step shows.
    let consistency = |flat: &[u8], mapped: &[u8]| {
        let (mut slope, mut shading) = (vec![], vec![]);
        for y in rows.clone() {
            for x in 4..WIDTH as usize - 5 {
                slope.push(green(flat, x + 1, y) - green(flat, x, y));
                shading.push(green(mapped, x, y) / green(flat, x, y).max(1.0));
            }
        }
        correlation(&slope, &shading)
    };
    for triplanar in [false, true] {
        let (plain, plain_mapped) = (
            render(triplanar, false, false),
            render(triplanar, false, true),
        );
        let (tiled, tiled_mapped) = (
            render(triplanar, true, false),
            render(triplanar, true, true),
        );
        let path = if triplanar { "triplanar" } else { "uv" };
        let (plain_repeat, tiled_repeat) = (repetition(&plain), repetition(&tiled));
        assert!(
            plain_repeat > 0.99 && tiled_repeat.abs() < 0.3,
            "{path}: correlation a repeat apart {plain_repeat} plain, {tiled_repeat} tiled"
        );
        // Blending patches steepens the texture a little; a seam would jump
        // by the difference between patches, several times more.
        let (plain_step, tiled_step) = (largest_step(&plain), largest_step(&tiled));
        assert!(
            tiled_step < 3.0 * plain_step,
            "{path}: largest step {tiled_step} tiled, {plain_step} plain"
        );
        // Each patch's normals turn with its colour: without that turn the
        // shading would not follow the colour at all (about 0).
        let (plain_follows, tiled_follows) = (
            consistency(&plain, &plain_mapped),
            consistency(&tiled, &tiled_mapped),
        );
        assert!(
            plain_follows < -0.9 && tiled_follows < -0.6,
            "{path}: shading against slope {plain_follows} plain, {tiled_follows} tiled"
        );
    }
    let tiled_mapped = render(false, true, true);
    assert_screenshot("scene_stochastic_tiling", &tiled_mapped);
}

/// A sun far from its light node over a long field of posts, each wider,
/// taller and deeper with distance so its shadow covers a few pixels.
fn sunlit_field(harness: &mut Harness, origin: [f32; 3], posts: &[f32]) {
    let at = |x: f32, y: f32, z: f32| [origin[0] + x, origin[1] + y, origin[2] + z];
    let mut ops = vec![
        RenderDiff::DefineMaterial {
            material: material("material/ground", [0.8, 0.8, 0.78, 1.0], None),
        },
        static_mesh(
            "mesh/ground",
            box_mesh(at(-80.0, -0.1, -260.0), at(80.0, 0.0, 10.0), |_| 0),
            "material/ground",
        ),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(100),
            parent: None,
            light: LightDescriptor::Directional {
                color: [1.0; 3],
                intensity: 3.0,
                enabled: true,
                direction: [-1.0, -1.0, 0.0],
                range: None,
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(101),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [1.0; 3],
                intensity: 0.3,
                enabled: true,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
                range: None,
            },
        },
        instance(1, None, "mesh/ground", Transform::IDENTITY),
    ];
    for (index, &distance) in posts.iter().enumerate() {
        let (width, height, depth) = post_size(distance);
        let asset = format!("mesh/post-{index}");
        ops.push(static_mesh(
            &asset,
            box_mesh(
                at(-width / 2.0, 0.0, -distance - depth / 2.0),
                at(width / 2.0, height, -distance + depth / 2.0),
                |_| 0,
            ),
            "material/ground",
        ));
        ops.push(instance(
            10 + index as u64,
            None,
            &asset,
            Transform::IDENTITY,
        ));
    }
    harness.apply(ops);
}

fn post_size(distance: f32) -> (f32, f32, f32) {
    (1.0 + distance / 30.0, 3.0 + distance / 10.0, distance / 3.0)
}

#[test]
fn a_sun_shadows_the_view_from_near_to_its_range_wherever_its_node_is() {
    let origin = [300.0, 0.0, -200.0];
    let posts = [15.0, 35.0, 70.0, 170.0];
    let options = |shadows| RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    };
    let (mut shadowed, mut plain) = (Harness::new(options(true)), Harness::new(options(false)));
    sunlit_field(&mut shadowed, origin, &posts);
    sunlit_field(&mut plain, origin, &posts);
    let eye = glam::Vec3::new(origin[0], 12.0, origin[2]);
    let pitch = -15f32;
    let mut view = camera(
        [eye.x as f64, eye.y as f64, eye.z as f64],
        0.0,
        f64::from(pitch),
    );
    view.projection = render_host_contracts::RendererCameraProjection::Perspective {
        fov_y_degrees: 60.0,
        near: 0.1,
        far: 500.0,
    };
    let (stats, lit) = shadowed.render(&view);
    assert_eq!(stats.shadow_layers, 4, "{stats:?}");
    assert_screenshot("sun-cascades", &lit);
    let unshadowed = plain.render(&view).1;

    // The ground beside each post, where the sun (travelling -X and down)
    // throws its shadow.
    let forward = glam::Vec3::new(0.0, pitch.to_radians().sin(), -pitch.to_radians().cos());
    let view_proj = glam::camera::rh::proj::directx::perspective(
        60f32.to_radians(),
        WIDTH as f32 / HEIGHT as f32,
        0.1,
        500.0,
    ) * glam::camera::rh::view::look_to_mat4(eye, forward, glam::Vec3::Y);
    let brightness = |pixels: &[u8], point: glam::Vec3| {
        let ndc = view_proj.project_point3(point);
        let x = ((ndc.x * 0.5 + 0.5) * WIDTH as f32) as usize;
        let y = ((0.5 - ndc.y * 0.5) * HEIGHT as f32) as usize;
        let index = (y * WIDTH as usize + x) * 4;
        pixels[index..index + 3]
            .iter()
            .map(|&c| u32::from(c))
            .sum::<u32>()
    };
    for &distance in &posts {
        let (width, height, _) = post_size(distance);
        let shade = glam::Vec3::new(
            origin[0] - width / 2.0 - height / 2.0,
            0.0,
            origin[2] - distance,
        );
        let (with, without) = (brightness(&lit, shade), brightness(&unshadowed, shade));
        if distance < 100.0 {
            assert!(
                with + 60 < without,
                "{distance} m: {with} shadowed, {without} plain"
            );
        } else {
            assert_eq!(with, without, "{distance} m is past the sun's 100 m range");
        }
    }
}

/// The lamp at `x` in a [`lamp_row`].
fn lamp(handle: u64, x: f32, resolution: u32) -> RenderDiff {
    RenderDiff::CreateLight {
        handle: RenderHandle::new(handle),
        parent: None,
        light: LightDescriptor::Point {
            color: [1.0, 0.85, 0.6],
            intensity: 6.0,
            enabled: true,
            position: [x, 1.6, 0.0],
            range: Some(4.0),
            decay: 2.0,
            shadow_intent: LightShadowIntent::Requested,
            shadow: LightShadowSettings {
                resolution,
                ..Default::default()
            },
        },
    }
}

/// Lamps over a floor, each with a crate beside it: `count` along X, 6 m
/// apart, each requesting a shadow at `resolution` (0 for the default).
fn lamp_row(harness: &mut Harness, count: u64, resolution: u32) {
    let mut ops = vec![
        RenderDiff::DefineMaterial {
            material: material("material/floor", [0.75, 0.75, 0.72, 1.0], None),
        },
        static_mesh(
            "mesh/floor",
            box_mesh([-4.0, -0.1, -4.0], [6.0 * count as f32, 0.0, 4.0], |_| 0),
            "material/floor",
        ),
        static_mesh(
            "mesh/crate",
            box_mesh([-0.4, 0.0, -0.4], [0.4, 0.8, 0.4], |_| 0),
            "material/floor",
        ),
        instance(1, None, "mesh/floor", Transform::IDENTITY),
    ];
    for index in 0..count {
        let x = 6.0 * index as f32;
        ops.push(instance(
            100 + index,
            None,
            "mesh/crate",
            transform([x + 0.8, 0.0, 0.0], 0.0, [1.0; 3]),
        ));
        ops.push(lamp(1000 + index, x, resolution));
    }
    harness.apply(ops);
}

#[test]
fn a_shadow_budget_casts_the_nearest_lamps_and_reports_the_rest() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            shadow_budget: Some(12),
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    lamp_row(&mut harness, 4, 0);
    // Near the first two lamps: they cast, the far two are skipped and cast
    // small shadows.
    harness.render(&camera([3.0, 3.0, 6.0], 0.0, -25.0));
    let report = harness.renderer.shadow_report();
    assert_eq!(
        (report.casting, report.casting_small, report.layers),
        (2, 2, 24)
    );
    assert_eq!(report.budget, Some(12));
    assert_eq!(report.skipped, vec![1002, 1003]);
    // Walking to the far end swaps them.
    harness.render(&camera([15.0, 3.0, 6.0], 0.0, -25.0));
    let report = harness.renderer.shadow_report();
    assert_eq!(report.skipped, vec![1000, 1001]);
    assert_eq!(report.casting_small, 2);
    // Without a budget every lamp casts.
    let mut unlimited = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    lamp_row(&mut unlimited, 4, 0);
    unlimited.render(&camera([3.0, 3.0, 6.0], 0.0, -25.0));
    let report = unlimited.renderer.shadow_report();
    assert_eq!((report.casting, report.skipped.len()), (4, 0));
    assert_eq!(report.casting_small, 0);
}

/// A lamp left out of a budget lights the floor before a wall 20 cm thick,
/// and none of it behind, as it does with a shadow of its own.
#[test]
fn a_lamp_past_the_budget_keeps_its_light_behind_a_wall() {
    let draw = |shadows, shadow_budget| {
        let mut harness = Harness::new(RendererOptions {
            default_world_lights: false,
            settings: RendererSettingsDescriptor {
                shadows,
                shadow_budget,
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        });
        lamp_row(&mut harness, 1, 0);
        harness.apply(vec![
            static_mesh(
                "mesh/wall",
                box_mesh([-4.0, 0.0, -0.1], [4.0, 3.0, 0.1], |_| 0),
                "material/floor",
            ),
            instance(
                2,
                None,
                "mesh/wall",
                transform([0.0, 0.0, -1.5], 0.0, [1.0; 3]),
            ),
        ]);
        // From above, the wall across the middle: rows by metres behind it.
        let (_, frame) = harness.render(&camera([0.0, 9.0, -1.5], 0.0, -90.0));
        let row =
            |z: f32| (HEIGHT as f32 * 0.5 * (1.0 - z / 9.0 / 30f32.to_radians().tan())) as u32;
        let across = WIDTH / 2 - 10..WIDTH / 2 + 10;
        let floor = |far, near| mean(&frame, across.clone(), row(far)..row(near))[1];
        let (behind, before) = (floor(1.6, 0.4), floor(-0.4, -1.6));
        let report = harness.renderer.shadow_report();
        (behind, before, (report.casting, report.casting_small))
    };
    let (dark, lit, casting) = draw(true, None);
    let (dark_small, lit_small, small) = draw(true, Some(4));
    let (through, ..) = draw(false, None);
    assert_eq!((casting, small), ((1, 0), (0, 1)));
    assert!(
        through > dark + 40.0,
        "{through} without a shadow, {dark} with"
    );
    assert!((dark_small - dark).abs() < 1.0, "{dark_small} for {dark}");
    assert!((lit_small - lit).abs() < 1.0, "{lit_small} for {lit}");
}

/// #12587: a charge's flash came on before the lamps of its place in the list
/// of lights, and every lamp's maps were drawn again, 107,000 casters in a
/// frame. Its own are, also where the lamps' maps had filled the buffers.
#[test]
fn a_lamp_that_comes_on_before_others_redraws_its_own_maps_alone() {
    let options = || RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    };
    let flash = |harness: &mut Harness| {
        harness.apply(vec![RenderDiff::CreateLight {
            handle: RenderHandle::new(900),
            parent: None,
            light: LightDescriptor::Point {
                color: [1.0, 0.66, 0.34],
                intensity: 20.0,
                enabled: true,
                position: [3.0, 1.2, 1.0],
                range: Some(6.0),
                decay: 2.0,
                shadow_intent: LightShadowIntent::Requested,
                shadow: LightShadowSettings {
                    resolution: 256,
                    ..Default::default()
                },
            },
        }]);
    };
    let eye = camera([12.0, 9.0, 14.0], 0.0, -32.0);
    let mut harness = Harness::new(options());
    // Thirty faces, of the 32 the buffers hold then.
    lamp_row(&mut harness, 5, 256);
    let before = harness.render(&eye).1;
    assert_eq!(harness.renderer.shadow_report().layers, 30);
    flash(&mut harness);
    let lit = harness.render(&eye).1;
    let report = harness.renderer.shadow_report();
    assert_eq!(report.layers, 36);
    assert!((1..=6).contains(&report.rendered_layers), "{report:?}");
    let mut fresh = Harness::new(options());
    lamp_row(&mut fresh, 5, 256);
    flash(&mut fresh);
    assert!(fresh.render(&eye).1 == lit, "as drawn whole");
    assert!(lit != before, "the flash shows");
    harness.apply(vec![RenderDiff::Destroy {
        handle: RenderHandle::new(900),
    }]);
    let after = harness.render(&eye).1;
    assert_eq!(harness.renderer.shadow_report().rendered_layers, 0);
    assert!(after == before, "as before it");
}

#[test]
fn shadow_layers_report_their_gpu_time_and_atlas_bytes() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    lamp_row(&mut harness, 2, 0);
    let eye = camera([3.0, 3.0, 6.0], 0.0, -25.0);
    harness.render(&eye);
    let report = harness.renderer.shadow_report();
    // Two lamps' twelve faces, 512 tiles on one 2048² depth page.
    assert_eq!((report.layers, report.rendered_layers), (12, 12));
    assert_eq!(report.atlas_bytes, 2048 * 2048 * 4);
    // A still scene reuses its layers; forcing a re-render draws them all.
    harness.render(&eye);
    assert_eq!(harness.renderer.shadow_report().rendered_layers, 0);
    harness.renderer.rerender_shadows();
    harness.render(&eye);
    let report = harness.renderer.shadow_report();
    assert_eq!(report.rendered_layers, 12);
    assert!(report.rendered_casters > 0);
    for _ in 0..4 {
        harness.renderer.rerender_shadows();
        harness.render(&eye);
    }
    let readout = harness.renderer.gpu_readout();
    let shadows = readout
        .passes
        .iter()
        .find(|timing| timing.pass == "shadows")
        .expect("a shadows pass");
    if readout.timestamps {
        assert!(shadows.timed_frames > 0 && shadows.median_gpu_ms > 0.0);
    }
    // Shadows turned off: the pass no longer runs, and reads no time.
    harness.renderer.set_options(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    harness.render(&eye);
    let readout = harness.renderer.gpu_readout();
    let shadows = readout
        .passes
        .iter()
        .find(|timing| timing.pass == "shadows")
        .expect("a shadows pass");
    assert_eq!(shadows.timed_frames, 0, "{shadows:?}");
}

/// The frames `gpu.passes` takes each pass's median over.
const READOUT_FRAMES: usize = 120;

#[test]
fn a_pass_that_stops_running_drops_out_of_the_readout_window() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    lamp_row(&mut harness, 2, 0);
    let eye = camera([3.0, 3.0, 6.0], 0.0, -25.0);
    for _ in 0..4 {
        harness.renderer.rerender_shadows();
        harness.render(&eye);
    }
    let pass = |harness: &Harness, name: &str| {
        harness
            .renderer
            .gpu_readout()
            .passes
            .into_iter()
            .find(|timing| timing.pass == name)
            .unwrap_or_else(|| panic!("a {name} pass"))
    };
    if !harness.renderer.gpu_readout().timestamps {
        return;
    }
    assert!(pass(&harness, "shadows").timed_frames > 0);
    // A still scene keeps its shadow layers, so the pass stops running
    // while the world goes on drawing.
    for _ in 0..READOUT_FRAMES / 2 {
        harness.render(&eye);
    }
    assert_eq!(harness.renderer.shadow_report().rendered_layers, 0);
    let shadows = pass(&harness, "shadows");
    assert!(
        (1..=4).contains(&shadows.timed_frames),
        "within the window the frames it ran still count: {shadows:?}"
    );
    // The window counts back from the newest frame whose time has come
    // back, which trails the frame drawn by its readback: a few frames more.
    for _ in 0..READOUT_FRAMES / 2 + 4 {
        harness.render(&eye);
    }
    let shadows = pass(&harness, "shadows");
    assert_eq!(
        (shadows.timed_frames, shadows.median_gpu_ms),
        (0, 0.0),
        "a pass that did not run in the window reads as not run"
    );
    assert!(pass(&harness, "world").timed_frames > READOUT_FRAMES / 2);
}

/// A lamp over a floor ringed with thirty static crates, and one crate at
/// `x` that a product moves (handle 99).
fn crowded_lamp(harness: &mut Harness, x: f32) {
    let mut ops = vec![
        RenderDiff::DefineMaterial {
            material: material("material/floor", [0.7, 0.7, 0.7, 1.0], None),
        },
        static_mesh(
            "mesh/floor",
            box_mesh([-6.0, -0.1, -6.0], [6.0, 0.0, 6.0], |_| 0),
            "material/floor",
        ),
        static_mesh(
            "mesh/crate",
            box_mesh([-0.2, 0.0, -0.2], [0.2, 0.5, 0.2], |_| 0),
            "material/floor",
        ),
        instance(1, None, "mesh/floor", Transform::IDENTITY),
        instance(
            99,
            None,
            "mesh/crate",
            transform([x, 0.0, 0.8], 0.0, [1.0; 3]),
        ),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(1000),
            parent: None,
            light: LightDescriptor::Point {
                color: [1.0, 0.85, 0.6],
                intensity: 8.0,
                enabled: true,
                position: [0.0, 1.8, 0.0],
                range: Some(5.0),
                decay: 2.0,
                shadow_intent: LightShadowIntent::Requested,
                shadow: LightShadowSettings::default(),
            },
        },
    ];
    for index in 0..30 {
        let angle = index as f32 * std::f32::consts::TAU / 30.0;
        ops.push(instance(
            100 + index,
            None,
            "mesh/crate",
            transform([2.2 * angle.cos(), 0.0, 2.2 * angle.sin()], 0.0, [1.0; 3]),
        ));
    }
    harness.apply(ops);
}

#[test]
fn a_moving_caster_redraws_only_itself_over_its_layers_cached_static_casters() {
    let options = || RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    };
    let eye = camera([0.0, 4.0, 5.0], 0.0, -40.0);
    let mut moving = Harness::new(options());
    crowded_lamp(&mut moving, -0.6);
    moving.render(&eye);
    let shift = |harness: &mut Harness, x: f32| {
        harness.apply(vec![RenderDiff::Update {
            handle: RenderHandle::new(99),
            transform: Some(transform([x, 0.0, 0.8], 0.0, [1.0; 3])),
            material: None,
            visible: None,
            metadata: None,
        }]);
    };
    // The first move turns the crate dynamic: its layers render their
    // static casters once into the static cache.
    shift(&mut moving, -0.5);
    moving.render(&eye);
    assert!(moving.renderer.shadow_report().static_cache_bytes > 0);
    // Each later move redraws only the crate in the layers it is in.
    let mut last = Vec::new();
    for step in 0..3 {
        shift(&mut moving, -0.4 + 0.1 * step as f32);
        last = moving.render(&eye).1;
        let report = moving.renderer.shadow_report();
        assert!(report.rendered_layers > 0, "the crate's layers re-render");
        assert_eq!(
            report.rendered_casters, report.rendered_layers,
            "one caster drawn per re-rendered layer: {report:?}"
        );
    }
    // The same scene drawn whole from the start: the same picture.
    let mut whole = Harness::new(options());
    crowded_lamp(&mut whole, -0.2);
    let fresh = whole.render(&eye).1;
    assert!(whole.renderer.shadow_report().rendered_casters > 6);
    assert_eq!(last, fresh, "restored static depth draws today's shadows");
}

/// The static cache takes the pages of the atlas that hold a moving caster's
/// layers alone, one a frame, and every frame meanwhile draws the shadows it
/// would without one.
#[test]
fn the_static_cache_comes_a_page_a_frame_where_casters_move() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    crowded_lamp(&mut harness, -0.6);
    // Each of the lamp's six faces takes a page; the crate moves in two, under
    // it and beside.
    harness.apply(vec![
        RenderDiff::Destroy {
            handle: RenderHandle::new(1000),
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(1000),
            parent: None,
            light: LightDescriptor::Point {
                color: [1.0, 0.85, 0.6],
                intensity: 8.0,
                enabled: true,
                position: [0.0, 1.8, 0.0],
                range: Some(5.0),
                decay: 2.0,
                shadow_intent: LightShadowIntent::Requested,
                shadow: LightShadowSettings {
                    resolution: 2048,
                    ..LightShadowSettings::default()
                },
            },
        },
    ]);
    let eye = camera([0.0, 4.0, 5.0], 0.0, -40.0);
    let mut moved = |step: u32| {
        harness.apply(vec![RenderDiff::Update {
            handle: RenderHandle::new(99),
            transform: Some(transform([0.1 * step as f32, 0.0, 1.55], 0.0, [1.0; 3])),
            material: None,
            visible: None,
            metadata: None,
        }]);
        let picture = harness.render(&eye).1;
        let report = harness.renderer.shadow_report();
        assert_eq!(picture, harness.render_fresh(&eye).1, "move {step}");
        report
    };
    assert_eq!(moved(0).static_cache_bytes, 0, "before it moves in a layer");
    assert_eq!(moved(1).static_cache_bytes, PAGE_BYTES);
    assert_eq!(moved(2).static_cache_bytes, 2 * PAGE_BYTES);
    let settled = moved(3);
    assert_eq!(settled.static_cache_bytes, 2 * PAGE_BYTES);
    assert_eq!(settled.atlas_bytes, 8 * PAGE_BYTES);
    assert_eq!((settled.rendered_layers, settled.rendered_casters), (2, 2));
}

#[test]
fn many_shadowed_lamps_share_atlas_pages_by_resolution() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    // Forty-four lamps' 264 faces: more layers than one array could hold
    // before, in seventeen pages of sixteen 512 tiles.
    lamp_row(&mut harness, 44, 0);
    let (stats, pixels) = harness.render(&camera([3.0, 3.0, 6.0], 0.0, -25.0));
    let report = harness.renderer.shadow_report();
    assert_eq!((report.layers, report.pages), (264, 17));
    assert_eq!(stats.shadow_layers, 264);
    // The first lamp's crate still shadows the floor beside it.
    let mut plain = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    lamp_row(&mut plain, 44, 0);
    let unshadowed = plain.render(&camera([3.0, 3.0, 6.0], 0.0, -25.0)).1;
    let darker = pixels
        .as_chunks::<4>()
        .0
        .iter()
        .zip(unshadowed.as_chunks::<4>().0)
        .filter(|(lit, plain)| {
            let sum = |pixel: &[u8; 4]| pixel[..3].iter().map(|&c| u32::from(c)).sum::<u32>();
            sum(plain) > sum(lit) + 30
        })
        .count();
    assert!(darker > 200, "{darker} shadowed pixels");
    // Their pages go with them: the next place holds what its own lamp needs.
    assert_eq!(report.atlas_bytes, 32 * PAGE_BYTES);
    harness.clear();
    let eye = camera([3.0, 3.0, 6.0], 0.0, -25.0);
    harness.render(&eye);
    assert!(harness.renderer.shadow_report().atlas_bytes <= PAGE_BYTES);
    lamp_row(&mut harness, 1, 0);
    let picture = harness.render(&eye).1;
    assert_eq!(harness.renderer.shadow_report().atlas_bytes, PAGE_BYTES);
    assert_eq!(picture, harness.render_fresh(&eye).1);
    // Nor does it take the page of its size behind others, when it comes in
    // the very frame the last place's lamps go.
    harness.clear();
    lamp_row(&mut harness, 1, 2048);
    harness.apply(vec![lamp(2000, 6.0, 512)]);
    harness.render(&eye);
    assert_eq!(harness.renderer.shadow_report().atlas_bytes, 8 * PAGE_BYTES);
    harness.clear();
    lamp_row(&mut harness, 1, 512);
    let picture = harness.render(&eye).1;
    assert_eq!(harness.renderer.shadow_report().atlas_bytes, PAGE_BYTES);
    assert_eq!(picture, harness.render_fresh(&eye).1);
    // A 2048 lamp takes a page of its own; a 256 one a sixty-fourth.
    let mut sized = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    lamp_row(&mut sized, 1, 2048);
    sized.render(&camera([3.0, 3.0, 6.0], 0.0, -25.0));
    assert_eq!(sized.renderer.shadow_report().pages, 6);
    let mut small = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    lamp_row(&mut small, 1, 200);
    small.render(&camera([3.0, 3.0, 6.0], 0.0, -25.0));
    assert_eq!(small.renderer.shadow_report().pages, 1);
}

#[test]
fn a_soft_light_filters_its_shadow_edges_differently() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    let mut render = |soft| {
        harness.clear();
        lamp_row(&mut harness, 1, 0);
        if soft {
            harness.apply(vec![RenderDiff::UpdateLight {
                handle: RenderHandle::new(1000),
                light: LightDescriptor::Point {
                    color: [1.0, 0.85, 0.6],
                    intensity: 6.0,
                    enabled: true,
                    position: [0.0, 1.6, 0.0],
                    range: Some(4.0),
                    decay: 2.0,
                    shadow_intent: LightShadowIntent::Requested,
                    shadow: LightShadowSettings {
                        soft: true,
                        ..Default::default()
                    },
                },
            }]);
        }
        harness.render(&camera([1.5, 2.5, 3.0], 0.0, -40.0)).1
    };
    let (hard, soft) = (render(false), render(true));
    // The 5×5 filter changes the shadow's edge pixels.
    let differing = |pixels: &[u8], other: &[u8]| {
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .zip(other.as_chunks::<4>().0)
            .filter(|(a, b)| a[..3] != b[..3])
            .count()
    };
    assert!(
        differing(&hard, &soft) > 50,
        "the filters draw the same image"
    );
}

fn pixel_at(frame: &[u8], x: u32, y: u32) -> [u8; 4] {
    let at = ((y * WIDTH + x) * 4) as usize;
    frame[at..at + 4].try_into().unwrap()
}

/// Pixels whose green channel differs by more than a shade between two frames.
fn differing_pixels(a: &[u8], b: &[u8]) -> usize {
    a.as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
        .filter(|(a, b)| a[1].abs_diff(b[1]) > 8)
        .count()
}

#[test]
fn a_part_that_does_not_cast_throws_no_shadow_and_still_receives_them() {
    let frame = |casting: ShadowCasting, shadows: bool| {
        let mut harness = Harness::new(RendererOptions {
            default_world_lights: false,
            settings: RendererSettingsDescriptor {
                shadows,
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        });
        shadow_scene(&mut harness);
        // The crates are recreated with the casting asked for; the floor
        // keeps casting into the layers.
        for handle in [2, 3] {
            harness.apply(vec![RenderDiff::Destroy {
                handle: RenderHandle::new(handle),
            }]);
            let mut held = instance(handle, None, "mesh/crate", Transform::IDENTITY);
            let RenderDiff::CreateStaticMeshInstance { instance: held, .. } = &mut held else {
                unreachable!()
            };
            held.shadow_casting = casting;
            held.transform = if handle == 2 {
                transform([-1.5, 0.0, -1.0], 20.0, [1.0; 3])
            } else {
                transform([1.2, 0.0, 0.5], -15.0, [1.0, 1.6, 1.0])
            };
            let descriptor = held.clone();
            harness.apply(vec![RenderDiff::CreateStaticMeshInstance {
                handle: RenderHandle::new(handle),
                parent: None,
                instance: descriptor,
            }]);
        }
        harness.render(&camera([0.0, 4.5, 6.5], 0.0, -32.0)).1
    };
    let unshadowed = frame(ShadowCasting::Cast, false);
    let cast = frame(ShadowCasting::Cast, true);
    let none = frame(ShadowCasting::None, true);
    let cast_shadow = differing_pixels(&cast, &unshadowed);
    let no_shadow = differing_pixels(&none, &unshadowed);
    assert!(
        cast_shadow > 400,
        "casting crates darken the floor: {cast_shadow} pixels"
    );
    assert!(
        no_shadow < cast_shadow / 8,
        "crates that do not cast leave the floor as lit as without shadows: {no_shadow} vs {cast_shadow} pixels"
    );
}

#[test]
fn a_hemisphere_light_lights_up_faces_in_sky_colour_and_down_faces_in_ground_colour() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    harness.apply(vec![
        RenderDiff::DefineMaterial {
            material: material("material/plaster", [0.85, 0.85, 0.85, 1.0], None),
        },
        static_mesh(
            "mesh/floor",
            box_mesh([-8.0, -0.2, -8.0], [8.0, 0.0, 8.0], |_| 0),
            "material/plaster",
        ),
        static_mesh(
            "mesh/ceiling",
            box_mesh([-8.0, 3.0, -8.0], [8.0, 3.2, 8.0], |_| 0),
            "material/plaster",
        ),
        instance(1, None, "mesh/floor", Transform::IDENTITY),
        instance(2, None, "mesh/ceiling", Transform::IDENTITY),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(10),
            parent: None,
            light: LightDescriptor::Hemisphere {
                color: [0.2, 0.4, 1.0],
                ground_color: [1.0, 0.4, 0.1],
                intensity: 2.0,
                enabled: true,
            },
        },
    ]);
    let frame = harness.render(&camera([0.0, 1.5, 6.0], 0.0, 0.0)).1;
    let floor = pixel_at(&frame, WIDTH / 2, HEIGHT - 4);
    let ceiling = pixel_at(&frame, WIDTH / 2, 4);
    assert!(
        floor[2] > floor[0] + 40,
        "the floor faces the sky and takes its blue: {floor:?}"
    );
    assert!(
        ceiling[0] > ceiling[2] + 40,
        "the ceiling faces the ground and takes its orange: {ceiling:?}"
    );

    harness.apply(vec![RenderDiff::UpdateLight {
        handle: RenderHandle::new(10),
        light: LightDescriptor::Hemisphere {
            color: [0.2, 0.4, 1.0],
            ground_color: [1.0, 0.4, 0.1],
            intensity: 2.0,
            enabled: false,
        },
    }]);
    let dark = harness.render(&camera([0.0, 1.5, 6.0], 0.0, 0.0)).1;
    assert!(
        pixel_at(&dark, WIDTH / 2, HEIGHT - 4)[2] < 8,
        "a disabled hemisphere light lights nothing"
    );
}

/// The centre pixel of a box in `material`, lit by a dim ambient light only;
/// `textures` are 2×2 solid textures admitted under the given ids.
fn material_centre(
    harness: &mut Harness,
    material: RenderMaterialDescriptor,
    textures: &[(&str, [u8; 4])],
) -> [u8; 4] {
    harness.clear();
    let mut ops: Vec<RenderDiff> = textures
        .iter()
        .map(|(id, rgba)| RenderDiff::DefineTexture {
            texture: harness
                .resources
                .texture(id, 2, 2, &rgba.repeat(4), TextureWrap::Repeat),
        })
        .collect();
    ops.extend([
        RenderDiff::DefineMaterial { material },
        static_mesh(
            "mesh/slab",
            box_mesh([-2.0, -0.5, -2.0], [2.0, 0.5, 2.0], |_| 0),
            "material/slab",
        ),
        instance(1, None, "mesh/slab", Transform::IDENTITY),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(10),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [1.0; 3],
                intensity: 0.25,
                enabled: true,
                range: None,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        },
    ]);
    harness.apply(ops);
    let frame = harness.render(&camera([0.0, 3.0, 4.0], 0.0, -36.0)).1;
    pixel_at(&frame, WIDTH / 2, HEIGHT / 2)
}

/// `material_centre` under a directional light that the slab's top face
/// mirrors into the camera, instead of the dim ambient alone.
fn lit_material_centre(
    harness: &mut Harness,
    material: RenderMaterialDescriptor,
    textures: &[(&str, [u8; 4])],
) -> [u8; 4] {
    let textures: Vec<_> = textures
        .iter()
        .map(|(id, rgba)| (*id, 2, rgba.repeat(4)))
        .collect();
    let frame = lit_material_frame(harness, material, &textures);
    pixel_at(&frame, WIDTH / 2, HEIGHT / 2)
}

/// The frame `lit_material_centre` reads, with `textures` as (id, width,
/// rgba) square textures. The slab's top face maps texture u along world x,
/// so u = 0.5 falls on the frame's centre column.
fn lit_material_frame(
    harness: &mut Harness,
    material: RenderMaterialDescriptor,
    textures: &[(&str, u32, Vec<u8>)],
) -> Vec<u8> {
    harness.clear();
    let mut ops: Vec<RenderDiff> = textures
        .iter()
        .map(|(id, size, rgba)| RenderDiff::DefineTexture {
            texture: harness
                .resources
                .texture(id, *size, *size, rgba, TextureWrap::Repeat),
        })
        .collect();
    ops.extend([
        RenderDiff::DefineMaterial { material },
        static_mesh(
            "mesh/slab",
            box_mesh([-2.0, -0.5, -2.0], [2.0, 0.5, 2.0], |_| 0),
            "material/slab",
        ),
        instance(1, None, "mesh/slab", Transform::IDENTITY),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(10),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [1.0; 3],
                intensity: 0.1,
                enabled: true,
                range: None,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(11),
            parent: None,
            light: LightDescriptor::Directional {
                color: [1.0; 3],
                intensity: 3.0,
                enabled: true,
                // The camera at (0, 3, 4) mirrored about the top face's normal.
                direction: [0.0, -3.0, 4.0],
                range: None,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        },
    ]);
    harness.apply(ops);
    harness.render(&camera([0.0, 3.0, 4.0], 0.0, -36.0)).1
}

#[test]
fn an_orm_map_sets_roughness_and_metalness_per_texel_and_a_white_one_changes_nothing() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    // A rough grey dielectric whose roughness and metalness the map may lower.
    let mut plain = material("material/slab", [0.6, 0.6, 0.6, 1.0], None);
    plain.roughness = 1.0;
    plain.metalness = 1.0;
    let orm = |texture: &str, strength: f32| {
        let mut material = plain.clone();
        material.occlusion_map =
            Some(MaterialOcclusionMapDescriptor::occlusion_roughness_metalness(texture, strength));
        material
    };
    // A white map leaves every channel at the material's own values.
    let reference = lit_material_centre(&mut harness, plain.clone(), &[]);
    let white = lit_material_centre(
        &mut harness,
        orm("texture/white", 1.0),
        &[("texture/white", [255; 4])],
    );
    assert_eq!(white, reference, "a white ORM map changes nothing");

    // Green 0.05 makes the metal glossy: the mirrored light shows at the
    // centre; green 1 keeps it matte. Blue 0 makes a dielectric of it, which
    // the directional light lights diffusely instead.
    let glossy = lit_material_centre(
        &mut harness,
        orm("texture/glossy", 1.0),
        &[("texture/glossy", [255, 13, 255, 255])],
    );
    let matte = lit_material_centre(
        &mut harness,
        orm("texture/matte", 1.0),
        &[("texture/matte", [255, 255, 255, 255])],
    );
    assert!(
        glossy[1] > matte[1] + 60,
        "the map's green lowers the roughness into a highlight: glossy {glossy:?} against matte {matte:?}"
    );
    let dielectric = lit_material_centre(
        &mut harness,
        orm("texture/dielectric", 1.0),
        &[("texture/dielectric", [255, 255, 0, 255])],
    );
    assert_ne!(dielectric, matte, "the map's blue sets the metalness");

    // One map, two regions: glossy metal where u < 0.5, rough dielectric
    // where u >= 0.5. Each side of the slab draws as its region's own uniform
    // map, so the map is read per texel through the mesh's UVs.
    const SIZE: u32 = 16;
    const GLOSSY: [u8; 4] = [255, 13, 255, 255];
    const DIELECTRIC: [u8; 4] = [255, 255, 0, 255];
    let split: Vec<u8> = (0..SIZE * SIZE)
        .flat_map(|texel| {
            if texel % SIZE < SIZE / 2 {
                GLOSSY
            } else {
                DIELECTRIC
            }
        })
        .collect();
    let uniform = |rgba: [u8; 4]| rgba.repeat((SIZE * SIZE) as usize);
    let mut frame = |rgba: Vec<u8>| {
        lit_material_frame(
            &mut harness,
            orm("texture/orm", 1.0),
            &[("texture/orm", SIZE, rgba)],
        )
    };
    let (two_region, all_glossy, all_dielectric) = (
        frame(split),
        frame(uniform(GLOSSY)),
        frame(uniform(DIELECTRIC)),
    );
    // Columns either side of the centre, on the top face.
    let (left, right) = (WIDTH / 2 - 24, WIDTH / 2 + 24);
    for column in [left, right] {
        assert_ne!(
            pixel_at(&all_glossy, column, HEIGHT / 2),
            pixel_at(&all_dielectric, column, HEIGHT / 2),
            "the two regions draw differently at column {column}"
        );
    }
    assert_eq!(
        pixel_at(&two_region, left, HEIGHT / 2),
        pixel_at(&all_glossy, left, HEIGHT / 2),
        "the u < 0.5 region draws as glossy metal"
    );
    assert_eq!(
        pixel_at(&two_region, right, HEIGHT / 2),
        pixel_at(&all_dielectric, right, HEIGHT / 2),
        "the u >= 0.5 region draws as a rough dielectric"
    );

    // Red is the occlusion, scaled by the strength.
    let dim = material_centre(&mut harness, plain.clone(), &[]);
    let occluded = material_centre(
        &mut harness,
        orm("texture/dark", 1.0),
        &[("texture/dark", [0, 255, 255, 255])],
    );
    let half = material_centre(
        &mut harness,
        orm("texture/dark", 0.5),
        &[("texture/dark", [0, 255, 255, 255])],
    );
    assert!(
        occluded[1] < half[1] && half[1] < dim[1],
        "the map's red darkens the ambient by the strength: {occluded:?} < {half:?} < {dim:?}"
    );
}

#[test]
fn material_request_features_draw_unlit_colour_mask_emission_by_the_map_and_darken_by_occlusion() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    });
    let plain = material("material/slab", [0.2, 0.8, 0.2, 1.0], None);
    let dim = material_centre(&mut harness, plain.clone(), &[]);
    let mut unlit = plain.clone();
    unlit.unlit = true;
    let flat = material_centre(&mut harness, unlit, &[]);
    assert!(
        flat[1] > 200 && flat[1] > dim[1] + 100,
        "an unlit material draws its colour whatever the light: {flat:?} against {dim:?} lit by a dim ambient"
    );

    let mut glowing = plain.clone();
    glowing.emission_color = [1.0, 0.5, 0.0];
    glowing.emission_intensity = 4.0;
    let glow = material_centre(&mut harness, glowing.clone(), &[]);
    let mut masked = glowing;
    masked.emission_map = Some(MaterialEmissionMapDescriptor {
        texture: "texture/black".to_owned(),
    });
    let dark = material_centre(&mut harness, masked, &[("texture/black", [0, 0, 0, 255])]);
    assert!(
        glow[0] > 200 && dark[0] < glow[0] / 3,
        "a black emission map masks the emission: {dark:?} against {glow:?}"
    );

    let mut occluded = plain;
    occluded.occlusion_map = Some(MaterialOcclusionMapDescriptor::occlusion("texture/grey"));
    let shaded = material_centre(
        &mut harness,
        occluded,
        &[("texture/grey", [64, 64, 64, 255])],
    );
    assert!(
        shaded[1] < dim[1] * 3 / 4,
        "a grey occlusion map darkens the ambient light: {shaded:?} against {dim:?}"
    );
}
