//! Shots into a dual-contoured wall, drawn (#12177): the scene of
//! `render-projection`'s `density_edit_cost`, its materials textured from
//! three planes, at 1920 × 1080 on a hardware adapter.
//!
//! ```text
//! cargo run --release -p render-wgpu --example density_edit_draw -- --out DIR
//!     [--shots 120]
//! ```
//!
//! Draws each step of a few edits before and after, as `<step>.png`, and
//! says how many bytes of the picture differ from one of the same scene
//! reconstructed whole and drawn by a new renderer. Then fires `--shots`
//! shots, one a frame, and reports the milliseconds of the edit, the
//! projection, the renderer taking the frame's changes and drawing it.

#[path = "../../render-projection/examples/density_shots/mod.rs"]
mod density_shots;
#[path = "../tests/support/mod.rs"]
mod support;

use std::{collections::BTreeMap, path::PathBuf, time::Instant};

use density_shots::{brush, scene, shot, Samples, Scatter, MATERIALS, PANEL, SCORCH, VOXEL, WALL};
use engine_spatial::{VoxelCollisionScene, VoxelDensityEditService, VoxelDensityOperation};
use render_host_contracts::RendererCompositionCamera;
use render_model::*;
use render_projection::{
    voxel_material_id, VoxelProjectionInstance, VoxelProjectionResult, VoxelRenderProjector,
};
use render_wgpu::{encode_png, OffscreenTarget, RendererOptions};
use support::{camera, directional, gpu, require_hardware_adapter, Harness, Resources};

const SIZE: [u32; 2] = [1920, 1080];
const TEXELS: u32 = 64;
/// Texture repeats a voxel.
const REPEAT: f32 = 0.125;
/// Shots at the start of a run fill caches and raise clocks.
const WARMING: usize = 20;

/// Bricks of `color`, so a turned or swimming texture shows.
fn bricks(color: [u8; 3]) -> Vec<u8> {
    (0..TEXELS * TEXELS)
        .flat_map(|index| {
            let [x, y] = [index % TEXELS, index / TEXELS];
            let row = y / 16;
            let mortar = y % 16 < 2 || (x + row % 2 * 16) % 32 < 2;
            let grain = (x * 7919 + y * 104_729) % 23;
            let shade = |channel: u8| {
                let value = u32::from(channel) + grain;
                (if mortar { value / 2 } else { value }).min(255) as u8
            };
            [shade(color[0]), shade(color[1]), shade(color[2]), 255]
        })
        .collect()
}

fn materials(
    resources: &mut Resources,
) -> (Vec<RenderDiff>, BTreeMap<u16, RenderMaterialDescriptor>) {
    let colors = [
        [120, 124, 130],
        [150, 120, 92],
        [92, 104, 120],
        [156, 152, 142],
        [34, 28, 26],
    ];
    let mut textures = Vec::new();
    let materials = MATERIALS
        .into_iter()
        .zip(colors)
        .map(|(slot, color)| {
            let texture = resources.texture(
                &format!("texture/{slot}"),
                TEXELS,
                TEXELS,
                &bricks(color),
                TextureWrap::Repeat,
            );
            let descriptor = RenderMaterialDescriptor {
                texture: Some(texture.id.clone()),
                roughness: 0.85,
                triplanar: Some(MaterialTriplanarDescriptor { sharpness: 4.0 }),
                texture_transform: Some(MaterialTextureTransformDescriptor {
                    scale: [REPEAT; 2],
                    offset: [0.0; 2],
                }),
                ..RenderMaterialDescriptor::plain(voxel_material_id(slot))
            };
            textures.push(RenderDiff::DefineTexture { texture });
            (slot, descriptor)
        })
        .collect();
    (textures, materials)
}

/// A renderer showing `scene`.
struct View {
    harness: Harness,
    projector: VoxelRenderProjector,
    materials: BTreeMap<u16, RenderMaterialDescriptor>,
}

impl View {
    fn new(scene: &VoxelCollisionScene) -> Self {
        let mut harness = Harness::new(RendererOptions {
            default_world_lights: false,
            ..RendererOptions::default()
        });
        harness.target = OffscreenTarget::new(&harness.gpu, SIZE[0], SIZE[1], 4);
        let (mut ops, materials) = materials(&mut harness.resources);
        ops.push(directional([-0.45, -0.6, -0.35], false));
        ops.push(RenderDiff::CreateLight {
            handle: RenderHandle::new(78),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [1.0; 3],
                intensity: 0.9,
                enabled: true,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
                range: None,
            },
        });
        harness.apply(ops);
        let mut view = Self {
            harness,
            projector: VoxelRenderProjector::new(),
            materials,
        };
        let frame = view.project(scene);
        view.harness.apply(frame.frame.ops);
        view
    }

    fn project(&mut self, scene: &VoxelCollisionScene) -> VoxelProjectionResult {
        self.projector.project(
            &[VoxelProjectionInstance {
                instance_id: "world".to_owned(),
                asset_id: "voxel-object/world".to_owned(),
                transform: Transform::IDENTITY,
                scene,
            }],
            &self.materials,
        )
    }
}

