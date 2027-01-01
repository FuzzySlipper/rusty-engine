//! Debris, the voxels an edit took out (`debris/`): it looks as the voxels
//! did, bounces off voxels no view sees, and goes on in another renderer.

mod support;

use std::collections::BTreeMap;
use std::sync::Arc;

use core_space::ChunkDims;
use core_voxel::{VoxelState, VoxelValue};
use render_model::*;
use render_presentation::{
    DebrisGround, DebrisLook, DebrisPiece, DebrisPose, DebrisProjectionOp, DebrisThrow,
    PresentationFrameDiff, PresentationOp, PresentationOpMeta,
};
use render_projection::{cube_mesh, voxel_material_id, CubeMeshCells, VoxelBodyLook};
use render_wgpu::{OffscreenTarget, RendererOptions};
use support::*;
use svc_volume::VoxelBody;

const NO_ENTITIES: &dyn Fn(u64) -> Option<[f32; 3]> = &|_| None;
const CELL: f32 = 0.25;
const TEXTURE_ORIGIN: [i64; 3] = [5, -3, 2];

fn stage(samples: u32) -> Harness {
    stage_with(samples, AmbientOcclusionMode::Disabled)
}

fn stage_with(samples: u32, ambient_occlusion: AmbientOcclusionMode) -> Harness {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            ambient_occlusion,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    harness.target = OffscreenTarget::new(&harness.gpu, 640, 360, samples);
    let bark: Vec<u8> = (0..32 * 32)
        .flat_map(|at| match (at % 32 / 8 + at / 32 / 8) % 2 {
            0 => [240, 200, 150, 255],
            _ => [130, 90, 60, 255],
        })
        .collect();
    let texture = (harness.resources).texture("texture/bark", 32, 32, &bark, TextureWrap::Repeat);
    let materials = materials(texture.version, texture.identity.as_deref().unwrap());
    let mut ops = vec![
        RenderDiff::DefineTexture { texture },
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [0.3, 0.4, 0.6, 1.0],
        }),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(80),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [1.0; 3],
                intensity: 0.8,
                enabled: true,
                range: None,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        },
        directional([-0.6, -0.7, -0.35], false),
        directional_from(79, [0.5, 0.2, -0.6]),
    ];
    ops.extend(
        materials
            .into_values()
            .map(|material| RenderDiff::DefineMaterial { material }),
    );
    harness.apply(ops);
    harness
}

/// A second light, from the other side.
fn directional_from(handle: u64, direction: [f32; 3]) -> RenderDiff {
    match directional(direction, false) {
        RenderDiff::CreateLight { parent, light, .. } => RenderDiff::CreateLight {
            handle: RenderHandle::new(handle),
            parent,
            light,
        },
        other => other,
    }
}

/// Bark on every side, bark that glows, tinted glass, and plain stone.
fn materials(
    texture_version: u32,
    texture_identity: &str,
) -> BTreeMap<u16, RenderMaterialDescriptor> {
    let bark = |slot: u16, tint| {
        let mut bark = material(&voxel_material_id(slot), tint, Some("texture/bark"));
        bark.voxel_surface = Some(VoxelSurfaceDescriptor {
            schema_version: 1,
            filter: TextureFilter::Nearest,
            wrap: TextureWrap::Repeat,
            alpha_mode: VoxelSurfaceAlphaModeDescriptor::Opaque,
            mapping: VoxelSurfaceMappingDescriptor::Repeat {
                texture: "texture/bark".to_owned(),
                texture_version,
                texture_identity: texture_identity.to_owned(),
                tile_scale_cells: [1.5; 2],
                tile_origin_cells: [0.0; 2],
            },
        });
        bark
    };
    let mut ember = bark(2, [0.9, 0.5, 0.3, 1.0]);
    ember.emission_color = [0.6, 0.2, 0.05];
    ember.emission_intensity = 1.0;
    let mut glass = material(&voxel_material_id(3), [0.5, 0.8, 0.9, 0.4], None);
    glass.alpha_mode = MaterialAlphaModeDescriptor::Blend;
    let stone = material(&voxel_material_id(4), [0.6, 0.6, 0.55, 1.0], None);
    BTreeMap::from([(1, bark(1, [1.0; 4])), (2, ember), (3, glass), (4, stone)])
}

