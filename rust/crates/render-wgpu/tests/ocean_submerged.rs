//! What blends under the sea (`ocean/submerged.rs`): parts, sprites,
//! particles and splats show through its surface from the air, dimmed by the
//! water over them, and from inside it by the water before them.

mod support;

use render_host_contracts::RendererCompositionCamera;
use render_model::*;
use render_presentation::{
    ParticleAnchor, ParticleBlendMode, ParticleColorKey, ParticleEmitterDescriptor,
    ParticleEmitterHandle, ParticleProjectionOp, ParticleScalarKey, ParticleSizeMode,
    ParticleSpriteRef, ParticleVisual, PresentationFrameDiff, PresentationOp, PresentationOpMeta,
};
use render_wgpu::RendererOptions;
use support::splat_glb::{splat_glb, Gaussian};
use support::*;
use svc_ocean::{Sea, SeaConditions, SeaState};

const RED: [f32; 4] = [1.0, 0.05, 0.02, 1.0];
const THING: u64 = 40;
const BUBBLE: ParticleEmitterHandle = ParticleEmitterHandle::new(1);

fn environment(op: EnvironmentOp) -> RenderDiff {
    RenderDiff::Environment(op)
}

/// A bay under a pale sky, over a pale bed 12 m down.
fn bay(options: RendererOptions) -> Harness {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        ..options
    });
    harness.apply(vec![
        environment(EnvironmentOp::SetBackgroundColor {
            color: [0.55, 0.65, 0.8, 1.0],
        }),
        environment(EnvironmentOp::SetSkyLight {
            sky_light: Some(SkyLightDescriptor { intensity: 1.0 }),
        }),
        directional([-0.2, -0.9, 0.2], false),
        environment(EnvironmentOp::SetOcean {
            ocean: Some(OceanDescriptor {
                sea: SeaState::new(
                    Sea {
                        seed: 11,
                        depth: 12.0,
                    },
                    SeaConditions::sheltered_bay(),
                ),
                coming: Vec::new(),
                epoch: 0.0,
                anchor: [0.0; 3],
                look: OceanLook::default(),
            }),
        }),
    ]);
    harness.apply(coloured_mesh(
        "bed",
        box_mesh([-60.0, -13.0, -60.0], [60.0, -12.0, 60.0], |_| 0),
        [0.6, 0.6, 0.5, 1.0],
    ));
    harness.apply(vec![instance(2, None, "mesh/bed", Transform::IDENTITY)]);
    harness.at(3.0);
    harness
}

fn blended(id: &str, color: [f32; 4]) -> RenderMaterialDescriptor {
    RenderMaterialDescriptor {
        alpha_mode: MaterialAlphaModeDescriptor::Blend,
        ..material(id, color, None)
    }
}

/// A red sheet a metre and a half across, or upright.
fn sheet(harness: &mut Harness, at: [f32; 3], upright: bool) {
    let (min, max) = if upright {
        ([-0.75, -2.0, -0.05], [0.75, 2.0, 0.05])
    } else {
        ([-0.75, -0.05, -0.75], [0.75, 0.05, 0.75])
    };
    harness.apply(vec![
        RenderDiff::DefineMaterial {
            material: blended("material/sheet", RED),
        },
        static_mesh("mesh/sheet", box_mesh(min, max, |_| 0), "material/sheet"),
        instance(THING, None, "mesh/sheet", transform(at, 0.0, [1.0; 3])),
    ]);
}

/// The same sheet as cells of a voxel volume.
fn cells(harness: &mut Harness, at: [f32; 3]) {
    const DIMS: [u32; 3] = [15, 1, 15];
    const VOLUME: &str = "volume/sheet";
    let palette = [None, Some(1)].map(|see_through| VolumePaletteEntry {
        see_through,
        ..Default::default()
    });
    harness.apply(vec![
        RenderDiff::DefineMaterial {
            material: blended("material/sheet", RED),
        },
        RenderDiff::DefineVoxelVolume {
            volume: VoxelVolume {
                id: VOLUME.to_owned(),
                cell_size: 0.1,
                texture_origin: [0; 3],
                half_cells: false,
                occupied: Some(VolumeBox {
                    min: [0; 3],
                    max: DIMS,
                }),
                corner_occlusion: 0.0,
                palette: palette.into(),
                materials: vec!["material/sheet".to_owned()],
                cells: VolumeCells::from_fn(DIMS, |_| 1),
            },
        },
        RenderDiff::CreateVoxelVolumeInstance {
            handle: RenderHandle::new(THING),
            parent: None,
            instance: VoxelVolumeInstanceDescriptor {
                volume: VOLUME.to_owned(),
                transform: transform([at[0] - 0.75, at[1] - 0.05, at[2] - 0.75], 0.0, [1.0; 3]),
                visible: true,
                metadata: RenderMetadata::default(),
                layer: RenderLayer::Scene,
                shadow_casting: Default::default(),
                in_place_of: None,
            },
        },
    ]);
}

