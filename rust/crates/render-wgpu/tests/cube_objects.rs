//! Cube objects: bodies of a kind that share a mesh.
//!
//! What a room of them costs is ignored; run it with
//! `cargo test --release -p render-wgpu --test cube_objects -- --ignored --nocapture`.

mod support;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use core_space::{ChunkDims, WorldPos};
use core_voxel::VoxelValue;
use engine_spatial::{SurfaceMeshOptions, VoxelBodies, VoxelBody, VoxelBodyKind, VoxelBodyPose};
use render_model::*;
use render_projection::{
    VoxelBodyConditions, VoxelBodyDrawing, VoxelBodyDrawings, VoxelBodyEye, VoxelBodyLook,
    VoxelBodyMeshReadout,
};
use render_wgpu::{OffscreenTarget, RendererOptions};
use support::*;
use svc_mesh::{CubeRelief, Reliefs};

const WOOD: u16 = 1;
const CELL: f64 = 0.03125;

fn body(size: [u32; 3], solid: impl Fn([u32; 3]) -> bool) -> VoxelBody {
    let [x, y, z] = size;
    let dims = ChunkDims::new(x, y, z).unwrap();
    let values: Vec<_> = (0..x * y * z)
        .map(|at| match solid([at % x, at / x % y, at / (x * y)]) {
            true => VoxelValue::solid_raw(WOOD),
            false => VoxelValue::EMPTY,
        })
        .collect();
    VoxelBody::new(dims, CELL, &values).unwrap()
}

/// A table, a chair, a crate with a lid that stands over, and a vase.
fn kinds() -> [VoxelBody; 4] {
    let post = |at: u32, end: u32| at < 2 || at >= end - 2;
    let round = |x: u32, z: u32, reach: f64| {
        let off = |at: u32| f64::from(at) + 0.5 - 6.0;
        off(x).hypot(off(z)) < reach
    };
    [
        body([32, 24, 20], move |[x, y, z]| {
            y >= 22 || (post(x, 32) && post(z, 20))
        }),
        body([14, 28, 14], move |[x, y, z]| {
            (12..14).contains(&y) || (y < 12 && post(x, 14) && post(z, 14)) || (y >= 14 && z < 2)
        }),
        body([20, 18, 20], |[x, y, z]| {
            let inside = |at: u32| (1..19).contains(&at);
            y >= 16 || (inside(x) && inside(z))
        }),
        body([12, 16, 12], move |[x, y, z]| {
            let reach = 5.5 - (f64::from(y) - 6.0).abs() * 0.3;
            round(x, z, reach) && !(y > 1 && round(x, z, reach - 1.6))
        }),
    ]
}

struct Room {
    /// Boxed: two rooms by value fill a test's stack.
    harness: Box<Harness>,
    bodies: VoxelBodies,
    drawings: VoxelBodyDrawings,
    materials: BTreeMap<String, RenderMaterialDescriptor>,
}

impl Room {
    /// `count` objects 1.1 m apart on a floor, sharing their kinds' meshes or
    /// each with its own, near enough for relief if that is wanted.
    fn new(count: u32, shared: bool, relief: bool, options: RendererOptions) -> Self {
        let mut harness = Box::new(Harness::new(options));
        let grain = checker(32, [150, 105, 60, 255], [120, 80, 45, 255]);
        let texture =
            (harness.resources).texture("texture/wood", 32, 32, &grain, TextureWrap::Repeat);
        let wood = material("wood", [1.0; 4], Some("texture/wood"));
        let ops = vec![
            directional([0.4, -0.7, 0.3], true),
            RenderDiff::DefineTexture { texture },
            RenderDiff::DefineMaterial {
                material: wood.clone(),
            },
            RenderDiff::DefineMaterial {
                material: material("floor", [0.5, 0.5, 0.5, 1.0], None),
            },
            static_mesh("mesh/floor", floor(120.0), "floor"),
            instance(2, None, "mesh/floor", Transform::IDENTITY),
        ];
        harness.apply(ops);
        let cut = (0..32 * 32).map(|at| (at % 32 / 4 + at / 32 / 8) % 5 == 0);
        let cut = Arc::new(CubeRelief::new(32, cut.collect(), 2, 0.1).unwrap());
        let look = VoxelBodyLook {
            materials: [(WOOD, "wood".into())].into(),
            relief: relief.then(|| Arc::new(Reliefs::of([(WOOD, cut)]))),
            corner_occlusion: 0.5,
            ..VoxelBodyLook::default()
        };
        let mut room = Self {
            harness,
            bodies: VoxelBodies::default(),
            drawings: VoxelBodyDrawings::new("body", 16, SurfaceMeshOptions::default()),
            materials: [("wood".to_owned(), wood)].into(),
        };
        room.drawings.see_from(Some(Self::eye()), None);
        let kinds = kinds();
        let side = f64::from(count).sqrt().ceil() as u32;
        for at in 0..count {
            let kind = (at % 4) as usize;
            let mut body = kinds[kind].clone();
            if shared {
                body = body.of_kind(VoxelBodyKind(kind as u64));
            }
            let (x, z) = (f64::from(at % side), f64::from(at / side));
            let half = (f64::from(at) * 0.7 % 3.1) * 0.5;
            let id = room.bodies.insert(body.with_pose(VoxelBodyPose {
                translation: WorldPos::new((x - f64::from(side) * 0.5) * 1.1, 0.0, -2.0 - z * 1.1),
                rotation: [0.0, half.sin(), 0.0, half.cos()],
            }));
            let choice = match shared {
                true => VoxelBodyDrawing::Automatic,
                false => VoxelBodyDrawing::Meshes,
            };
            let body = room.bodies.get(id).unwrap();
            let ops = (room.drawings).show(id, body, look.clone(), choice, None, |_| true);
            room.harness.apply(ops);
        }
        room
    }