/// Four voxels apart from each other, of a slot each, some of them turned.
fn cells() -> [([u32; 3], u16, u16); 4] {
    [
        ([0, 0, 0], 1, 1),
        ([2, 1, 0], 2, 0),
        ([4, 0, 1], 3, 0),
        ([6, 1, 0], 4, 3),
    ]
}

const POSE: DebrisPose = DebrisPose {
    position: [-0.85, 1.4, -1.3],
    // 0.5 radians about the vertical.
    rotation: [0.0, 0.247_404, 0.0, 0.968_912_4],
};

fn eye() -> render_host_contracts::RendererCompositionCamera {
    named_camera("eye", [0.0, 1.8, 0.0], 0.0, -6.0)
}

fn told(harness: &mut Harness, ops: Vec<DebrisProjectionOp>) {
    let meta = PresentationOpMeta::new(0);
    let ops = ops
        .into_iter()
        .map(|op| PresentationOp::Debris { meta, op });
    let frame = PresentationFrameDiff::from_ops(ops.collect());
    let issues = (harness.renderer).apply_presentation(&frame, &harness.resources, NO_ENTITIES);
    assert!(issues.is_empty(), "{issues:?}");
    harness.renderer.settle_prepared();
}

fn look(slot: u16, turns: u8) -> DebrisLook {
    let id: Arc<str> = voxel_material_id(slot).into();
    DebrisLook {
        materials: [0; 6].map(|_| id.clone()),
        turns,
        tile_origin: TEXTURE_ORIGIN.map(|cell| cell as f32),
        restitution: 0.3,
        friction: 0.6,
    }
}

/// The voxels of `stage` as a mesh, or as the debris they are at first.
fn picture(harness: &mut Harness, debris: bool) -> Vec<u8> {
    if debris {
        told(
            harness,
            vec![DebrisProjectionOp::Throw(DebrisThrow {
                throw: 1,
                pose: POSE,
                cell_size: CELL,
                seed: 1,
                spin: [0.0; 3],
                tumble: 0.0,
                gravity: [0.0; 3],
                seconds: [9.0; 2],
                looks: (cells().iter())
                    .map(|(_, slot, state)| look(*slot, *state as u8))
                    .collect(),
                pieces: (cells().iter().zip(0..))
                    .map(|((cell, ..), look)| {
                        DebrisPiece {
                            cell: cell.map(|along| along as i16),
                            look,
                            velocity: [0.0; 3],
                            half: None,
                        }
                        .pack()
                    })
                    .collect(),
            })],
        );
        assert_eq!(harness.renderer.debris_count(), 4);
    } else {
        let mut values = vec![VoxelValue::EMPTY; 8 * 2 * 2];
        for ([x, y, z], slot, state) in cells() {
            let state = VoxelState::from_raw(state).unwrap();
            values[(x + 8 * (y + 2 * z)) as usize] = VoxelValue::solid_raw(slot).with_state(state);
        }
        let dims = ChunkDims::new(8, 2, 2).unwrap();
        let body = VoxelBody::new(dims, f64::from(CELL), &values).unwrap();
        let look = VoxelBodyLook {
            materials: [1, 2, 3, 4]
                .map(|slot| (slot, voxel_material_id(slot)))
                .into(),
            ..VoxelBodyLook::default()
        };
        let cells = CubeMeshCells {
            cells: body.cells(),
            cell_size: f64::from(CELL),
            foot: [0; 3],
            texture_origin: TEXTURE_ORIGIN,
            doublings: 0,
        };
        let materials = materials(1, "");
        let period = |id: &str| {
            let mut all = materials.values();
            all.find(|material| material.id == id)?.voxel_tile_period()
        };
        let mesh = cube_mesh(cells, &look, period).unwrap().unwrap();
        let mut stands = transform(POSE.position, 0.0, [1.0; 3]);
        stands.rotation = POSE.rotation;
        harness.apply(vec![
            RenderDiff::DefineStaticMesh {
                asset: StaticMeshAsset {
                    asset: "mesh/cells".to_owned(),
                    payload: mesh.payload,
                    material_slots: mesh.materials,
                    collision: MeshCollisionPolicy::VisualOnly,
                    deferred: false,
                },
            },
            instance(1, None, "mesh/cells", stands),
        ]);
    }
    harness.render(&eye()).1
}

