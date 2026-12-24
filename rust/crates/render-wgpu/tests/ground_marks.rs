//! Soft ground and the marks pressed into it (`ground_marks.rs`,
//! `rusty::ground_marks`): a post on flat ground stands in the soft layer up
//! to its depth, a pit pressed down to the ground shows the post's foot, and
//! filled again it hides it; so it is in the weather's snow. Marks are shaded
//! into voxel ground, and tread down what grows in them. Same harness as
//! `tests/screenshots.rs`.

mod support;
mod terrain;

use render_model::*;
use render_wgpu::RendererOptions;
use support::*;
use svc_ground_marks::{Grid, Ground, GroundMarks, Press, Shape};
use terrain::{Layers, Terrain};

const DEPTH: f32 = 0.4;
const SOFT: SoftGroundDescriptor = SoftGroundDescriptor {
    depth: DEPTH,
    firm: 0.0,
    pressed_color: [1.0; 3],
    pressed_roughness: 0.9,
    water: 0.0,
};
const CELL: f64 = 0.025;
/// The post's front, metres down −z, and how high it is.
const POST: f32 = 4.0;
const HIGH: f32 = 1.0;

fn flat(_x: f64, _z: f64) -> f32 {
    0.0
}

/// A red post on grey ground of `terrain`, whose material is soft in layer
/// `layer`.
fn scene(terrain: Terrain, layered: bool) -> Harness {
    scene_in(terrain, layered, VolumetricFogQuality::Off)
}

fn scene_in(mut terrain: Terrain, layered: bool, fog: VolumetricFogQuality) -> Harness {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            volumetric_fog: fog,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    let mut ground = material("material/ground", [0.5, 0.5, 0.5, 1.0], None);
    if layered {
        let texture = harness.resources.texture(
            "texture/grey",
            1,
            1,
            &[128, 128, 128, 255],
            TextureWrap::Repeat,
        );
        let surface = VoxelSurfaceDescriptor {
            schema_version: 1,
            filter: TextureFilter::Nearest,
            wrap: TextureWrap::Repeat,
            alpha_mode: VoxelSurfaceAlphaModeDescriptor::Opaque,
            mapping: VoxelSurfaceMappingDescriptor::Repeat {
                texture: texture.id.clone(),
                texture_version: texture.version,
                texture_identity: texture.identity.clone().unwrap(),
                tile_scale_cells: [1.0, 1.0],
                tile_origin_cells: [0.0, 0.0],
            },
        };
        harness.apply(vec![RenderDiff::DefineTexture { texture }]);
        ground = material("material/ground", [1.0; 4], Some("texture/grey"));
        ground.voxel_surface = Some(surface.clone());
        ground.terrain_layers = Some(MaterialTerrainLayersDescriptor {
            layers: vec![MaterialTerrainLayerDescriptor {
                voxel_surface: surface,
                normal_map: None,
                color: None,
                roughness: None,
            }],
            contrast: 1.0,
        });
    }
    harness.apply(vec![
        RenderDiff::DefineMaterial { material: ground },
        RenderDiff::DefineMaterial {
            material: material("material/red", [1.0, 0.0, 0.0, 1.0], None),
        },
        static_mesh(
            "mesh/post",
            box_mesh([-0.5, 0.0, -POST - 0.5], [0.5, HIGH, -POST], |_| 0),
            "material/red",
        ),
        instance(20, None, "mesh/post", transform([0.0; 3], 0.0, [1.0; 3])),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(901),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [1.0; 3],
                intensity: 2.0,
                enabled: true,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
                range: None,
            },
        },
    ]);
    harness.apply(terrain.settle([0.0, 0.0]));
    harness
}

fn soften(layer: usize) -> RenderDiff {
    let mut layers = [0; SOFT_LAYERS];
    layers[layer] = 1;
    shown_marks(GroundMarksDescriptor {
        surfaces: [("material/ground".to_owned(), layers)].into(),
        ..Default::default()
    })
}

fn shown_marks(marks: GroundMarksDescriptor) -> RenderDiff {
    RenderDiff::Environment(EnvironmentOp::SetGroundMarks {
        marks: Some(GroundMarksDescriptor {
            cell_size: CELL,
            grounds: vec![SOFT],
            ..marks
        }),
    })
}

