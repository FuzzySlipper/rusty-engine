//! Heightfield tiles drawn from pages of their samples (#12193) against the
//! same tiles expanded to triangles on the CPU
//! (`RendererOptions::heightfield_triangles`), on one adapter: rough ground
//! under a morph, tints with abrupt materials and holes, six layers, and
//! water over a bed. Same harness as `tests/screenshots.rs`.

mod support;
mod terrain;

use render_model::*;
use render_wgpu::RendererOptions;
use support::*;
use terrain::{Layers, Paint, Terrain};

const BACKGROUND: [f32; 4] = [1.0, 0.0, 1.0, 1.0];

fn harness(heightfield_triangles: bool) -> Harness {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        heightfield_triangles,
        ..RendererOptions::default()
    });
    let mut blend = material("material/water", [0.2, 0.5, 0.6, 0.35], None);
    blend.alpha_mode = MaterialAlphaModeDescriptor::Blend;
    blend.water = Some(MaterialWaterDescriptor {
        shallow_color: [0.18, 0.55, 0.5],
        deep_color: [0.01, 0.08, 0.2],
        depth_scale: 1.8,
        shoreline_width: 0.01,
        foam_threshold: 1.0,
        foam_scroll: [0.0; 2],
        normal_scroll_a: [0.0; 2],
        normal_scroll_b: [0.0; 2],
        wave_scale: 200.0,
        foam_texture: None,
        ripple_texture: None,
        ripple_scale: 1.0,
        absorption_color: [1.0; 3],
        absorption_distance: 0.0,
        refraction: 0.0,
    });
    let mut layered = material("material/layered", [1.0; 4], None);
    let mut ops = vec![
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor { color: BACKGROUND }),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(900),
            parent: None,
            light: LightDescriptor::Directional {
                color: [1.0; 3],
                intensity: 3.0,
                enabled: true,
                direction: [-0.6, -0.5, 0.3],
                range: None,
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(901),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [1.0; 3],
                intensity: 0.5,
                enabled: true,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
                range: None,
            },
        },
    ];
    for (name, color) in [
        ("material/ground", [0.8, 0.8, 0.8, 1.0]),
        ("material/rock", [0.7, 0.3, 0.2, 1.0]),
        ("material/moss", [0.2, 0.6, 0.2, 1.0]),
    ] {
        ops.push(RenderDiff::DefineMaterial {
            material: material(name, color, None),
        });
    }
    let mut surfaces: Vec<VoxelSurfaceDescriptor> = (0..6u8)
        .map(|index| {
            let color = [
                40 + 180 * (index & 1),
                40 + 180 * ((index >> 1) & 1),
                40 + 180 * ((index >> 2) & 1),
                255,
            ];
            let texture = harness.resources.texture(
                &format!("texture/layer-{index}"),
                4,
                4,
                &color.repeat(16),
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
            ops.push(RenderDiff::DefineTexture { texture });
            surface
        })
        .collect();
    layered.texture = Some("texture/layer-0".to_owned());
    layered.voxel_surface = Some(surfaces.remove(0));
    layered.terrain_layers = Some(MaterialTerrainLayersDescriptor {
        layers: surfaces
            .into_iter()
            .map(|voxel_surface| MaterialTerrainLayerDescriptor {
                voxel_surface,
                normal_map: None,
                color: None,
                roughness: None,
            })
            .collect(),
        contrast: 1.0,
    });
    ops.push(RenderDiff::DefineMaterial { material: layered });
    ops.push(RenderDiff::DefineMaterial { material: blend });
    harness.apply(ops);
    harness
}

fn rough(x: f64, z: f64) -> f32 {
    (0.6 * (x * 1.9).sin() * (z * 1.3).cos() + 0.4 * (x / 7.0).sin() + 0.3 * (z / 5.0).cos()) as f32
}

/// The same with holes, one of them across a tile's edge.
fn holed(x: f64, z: f64) -> f32 {
    let hole = |a: f64, b: f64, r: f64| (x - a).hypot(z - b) < r;
    if hole(16.0, 1.0, 1.6) || hole(20.0, -6.0, 3.0) || hole(11.0, 5.0, 0.6) {
        f32::NAN
    } else {
        rough(x, z)
    }
}