#[test]
fn a_voxel_looks_the_same_as_it_breaks_out() {
    // The occlusion reads the depth of what the view shows, debris too.
    let (none, screen) = (
        AmbientOcclusionMode::Disabled,
        AmbientOcclusionMode::ScreenSpace,
    );
    let empty = stage(1).render(&eye()).1;
    for (samples, occlusion) in [(1, none), (4, none), (1, screen), (4, screen)] {
        let stood = picture(&mut stage_with(samples, occlusion), false);
        let flies = picture(&mut stage_with(samples, occlusion), true);
        let case = format!("{samples}-{occlusion:?}");
        keep_sized(&format!("debris-stood-{case}"), 640, 360, &stood);
        keep_sized(&format!("debris-flies-{case}"), 640, 360, &flies);
        assert!(differing_pixels(&stood, &empty) > 8_000, "the voxels show");
        let apart = differing_pixels(&stood, &flies);
        assert!(apart < 20, "{apart} pixels differ: {case}");
    }
}

/// What blends reads the opaque scene, each kind its own way: glass flies
/// after water or a pane that reflects the scene as it does after nothing, and
/// so do voxels of such materials themselves.
#[test]
fn glass_flies_in_front_of_water_and_panes() {
    let water = MaterialWaterDescriptor {
        shallow_color: [0.3, 0.9, 0.8],
        deep_color: [0.0, 0.05, 0.3],
        depth_scale: 1.0,
        shoreline_width: 0.0,
        foam_threshold: 0.0,
        foam_scroll: [0.0; 2],
        normal_scroll_a: [0.0; 2],
        normal_scroll_b: [0.0; 2],
        wave_scale: 4.0,
        foam_texture: None,
        ripple_texture: None,
        ripple_scale: 1.0,
        absorption_color: [1.0; 3],
        absorption_distance: 2.0,
        refraction: 0.1,
    };
    let blends = |id: &str, water: Option<&MaterialWaterDescriptor>, reflects| {
        let mut material = material(id, [0.5, 0.8, 0.9, 0.4], None);
        material.alpha_mode = MaterialAlphaModeDescriptor::Blend;
        material.roughness = 0.1;
        material.water = water.cloned();
        material.screen_reflection = if reflects { 0.4 } else { 0.0 };
        material
    };
    const GLASS: u16 = 3;
    const PANE: u16 = 5;
    const WATER: u16 = 6;
    for behind in [None, Some("water"), Some("pane")] {
        for flies in [GLASS, PANE, WATER] {
            let mut harness = stage(1);
            let materials = [
                blends("water", Some(&water), false),
                blends("pane", None, true),
                blends(&voxel_material_id(PANE), None, true),
                blends(&voxel_material_id(WATER), Some(&water), false),
            ];
            harness.apply(
                (materials.into_iter())
                    .map(|material| RenderDiff::DefineMaterial { material })
                    .collect(),
            );
            if let Some(behind) = behind {
                let at = transform([0.0, 0.5, -3.0], 0.0, [1.0; 3]);
                harness.apply(vec![
                    static_mesh("mesh/behind", floor(6.0), behind),
                    instance(1, None, "mesh/behind", at),
                ]);
            }
            let before = harness.render(&eye()).1;
            told(
                &mut harness,
                vec![DebrisProjectionOp::Throw(DebrisThrow {
                    throw: 1,
                    pose: POSE,
                    cell_size: CELL,
                    seed: 1,
                    spin: [0.0; 3],
                    tumble: 0.0,
                    gravity: [0.0; 3],
                    seconds: [9.0; 2],
                    looks: vec![look(flies, 0)],
                    pieces: vec![DebrisPiece {
                        cell: [3, 0, 0],
                        look: 0,
                        velocity: [0.0; 3],
                        half: None,
                    }
                    .pack()],
                })],
            );
            let after = harness.render(&eye()).1;
            let shows = differing_pixels(&before, &after);
            assert!(shows > 1_000, "{shows} pixels: {flies} over {behind:?}");
        }
    }
}

