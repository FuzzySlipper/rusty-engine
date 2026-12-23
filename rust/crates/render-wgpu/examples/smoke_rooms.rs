//! The smoke and heat scene (`voxel-smoke-fixture`) as a film: the rooms seen
//! through their near walls, and in them the smoke a transport measured.
//!
//! ```text
//! cargo run --release -p voxel-smoke-fixture --example compare -- \
//!     --out DIR --models reference,rooms-8 --fields 0.5
//! cargo run --release -p render-wgpu --example smoke_rooms -- \
//!     --fields DIR/rooms-8.fields --out FRAMES [--size 960x560]
//!     [--frames 0..1200] [--every 1]
//! ```
//!
//! The picture follows the measurement and gives nothing back. A coarse
//! transport knows one smoke for a whole pocket; here each pocket's smoke is
//! spread over the fine air near it, never through a solid voxel and never
//! more or less of it than was measured.
//!
//! Beside the pictures lie `solid-<seconds>.bin`, a byte a voxel after each
//! thing that is done to the place, for cuts through it.

#[path = "../tests/support/mod.rs"]
mod support;

use render_host_contracts::{RendererCameraProjection, RendererCompositionCamera};
use render_model::*;
use render_wgpu::{encode_png, FogField, FogFieldRegion, OffscreenTarget, RendererOptions};
use support::{instance, material, plain_payload, static_mesh, transform, Harness};
use voxel_pockets::{Voxels, AIR};
use voxel_smoke_fixture::scene::{Act, Scene, Variant, FIRE_OUT, PLACE, VOXEL};

/// Seconds between the pictures of a `.fields` file.
const APART: f64 = 0.5;
/// How much a gram of smoke in a cubic metre hides, per metre: what wood
/// smoke does.
const HIDES: f32 = 8.0;
/// Only lamps light fog: this stands for the daylight that lights the walls.
const SMOKE_GLOWS: [f32; 3] = [0.42, 0.43, 0.45];
/// Turns of the spreading: about half a metre.
const TURNS: usize = 24;
const EDGE: f32 = VOXEL as f32;
/// Stone, partition, door, and what is heaped.
const COLOURS: [[f32; 4]; 4] = [
    [0.20, 0.19, 0.18, 1.0],
    [0.12, 0.24, 0.40, 1.0],
    [0.42, 0.18, 0.06, 1.0],
    [0.12, 0.24, 0.40, 1.0],
];
const FIRE_AT: [f32; 3] = [2.1, 0.55, 2.1];

struct Arguments {
    fields: std::path::PathBuf,
    out: std::path::PathBuf,
    size: (u32, u32),
    frames: std::ops::Range<usize>,
    every: usize,
}

fn arguments() -> Arguments {
    let mut parsed = Arguments {
        fields: Default::default(),
        out: ".".into(),
        size: (960, 560),
        frames: 0..usize::MAX,
        every: 1,
    };
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        let value = args
            .next()
            .unwrap_or_else(|| panic!("{flag} takes a value"));
        let pair = |between: &str| {
            let (a, b) = value.split_once(between).expect("two numbers");
            (a.parse().expect("a number"), b.parse().expect("a number"))
        };
        match flag.as_str() {
            "--fields" => parsed.fields = value.into(),
            "--out" => parsed.out = value.into(),
            "--size" => parsed.size = pair("x"),
            "--frames" => {
                let (from, to) = pair("..");
                parsed.frames = from as usize..to as usize;
            }
            "--every" => parsed.every = value.parse().expect("a number"),
            _ => panic!("unknown {flag}"),
        }
    }
    parsed
}

/// The scene's voxels as they stand at each moment.
struct Place {
    scene: Scene,
    next: usize,
}

impl Place {
    /// Moves on to `seconds`; whether anything changed.
    fn at(&mut self, seconds: f64) -> bool {
        let mut changed = false;
        while let Some((when, act)) = self.scene.acts.get(self.next).copied() {
            if when > seconds {
                break;
            }
            self.next += 1;
            changed |= !matches!(act, Act::Fire { .. });
            for (span, material) in self.scene.changes(act) {
                for voxel in span.voxels() {
                    self.scene.voxels.set(voxel, material);
                }
            }
        }
        changed
    }

    fn voxels(&self) -> &Voxels {
        &self.scene.voxels
    }

    fn material(&self, at: [i64; 3]) -> Option<u8> {
        let inside = (0..3).all(|axis| (0..PLACE[axis] as i64).contains(&at[axis]));
        inside.then(|| {
            let offset = self.scene.variant.offset;
            self.voxels()
                .get([0, 1, 2].map(|axis| at[axis] as usize + offset[axis]))
        })
    }