    fn eye() -> VoxelBodyEye {
        VoxelBodyEye {
            position: WorldPos::new(0.0, 1.7, 0.0),
            half_height: 0.6,
            relief: 1e6,
            orthographic: false,
        }
    }

    /// The end of a call. Returns how many bodies wait, and what it did.
    fn settle(&mut self) -> (u32, usize) {
        let materials = &self.materials;
        let conditions = VoxelBodyConditions {
            scene: Some(Self::eye()),
            backdrop: None,
            by_volumes: &|_| true,
            asleep: &|_| true,
            more: &mut |_| true,
        };
        let (mut ops, mut meshed) = (Vec::new(), VoxelBodyMeshReadout::default());
        let material = |id: &str| materials.get(id);
        let choice = (self.drawings)
            .choose(&self.bodies, material, conditions, &mut ops, &mut meshed)
            .unwrap();
        ops.extend(self.drawings.draw(&self.bodies, material).unwrap().0);
        let count = ops.len();
        if count > 0 {
            self.harness.apply(ops);
        }
        (choice.waiting, count)
    }

    fn settled(mut self) -> Self {
        while self.settle().0 > 0 {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        self
    }
}

fn options(shadows: bool) -> RendererOptions {
    RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    }
}

#[test]
fn objects_of_a_kind_draw_what_bodies_of_their_own_do() {
    for relief in [false, true] {
        let [mut shared, mut alone] =
            [true, false].map(|shared| Room::new(9, shared, relief, options(true)).settled());
        for yaw in [-20.0, 15.0] {
            let view = camera([0.3, 1.5, 0.4], yaw, -20.0);
            let (stats, together) = shared.harness.render(&view);
            let apart = alone.harness.render(&view).1;
            assert!(stats.draws > 0);
            let differing = differing_fraction(&together, &apart);
            assert!(differing < 1e-3, "relief {relief}, {yaw}: {differing}");
        }
    }
}

#[test]
#[ignore = "a timing bench: run explicitly with --release"]
fn what_a_room_costs() {
    println!("adapter: {}", gpu().adapter_summary().name);
    let median = |values: &mut Vec<f64>| {
        values.sort_by(f64::total_cmp);
        values[values.len() / 2]
    };
    for (count, relief) in [
        (0, false),
        (50, false),
        (50, true),
        (200, true),
        (1000, false),
        (1000, true),
    ] {
        for shared in [true, false] {
            let started = Instant::now();
            let mut room = Room::new(count, shared, relief, options(true)).settled();
            let placed = started.elapsed().as_secs_f64() * 1e3;
            room.harness.target = OffscreenTarget::new(&room.harness.gpu, 1920, 1080, 4);
            let view = |frame: u32| camera([0.0, 1.7, 0.0], f64::from(frame % 40) - 20.0, -12.0);
            let (mut rest, mut encode, mut whole) = (Vec::new(), Vec::new(), Vec::new());
            let mut stats = None;
            for frame in 0..160 {
                let started = Instant::now();
                room.settle();
                let settled = started.elapsed().as_secs_f64() * 1e3;
                let started = Instant::now();
                let drawn =
                    (room.harness.renderer).render_offscreen(&view(frame), &room.harness.target);
                let encoded = started.elapsed().as_secs_f64() * 1e3;
                room.harness.gpu.wait();
                if frame >= 40 {
                    rest.push(settled);
                    encode.push(encoded);
                    whole.push(started.elapsed().as_secs_f64() * 1e3);
                }
                stats = Some(drawn);
            }
            let stats = stats.unwrap();
            println!(
                "{count:4} objects, relief {relief:5}, shared {shared:5}: set up {placed:7.1} ms; a frame: bodies {:.3} ms, draw on the CPU {:.3} ms, until the GPU is done {:.3} ms; {} draws, {} calls, {} shadow draws",
                median(&mut rest),
                median(&mut encode),
                median(&mut whole),
                stats.draws,
                stats.draw_calls,
                stats.shadow_draws,
            );
        }
    }
}