/// Shows a material's first parameter.
const PLAIN: &str = "#import rusty::types::Surface
#import rusty::material::material
#import rusty::finish::finish

fn shade(surface: Surface) -> vec4<f32> {
    return finish(vec4<f32>(material.parameters[0].rgb, surface.base.a), surface.world_position);
}
";

/// A material defined again while debris of it flies: that debris, and what
/// is thrown after, look as it is defined last, also while no time passes.
#[test]
fn debris_looks_as_its_material_is_defined_last() {
    const STONE: u16 = 4;
    let id = voxel_material_id(STONE);
    let plain = |tint, texture| material(&id, tint, texture);
    let shaded = |colour: [f32; 4]| {
        let mut material = plain([1.0; 4], None);
        material.shader = Some(MaterialShaderDescriptor {
            shader: "shader/plain".to_owned(),
            parameters: [colour; 8],
            textures: [None, None],
            displacement_bound: 0.0,
            skinned: false,
        });
        material
    };
    let (red, green) = ([0.8, 0.1, 0.1, 1.0], [0.1, 0.8, 0.1, 1.0]);
    for (case, first, last) in [
        ("colour", plain(red, None), plain(green, None)),
        (
            "texture",
            plain([1.0; 4], Some("texture/bark")),
            plain([1.0; 4], Some("texture/moss")),
        ),
        ("shader", shaded(red), shaded(green)),
    ] {
        // A piece is thrown after each definition.
        let shown = |definitions: [&RenderMaterialDescriptor; 2]| {
            let mut harness = stage(1);
            let moss = [[40, 160, 60, 255], [20, 70, 30, 255]]
                .as_flattened()
                .repeat(32 * 16);
            let moss =
                (harness.resources).texture("texture/moss", 32, 32, &moss, TextureWrap::Repeat);
            harness.apply(vec![
                RenderDiff::DefineTexture { texture: moss },
                RenderDiff::DefineShader {
                    shader: ShaderDescriptor {
                        id: "shader/plain".to_owned(),
                        path: "shaders/plain.wgsl".to_owned(),
                        source: PLAIN.to_owned(),
                        keywords: Vec::new(),
                    },
                },
            ]);
            let mut pictures = Vec::new();
            for (material, throw) in definitions.into_iter().zip(1..) {
                harness.apply(vec![RenderDiff::DefineMaterial {
                    material: material.clone(),
                }]);
                pictures.push(harness.render(&eye()).1);
                told(
                    &mut harness,
                    vec![DebrisProjectionOp::Throw(DebrisThrow {
                        throw,
                        pose: POSE,
                        cell_size: CELL,
                        seed: 1,
                        spin: [0.0; 3],
                        tumble: 0.0,
                        gravity: [0.0; 3],
                        seconds: [9.0; 2],
                        looks: vec![look(STONE, 0)],
                        pieces: vec![DebrisPiece {
                            cell: [throw as i16 * 2, 0, 0],
                            look: 0,
                            velocity: [0.0; 3],
                            half: None,
                        }
                        .pack()],
                    })],
                );
                pictures.push(harness.render(&eye()).1);
                // From this frame on nothing moves.
                harness.render(&eye());
            }
            pictures
        };
        let (wanted, followed) = (shown([&last, &last]), shown([&first, &last]));
        let differ = |at: usize| differing_pixels(&wanted[at], &followed[at]);
        assert!(differ(1) > 1_000, "{case}: both definitions look alike");
        assert_eq!(differ(2), 0, "{case}: what flies");
        assert_eq!(differ(3), 0, "{case}: and what is thrown after");
    }
}