    /// The faces the rooms' own air meets, one mesh for each material: seen
    /// from outside they face away, so the near walls and the ceiling are
    /// not drawn.
    fn faces(&self) -> [(Vec<f32>, Vec<f32>, Vec<u32>); 4] {
        let mut meshes: [(Vec<f32>, Vec<f32>, Vec<u32>); 4] = Default::default();
        let offset = self.scene.variant.offset;
        for voxel in all() {
            let own = [0, 1, 2].map(|axis| voxel[axis] + offset[axis]);
            if self.voxels().get(own) != AIR || !self.scene.inside(own) {
                continue;
            }
            for axis in 0..3 {
                for side in [-1, 1] {
                    let mut beside = voxel.map(|along| along as i64);
                    beside[axis] += side;
                    let Some(solid) = self.material(beside).filter(|solid| *solid != AIR) else {
                        continue;
                    };
                    quad(&mut meshes[usize::from(solid) - 1], voxel, axis, side);
                }
            }
        }
        meshes
    }
}

fn all() -> impl Iterator<Item = [usize; 3]> {
    (0..PLACE[2])
        .flat_map(|z| (0..PLACE[1]).flat_map(move |y| (0..PLACE[0]).map(move |x| [x, y, z])))
}

/// The face of an air voxel on one side, turned to the air.
fn quad(mesh: &mut (Vec<f32>, Vec<f32>, Vec<u32>), voxel: [usize; 3], axis: usize, side: i64) {
    let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
    let first = (mesh.0.len() / 3) as u32;
    let mut normal = [0.0; 3];
    normal[axis] = -side as f32;
    for (du, dv) in [(0, 0), (1, 0), (1, 1), (0, 1)] {
        let mut corner = voxel;
        corner[axis] += usize::from(side > 0);
        corner[u] += du;
        corner[v] += dv;
        mesh.0.extend(corner.map(|along| along as f32 * EDGE));
        mesh.1.extend(normal);
    }
    // Counter-clockwise as seen from the air.
    let turns = if side > 0 {
        [0, 2, 1, 0, 3, 2]
    } else {
        [0, 1, 2, 0, 2, 3]
    };
    mesh.2.extend(turns.map(|corner| first + corner));
}

/// One picture's smoke in every voxel of the place, grams a cubic metre.
fn smoke(file: &mut std::fs::File, frame: usize) -> Option<Vec<f32>> {
    use std::io::{Read, Seek, SeekFrom};
    let bytes = PLACE.iter().product::<usize>() * 4;
    file.seek(SeekFrom::Start((frame * bytes) as u64)).ok()?;
    let mut read = vec![0; bytes];
    file.read_exact(&mut read).ok()?;
    let (voxels, _) = read.as_chunks::<4>();
    Some(
        voxels
            .iter()
            .map(|voxel| f32::from(u16::from_le_bytes([voxel[0], voxel[1]])) * 1e-5)
            .collect(),
    )
}

/// Spreads what a coarse pocket holds evenly over the fine air around: each
/// two voxels of air that meet share a part of their difference, so none is
/// lost and none goes through a wall.
fn spread(smoke: &mut Vec<f32>, air: &[bool]) {
    let strides = [1, PLACE[0], PLACE[0] * PLACE[1]];
    let mut next = smoke.clone();
    for _ in 0..TURNS {
        next.copy_from_slice(smoke);
        for (axis, stride) in strides.into_iter().enumerate() {
            for low in 0..smoke.len() - stride {
                let high = low + stride;
                let last = low / stride % PLACE[axis] + 1 == PLACE[axis];
                if !last && air[low] && air[high] {
                    let moved = (smoke[low] - smoke[high]) / 7.0;
                    next[low] -= moved;
                    next[high] += moved;
                }
            }
        }
        std::mem::swap(smoke, &mut next);
    }
}

fn camera() -> RendererCompositionCamera {
    let mut camera = support::camera([10.4, 11.0, 14.4], -23.0, -41.0);
    camera.projection = RendererCameraProjection::Perspective {
        fov_y_degrees: 32.0,
        near: 0.1,
        far: 60.0,
    };
    camera
}

