//! The scenes lighting is judged on (docs/lighting.md, "A reference to judge
//! by"), written as snapshots `rusty-scene-render` draws:
//!
//! ```text
//! cargo run -p csharp-product-runtime --example lighting-scenes -- DIR
//! ```
//!
//! - `torch-cave`: a cavern of half-metre cells and pillars, closed to the
//!   sky, lit by torches (a flame that glows and a point light above it), a
//!   glowing pool with no light of its own, and crystals around a corner
//!   whose light arrives by bounces alone.
//! - `colour-room`: a white room with a red and a green wall whose only light
//!   is a glowing ceiling panel, with matt, glossy and metal things in it.
//! - `reflecting-pond`: still water and a glass table under the sun and the
//!   sky, reflecting a bright tower that stands above the picture.
//! - `night-market`: a square of stalls under the moon, lit by 72 lanterns
//!   whose reaches cross, four floodlights that reach without end, and
//!   glowing signs that no lamp stands for.
//!
//! They ask for ray-traced global illumination under DLSS; the tool's
//! `--choose` picks other settings.

use std::collections::{BTreeMap, HashMap};
use std::f32::consts::TAU;
use std::path::PathBuf;

use csharp_product_runtime::scene_snapshot::{
    write_scene_snapshot, SceneSnapshotHost, SceneSnapshotMetadata, SceneSnapshotProduct,
};
use render_host_contracts::*;
use render_model::*;
use render_presentation::{SceneCall, SceneState};
use render_wgpu::{encode_png, RendererOptions, SceneChange};

fn main() -> Result<(), String> {
    let directory = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .ok_or("usage: lighting-scenes DIR")?;
    std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    for (name, scene) in [
        ("torch-cave", torch_cave()),
        ("colour-room", colour_room()),
        ("reflecting-pond", reflecting_pond()),
        ("night-market", night_market()),
    ] {
        let path = directory.join(format!("{name}.rscene"));
        scene.write(name, &path)?;
        println!("{}", path.display());
    }
    Ok(())
}

/// What is drawn, and from where.
#[derive(Default)]
struct Scene {
    ops: Vec<RenderDiff>,
    resources: BTreeMap<String, Vec<u8>>,
    handles: u64,
    eye: [f64; 3],
    yaw_degrees: f64,
    pitch_degrees: f64,
    fov_y_degrees: f64,
}

impl Scene {
    fn seen_from(eye: [f64; 3], yaw_degrees: f64, pitch_degrees: f64, fov_y_degrees: f64) -> Self {
        Self {
            eye,
            yaw_degrees,
            pitch_degrees,
            fov_y_degrees,
            ..Self::default()
        }
    }

    fn handle(&mut self) -> RenderHandle {
        self.handles += 1;
        RenderHandle::new(self.handles)
    }

    fn material(&mut self, id: &str, material: RenderMaterialDescriptor) {
        let material = RenderMaterialDescriptor {
            id: format!("material/{id}"),
            ..material
        };
        self.ops.push(RenderDiff::DefineMaterial { material });
    }

    fn texture(&mut self, id: &str, size: [u32; 2], rgba: &[u8]) -> String {
        let id = format!("texture/{id}");
        let png = encode_png(size[0], size[1], rgba).expect("a texture encodes");
        let texture = TextureDescriptor::admit_png_rgba8_resource(
            id.clone(),
            &png,
            TextureFilter::Linear,
            TextureWrap::Repeat,
            1,
        )
        .expect("a texture is admitted");
        if let Some(TexturePayloadSource::Resource { resource }) =
            texture.payload.as_ref().map(|payload| &payload.source)
        {
            self.resources.insert(resource.clone(), png);
        }
        self.ops.push(RenderDiff::DefineTexture { texture });
        id
    }

    /// Show `mesh` where it was built, each slot in the material named.
    fn show(&mut self, name: &str, mesh: Mesh, materials: &[&str]) {
        let asset = format!("mesh/{name}");
        self.ops.push(RenderDiff::DefineStaticMesh {
            asset: StaticMeshAsset {
                asset: asset.clone(),
                payload: mesh.payload(materials.len()),
                material_slots: materials
                    .iter()
                    .enumerate()
                    .map(|(slot, material)| MeshMaterialSlot {
                        slot: slot as u16,
                        material: format!("material/{material}"),
                    })
                    .collect(),
                collision: MeshCollisionPolicy::VisualOnly,
                deferred: false,
            },
        });
        let handle = self.handle();
        self.ops.push(RenderDiff::CreateStaticMeshInstance {
            handle,
            parent: None,
            instance: StaticMeshInstanceDescriptor {
                asset,
                transform: Transform {
                    translation: [0.0; 3],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    scale: [1.0; 3],
                },
                visible: true,
                material_overrides: Vec::new(),
                metadata: RenderMetadata::default(),
                layer: RenderLayer::Scene,
                shadow_casting: ShadowCasting::Cast,
            },
        });
    }