/// Debris whose material is given what no pipeline is made for yet is there
/// all the while, as it was until then, and after that as it is given, also
/// while no time passes.
#[test]
fn debris_stays_while_what_its_material_needs_is_made() {
    let all = |change: &dyn Fn(&mut RenderMaterialDescriptor)| -> Vec<RenderDiff> {
        (1..=4)
            .map(|slot| {
                let mut material = material(&voxel_material_id(slot), [1.0; 4], None);
                change(&mut material);
                RenderDiff::DefineMaterial { material }
            })
            .collect()
    };
    let masked = |material: &mut RenderMaterialDescriptor| {
        material.alpha_mode = MaterialAlphaModeDescriptor::Mask { cutoff: 0.5 };
    };
    // Its alpha is under what the mask before it cuts away.
    let glass = |material: &mut RenderMaterialDescriptor| {
        material.color = [0.9, 0.2, 0.9, 0.4];
        material.emission_color = [0.2, 0.6, 0.1];
        material.emission_intensity = 1.0;
        material.alpha_mode = MaterialAlphaModeDescriptor::Blend;
        material.double_sided = true;
    };
    for (case, first) in [("as staged", None), ("masked", Some(all(&masked)))] {
        let flying = |ops: Option<Vec<RenderDiff>>| {
            let mut harness = stage(1);
            harness.apply(ops.unwrap_or_default());
            let flies = picture(&mut harness, true);
            // From this frame on nothing moves.
            assert_eq!(harness.render(&eye()).1, flies, "{case}");
            (harness, flies)
        };
        let (mut harness, flies) = flying(first);
        harness.settle = false;
        harness.apply(all(&glass));
        let meanwhile = harness.render(&eye()).1;
        assert_eq!(differing_pixels(&flies, &meanwhile), 0, "{case}: as it was");
        harness.renderer.settle_prepared();
        let then = harness.render(&eye()).1;
        let (_, wanted) = flying(Some(all(&glass)));
        assert!(differing_pixels(&flies, &wanted) > 1_000, "{case}");
        assert_eq!(
            differing_pixels(&wanted, &then),
            0,
            "{case}: as it is given"
        );
    }
}

/// A floor of one brick a voxel thick on each side of the middle, its top at
/// y = 0, with a wall a metre high along x = 1.
fn ground() -> DebrisProjectionOp {
    let cell = 0.1;
    let mut cells = vec![0u32; 128];
    // The brick above the floor: a wall ten cells high at its end.
    for z in 0..16 {
        for y in 0..10 {
            let bit = 10 + 16 * (y + 16 * z);
            cells[bit / 32] |= 1 << (bit % 32);
        }
    }
    let floor = (-2i32..2).flat_map(|x| (-2i32..2).map(move |z| [x, -1, z, 1]));
    let walls = [-1, 0].map(|z| [0, 0, z, 2]);
    DebrisProjectionOp::Ground(DebrisGround {
        grid: 1,
        pose: DebrisPose {
            position: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
        },
        cell_size: cell,
        bricks: (floor.chain(walls))
            .map(|brick| brick.map(|along| along as u32))
            .collect(),
        cells: cells.repeat(2),
    })
}

/// Cubes a tenth of a metre wide that fly toward the wall.
fn toward_the_wall(count: i16) -> DebrisProjectionOp {
    DebrisProjectionOp::Throw(DebrisThrow {
        throw: count as u64,
        pose: DebrisPose {
            position: [-0.8, 0.4, -0.8],
            rotation: [0.0, 0.0, 0.0, 1.0],
        },
        cell_size: 0.1,
        seed: 3,
        spin: [0.0; 3],
        tumble: 12.0,
        gravity: [0.0, -9.8, 0.0],
        seconds: [6.0; 2],
        looks: vec![look(4, 0)],
        pieces: (0..count)
            .map(|index| {
                DebrisPiece {
                    cell: [index % 4, index / 4 % 4, index / 16 * 2],
                    look: 0,
                    velocity: [2.5 + f32::from(index % 7) * 0.4, 1.0, 0.0],
                    half: (index % 5 == 0).then_some((index % 8) as u8),
                }
                .pack()
            })
            .collect(),
    })
}

fn later(harness: &mut Harness, frames: u32) -> Vec<(glam::Vec3, f32)> {
    // It looks the other way: nothing of it is in view.
    let away = named_camera("eye", [0.0, 1.6, -30.0], 0.0, 0.0);
    for _ in 0..frames {
        harness.renderer.advance_effects(1.0 / 60.0, NO_ENTITIES);
        harness.render(&away);
    }
    harness.renderer.read_debris()
}

