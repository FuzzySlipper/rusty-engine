//! Soft ground and the marks pressed into it (`ground_marks.rs`,
//! `rusty::ground_marks`): a post on flat ground stands in the soft layer up
//! to its depth, a pit pressed down to the ground shows the post's foot, and
//! filled again it hides it. Same harness as `tests/screenshots.rs`.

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
fn scene(mut terrain: Terrain, layered: bool) -> Harness {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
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
    RenderDiff::Environment(EnvironmentOp::SetGroundMarks {
        marks: Some(GroundMarksDescriptor {
            cell_size: CELL,
            grounds: vec![SOFT],
            surfaces: [("material/ground".to_owned(), layers)].into(),
            ..Default::default()
        }),
    })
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
    let plain = || Terrain::rings(flat, 8, &[(0.5, 10.0), (2.0, 60.0)]);
    let layers = Layers {
        weights: |_, _| [0.0, 1.0, 0.0, 0.0, 0.0, 0.0],
    };
    let layered = || Terrain::layered_rings(flat, layers, 8, &[(0.5, 10.0), (2.0, 60.0)]);
    for (terrain, layer) in [(plain(), 0), (layered(), 1)] {
        let mut harness = scene(terrain, layer > 0);
        let bare = shown(&mut harness);
        assert!((bare - HIGH).abs() < NEAR, "layer {layer}: {bare} m bare");
        harness.apply(vec![soften(layer)]);
        let deep = shown(&mut harness);
        assert!(
            (deep - (HIGH - DEPTH)).abs() < NEAR,
            "layer {layer}: {deep} m stand out of the soft ground"
        );
        // A pit from the post to under the eye.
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