/// A whole cover of snow, itself the soft ground.
fn snow() -> Vec<RenderDiff> {
    vec![
        RenderDiff::Environment(EnvironmentOp::SetSnow {
            snow: Some(SnowDescriptor {
                amount: 1.0,
                color: [0.82, 0.86, 0.92],
                texels_per_metre: 0.0,
            }),
        }),
        shown_marks(GroundMarksDescriptor {
            snow: 1,
            ..Default::default()
        }),
    ]
}

/// A pit from the post to under the eye, as deep as the soft ground.
fn pit() -> GroundMarks {
    let mut marks = GroundMarks::new(Grid {
        cell_size: CELL,
        ..Default::default()
    });
    marks.set_ground(
        1,
        Ground {
            rim: 0.0,
            ..Default::default()
        },
    );
    marks.press(&Press {
        ground: 1,
        shape: Shape::Box,
        at: [0.0, 0.0, f64::from(-POST) * 0.5],
        from: None,
        turn: [0.0, 0.0, 0.0, 1.0],
        half: [0.8, 0.5, POST * 0.5 + 0.3],
        normal: [0.0, 1.0, 0.0],
        sink: DEPTH * 1.5,
    });
    marks
}

fn tiles(marks: &mut GroundMarks) -> Vec<RenderDiff> {
    let change = |(id, tile)| {
        RenderDiff::Environment(match tile {
            Some(tile) => EnvironmentOp::SetMarkTile { id, tile },
            None => EnvironmentOp::RemoveMarkTile { id },
        })
    };
    marks.changes().into_iter().map(change).collect()
}

/// How much of the post shows down the middle of the picture, metres.
fn shown(harness: &mut Harness) -> f32 {
    // Level with the post's top, so its front is seen square.
    let view = camera([0.0, f64::from(HIGH) + 0.2, 0.0], 0.0, 0.0);
    let pixels = harness.render(&view).1;
    let red = (0..HEIGHT)
        .filter(|row| {
            let at = ((row * WIDTH + WIDTH / 2) * 4) as usize;
            pixels[at] > 60 && pixels[at + 1] < 40
        })
        .count();
    let half_fov = 30f32.to_radians().tan();
    red as f32 * 2.0 * half_fov * POST / HEIGHT as f32
}

#[test]
fn soft_ground_stands_as_deep_as_it_lies_until_it_is_pressed() {
    const NEAR: f32 = 0.06;
    // Two tiles meet in the pit, 3.2 metres from the eye: with a coarser ring
    // its larger tiles would draw flat ground.
    const RINGS: [(f64, f64); 1] = [(0.4, 10.0)];
    let plain = || Terrain::rings(flat, 8, &RINGS);
    let layers = Layers {
        weights: |_, _| [0.0, 1.0, 0.0, 0.0, 0.0, 0.0],
    };
    let layered = || Terrain::layered_rings(flat, layers, 8, &RINGS);
    for (terrain, layer, soft) in [
        (plain(), 0, vec![soften(0)]),
        (layered(), 1, vec![soften(1)]),
        (plain(), 0, snow()),
    ] {
        let mut harness = scene(terrain, layer > 0);
        let bare = shown(&mut harness);
        assert!((bare - HIGH).abs() < NEAR, "layer {layer}: {bare} m bare");
        harness.apply(soft);
        let deep = shown(&mut harness);
        assert!(
            (deep - (HIGH - DEPTH)).abs() < NEAR,
            "layer {layer}: {deep} m stand out of the soft ground"
        );
        let mut marks = pit();
        harness.apply(tiles(&mut marks));
        let pit = shown(&mut harness);
        assert!(
            (pit - HIGH).abs() < NEAR,
            "layer {layer}: {pit} m show in the pit, of {bare}"
        );
        let readout = harness.renderer.gpu_readout().ground_marks;
        assert!(
            readout.patches > 0 && readout.overflowed == 0,
            "{readout:?}"
        );
        // Snow falls into it until nothing of it is left.
        marks.fill(1, 10.0);
        while marks.settle(usize::MAX) {}
        harness.apply(tiles(&mut marks));
        let filled = shown(&mut harness);
        assert!(
            (filled - deep).abs() < NEAR,
            "layer {layer}: {filled} m show once it filled"
        );
        assert_eq!(harness.renderer.gpu_readout().ground_marks.patches, 0);
    }
}