fn main() {
    let a = arguments();
    std::fs::create_dir_all(&a.out).expect("the directory is writable");
    let mut file = std::fs::File::open(&a.fields).expect("--fields names a file");
    let mut place = Place {
        scene: Scene::sequence(Variant::default()),
        next: 0,
    };
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            volumetric_fog: VolumetricFogQuality::High,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    support::require_hardware_adapter(&harness.gpu, "smoke in fog regions");
    harness.target = OffscreenTarget::new(&harness.gpu, a.size.0, a.size.1, 1);
    let mut ops = vec![
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [0.018, 0.02, 0.026, 1.0],
        }),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(70),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [0.75, 0.85, 1.0],
                intensity: 0.55,
                enabled: true,
                range: None,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        },
        support::directional([-0.35, -0.85, -0.4], false),
    ];
    for (index, colour) in COLOURS.into_iter().enumerate() {
        ops.push(RenderDiff::DefineMaterial {
            material: material(&format!("material/{index}"), colour, None),
        });
    }
    harness.apply(ops);

    let mut shown: Vec<u64> = Vec::new();
    let mut air = Vec::new();
    let mut version = 0;
    let mut lit = false;
    let mut region = 1;
    for frame in a.frames.step_by(a.every) {
        let Some(mut measured) = smoke(&mut file, frame) else {
            break;
        };
        let seconds = (frame + 1) as f64 * APART;
        let mut ops = Vec::new();
        if place.at(seconds) || version == 0 {
            version += 1;
            ops.extend(shown.drain(..).map(|handle| RenderDiff::Destroy {
                handle: RenderHandle::new(handle),
            }));
            for (index, (positions, normals, indices)) in place.faces().into_iter().enumerate() {
                if indices.is_empty() {
                    continue;
                }
                let mesh = format!("mesh/{index}-{version}");
                let payload = plain_payload(positions, normals, indices);
                ops.push(static_mesh(&mesh, payload, &format!("material/{index}")));
                let handle = 100 + version * 10 + index as u64;
                ops.push(instance(
                    handle,
                    None,
                    &mesh,
                    transform([0.0; 3], 0.0, [1.0; 3]),
                ));
                shown.push(handle);
            }
            let offset = place.scene.variant.offset;
            let solid: Vec<u8> = all()
                .map(|at| {
                    let own = [0, 1, 2].map(|axis| at[axis] + offset[axis]);
                    u8::from(place.voxels().get(own) != AIR || !place.scene.inside(own))
                })
                .collect();
            let name = format!("solid-{seconds:.1}.bin");
            std::fs::write(a.out.join(name), solid).expect("writes");
            air = all()
                .map(|at| {
                    let own = [0, 1, 2].map(|axis| at[axis] + offset[axis]);
                    place.voxels().get(own) == AIR && place.scene.inside(own)
                })
                .collect();
        }
        for (smoke, air) in measured.iter_mut().zip(&air) {
            if !air {
                *smoke = 0.0;
            }
        }
        spread(&mut measured, &air);
        // A region's cells are only taken as it is placed, so each picture
        // places another.
        let last = region;
        region = 3 - region;
        let half = PLACE.map(|along| along as f32 * EDGE * 0.5);
        ops.push(RenderDiff::Environment(EnvironmentOp::RemoveFogRegion {
            id: last,
        }));
        ops.push(RenderDiff::Environment(EnvironmentOp::SetFogRegion {
            id: region,
            region: FogRegionDescriptor {
                center: half,
                half_extents: half,
                yaw_degrees: 0.0,
                cell_size: EDGE,
                density: HIDES,
                albedo: [0.80, 0.80, 0.80],
                emission: SMOKE_GLOWS,
                edge: 0.0,
                noise_scale: 2.2,
                noise_strength: 0.35,
                current: [0.0; 3],
                settle_seconds: 1e6,
            },
        }));
        let burning = seconds < FIRE_OUT;
        let flicker = 1.0 + 0.18 * (seconds * 9.0).sin() + 0.1 * (seconds * 23.0).sin();
        let light = |intensity: f32| LightDescriptor::Point {
            color: [1.0, 0.5, 0.18],
            intensity,
            enabled: burning,
            position: FIRE_AT,
            range: Some(9.0),
            decay: 2.0,
            shadow_intent: LightShadowIntent::Requested,
            shadow: Default::default(),
        };
        if lit {
            ops.push(RenderDiff::Destroy {
                handle: RenderHandle::new(71),
            });
        }
        ops.push(RenderDiff::CreateLight {
            handle: RenderHandle::new(71),
            parent: None,
            light: light(7.0 * flicker as f32),
        });
        lit = true;
        harness.renderer.seed_fog_field(FogField {
            regions: vec![FogFieldRegion {
                id: region,
                center: half,
                half_extents: half,
                yaw_degrees: 0.0,
                cells: PLACE.map(|along| along as u32),
                data: measured
                    .iter()
                    .map(|smoke| [0.0, 0.0, 0.0, *smoke])
                    .collect(),
            }],
        });
        harness.apply(ops);
        harness.renderer.set_presentation_time(seconds);
        // Fog takes a tenth of itself from each new picture.
        let mut pixels = Vec::new();
        for _ in 0..if a.every > 1 { 40 } else { 10 } {
            pixels = harness.render(&camera()).1;
        }
        let png = encode_png(a.size.0, a.size.1, &pixels).expect("encodes");
        std::fs::write(a.out.join(format!("frame-{frame:05}.png")), png).expect("writes");
    }
}