    fn light(&mut self, light: LightDescriptor) {
        let handle = self.handle();
        self.ops.push(RenderDiff::CreateLight {
            handle,
            parent: None,
            light,
        });
    }

    fn write(self, name: &str, path: &std::path::Path) -> Result<(), String> {
        let camera = RendererCompositionCamera {
            id: "main".to_owned(),
            pose: RendererCameraPose {
                position: self.eye,
                pitch_degrees: self.pitch_degrees,
                yaw_degrees: self.yaw_degrees,
            },
            basis: None,
            projection: RendererCameraProjection::Perspective {
                fov_y_degrees: self.fov_y_degrees,
                near: 0.05,
                far: 200.0,
            },
            motion: None,
            viewmodel_fov_y_degrees: 0.0,
        };
        let composition = RendererViewComposition {
            views: vec![RendererCompositionView {
                id: "main".to_owned(),
                camera_id: camera.id.clone(),
                target: RendererViewTarget::Primary,
                viewport: RendererViewport {
                    x: 0.0,
                    y: 0.0,
                    width: 1.0,
                    height: 1.0,
                },
                order: 0,
                viewport_anchor: None,
            }],
            cameras: vec![camera],
            targets: Vec::new(),
            presentations: Vec::new(),
        };
        let options = RendererOptions {
            default_world_lights: false,
            settings: RendererSettingsDescriptor {
                shadows: true,
                ray_traced_shadows: true,
                antialiasing: Antialiasing::Dlss,
                global_illumination: GlobalIllumination::RayTraced,
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        };
        let metadata = SceneSnapshotMetadata {
            product: Some(SceneSnapshotProduct {
                id: "engine.lighting-scenes".to_owned(),
                title: name.to_owned(),
            }),
            host: SceneSnapshotHost {
                version: env!("CARGO_PKG_VERSION").to_owned(),
                abi_fingerprint: String::new(),
            },
            adapter: None,
            // Nothing of the scene is of a time.
            written_at_unix_ms: 0,
            options: options.into(),
            player_settings: Default::default(),
        };
        let call = SceneCall {
            changes: vec![
                SceneChange::Frame(RenderFrameDiff { ops: self.ops }),
                SceneChange::ViewComposition(composition),
            ],
            entities: HashMap::new(),
            state: SceneState {
                elapsed_seconds: 10.0,
                world_revision: 1,
                step: 1,
                held: true,
                lead: None,
                preparation_batch: 0,
                update: 0,
            },
        };
        let resources = self
            .resources
            .iter()
            .map(|(id, bytes)| (id.as_str(), bytes.as_slice()));
        write_scene_snapshot(path, &metadata, call, resources, &Default::default()).map(|_| ())
    }
}

/// Triangles by material slot.
#[derive(Default)]
struct Mesh {
    positions: Vec<f32>,
    normals: Vec<f32>,
    uvs: Vec<f32>,
    indices: BTreeMap<u16, Vec<u32>>,
}

impl Mesh {
    fn vertex(&mut self, position: [f32; 3], normal: [f32; 3], uv: [f32; 2]) -> u32 {
        self.positions.extend(position);
        self.normals.extend(normal);
        self.uvs.extend(uv);
        (self.positions.len() / 3 - 1) as u32
    }

    /// The parallelogram from `corner` along `u` and `v`, facing u × v.
    fn quad(&mut self, slot: u16, corner: [f32; 3], u: [f32; 3], v: [f32; 3]) {
        let normal = unit(cross(u, v));
        let at = |s: f32, t: f32| std::array::from_fn(|i| corner[i] + u[i] * s + v[i] * t);
        let (across, up) = (length(u), length(v));
        let corners = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]
            .map(|(s, t)| self.vertex(at(s, t), normal, [s * across, (1.0 - t) * up]));
        let [a, b, c, d] = corners;
        self.indices
            .entry(slot)
            .or_default()
            .extend([a, b, c, a, c, d]);
    }

    /// The box from `min` to `max`, its faces outward, or `inward` for a
    /// room; `slot` picks each face's by its outward normal.
    fn boxed(
        &mut self,
        min: [f32; 3],
        max: [f32; 3],
        inward: bool,
        slot: impl Fn([f32; 3]) -> u16,
    ) {
        for axis in 0..3 {
            for side in [0, 1] {
                let (a, b) = ((axis + 1) % 3, (axis + 2) % 3);
                let mut normal = [0.0; 3];
                normal[axis] = if side == 1 { 1.0 } else { -1.0 };
                let mut corner = min;
                corner[axis] = if side == 1 { max[axis] } else { min[axis] };
                let (mut u, mut v) = ([0.0; 3], [0.0; 3]);
                u[a] = max[a] - min[a];
                v[b] = max[b] - min[b];
                // u × v is along +axis.
                if (side == 1) == inward {
                    std::mem::swap(&mut u, &mut v);
                }
                self.quad(slot(normal), corner, u, v);
            }
        }
    }