fn white(harness: &mut Harness) -> String {
    let (texture, hash) =
        harness
            .resources
            .define_texture("texture/white", 2, 2, &[255; 16], TextureFilter::Nearest);
    harness.apply(vec![texture]);
    hash
}

fn sprite(harness: &mut Harness, at: [f32; 3], softness_metres: f32) {
    white(harness);
    harness.apply(vec![
        RenderDiff::DefineSpriteAtlas {
            atlas: SpriteAtlasDescriptor {
                id: "sprite/white".to_owned(),
                texture: "texture/white".to_owned(),
                frames: vec![SpriteFrameRect {
                    frame: 0,
                    uv_min: [0.0; 2],
                    uv_max: [1.0; 2],
                    size: None,
                }],
            },
        },
        RenderDiff::CreateSprite {
            handle: RenderHandle::new(THING),
            parent: None,
            sprite: SpriteInstanceDescriptor {
                asset: "sprite/white".to_owned(),
                frame: 0,
                pivot: [0.5, 0.5],
                size: [1.5, 1.5],
                size_mode: SpriteSizeMode::World,
                billboard: BillboardMode::Spherical,
                tint: RED,
                render_order: 0,
                depth: SpriteDepthPolicy::Default,
                layer: RenderLayer::Scene,
                viewport_placement: None,
                shading: SpriteShading::Unlit,
                material: SpriteMaterialDescriptor {
                    alpha: SpriteAlphaMode::Blend,
                    softness_metres,
                    ..Default::default()
                },
                visible: true,
                transform: transform(at, 0.0, [1.0; 3]),
                attachment: SpriteAttachment::default(),
                metadata: RenderMetadata::default(),
            },
        },
    ]);
}

/// One particle that stays where it is.
fn particle(
    harness: &mut Harness,
    at: [f32; 3],
    cube: bool,
    softness_metres: f32,
    blend: ParticleBlendMode,
) {
    let identity = white(harness);
    let descriptor = ParticleEmitterDescriptor {
        anchor: ParticleAnchor::World { position: at },
        visual: if cube {
            ParticleVisual::Cube
        } else {
            ParticleVisual::Billboard {
                sprite: ParticleSpriteRef {
                    asset: "texture/white".to_owned(),
                    identity,
                    frame_count: 1,
                },
            }
        },
        size_mode: ParticleSizeMode::World,
        blend,
        softness_metres,
        rate_per_second: 0.0,
        burst_count: 1,
        lifetime_seconds: [100.0; 2],
        velocity_min: [0.0; 3],
        velocity_max: [0.0; 3],
        acceleration: [0.0; 3],
        size_curve: vec![ParticleScalarKey {
            age: 0.0,
            value: 1.5,
        }],
        color_curve: vec![ParticleColorKey {
            age: 0.0,
            color: RED,
        }],
        flipbook_frames_per_second: 0.0,
        seed: 1,
        max_particles: 1,
        visible: true,
        collision: None,
        backdrop: false,
        motion: Default::default(),
        lit: false,
    };
    let issues = harness.apply_presentation(PresentationFrameDiff::from_ops(vec![
        PresentationOp::Particle {
            meta: PresentationOpMeta::new(0),
            op: ParticleProjectionOp::Create {
                handle: BUBBLE,
                descriptor,
            },
        },
    ]));
    assert!(issues.is_empty(), "{issues:?}");
}

fn splat(harness: &mut Harness, at: [f32; 3]) {
    let bytes = splat_glb(
        &[Gaussian::round([0.0; 3], 0.5, [255, 40, 20, 255])],
        [0.0; 3],
    );
    let asset = open_glb(&bytes);
    let hash = asset.identity.clone().expect("identity");
    harness.resources.insert(
        &format!(
            "animated-mesh-resource/{}",
            hash.trim_start_matches("sha256:")
        ),
        bytes,
    );
    harness.apply(vec![
        RenderDiff::DefineAnimatedMesh {
            asset: asset.clone(),
        },
        animated(THING, None, &asset, transform(at, 0.0, [1.0; 3])),
    ]);
}