/// The scene's own reconstruction from its voxels, whole.
fn reconstructed(scene: &VoxelCollisionScene) -> VoxelCollisionScene {
    let mut fresh = scene.clone();
    fresh
        .set_mesh_options(scene.mesh_options().clone())
        .expect("the scene meshes");
    fresh
}

/// Looking at `at` (in voxels) of the wall from `back` metres in front.
fn facing(at: [f64; 3], back: f64) -> RendererCompositionCamera {
    camera(
        [
            at[0] * VOXEL + back,
            at[1] * VOXEL + 0.25 * back,
            at[2] * VOXEL + 0.45 * back,
        ],
        -65.0,
        -13.0,
    )
}

fn main() {
    let mut out = None;
    let mut shots = 120;
    let mut arguments = std::env::args().skip(1);
    while let Some(flag) = arguments.next() {
        let value = arguments.next().expect("a flag takes a value");
        match flag.as_str() {
            "--out" => out = Some(PathBuf::from(value)),
            "--shots" => shots = value.parse().expect("--shots takes a count"),
            _ => panic!("unknown flag {flag}"),
        }
    }
    let out = out.expect("--out DIR");
    std::fs::create_dir_all(&out).expect("the output directory");
    require_hardware_adapter(&gpu(), "density_edit_draw");
    println!("adapter: {}", gpu().adapter_summary().line());

    let seam = [WALL[0], 14.0, 96.0];
    let steps = [
        ("0-before", WALL, Vec::new()),
        ("1-hit", WALL, shot(WALL, 3.0)),
        (
            "2-second-cut",
            WALL,
            shot([WALL[0], WALL[1] + 3.0, WALL[2] + 3.5], 3.0),
        ),
        (
            "3-paint",
            WALL,
            vec![brush(
                [WALL[0], WALL[1] - 5.0, WALL[2] - 4.0],
                2.5,
                VoxelDensityOperation::Paint,
                SCORCH,
            )],
        ),
        ("4-seam-hit", seam, shot(seam, 3.0)),
        ("5-blast", seam, shot([48.0, 14.0, 96.0], 9.0)),
        (
            "6-fill",
            WALL,
            vec![brush(WALL, 4.0, VoxelDensityOperation::Add, PANEL)],
        ),
    ];
    let mut world = scene();
    let mut view = View::new(&world);
    for (name, at, batch) in steps {
        if !batch.is_empty() {
            VoxelDensityEditService::apply(&mut world, &batch).expect("the edit applies");
            let frame = view.project(&world);
            view.harness.apply(frame.frame.ops);
        }
        let camera = facing(at, 2.2);
        let (_, drawn) = view.harness.render(&camera);
        let (_, whole) = View::new(&reconstructed(&world)).harness.render(&camera);
        let differing = drawn.iter().zip(&whole).filter(|(a, b)| a != b).count();
        println!("{name}: {differing} bytes differ from the scene reconstructed whole");
        let png = encode_png(SIZE[0], SIZE[1], &drawn).expect("the frame encodes");
        std::fs::write(out.join(format!("{name}.png")), png).expect("the picture is written");
    }

    // One shot a frame over the wall.
    let mut world = scene();
    let mut view = View::new(&world);
    let camera = facing(WALL, 2.2);
    let mut random = Scatter(12177);
    let mut samples = Samples::default();
    for index in 0..WARMING + shots {
        let mut near = |spread: f64| (random.next() - 0.5) * spread;
        let center = [
            WALL[0] + near(1.0),
            WALL[1] + near(16.0),
            WALL[2] + near(20.0),
        ];
        let started = Instant::now();
        let applied = VoxelDensityEditService::apply(&mut world, &shot(center, 2.0));
        let edited = started.elapsed();
        if applied.is_err() {
            continue;
        }
        let frame = view.project(&world);
        let projected = started.elapsed();
        let delta = view
            .harness
            .world
            .apply(frame.frame)
            .expect("the frame applies");
        let retained = started.elapsed();
        let issues = view.harness.renderer.apply(&delta, &view.harness.resources);
        assert!(issues.is_empty(), "{issues:?}");
        let uploaded = started.elapsed();
        let stats = view
            .harness
            .renderer
            .render_offscreen(&camera, &view.harness.target);
        assert!(stats.draws > 0);
        let drawn = started.elapsed();
        // Out of the timings: the queue empties before the next shot.
        view.harness.target.read_rgba(&view.harness.gpu);
        if index < WARMING {
            continue;
        }
        for (name, from, to) in [
            ("edit", Default::default(), edited),
            ("project", edited, projected),
            ("retain", projected, retained),
            ("upload", retained, uploaded),
            ("draw", uploaded, drawn),
            ("all", Default::default(), drawn),
        ] {
            samples.add(name, (to - from).as_secs_f64() * 1e3);
        }
    }
    println!("{:<8} {:>7} {:>7}", "ms", "p50", "p95");
    for name in ["edit", "project", "retain", "upload", "draw", "all"] {
        println!(
            "{name:<8} {:>7.2} {:>7.2}",
            samples.at(name, 0.5),
            samples.at(name, 0.95)
        );
    }
}