    fn ball(&mut self, slot: u16, center: [f32; 3], radius: f32) {
        const RINGS: u32 = 64;
        const SECTORS: u32 = 128;
        let mut rows = Vec::new();
        for ring in 0..=RINGS {
            let (sin, cos) = (ring as f32 / RINGS as f32 * TAU * 0.5).sin_cos();
            for sector in 0..=SECTORS {
                let turn = sector as f32 / SECTORS as f32;
                let (s, c) = (turn * TAU).sin_cos();
                let normal = [sin * c, cos, sin * s];
                let position = std::array::from_fn(|i| center[i] + normal[i] * radius);
                let uv = [turn, ring as f32 / RINGS as f32];
                rows.push(self.vertex(position, normal, uv));
            }
        }
        let at = |ring: u32, sector: u32| rows[(ring * (SECTORS + 1) + sector) as usize];
        let indices = self.indices.entry(slot).or_default();
        for ring in 0..RINGS {
            for sector in 0..SECTORS {
                let (a, b) = (at(ring, sector), at(ring, sector + 1));
                let (c, d) = (at(ring + 1, sector), at(ring + 1, sector + 1));
                indices.extend([a, b, d, a, d, c]);
            }
        }
    }

    fn payload(self, slots: usize) -> MeshPayloadDescriptor {
        let (mut min, mut max) = ([f32::MAX; 3], [f32::MIN; 3]);
        for point in self.positions.as_chunks::<3>().0 {
            for axis in 0..3 {
                min[axis] = min[axis].min(point[axis]);
                max[axis] = max[axis].max(point[axis]);
            }
        }
        let mut indices = Vec::new();
        let mut groups = Vec::new();
        for (slot, triangles) in self.indices {
            assert!(usize::from(slot) < slots);
            groups.push(MeshGroupDescriptor {
                material_slot: slot,
                start: indices.len() as u32,
                count: triangles.len() as u32,
            });
            indices.extend(triangles);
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
                vertex_count: (self.positions.len() / 3) as u32,
                index_count: indices.len() as u32,
                index_width: MeshIndexWidth::U32,
                attributes: vec![
                    attribute(MeshAttributeName::Position, 3),
                    attribute(MeshAttributeName::Normal, 3),
                    attribute(MeshAttributeName::Uv, 2),
                ],
            },
            groups,
            bounds: MeshBoundsDescriptor { min, max },
            source: MeshPayloadSource::Inline {
                positions: self.positions.into(),
                normals: self.normals.into(),
                uvs: Some(self.uvs.into()),
                colors: None,
                indices: indices.into(),
            },
            provenance: MeshProvenance::Generated,
            layer_weights: None,
            layer_palette: Vec::new(),
            billboard: false,
            vertex_occlusion: false,
            morph: None,
            product_data: None,
            water_bed: None,
            closed_solid: None,
        }
    }
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn length(a: [f32; 3]) -> f32 {
    a.iter().map(|v| v * v).sum::<f32>().sqrt()
}

fn unit(a: [f32; 3]) -> [f32; 3] {
    let length = length(a);
    a.map(|v| v / length)
}