/// A floor of a voxel's surface in snow: a mark is shaded into it, and only
/// where it is; a mesh with no voxels has none.
#[test]
fn a_mark_in_snow_is_shaded_into_voxel_ground_and_not_into_things() {
    for voxels in [true, false] {
        let mut harness = scene(Terrain::rings(|_, _| -20.0, 8, &[(8.0, 60.0)]), true);
        let floor = if voxels {
            "material/ground"
        } else {
            "material/red"
        };
        harness.apply(vec![
            static_mesh(
                "mesh/floor",
                box_mesh([-8.0, -0.2, -9.0], [8.0, 0.0, 1.0], |_| 0),
                floor,
            ),
            instance(21, None, "mesh/floor", transform([0.0; 3], 0.0, [1.0; 3])),
        ]);
        harness.apply(snow());
        let view = camera([0.0, 3.0, 0.0], 0.0, -60.0);
        let level = harness.render(&view).1;
        harness.apply(tiles(&mut pit()));
        let marked = harness.render(&view).1;
        // The pit is 1.6 m wide, and the picture over 6 m.
        let differ = |columns: std::ops::Range<u32>| {
            (0..HEIGHT)
                .flat_map(|row| {
                    columns
                        .clone()
                        .map(move |column| (row * WIDTH + column) * 4)
                })
                .filter(|at| {
                    let at = *at as usize;
                    level[at].abs_diff(marked[at]) > 2
                })
                .count()
        };
        let (beside, across) = (differ(0..WIDTH / 8), differ(0..WIDTH));
        assert_eq!(beside, 0, "voxels {voxels}");
        assert_eq!(across > 200, voxels, "voxels {voxels}: {across} pixels");
    }
}

/// Marked ground that fades keeps its marks and its soft layer's height, with
/// volumetric fog in the view and without: under the fade a mark changes the
/// picture where it does in solid ground, by about as much.
#[test]
fn marks_stay_in_ground_that_fades() {
    for (foggy, voxels) in [(false, true), (false, false), (true, true), (true, false)] {
        let quality = match foggy {
            true => VolumetricFogQuality::High,
            false => VolumetricFogQuality::Off,
        };
        // The heightfield, or far over it a floor of a voxel's surface.
        let ground = if voxels { |_, _| -20.0 } else { flat };
        let mut harness = scene_in(Terrain::rings(ground, 8, &[(0.4, 10.0)]), voxels, quality);
        if foggy {
            if harness.renderer.settings_readout().volumetric_fog.is_some() {
                continue;
            }
            harness.apply(vec![RenderDiff::Environment(
                EnvironmentOp::SetVolumetricFog {
                    fog: VolumetricFogDescriptor {
                        density: 0.05,
                        albedo: [0.9; 3],
                        anisotropy: 0.0,
                        base_height: 0.0,
                        falloff_height: 0.0,
                        distance: 60.0,
                        ambient: 1.0,
                    },
                },
            )]);
        }
        harness.apply(vec![RenderDiff::Destroy {
            handle: RenderHandle::new(20),
        }]);
        if voxels {
            harness.apply(vec![
                static_mesh(
                    "mesh/floor",
                    box_mesh([-8.0, -0.2, -9.0], [8.0, 0.0, 1.0], |_| 0),
                    "material/ground",
                ),
                instance(21, None, "mesh/floor", transform([0.0; 3], 0.0, [1.0; 3])),
            ]);
        }
        // Pressed ground much darker than the rest.
        let mut soft = if voxels { snow() } else { vec![soften(0)] };
        for op in &mut soft {
            if let RenderDiff::Environment(EnvironmentOp::SetGroundMarks { marks: Some(marks) }) =
                op
            {
                marks.grounds[0].pressed_color = [0.3; 3];
            }
        }
        harness.apply(soft);
        let view = camera([0.0, 3.0, 0.0], 0.0, -60.0);
        let ground = harness
            .world
            .snapshot()
            .frame
            .ops
            .into_iter()
            .find_map(|op| match op {
                RenderDiff::DefineMaterial { material } if material.id == "material/ground" => {
                    Some(material)
                }
                _ => None,
            })
            .expect("the ground's material");
        let mut marks = pit();
        let marked = tiles(&mut marks);
        let mut changed = [0.0; 2];
        for (index, alpha) in [1.0, 0.98].into_iter().enumerate() {
            let mut material = ground.clone();
            material.color[3] = alpha;
            harness.apply(vec![RenderDiff::DefineMaterial { material }]);
            let level = harness.render(&view).1;
            harness.apply(marked.clone());
            let pressed = harness.render(&view).1;
            harness.apply(
                marked
                    .iter()
                    .filter_map(|op| match op {
                        RenderDiff::Environment(EnvironmentOp::SetMarkTile { id, .. }) => {
                            Some(RenderDiff::Environment(EnvironmentOp::RemoveMarkTile {
                                id: *id,
                            }))
                        }
                        _ => None,
                    })
                    .collect(),
            );
            let name = |what: &str| format!("fade-{what}-fog-{foggy}-voxels-{voxels}-{alpha}");
            keep(&name("level"), &level);
            keep(&name("pressed"), &pressed);
            let differ = level
                .chunks(4)
                .zip(pressed.chunks(4))
                .filter(|(level, pressed)| level[0].abs_diff(pressed[0]) > 2);
            changed[index] = differ.count() as f64 / f64::from(WIDTH * HEIGHT);
        }
        let [solid, fading] = changed;
        assert!(solid > 0.05, "fog {foggy}, voxels {voxels}: {solid}");
        assert!(
            fading > solid * 0.5,
            "fog {foggy}, voxels {voxels}: a mark changes {fading} of a fading ground, and {solid} of a solid one"
        );
    }
}