type Put = fn(&mut Harness, [f32; 3]);

const KINDS: [(&str, Put); 9] = [
    ("part", |harness, at| sheet(harness, at, false)),
    ("cells", cells),
    ("sprite", |harness, at| sprite(harness, at, 0.0)),
    ("soft sprite", |harness, at| sprite(harness, at, 0.2)),
    ("cube", |harness, at| {
        particle(harness, at, true, 0.0, ParticleBlendMode::Alpha);
    }),
    ("particle", |harness, at| {
        particle(harness, at, false, 0.0, ParticleBlendMode::Alpha);
    }),
    ("soft particle", |harness, at| {
        particle(harness, at, false, 0.2, ParticleBlendMode::Alpha);
    }),
    ("added particle", |harness, at| {
        particle(harness, at, false, 0.0, ParticleBlendMode::Additive);
    }),
    ("splat", splat),
];

/// Take what a [`Put`] put there away again.
fn clear(harness: &mut Harness, kind: &str) {
    if kind.contains("particle") || kind == "cube" {
        let gone = ParticleProjectionOp::Destroy { handle: BUBBLE };
        let issues = harness.apply_presentation(PresentationFrameDiff::from_ops(vec![
            PresentationOp::Particle {
                meta: PresentationOpMeta::new(0),
                op: gone,
            },
        ]));
        assert!(issues.is_empty(), "{issues:?}");
    } else {
        harness.apply(vec![RenderDiff::Destroy {
            handle: RenderHandle::new(THING),
        }]);
    }
}

/// Straight down from 7 m over the sea.
fn overhead() -> RendererCompositionCamera {
    camera([0.0, 7.0, 0.0], 0.0, -90.0)
}

/// The middle of the picture's red over its green and blue.
fn red(picture: &[u8]) -> f32 {
    redness(
        picture,
        WIDTH / 2 - 5..WIDTH / 2 + 5,
        HEIGHT / 2 - 5..HEIGHT / 2 + 5,
    )
}

/// Each kind of blended draw shows through the surface, the fainter the
/// deeper it lies; multisampled, a part, cells and a splat, whose passes differ.
#[test]
fn what_blends_under_the_sea_shows_through_it() {
    let one_of_each = [KINDS[0], KINDS[1], KINDS[8]];
    for (samples, kinds) in [
        (Antialiasing::Off, &KINDS[..]),
        (Antialiasing::Msaa4, &one_of_each),
    ] {
        let mut harness = bay(RendererOptions {
            settings: RendererSettingsDescriptor {
                antialiasing: samples,
                ..RendererSettingsDescriptor::default()
            },
            ..RendererOptions::default()
        });
        let bare = red(&harness.render(&overhead()).1);
        for &(kind, put) in kinds {
            let [near, deep] = [1.0, 4.0].map(|depth| {
                put(&mut harness, [0.0, -depth, 0.0]);
                let shown = red(&harness.render(&overhead()).1);
                clear(&mut harness, kind);
                shown - bare
            });
            assert!(
                deep > 4.0 && near > 1.5 * deep,
                "{kind} under {samples:?}: {near} a metre down, {deep} four, over {bare}"
            );
        }
        let after = red(&harness.render(&overhead()).1);
        assert_eq!(after, bare, "nothing is left of what went");
    }
}

/// What lies behind the bed stays behind it, and nothing under the sea makes
/// nothing to pay for.
#[test]
fn nothing_shows_through_the_bed() {
    let mut harness = bay(RendererOptions::default());
    let bytes = |harness: &Harness| {
        let ocean = harness.renderer.gpu_readout().ocean;
        ocean.expect("a sea").bytes
    };
    let bare = harness.render(&overhead()).1;
    let without = bytes(&harness);
    for (place, layer) in [([30.0, 6.0, 0.0], false), ([0.0, -15.0, 0.0], true)] {
        for (kind, put) in [KINDS[0], KINDS[1], KINDS[5], KINDS[8]] {
            put(&mut harness, place);
            let hidden = harness.render(&overhead()).1;
            clear(&mut harness, kind);
            assert_eq!(differing_pixels(&bare, &hidden), 0, "{kind} at {place:?}");
            assert_eq!(bytes(&harness) > without, layer, "{kind} at {place:?}");
        }
    }
}