fn smoothstep(low: f32, high: f32, value: f32) -> f32 {
    let t = ((value - low) / (high - low)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A number in [0, 1) for a lattice point.
fn lattice(point: [i32; 3]) -> f32 {
    let mut bits = 0x9e37_79b9_u32;
    for value in point {
        bits = (bits ^ value as u32).wrapping_mul(0x85eb_ca6b);
        bits ^= bits >> 13;
    }
    bits = bits.wrapping_mul(0xc2b2_ae35);
    ((bits ^ (bits >> 16)) >> 8) as f32 / (1 << 24) as f32
}

/// Smooth noise in [0, 1) over a lattice that repeats every `period` cells.
fn noise(at: [f32; 3], period: i32) -> f32 {
    let base = at.map(f32::floor);
    let blend: [f32; 3] = std::array::from_fn(|i| smoothstep(0.0, 1.0, at[i] - base[i]));
    let mut sum = 0.0;
    for corner in 0..8 {
        let offset: [i32; 3] = std::array::from_fn(|i| (corner >> i) & 1);
        let weight: f32 = (0..3)
            .map(|i| {
                if offset[i] == 1 {
                    blend[i]
                } else {
                    1.0 - blend[i]
                }
            })
            .product();
        let cell = std::array::from_fn(|i| (base[i] as i32 + offset[i]).rem_euclid(period));
        sum += weight * lattice(cell);
    }
    sum
}

/// Patchy grey in sRGB, `dark` to `light`, that tiles.
fn mottled(size: u32, dark: f32, light: f32) -> Vec<u8> {
    (0..size * size)
        .flat_map(|at| {
            let (x, y) = ((at % size) as f32, (at / size) as f32);
            let octave = |cells: i32| {
                let scale = cells as f32 / size as f32;
                noise([x * scale, y * scale, cells as f32], cells)
            };
            let value = 0.5 * octave(4) + 0.3 * octave(16) + 0.2 * octave(48);
            let level = ((dark + (light - dark) * value) * 255.0).round() as u8;
            [level, level, level, 255]
        })
        .collect()
}

fn matt(color: [f32; 3], roughness: f32) -> RenderMaterialDescriptor {
    RenderMaterialDescriptor {
        color: [color[0], color[1], color[2], 1.0],
        roughness,
        ..RenderMaterialDescriptor::plain("")
    }
}

fn metal(color: [f32; 3], roughness: f32) -> RenderMaterialDescriptor {
    RenderMaterialDescriptor {
        metalness: 1.0,
        ..matt(color, roughness)
    }
}

fn glowing(color: [f32; 3], radiance: f32) -> RenderMaterialDescriptor {
    RenderMaterialDescriptor {
        emission_color: color,
        emission_intensity: radiance,
        ..matt([0.05; 3], 1.0)
    }
}

/// Metres along a cell of the cave.
const CELL: f32 = 0.5;
/// The cells the cave may reach, from the corner of cell 0.
const CAVE_CORNER: [f32; 3] = [-17.0, -1.0, -20.0];
const CAVE_CELLS: [i32; 3] = [56, 16, 46];
/// The pillars' middles and half widths, metres.
const PILLARS: [([f32; 2], f32); 7] = [
    ([-3.0, -5.0], 0.75),
    ([3.0, -4.5], 0.5),
    ([-0.5, -9.0], 0.75),
    ([5.5, -9.5], 1.0),
    ([-6.0, -10.5], 0.75),
    ([2.0, -13.0], 0.75),
    ([-2.5, -14.0], 0.5),
];
/// Where a torch hangs and the way it stands off its wall.
const TORCHES: [([f32; 3], [f32; 3]); 4] = [
    ([-2.25, 1.8, -5.0], [1.0, 0.0, 0.0]),
    ([-0.5, 1.8, -9.75], [0.0, 0.0, -1.0]),
    ([4.5, 1.8, -9.5], [-1.0, 0.0, 0.0]),
    ([2.0, 1.8, -12.25], [0.0, 0.0, 1.0]),
];

/// Whether the cave is open at a point, metres.
fn open([x, y, z]: [f32; 3]) -> bool {
    let within = |center: [f32; 3], radius: [f32; 3]| {
        let from = std::array::from_fn(|i| ([x, y, z][i] - center[i]) / radius[i]);
        length(from) + 0.5 * (noise([x * 0.45, y * 0.45, z * 0.45], 1 << 20) - 0.5)
    };
    if y < 0.0 {
        return false;
    }
    let hall = within([0.0, 0.5, -7.0], [8.5, 4.5, 9.0]) < 1.0;
    // Out of the hall to the left, then away from the camera round a corner.
    let corridor = (-13.0..-5.0).contains(&x) && (-8.5..-6.0).contains(&z) && y < 2.5;
    let chamber = within([-12.5, 0.5, -13.0], [3.0, 3.0, 5.0]) < 1.0;
    let pillar = PILLARS.iter().any(|([px, pz], half)| {
        // Wider at the foot and the head.
        let half = half + if !(0.5..3.0).contains(&y) { 0.5 } else { 0.0 };
        (x - px).abs() < half && (z - pz).abs() < half
    });
    (hall || corridor || chamber) && !pillar
}

fn torch_cave() -> Scene {
    let mut scene = Scene::seen_from([0.6, 1.7, 0.2], -15.0, -4.0, 62.0);
    scene
        .ops
        .push(RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [0.0, 0.0, 0.0, 1.0],
        }));
    let grain = scene.texture("stone", [128, 128], &mottled(128, 0.55, 1.0));
    let stone = |color| RenderMaterialDescriptor {
        texture: Some(grain.clone()),
        ..matt(color, 0.9)
    };
    scene.material("granite", stone([0.42, 0.38, 0.34]));
    scene.material("slate", stone([0.24, 0.26, 0.3]));
    scene.material("sandstone", stone([0.62, 0.48, 0.32]));
    scene.material("gold", metal([0.95, 0.72, 0.34], 0.45));
    scene.material("crystal", glowing([0.25, 0.6, 1.0], 6.0));
    scene.material("lava", glowing([1.0, 0.28, 0.04], 9.0));
    scene.material("flame", glowing([1.0, 0.5, 0.15], 40.0));
    scene.material("wood", matt([0.25, 0.14, 0.07], 0.8));

    let cell_open = |cell: [i32; 3]| {
        (0..3).all(|i| (1..CAVE_CELLS[i] - 1).contains(&cell[i]))
            && open(std::array::from_fn(|i| {
                CAVE_CORNER[i] + (cell[i] as f32 + 0.5) * CELL
            }))
    };
    let slot = |cell: [i32; 3]| {
        let at: [f32; 3] = std::array::from_fn(|i| CAVE_CORNER[i] + (cell[i] as f32 + 0.5) * CELL);
        let pool = (at[0] - 2.75).abs() < 1.0 && (at[2] + 7.0).abs() < 0.6 && at[1] < 0.0;
        let crystals = at[0] < -10.0 && at[2] < -11.0 && lattice(cell) > 0.96;
        if pool {
            5
        } else if crystals {
            4
        } else if lattice([cell[1], cell[2], cell[0]]) > 0.985 {
            3
        } else if noise(at.map(|v| v * 0.7), 1 << 20) > 0.6 {
            1
        } else if at[1] < 0.0 {
            2
        } else {
            0
        }
    };
    let mut rock = Mesh::default();
    for z in 0..CAVE_CELLS[2] {
        for y in 0..CAVE_CELLS[1] {
            for x in 0..CAVE_CELLS[0] {
                let cell = [x, y, z];
                if cell_open(cell) {
                    continue;
                }
                for axis in 0..3 {
                    for side in [-1, 1] {
                        let mut beside = cell;
                        beside[axis] += side;
                        if !cell_open(beside) {
                            continue;
                        }
                        let (a, b) = ((axis + 1) % 3, (axis + 2) % 3);
                        let mut corner: [f32; 3] =
                            std::array::from_fn(|i| CAVE_CORNER[i] + cell[i] as f32 * CELL);
                        let (mut u, mut v) = ([0.0; 3], [0.0; 3]);
                        u[a] = CELL;
                        v[b] = CELL;
                        if side == 1 {
                            corner[axis] += CELL;
                        } else {
                            std::mem::swap(&mut u, &mut v);
                        }
                        rock.quad(slot(cell), corner, u, v);
                    }
                }
            }
        }
    }
    let rocks = ["granite", "slate", "sandstone", "gold", "crystal", "lava"];
    scene.show("cave", rock, &rocks);

    let mut torches = Mesh::default();
    for (at, off) in TORCHES {
        let around = |middle: [f32; 3], half: [f32; 3]| {
            (
                std::array::from_fn(|i| middle[i] - half[i]),
                std::array::from_fn(|i| middle[i] + half[i]),
            )
        };
        let along = |distance: f32, height: f32| {
            [
                at[0] + off[0] * distance,
                at[1] + height,
                at[2] + off[2] * distance,
            ]
        };
        let (min, max) = around(along(0.25, -0.25), [0.04, 0.25, 0.04]);
        torches.boxed(min, max, false, |_| 0);
        let (min, max) = around(along(0.25, 0.1), [0.07, 0.1, 0.07]);
        torches.boxed(min, max, false, |_| 1);
        scene.light(LightDescriptor::Point {
            color: [1.0, 0.55, 0.22],
            intensity: 12.0,
            enabled: true,
            position: along(0.35, 0.4),
            range: Some(18.0),
            decay: 2.0,
            shadow_intent: LightShadowIntent::Requested,
            shadow: Default::default(),
        });
    }
    scene.show("torches", torches, &["wood", "flame"]);
    scene
}