fn tint(x: f64, z: f64) -> [f32; 4] {
    let wave = |v: f64| 0.6 + 0.4 * v.sin() as f32;
    [wave(x * 0.7), wave(z * 0.9), wave(x + z), 1.0]
}

/// Three materials meeting along wandering lines and at points.
fn abrupt(x: f64, z: f64) -> u32 {
    let line = x + 2.0 * (z * 0.8).sin();
    if line < 13.0 {
        0
    } else if z + (x * 1.1).sin() < 0.0 {
        1
    } else {
        2
    }
}

fn six(x: f64, z: f64) -> [f32; 6] {
    let mut weights = [0.0; 6];
    for (index, weight) in weights.iter_mut().enumerate() {
        let centre = 8.0 + index as f64 * 3.0;
        *weight = (1.0 - ((x + (z * 0.5).sin()) - centre).abs() / 4.0).max(0.0) as f32;
    }
    if weights.iter().sum::<f32>() == 0.0 {
        weights[0] = 1.0;
    }
    weights
}

fn bed(x: f64, z: f64) -> f32 {
    (0.25 * (x - 16.0) + 0.5 * (z * 0.7).sin()) as f32
}

fn level(x: f64, z: f64) -> f32 {
    let _ = z;
    if x < 21.0 {
        0.1 + 0.05 * (x * 0.5).sin() as f32
    } else {
        f32::NAN
    }
}

/// Draw `terrain` both ways as its focus walks across the fine ring's edge,
/// and compare each frame.
fn compare(name: &str, terrain: impl Fn() -> Terrain) {
    let frames = [false, true].map(|triangles| {
        let mut harness = harness(triangles);
        let mut terrain = terrain();
        let frames: Vec<Vec<u8>> = [15.5, 15.95, 16.15, 17.4]
            .into_iter()
            .map(|x| {
                let ops = terrain.settle([x, 0.0]);
                harness.apply(ops);
                harness.render(&camera([16.0, 9.0, 11.0], 0.0, -38.0)).1
            })
            .collect();
        let pages = harness.renderer.gpu_readout().terrain_pages;
        assert_eq!(pages.pages == 0, triangles, "{name}: {pages:?}");
        assert_eq!((pages.overflowed, pages.expanded), (0, 0), "{name}");
        frames
    });
    for (step, (pages, triangles)) in frames[0].iter().zip(&frames[1]).enumerate() {
        let steps: Vec<u8> = pages
            .iter()
            .zip(triangles)
            .map(|(a, b)| a.abs_diff(*b))
            .collect();
        let far = steps
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| pixel.iter().any(|step| *step > 6))
            .count();
        let mean = steps.iter().map(|step| f64::from(*step)).sum::<f64>() / steps.len() as f64;
        eprintln!("{name} step {step}: mean {mean:.4}, {far} pixels past 6");
        assert!(mean < 0.1, "{name} step {step}: mean {mean}");
        assert!(far <= 12, "{name} step {step}: {far} pixels differ");
    }
}

#[test]
fn rough_ground_draws_as_its_triangles_do_through_a_morph() {
    compare("rough", || Terrain::new(rough));
}

#[test]
fn abrupt_materials_tints_and_holes_draw_as_their_triangles_do() {
    compare("abrupt", || {
        Terrain::new(holed).painted(
            Paint {
                tint,
                material: abrupt,
            },
            &["material/ground", "material/rock", "material/moss"],
        )
    });
}

#[test]
fn six_layers_draw_as_their_triangles_do() {
    compare("layers", || {
        Terrain::layered(rough, Some(Layers { weights: six })).painted(
            Paint {
                tint,
                material: |_, _| 0,
            },
            &["material/layered"],
        )
    });
}

#[test]
fn water_draws_over_its_bed_as_its_triangles_do() {
    compare("water", || {
        Terrain::new(bed).with_water(level, "material/water")
    });
}

/// Ring ratios and tile sizes that are no powers of two, away from the
/// world's origin and scaled.
#[test]
fn uneven_rings_draw_as_their_triangles_do() {
    compare("uneven", || {
        Terrain::rings(rough, 12, &[(0.25, 9.0), (0.75, 30.0), (2.25, 100.0)])
    });
}