/// A sheet that stands out of the water shows below the waterline through
/// it and above it as it is.
#[test]
fn a_thing_half_in_the_water_shows_on_both_sides_of_its_line() {
    let from = camera([0.0, 3.0, 6.0], 0.0, -22.0);
    let shown = |sea: bool| {
        let mut harness = bay(RendererOptions::default());
        if !sea {
            harness.apply(vec![environment(EnvironmentOp::SetOcean { ocean: None })]);
        }
        sheet(&mut harness, [0.0; 3], true);
        harness.render(&from).1
    };
    let (dry, wet) = (shown(false), shown(true));
    let column = WIDTH / 2 - 4..WIDTH / 2 + 4;
    let at = |picture: &[u8], y: u32| redness(picture, column.clone(), y..y + 4);
    let rows: Vec<(f32, f32)> = (0..HEIGHT / 4)
        .map(|row| (at(&dry, 4 * row), at(&wet, 4 * row)))
        .filter(|(dry, _)| *dry > 60.0)
        .collect();
    let same = rows
        .iter()
        .take_while(|(dry, wet)| (dry - wet).abs() < 2.0)
        .count();
    // Fainter with every row down, to where the water bends its foot up.
    let under = &rows[same..];
    let dimmed = under
        .windows(2)
        .take_while(|pair| pair[1].1 < pair[0].1 && pair[1].1 > 0.0)
        .count();
    assert!(
        same > 6 && dimmed > 4 && under[0].1 > 0.7 * under[0].0,
        "{same} rows as they are, then {dimmed} dimmed: {rows:?}"
    );
}

/// An eye in the water sees each kind through the water before it, not that
/// of the bed or the open sea behind it.
#[test]
fn an_eye_in_the_water_sees_what_blends_through_its_own_distance() {
    let mut harness = bay(RendererOptions::default());
    // Level into open water, and down at the bed.
    for (pitch, ahead) in [(0.0, [0.0, 0.0, -1.0]), (-40.0, [0.0, -0.643, -0.766])] {
        let below = camera([0.0, -3.0, 2.0], 0.0, pitch);
        let bare = red(&harness.render(&below).1);
        for (kind, put) in KINDS {
            // A level sheet is seen edge on from beside it.
            let put = if kind == "part" && pitch == 0.0 {
                |harness: &mut Harness, at: [f32; 3]| sheet(harness, at, true)
            } else {
                put
            };
            let [near, far] = [2.0, 7.0].map(|away| {
                let at = [0.0, -3.0 + away * ahead[1], 2.0 + away * ahead[2]];
                put(&mut harness, at);
                let shown = red(&harness.render(&below).1);
                clear(&mut harness, kind);
                shown - bare
            });
            assert!(
                far > 4.0 && near > 1.5 * far,
                "{kind} at {pitch}: {near} two metres off, {far} seven, over {bare}"
            );
        }
        let after = red(&harness.render(&below).1);
        assert_eq!(after, bare, "nothing is left of what went");
    }
}

/// A far thing seen through a faint near one keeps the haze of its own
/// distance: the pixel's one depth lies between the two.
#[test]
fn a_faint_leaf_does_not_clear_the_water_before_a_fish() {
    // The middle's red, whatever else is there.
    let reddest =
        |picture: &[u8]| f32::from(picture[4 * (HEIGHT / 2 * WIDTH + WIDTH / 2) as usize]);
    let mut harness = bay(RendererOptions::default());
    let below = camera([0.0, -3.0, 2.0], 0.0, 0.0);
    sheet(&mut harness, [0.0, -3.0, -6.0], true);
    let alone = reddest(&harness.render(&below).1);
    harness.apply(vec![
        RenderDiff::DefineMaterial {
            material: blended("material/leaf", [0.0, 0.2, 0.0, 0.2]),
        },
        static_mesh(
            "mesh/leaf",
            box_mesh([-0.5; 3], [0.5; 3], |_| 0),
            "material/leaf",
        ),
        instance(
            THING + 1,
            None,
            "mesh/leaf",
            transform([0.0, -3.0, 0.5], 0.0, [1.0; 3]),
        ),
    ]);
    let behind = reddest(&harness.render(&below).1);
    assert!(
        behind < alone + 2.0,
        "red {behind} through a green leaf, {alone} without it"
    );
}