fn colour_room() -> Scene {
    let mut scene = Scene::seen_from([0.0, 1.5, 2.35], 0.0, -4.0, 62.0);
    scene
        .ops
        .push(RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [0.0, 0.0, 0.0, 1.0],
        }));
    scene.material("white", matt([0.75, 0.75, 0.75], 0.9));
    scene.material("red", matt([0.65, 0.06, 0.05], 0.9));
    scene.material("green", matt([0.12, 0.5, 0.1], 0.9));
    scene.material("panel", glowing([1.0, 0.86, 0.68], 14.0));
    scene.material("steel", metal([0.9, 0.9, 0.92], 0.2));
    scene.material("rough-silver", metal([0.95, 0.95, 0.95], 0.6));
    scene.material("glazed", matt([0.08, 0.2, 0.55], 0.12));

    let mut room = Mesh::default();
    room.boxed([-2.0, 0.0, -2.5], [2.0, 3.0, 2.5], true, |out| match out {
        [x, ..] if x < 0.0 => 1,
        [x, ..] if x > 0.0 => 2,
        _ => 0,
    });
    scene.show("room", room, &["white", "red", "green"]);
    let mut panel = Mesh::default();
    panel.boxed([-0.65, 2.92, -1.0], [0.65, 2.96, 0.3], false, |_| 0);
    scene.show("panel", panel, &["panel"]);
    // Two turned blocks, one matt and one of steel.
    let mut blocks = Mesh::default();
    turned_block(&mut blocks, 0, [-0.75, -1.35], 18.0, [0.55, 1.7, 0.55]);
    turned_block(&mut blocks, 1, [0.95, -1.2], -24.0, [0.45, 1.1, 0.45]);
    scene.show("blocks", blocks, &["white", "steel"]);
    let mut balls = Mesh::default();
    balls.ball(0, [-1.2, 0.32, 0.35], 0.32);
    balls.ball(1, [0.25, 0.3, 0.1], 0.3);
    scene.show("balls", balls, &["rough-silver", "glazed"]);
    scene
}