#[test]
fn cubes_come_to_rest_on_voxels_out_of_view() {
    let mut harness = stage(1);
    told(&mut harness, vec![ground(), toward_the_wall(100)]);
    let lie = later(&mut harness, 180);
    assert_eq!(lie.len(), 100);
    for (place, half) in &lie {
        let on_floor = (place.y - half).abs() < 0.02;
        let on_wall = (place.y - half - 1.0).abs() < 0.02;
        assert!(on_floor || on_wall, "{place} of half {half}");
        assert!(place.x + half < 1.02 || on_wall, "{place} is in the wall");
    }
    let far = lie.iter().filter(|(place, _)| place.x > 0.6).count();
    assert!(far > 30, "{far} came to the wall");
    // They lie still, until the floor goes.
    let again = later(&mut harness, 30);
    let moved = lie
        .iter()
        .zip(&again)
        .filter(|(a, b)| a.0.distance(b.0) > 1e-4);
    assert!(moved.count() <= 5);
    told(
        &mut harness,
        vec![DebrisProjectionOp::DropGround { grid: 1 }],
    );
    let falls = later(&mut harness, 30);
    assert!(falls.iter().all(|(place, _)| place.y < -0.5), "{falls:?}");
    // And each goes in its time.
    later(&mut harness, 180);
    assert_eq!(harness.renderer.debris_count(), 0);
}

/// Those of a throw that are told to shrink away before their time, and the
/// others stay: in another renderer too.
#[test]
fn those_told_to_go_early() {
    let mut first = stage(1);
    let hurry = |throw, pieces| DebrisProjectionOp::Hurry { throw, pieces };
    told(&mut first, vec![ground(), toward_the_wall(200)]);
    later(&mut first, 30);
    let even = (0..100).map(|piece| piece * 2).collect();
    told(&mut first, vec![hurry(200, even), toward_the_wall(100)]);
    assert_eq!(later(&mut first, 5).len(), 300);
    let before = later(&mut first, 40);
    assert_eq!(before.len(), 200);
    let living = first.renderer.read_living_particles();
    let mut second = stage(1);
    second
        .renderer
        .adopt_living_particles(living, &second.resources);
    // Some of them have gone already.
    for harness in [&mut first, &mut second] {
        told(harness, vec![hurry(200, (0..100).collect())]);
        assert_eq!(later(harness, 45).len(), 150);
    }
}

#[test]
fn another_renderer_goes_on_with_them() {
    let mut first = stage(1);
    told(&mut first, vec![ground(), toward_the_wall(64)]);
    later(&mut first, 20);
    let living = first.renderer.read_living_particles();
    let words = living.particles.clone();
    let mut kept: render_wgpu::LivingParticles =
        serde_json::from_str(&serde_json::to_string(&living).unwrap()).unwrap();
    kept.particles = words;
    let mut second = stage(1);
    second
        .renderer
        .adopt_living_particles(kept, &second.resources);
    assert_eq!(second.renderer.debris_count(), 64);
    let (stayed, went) = (later(&mut first, 120), later(&mut second, 120));
    let apart = stayed
        .iter()
        .zip(&went)
        .filter(|(a, b)| a.0.distance(b.0) > 0.02);
    assert_eq!(apart.count(), 0);
}

/// The world's origin moves: they go on as if it had not.
#[test]
fn a_moved_origin_takes_them_along() {
    let offset = [64.0, 8.0, -128.0];
    let lie = |shifts: bool| {
        let mut harness = stage(1);
        told(&mut harness, vec![ground(), toward_the_wall(64)]);
        later(&mut harness, 20);
        if shifts {
            told(&mut harness, vec![DebrisProjectionOp::Shift { offset }]);
        }
        later(&mut harness, 120)
    };
    let (stayed, went) = (lie(false), lie(true));
    let low = went
        .iter()
        .filter(|(place, half)| (place.y - half - 8.0).abs() < 0.02);
    assert!(low.count() >= 60, "{went:?}");
    assert_eq!(stayed.len(), went.len());
}