/// What grows where the ground is pressed is trodden down, if it is a plant
/// that sinks under snow.
#[test]
fn a_mark_treads_down_the_grass_in_it() {
    for sinks in [true, false] {
        let mut harness = scene(Terrain::rings(flat, 8, &[(0.5, 10.0), (2.0, 60.0)]), false);
        let mut grass = material("material/grass", [1.0, 0.0, 0.0, 1.0], None);
        grass.sinks_under_snow = sinks;
        harness.apply(vec![
            RenderDiff::Destroy {
                handle: RenderHandle::new(20),
            },
            RenderDiff::DefineMaterial { material: grass },
            static_mesh(
                "mesh/grass",
                box_mesh([-0.5, 0.0, -0.5], [0.5, HIGH, 0.0], |_| 0),
                "material/grass",
            ),
            group(23, None, transform([0.0; 3], 0.0, [1.0; 3])),
            RenderDiff::CreateScatterPatch {
                handle: RenderHandle::new(24),
                parent: Some(RenderHandle::new(23)),
                patch: ScatterPatchDescriptor {
                    asset: "mesh/grass".into(),
                    material_overrides: Vec::new(),
                    instances: vec![ScatterInstance {
                        translation: [0.0, 0.0, -POST],
                        rotation: [0.0, 0.0, 0.0, 1.0],
                        scale: 1.0,
                        tint: [1.0; 3],
                        rank: 0.5,
                    }],
                    fade: ScatterFade::default(),
                    shadow_casting: ShadowCasting::Cast,
                    lods: Vec::new(),
                    lod_band: 0.0,
                    lod_size_band: 0.0,
                    casters: Vec::new(),
                    thinning: Default::default(),
                },
            },
            shown_marks(GroundMarksDescriptor::default()),
        ]);
        let stands = shown(&mut harness);
        assert!((stands - HIGH).abs() < 0.06, "{stands} m stand");
        harness.apply(tiles(&mut pit()));
        let trodden = shown(&mut harness);
        assert_eq!(trodden < HIGH * 0.4, sinks, "{trodden} m stand trodden");
    }
}