/// A block standing on the floor at (x, z), turned about its own height;
/// `half` its half width, whole height and half depth.
fn turned_block(mesh: &mut Mesh, slot: u16, [x, z]: [f32; 2], degrees: f32, half: [f32; 3]) {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let along = [cos, 0.0, -sin].map(|v| v * 2.0 * half[0]);
    let back = [-sin, 0.0, -cos].map(|v| v * 2.0 * half[2]);
    let up = [0.0, half[1], 0.0];
    let add = |a: [f32; 3], b: [f32; 3]| std::array::from_fn(|i| a[i] + b[i]);
    let less = |a: [f32; 3]| a.map(|v| -v);
    let corner = [
        x - 0.5 * (along[0] + back[0]),
        0.0,
        z - 0.5 * (along[2] + back[2]),
    ];
    let far = add(add(corner, along), back);
    mesh.quad(slot, corner, along, up);
    mesh.quad(slot, add(corner, along), back, up);
    mesh.quad(slot, far, less(along), up);
    mesh.quad(slot, add(corner, back), less(back), up);
    mesh.quad(slot, add(corner, up), along, back);
}

/// The ground's height around the pond.
fn ground([x, z]: [f32; 2]) -> f32 {
    let from = length([x / 6.2, (z + 5.5) / 5.4, 0.0]);
    let bank = -0.9 + 1.35 * smoothstep(0.62, 1.12, from);
    bank + 0.22 * (noise([x * 0.8, 7.0, z * 0.8], 1 << 20) - 0.5)
}

fn reflecting_pond() -> Scene {
    // The picture's top edge looks 11 degrees down: it holds no sky and
    // nothing of the tower but its reflection.
    let mut scene = Scene::seen_from([0.0, 2.4, 1.6], 0.0, -36.0, 50.0);
    let sky = scene.texture("sky", [256, 128], &evening_sky(256, 128));
    scene.ops.extend([
        RenderDiff::Environment(EnvironmentOp::SetSkyBackground {
            background: Some(SkyBackgroundDescriptor {
                texture: sky,
                blend: None,
            }),
        }),
        RenderDiff::Environment(EnvironmentOp::SetSkyLight {
            sky_light: Some(SkyLightDescriptor { intensity: 1.0 }),
        }),
    ]);
    let grain = scene.texture("ground", [128, 128], &mottled(128, 0.45, 1.0));
    scene.material(
        "bank",
        RenderMaterialDescriptor {
            texture: Some(grain.clone()),
            ..matt([0.34, 0.36, 0.16], 0.95)
        },
    );
    scene.material(
        "rock",
        RenderMaterialDescriptor {
            texture: Some(grain),
            ..matt([0.45, 0.43, 0.4], 0.8)
        },
    );
    scene.material("plaster", matt([0.82, 0.78, 0.7], 0.85));
    scene.material("tiles", matt([0.6, 0.12, 0.08], 0.6));
    scene.material("windows", glowing([1.0, 0.75, 0.35], 12.0));
    scene.material(
        "water",
        RenderMaterialDescriptor {
            alpha_mode: MaterialAlphaModeDescriptor::Blend,
            water: Some(MaterialWaterDescriptor {
                shallow_color: [0.05, 0.16, 0.16],
                deep_color: [0.01, 0.05, 0.08],
                depth_scale: 1.6,
                shoreline_width: 0.0,
                foam_threshold: 1.0,
                foam_scroll: [0.0; 2],
                normal_scroll_a: [0.03, 0.01],
                normal_scroll_b: [-0.02, 0.025],
                wave_scale: 1.4,
                foam_texture: None,
                ripple_texture: None,
                ripple_scale: 0.05,
                absorption_color: [1.0; 3],
                absorption_distance: 0.0,
                refraction: 0.0,
            }),
            ..matt([1.0; 3], 0.06)
        },
    );

    let mut land = Mesh::default();
    const SIDE: i32 = 120;
    const STEP: f32 = 0.35;
    let place = |column: i32, row: i32| {
        [
            (column as f32 - SIDE as f32 * 0.5) * STEP,
            (row as f32 - SIDE as f32 * 0.5) * STEP - 6.0,
        ]
    };
    for row in 0..=SIDE {
        for column in 0..=SIDE {
            let at = place(column, row);
            let slope = |axis: usize| {
                let (mut less, mut more) = (at, at);
                less[axis] -= 0.1;
                more[axis] += 0.1;
                (ground(more) - ground(less)) / 0.2
            };
            let normal = unit([-slope(0), 1.0, -slope(1)]);
            land.vertex(
                [at[0], ground(at), at[1]],
                normal,
                [at[0] * 0.5, at[1] * 0.5],
            );
        }
    }
    let vertex = |column: i32, row: i32| (row * (SIDE + 1) + column) as u32;
    let triangles = land.indices.entry(0).or_default();
    for row in 0..SIDE {
        for column in 0..SIDE {
            let (a, b) = (vertex(column, row), vertex(column + 1, row));
            let (c, d) = (vertex(column, row + 1), vertex(column + 1, row + 1));
            triangles.extend([a, c, b, b, c, d]);
        }
    }
    scene.show("land", land, &["bank"]);
    let mut water = Mesh::default();
    water.quad(0, [-7.0, 0.0, 0.5], [14.0, 0.0, 0.0], [0.0, 0.0, -12.0]);
    scene.show("water", water, &["water"]);

    let mut rocks = Mesh::default();
    for (x, z, turn, size) in [
        (-3.4, -2.2, 20.0, 0.45),
        (-2.6, -2.9, 55.0, 0.3),
        (3.1, -3.4, -15.0, 0.5),
        (3.9, -2.4, 40.0, 0.35),
        (-1.2, -5.6, 10.0, 0.4),
    ] {
        turned_block(&mut rocks, 0, [x, z], turn, [size, 0.9 * size, 0.8 * size]);
    }
    scene.show("rocks", rocks, &["rock"]);

    // A glass table in the shallows, which has the tower in it too.
    const TABLE: ([f32; 3], [f32; 3]) = ([-1.3, 0.85, -1.9], [0.1, 0.87, -0.8]);
    let mut legs = Mesh::default();
    for x in [TABLE.0[0] + 0.1, TABLE.1[0] - 0.1] {
        for z in [TABLE.0[2] + 0.1, TABLE.1[2] - 0.1] {
            legs.boxed(
                [x - 0.03, -1.0, z - 0.03],
                [x + 0.03, TABLE.0[1], z + 0.03],
                false,
                |_| 0,
            );
        }
    }
    scene.show("legs", legs, &["tiles"]);
    scene.material(
        "glass",
        RenderMaterialDescriptor {
            color: [0.5, 0.7, 0.65, 0.12],
            alpha_mode: MaterialAlphaModeDescriptor::Blend,
            screen_reflection: 0.4,
            ..matt([0.0; 3], 0.05)
        },
    );
    let mut glass = Mesh::default();
    glass.boxed(TABLE.0, TABLE.1, false, |_| 0);
    scene.show("glass", glass, &["glass"]);

    let mut tower = Mesh::default();
    tower.boxed([-1.5, 0.0, -17.0], [1.5, 11.5, -14.0], false, |_| 0);
    tower.boxed([-1.9, 11.5, -17.4], [1.9, 12.4, -13.6], false, |_| 1);
    for storey in 0..4 {
        let sill = 1.6 + 2.6 * storey as f32;
        for x in [-0.95, 0.35] {
            tower.boxed(
                [x, sill, -14.0],
                [x + 0.6, sill + 1.2, -13.96],
                false,
                |_| 2,
            );
        }
    }
    scene.show("tower", tower, &["plaster", "tiles", "windows"]);
    scene.light(LightDescriptor::Directional {
        color: [1.0, 0.9, 0.74],
        intensity: 4.0,
        enabled: true,
        direction: [-0.5, -0.8, -0.55],
        range: None,
        shadow_intent: LightShadowIntent::Requested,
        shadow: Default::default(),
    });
    scene
}

/// The market's stalls: how many a row and rows, and metres between them.
const STALLS: [i32; 2] = [6, 6];
const STALL_STEP: [f32; 2] = [5.0, 5.5];

fn night_market() -> Scene {
    let mut scene = Scene::seen_from([1.2, 2.6, 5.0], -9.0, -9.0, 62.0);
    scene
        .ops
        .push(RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [0.004, 0.006, 0.012, 1.0],
        }));
    let grain = scene.texture("stone", [128, 128], &mottled(128, 0.5, 1.0));
    scene.material(
        "paving",
        RenderMaterialDescriptor {
            texture: Some(grain),
            ..matt([0.4, 0.38, 0.36], 0.75)
        },
    );
    scene.material("plaster", matt([0.62, 0.55, 0.45], 0.9));
    scene.material("wood", matt([0.3, 0.18, 0.09], 0.8));
    scene.material("canvas", matt([0.65, 0.2, 0.14], 0.9));
    scene.material("fruit", matt([0.7, 0.42, 0.06], 0.4));
    scene.material("copper", metal([0.95, 0.6, 0.42], 0.3));
    scene.material("sign", glowing([0.2, 0.9, 0.75], 7.0));

    // Paving and the houses that close the square.
    let mut square = Mesh::default();
    square.boxed([-22.0, -0.5, -38.0], [22.0, 0.0, 9.0], false, |_| 0);
    for (x, z, half, height) in [
        (-19.5, -8.0, [2.5, 10.0], 6.5),
        (19.5, -8.0, [2.5, 10.0], 8.0),
        (-8.0, -36.0, [9.0, 2.0], 7.0),
        (10.0, -36.0, [8.0, 2.0], 9.5),
    ] {
        square.boxed(
            [x - half[0], 0.0, z - half[1]],
            [x + half[0], height, z + half[1]],
            false,
            |_| 1,
        );
    }
    scene.show("square", square, &["paving", "plaster"]);

    let mut stalls = Mesh::default();
    let mut goods = Mesh::default();
    let mut signs = Mesh::default();
    for row in 0..STALLS[1] {
        for column in 0..STALLS[0] {
            let middle = [
                (column as f32 - 0.5 * (STALLS[0] - 1) as f32) * STALL_STEP[0],
                -2.0 - row as f32 * STALL_STEP[1],
            ];
            let at = |x: f32, y: f32, z: f32| [middle[0] + x, y, middle[1] + z];
            let chance = |which: i32| lattice([column, row, which]);
            // A counter, four posts and an awning.
            stalls.boxed(at(-1.1, 0.0, -0.4), at(1.1, 0.9, 0.4), false, |_| 0);
            for (x, z) in [(-1.1, -0.8), (1.0, -0.8), (-1.1, 0.7), (1.0, 0.7)] {
                stalls.boxed(at(x, 0.0, z), at(x + 0.1, 2.3, z + 0.1), false, |_| 0);
            }
            stalls.boxed(at(-1.3, 2.3, -1.0), at(1.3, 2.36, 1.0), false, |_| 1);
            for piece in 0..4 {
                let x = -0.8 + 0.5 * piece as f32;
                let size = 0.1 + 0.08 * chance(10 + piece);
                let slot = u16::from(chance(20 + piece) > 0.7);
                goods.ball(slot, at(x, 0.9 + size, 0.1), size);
            }
            let warm = [1.0, 0.45 + 0.35 * chance(1), 0.12 + 0.5 * chance(2)];
            // One lantern under the awning and one on a corner of it.
            for position in [
                at(-0.5 + chance(3), 2.0, -0.2),
                at(1.45, 2.1 + 0.4 * chance(4), 1.1),
            ] {
                scene.light(LightDescriptor::Point {
                    color: warm,
                    intensity: 2.0 + 3.0 * chance(5),
                    enabled: true,
                    position,
                    range: Some(9.0),
                    decay: 2.0,
                    shadow_intent: LightShadowIntent::Requested,
                    shadow: Default::default(),
                });
            }
            if (row + 2 * column) % 5 == 0 {
                signs.boxed(at(-0.9, 2.5, 0.96), at(0.9, 2.9, 1.0), false, |_| 0);
            }
        }
    }
    scene.show("stalls", stalls, &["wood", "canvas"]);
    scene.show("goods", goods, &["fruit", "copper"]);
    scene.show("signs", signs, &["sign"]);
    // Floodlights over the square, whose light ends at no distance.
    for (at, aim, color) in [
        ([-16.0, 6.0, 1.0], [6.0, 0.0, -9.0], [0.5, 0.65, 1.0]),
        ([16.0, 7.5, 1.0], [-5.0, 0.0, -12.0], [1.0, 0.8, 0.6]),
        ([-16.0, 6.0, -17.0], [3.0, 0.0, -20.0], [1.0, 0.8, 0.6]),
        ([16.0, 7.5, -17.0], [-4.0, 0.0, -24.0], [0.5, 0.65, 1.0]),
    ] {
        scene.light(LightDescriptor::Spot {
            color,
            intensity: 60.0,
            enabled: true,
            position: at,
            direction: unit(std::array::from_fn(|i| aim[i] - at[i])),
            range: None,
            outer_angle_radians: 0.6,
            penumbra: 0.4,
            decay: 2.0,
            shadow_intent: LightShadowIntent::Requested,
            shadow: Default::default(),
        });
    }
    scene.light(LightDescriptor::Directional {
        color: [0.55, 0.68, 1.0],
        intensity: 0.12,
        enabled: true,
        direction: [0.45, -0.8, -0.3],
        range: None,
        shadow_intent: LightShadowIntent::Requested,
        shadow: Default::default(),
    });
    scene
}

/// A clear evening in sRGB, zenith at the top: blue over a pale horizon, dark
/// ground below, and a warm glow to one side.
fn evening_sky(width: u32, height: u32) -> Vec<u8> {
    (0..width * height)
        .flat_map(|at| {
            let turn = (at % width) as f32 / width as f32;
            let up = 1.0 - 2.0 * ((at / width) as f32 + 0.5) / height as f32;
            let horizon = (1.0 - up.abs()).powi(3);
            let glow = horizon * (0.5 + 0.5 * (turn * TAU).cos()).powi(4);
            let color = if up > 0.0 {
                [
                    0.18 + 0.45 * horizon + 0.35 * glow,
                    0.34 + 0.38 * horizon + 0.12 * glow,
                    0.62 + 0.2 * horizon - 0.1 * glow,
                ]
            } else {
                [0.2, 0.19, 0.14]
            };
            let [r, g, b] = color.map(|v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
            [r, g, b, 255]
        })
        .collect()
}
