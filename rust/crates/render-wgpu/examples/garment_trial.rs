//! A character's loose garments skinned, simulated by Rapier's soft bodies,
//! or solved by NeDO on the GPU (`render_wgpu::garments`, #12207), through
//! the same poses, colliders, camera and materials.
//!
//! ```text
//! cargo run --release -p render-wgpu --example garment_trial -- \
//!     --character skirt.glb --pins skirt.pins.json --clips townsfolk.clips.glb \
//!     --weights nedo.fp16.nedw --mode nedo --script stride \
//!     [--video out.mp4 | --time 600] [--measure out.json]
//! ```
//!
//! The pins are Asset Studio's: for each shell, by its GLB material's
//! suffix, how far each vertex is held to the pose. `--video` needs
//! `ffmpeg`.

#[path = "../tests/support/mod.rs"]
mod support;

use std::collections::HashMap;
use std::io::Write as _;
use std::path::PathBuf;
use std::time::Instant;

use glam::{Quat, Vec3};
use render_model::*;
use render_wgpu::garments::{Fabric, GarmentCone, GarmentMesh, GarmentRequest, GarmentSettings};
use render_wgpu::{OffscreenTarget, RendererOptions};
use support::*;
use svc_collision::{
    DynamicsBodyId, DynamicsBodyInput, DynamicsShape, DynamicsSleep, DynamicsSoftBodyId,
    DynamicsSoftBodyInput, DynamicsSoftBodyMaterial, DynamicsSoftBodySettings,
    DynamicsSoftBodyShape, DynamicsSoftness, DynamicsSolver,
};

const STEP: f64 = 1.0 / 60.0;
const FIRST_CHARACTER: u64 = 1000;
/// A seat behind where the character starts: how high, from where to where,
/// and the bars that stand for it in the solvers.
const SEAT_HEIGHT: f32 = 0.5;
const SEAT: [f32; 2] = [-0.62, -0.22];
const SEAT_BAR: f32 = 0.06;
const SEAT_BARS: usize = 5;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Skin,
    Rapier,
    Nedo,
}

struct Options {
    values: HashMap<String, String>,
}

impl Options {
    fn read() -> Self {
        let mut values = HashMap::new();
        let mut words = std::env::args().skip(1);
        while let Some(flag) = words.next() {
            let name = flag.strip_prefix("--").expect("a --flag").to_owned();
            values.insert(name, words.next().expect("a value for each flag"));
        }
        Self { values }
    }

    fn text(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(String::as_str)
    }

    fn number(&self, name: &str, otherwise: f64) -> f64 {
        self.text(name)
            .map_or(otherwise, |text| text.parse().expect("a number"))
    }

    fn path(&self, name: &str) -> PathBuf {
        PathBuf::from(
            self.text(name)
                .unwrap_or_else(|| panic!("--{name} is needed")),
        )
    }
}

/// A leg of a script: until when, the clip played, how fast the character
/// goes forward and turns (radians a second) at the leg's end.
struct Leg {
    until: f64,
    clip: &'static str,
    fade: f32,
    speed: f32,
    turn: f32,
}

/// The clips' own ground speeds: a planted foot stays put.
const WALK: f32 = 1.59;
const HURRY: f32 = 3.93;

fn script(name: &str) -> Vec<Leg> {
    let leg = |until, clip, fade, speed, turn| Leg {
        until,
        clip,
        fade,
        speed,
        turn,
    };
    let half_turn = std::f32::consts::PI / 0.8;
    match name {
        // Stand, walk, turn about, run, stop short and stand.
        "stride" => vec![
            leg(1.0, "idle", 0.0, 0.0, 0.0),
            leg(3.6, "walk", 0.25, WALK, 0.0),
            leg(4.4, "walk", 0.0, WALK, half_turn),
            leg(5.4, "walk", 0.0, WALK, 0.0),
            leg(7.4, "hurry", 0.25, HURRY, 0.0),
            leg(10.0, "idle", 0.25, 0.0, 0.0),
        ],
        // Turn on the spot, and stop.
        "spin" => vec![
            leg(1.0, "idle", 0.0, 0.0, 0.0),
            leg(2.6, "idle", 0.0, 0.0, half_turn),
            leg(4.5, "idle", 0.0, 0.0, 0.0),
        ],
        // Stand before a seat, sit, stand again.
        "sit" => vec![
            leg(1.0, "idle", 0.0, 0.0, 0.0),
            leg(1.8, "sit_idle", 0.8, -0.45, 0.0),
            leg(4.0, "sit_idle", 0.0, 0.0, 0.0),
            leg(4.8, "idle", 0.8, 0.45, 0.0),
            leg(6.5, "idle", 0.0, 0.0, 0.0),
        ],
        // Kneel to work, and up.
        "kneel" => vec![
            leg(1.0, "idle", 0.0, 0.0, 0.0),
            leg(4.0, "kneel_work", 0.6, 0.0, 0.0),
            leg(6.0, "idle", 0.6, 0.0, 0.0),
        ],
        other => panic!("no script {other}"),
    }
}

struct Pins {
    id: String,
    held: Vec<f32>,
}

fn pins(path: &PathBuf) -> Vec<Pins> {
    let json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(path).expect("the pins")).expect("pins JSON");
    json.as_array()
        .expect("shells")
        .iter()
        .map(|shell| Pins {
            id: shell["id"].as_str().expect("an id").to_owned(),
            held: shell["pins"]
                .as_array()
                .expect("pins")
                .iter()
                .map(|pin| pin.as_f64().expect("a pin") as f32)
                .collect(),
        })
        .collect()
}

/// What the trial reads of a character beside what the renderer draws.
struct Body {
    /// Each primitive's node and number, by its material.
    primitives: HashMap<String, Vec<(u32, u32)>>,
    /// Rest positions, normals, indices, joints' names and weights.
    skinned: HashMap<(u32, u32), Skinned>,
    /// Each joint's rest matrix.
    rest: HashMap<String, glam::Mat4>,
}

struct Skinned {
    positions: Vec<[f32; 3]>,
    indices: Vec<u32>,
    /// The joint each vertex follows most.
    joint: Vec<String>,
}

fn body(bytes: &[u8]) -> Body {
    let gltf::Gltf { document, blob } = gltf::Gltf::from_slice(bytes).expect("a character GLB");
    let mut globals = HashMap::new();
    let mut parents = HashMap::new();
    for node in document.nodes() {
        for child in node.children() {
            parents.insert(child.index(), node.index());
        }
    }
    let nodes: Vec<_> = document.nodes().collect();
    fn global(
        node: usize,
        nodes: &[gltf::Node<'_>],
        parents: &HashMap<usize, usize>,
    ) -> glam::Mat4 {
        let local = glam::Mat4::from_cols_array_2d(&nodes[node].transform().matrix());
        parents
            .get(&node)
            .map_or(local, |parent| global(*parent, nodes, parents) * local)
    }
    for node in &nodes {
        if let Some(name) = node.name() {
            globals.insert(name.to_owned(), global(node.index(), &nodes, &parents));
        }
    }
    let mut primitives: HashMap<String, Vec<(u32, u32)>> = HashMap::new();
    let mut skinned = HashMap::new();
    for node in &nodes {
        let (Some(mesh), Some(skin)) = (node.mesh(), node.skin()) else {
            continue;
        };
        let names: Vec<String> = skin
            .joints()
            .map(|joint| joint.name().unwrap_or_default().to_owned())
            .collect();
        for primitive in mesh.primitives() {
            let key = (node.index() as u32, primitive.index() as u32);
            let material = primitive.material().name().unwrap_or_default().to_owned();
            primitives.entry(material).or_default().push(key);
            let reader = primitive.reader(|_| blob.as_deref());
            let positions: Vec<[f32; 3]> = reader.read_positions().expect("positions").collect();
            let indices = reader.read_indices().expect("indices").into_u32().collect();
            let joints = reader.read_joints(0).expect("joints").into_u16();
            let weights = reader.read_weights(0).expect("weights").into_f32();
            let joint = joints
                .zip(weights)
                .map(|(joints, weights)| {
                    let most = (0..4)
                        .max_by(|a, b| weights[*a].total_cmp(&weights[*b]))
                        .expect("four");
                    names[usize::from(joints[most])].clone()
                })
                .collect();
            skinned.insert(
                key,
                Skinned {
                    positions,
                    indices,
                    joint,
                },
            );
        }
    }
    Body {
        primitives,
        skinned,
        rest: globals,
    }
}

const SIDES: [&str; 2] = ["Left", "Right"];

/// Cones round the body at rest, its skin and boots: each limb's through the
/// middles of its slices near either joint, the trunk's across it. `grown`
/// is how much of a slice's outline a cone reaches, 1 the most of it.
fn cones(body: &Body, surface: &[(u32, u32)], grown: f32) -> Vec<GarmentCone> {
    let skin: Vec<(Vec3, &String)> = surface
        .iter()
        .flat_map(|key| {
            let skinned = &body.skinned[key];
            skinned
                .positions
                .iter()
                .map(|position| Vec3::from(*position))
                .zip(&skinned.joint)
        })
        .collect();
    let at = |joint: &str| {
        body.rest[&format!("mixamorig:{joint}")]
            .to_scale_rotation_translation()
            .2
    };
    // The cone's end near `share` of the way from `a` to `b`.
    let slice = |joint: &str, a: Vec3, b: Vec3, share: f32| -> (Vec3, f32) {
        let axis = b - a;
        let along = |p: Vec3| (p - a).dot(axis) / axis.length_squared();
        let near: Vec<Vec3> = skin
            .iter()
            .filter(|(p, name)| {
                *name.as_str() == format!("mixamorig:{joint}") && (along(*p) - share).abs() < 0.12
            })
            .map(|(p, _)| *p - axis * (along(*p) - share))
            .collect();
        if near.is_empty() {
            return (a + axis * share, 0.04);
        }
        let middle = (near.iter().copied().reduce(Vec3::min).expect("some")
            + near.iter().copied().reduce(Vec3::max).expect("some"))
            / 2.0;
        let mut far: Vec<f32> = near.iter().map(|p| p.distance(middle)).collect();
        far.sort_by(f32::total_cmp);
        (middle, far[far.len() * 9 / 10] * grown)
    };
    let mut cones = Vec::new();
    let mut add = |joint: &str, ends: [Vec3; 2], radii: [f32; 2]| {
        let into = body.rest[&format!("mixamorig:{joint}")].inverse();
        cones.push(GarmentCone {
            joint: Some(format!("mixamorig:{joint}")),
            ends: ends.map(|end| into.transform_point3(end)),
            radii,
        });
    };
    for side in SIDES {
        let limb = |name: &str| format!("{side}{name}");
        for (joint, next) in [
            ("UpLeg", "Leg"),
            ("Leg", "Foot"),
            ("Foot", "ToeBase"),
            ("Arm", "ForeArm"),
            ("ForeArm", "Hand"),
        ] {
            let (joint, next) = (limb(joint), limb(next));
            let (a, b) = (at(&joint), at(&next));
            let ((low, first), (high, second)) =
                (slice(&joint, a, b, 0.12), slice(&joint, a, b, 0.88));
            // On past the slices to the joints, as they taper.
            let on = (high - low) * (0.12 / 0.76);
            let taper = (second - first) * (0.12 / 0.76);
            add(
                &joint,
                [low - on, high + on],
                [(first - taper).max(0.02), (second + taper).max(0.02)],
            );
        }
    }
    // The trunk is wider than deep: two cones side by side, each as deep as
    // the skin is at each end's height.
    let trunk = [
        "Hips",
        "Spine",
        "Spine1",
        "Spine2",
        "LeftShoulder",
        "RightShoulder",
        "LeftUpLeg",
        "RightUpLeg",
    ]
    .map(|name| format!("mixamorig:{name}"));
    let level = |height: f32| {
        let (mut x, mut z) = (Vec::new(), Vec::new());
        for (position, bone) in &skin {
            if (position[1] - height).abs() < 0.03 && trunk.contains(*bone) {
                x.push(position[0].abs());
                z.push(position[2]);
            }
        }
        x.sort_by(f32::total_cmp);
        z.sort_by(f32::total_cmp);
        let (back, front) = (z[z.len() / 50], z[z.len() * 49 / 50]);
        let radius = (front - back) / 2.0 * grown;
        let aside = (x[x.len() * 49 / 50] - radius).max(0.0);
        (Vec3::new(aside, height, (front + back) / 2.0), radius)
    };
    for (joint, next, down, up) in [
        ("Hips", "Spine", 0.06, 0.0),
        ("Spine", "Spine1", 0.0, 0.0),
        ("Spine1", "Spine2", 0.0, 0.0),
        ("Spine2", "Neck", 0.0, -0.1),
    ] {
        let (a, low) = level(at(joint).y - down);
        let (b, high) = level(at(next).y + up);
        for side in [Vec3::ONE, Vec3::new(-1.0, 1.0, 1.0)] {
            add(joint, [a * side, b * side], [low, high]);
        }
    }
    cones
}

/// A garment to simulate, and its cloth.
struct Loose {
    key: (u32, u32),
    held: Vec<f32>,
    mesh: GarmentMesh,
    /// Each edge once, whether it joins a held vertex to a loose one, and
    /// its length at rest.
    edges: Vec<([u32; 2], bool, f32)>,
}

/// The triangles of `worn` that nothing else among them covers: not a boot's
/// lining, nor the skin inside it. Of a garment that is solved itself, those
/// it is held by.
fn outermost(body: &Body, worn: &[(u32, u32)], loose: &[Loose]) -> Vec<((u32, u32), Vec<u32>)> {
    const COVER: f32 = 0.03;
    // Across the inside of anything worn round a limb.
    const ACROSS: f32 = 0.25;
    let cell = |p: Vec3| (p / COVER).floor().as_ivec3();
    let mut triangles = Vec::new();
    for key in worn {
        let skinned = &body.skinned[key];
        for ids in skinned.indices.as_chunks::<3>().0 {
            let solved = loose.iter().find(|garment| garment.key == *key);
            if solved.is_some_and(|garment| ids.iter().any(|id| garment.held[*id as usize] < 0.5)) {
                continue;
            }
            let corners = ids.map(|id| Vec3::from(skinned.positions[id as usize]));
            triangles.push((*key, *ids, corners));
        }
    }
    let mut grid: HashMap<glam::IVec3, Vec<usize>> = HashMap::new();
    for (index, (_, _, corners)) in triangles.iter().enumerate() {
        let low = cell(corners[0].min(corners[1]).min(corners[2]));
        let high = cell(corners[0].max(corners[1]).max(corners[2]));
        for x in low.x..=high.x {
            for y in low.y..=high.y {
                for z in low.z..=high.z {
                    grid.entry(glam::IVec3::new(x, y, z))
                        .or_default()
                        .push(index);
                }
            }
        }
    }
    // How far along a ray a triangle is, and whether it faces it.
    let meets = |from: Vec3, normal: Vec3, other: usize| {
        let [a, b, c] = triangles[other].2;
        let (ab, ac) = (b - a, c - a);
        let p = normal.cross(ac);
        let det = ab.dot(p);
        let to = from - a;
        let u = to.dot(p) / det;
        let q = to.cross(ab);
        let v = normal.dot(q) / det;
        (det.abs() > 1e-12 && u >= 0.0 && v >= 0.0 && u + v <= 1.0)
            .then_some((ac.dot(q) / det, det > 0.0))
    };
    let lined: Vec<(u32, u32)> = body
        .primitives
        .iter()
        .filter(|(material, _)| material.starts_with("boots"))
        .flat_map(|(_, keys)| keys.iter().copied())
        .collect();
    let covered = |index: usize| {
        let (key, _, [a, b, c]) = triangles[index];
        let normal = (b - a).cross(c - a).normalize_or_zero();
        let from = (a + b + c) / 3.0 + normal * 1e-4;
        // A lining sees the lining across from it.
        if lined.contains(&key)
            && (0..triangles.len()).any(|other| {
                triangles[other].0 == key
                    && meets(from, normal, other)
                        .is_some_and(|(far, facing)| facing && (0.0..ACROSS).contains(&far))
            })
        {
            return true;
        }
        (0..=4).any(|part| {
            let middle = cell(from + normal * (COVER * part as f32 / 4.0));
            grid.get(&middle).into_iter().flatten().any(|other| {
                *other != index
                    && meets(from, normal, *other)
                        .is_some_and(|(far, _)| (0.0..COVER).contains(&far))
            })
        })
    };
    let mut kept: Vec<((u32, u32), Vec<u32>)> = worn.iter().map(|key| (*key, Vec::new())).collect();
    for (index, (key, ids, _)) in triangles.iter().enumerate() {
        if !covered(index) {
            let row = kept.iter_mut().find(|(other, _)| other == key);
            row.expect("a worn primitive").1.extend(ids);
        }
    }
    println!(
        "body: {} of {} triangles are outermost",
        kept.iter().map(|(_, ids)| ids.len() / 3).sum::<usize>(),
        triangles.len()
    );
    kept
}

/// Where a character is and what it plays.
struct Walker {
    handle: u64,
    place: Vec3,
    heading: f32,
    speed: f32,
    leg: usize,
    /// Where the chasing camera has turned to.
    behind: f32,
    /// How long after the first it starts.
    late: f64,
}

/// Rapier's side: one world for all the characters.
struct Soft {
    solver: DynamicsSolver,
    /// Each body: its character, the cone it is part of and which part.
    capsules: Vec<(usize, usize, usize)>,
    joints: Vec<Vec<u32>>,
}

/// Dynamics has capsules, not cones: as many in a row stand for one.
const CONE_PARTS: usize = 3;

/// The ends and radius of part `part` of a cone.
fn cone_part(ends: &[[f32; 4]], part: usize) -> (Vec3, Vec3, f32) {
    let at = |share: f32| {
        glam::Vec4::from(ends[0]).lerp(glam::Vec4::from(ends[1]), share / CONE_PARTS as f32)
    };
    let (a, b) = (at(part as f32), at(part as f32 + 1.0));
    (a.truncate(), b.truncate(), (a.w + b.w) / 2.0)
}

fn doubles(v: Vec3) -> [f64; 3] {
    v.to_array().map(f64::from)
}

fn quarter(a: Vec3, b: Vec3) -> [f64; 4] {
    Quat::from_rotation_arc(Vec3::Y, (b - a).normalize_or(Vec3::Y))
        .to_array()
        .map(f64::from)
}

fn main() {
    let options = Options::read();
    let mode = match options.text("mode").unwrap_or("nedo") {
        "skin" => Mode::Skin,
        "rapier" => Mode::Rapier,
        "nedo" => Mode::Nedo,
        other => panic!("no mode {other}"),
    };
    let count = options.number("count", 1.0) as usize;
    let (width, height) = (
        options.number("width", 1920.0) as u32,
        options.number("height", 1080.0) as u32,
    );
    let legs = script(options.text("script").unwrap_or("stride"));
    let seated = options.text("script") == Some("sit");
    let bytes = std::fs::read(options.path("character")).expect("the character");
    let pack = std::fs::read(options.path("clips")).expect("the clips");
    let body = body(&bytes);
    let solved: Vec<String> = options
        .text("garments")
        .map(|names| names.split(',').map(str::to_owned).collect())
        .unwrap_or_default();
    let mut loose: Vec<Loose> = Vec::new();
    for shell in pins(&options.path("pins")) {
        if !solved.is_empty() && !solved.contains(&shell.id) {
            continue;
        }
        let key = body.primitives[&format!("garment/{}", shell.id)][0];
        let skinned = &body.skinned[&key];
        let mesh = GarmentMesh::weld(&skinned.positions, &skinned.indices, &shell.held);
        let mut edges = std::collections::BTreeMap::new();
        for triangle in &mesh.triangles {
            for turn in 0..3 {
                let (a, b) = (triangle[turn], triangle[(turn + 1) % 3]);
                let held = |v: u32| mesh.held[v as usize] >= 1.0;
                if held(a) && held(b) {
                    continue;
                }
                let rest = mesh.positions[a as usize].distance(mesh.positions[b as usize]);
                edges.insert([a.min(b), a.max(b)], (held(a) != held(b), rest));
            }
        }
        println!(
            "garment/{}: {} drawn vertices, {} in the cloth, {} loose, {} triangles, edges {:.1} mm",
            shell.id,
            shell.held.len(),
            mesh.positions.len(),
            mesh.loose(),
            mesh.triangles.len(),
            1000.0 * edges.values().map(|(_, rest)| rest).sum::<f32>() / edges.len() as f32,
        );
        loose.push(Loose {
            key,
            held: shell.held,
            mesh,
            edges: edges
                .into_iter()
                .map(|(ids, (seam, rest))| (ids, seam, rest))
                .collect(),
        });
    }
    let mut shown: Vec<(u32, u32)> = body.primitives["skin"].clone();
    for (material, keys) in &body.primitives {
        if material.starts_with("boots") {
            shown.extend(keys);
        }
    }
    let mut cones = cones(&body, &shown, options.number("grown", 1.0) as f32);
    if seated {
        // The seat, as rounded bars across it that stand where it does.
        for bar in 0..SEAT_BARS {
            let along = bar as f32 / (SEAT_BARS - 1) as f32;
            let z = SEAT[0] + SEAT_BAR + along * (SEAT[1] - SEAT[0] - 2.0 * SEAT_BAR);
            cones.push(GarmentCone {
                joint: None,
                ends: [-1.0, 1.0].map(|x| Vec3::new(0.3 * x, SEAT_HEIGHT - SEAT_BAR, z)),
                radii: [SEAT_BAR; 2],
            });
        }
    }
    if options.text("cones") == Some("none") {
        cones.clear();
    }

    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    harness.target = OffscreenTarget::new(&harness.gpu, width, height, 1);
    // The motion vectors in place of the picture.
    if options.text("motion").is_some() {
        harness
            .renderer
            .set_overlay_shown(render_wgpu::OverlayShown {
                motion: true,
                ..Default::default()
            });
    }
    println!("{:?}", harness.gpu.adapter_summary());
    let mut walkers = stage(&mut harness, &body, &bytes, &pack, &legs, count, seated);
    let mut clock = 0.0;
    harness.at(clock);

    // Bodies the garment rests on as they are posed: the skin, and with it
    // the worn things its own shells do not stand in for.
    let worn: Vec<(u32, u32)> = options
        .text("body")
        .into_iter()
        .flat_map(|names| names.split(','))
        .flat_map(|name| body.primitives[name].iter().copied())
        .collect();
    let bodies = outermost(&body, &worn, &loose);
    let fabric = Fabric {
        density: options.number("density", 0.36) as f32,
        stretch: options.number("stretch", 42.0) as f32,
        area: options.number("area", 84.0) as f32,
        bend: options.number("bend", 0.001) as f32,
    };
    let settings = GarmentSettings {
        substeps: options.number("substeps", 4.0) as u32,
        iterations: options.number("iterations", 5.0) as u32,
        contact_radius: options.number("radius", 0.005) as f32,
        friction: options.number("friction", 0.55) as f32,
        share_below: options.number("share", 4000.0) as u32,
        search_every: options.number("search", 2.0) as u32,
        self_contact: options
            .text("self")
            .map(|text| text.parse().expect("a radius")),
        ..GarmentSettings::default()
    };
    let mut requests = Vec::new();
    for walker in &walkers {
        for garment in &loose {
            requests.push(GarmentRequest {
                character: RenderHandle::new(walker.handle),
                primitive: garment.key,
                held: garment.held.clone(),
                fabric,
                cones: cones.clone(),
                body: bodies.clone(),
            });
        }
    }
    if mode != Mode::Skin {
        let weights = std::fs::read(options.path("weights")).expect("the weights");
        // The first frame skins the characters for the solver to find.
        let camera = view(&walkers, options.text("view"), 0.0);
        harness.render(&camera);
        harness
            .renderer
            .simulate_garments(&weights, settings, requests)
            .expect("the garments are solved");
    }
    let mut soft =
        (mode == Mode::Rapier).then(|| rapier(&harness, &walkers, &loose, fabric, &options));

    let timed = options.number("time", 0.0) as usize;
    let length = legs.last().expect("a leg").until;
    let frames = if timed > 0 {
        timed
    } else {
        (options.number("seconds", length) / STEP) as usize
    };
    let mut video = options.text("video").map(|path| {
        std::process::Command::new("ffmpeg")
            .args([
                "-loglevel",
                "error",
                "-y",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
            ])
            .args(["-s", &format!("{width}x{height}"), "-r", "60", "-i", "-"])
            .args(["-c:v", "libx264", "-crf", "16", "-pix_fmt", "yuv420p", path])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .expect("ffmpeg")
    });
    let stills: Vec<f64> = options
        .text("stills")
        .map(|text| {
            text.split(',')
                .map(|t| t.parse().expect("a time"))
                .collect()
        })
        .unwrap_or_default();
    // What the cloth is measured against, whatever it was solved against.
    let surface = outermost(&body, &shown, &loose);
    let mut report = Vec::new();
    let mut before: Vec<Vec<Vec3>> = Vec::new();
    let (mut whole, mut cpu, mut garment_cpu, mut rapier_ms) = (vec![], vec![], vec![], vec![]);
    for frame in 0..frames {
        let began = Instant::now();
        clock += STEP;
        for walker in &mut walkers {
            walk(&mut harness, walker, &legs, clock, length, timed > 0);
        }
        harness.at(clock);
        if let Some(soft) = &mut soft {
            let started = Instant::now();
            step_rapier(&mut harness, soft, &walkers, &loose);
            rapier_ms.push(started.elapsed().as_secs_f64() * 1000.0);
        }
        harness.renderer.advance_garments(STEP as f32);
        let camera = view(&walkers, options.text("view"), clock);
        if timed > 0 {
            harness.renderer.render_offscreen(&camera, &harness.target);
            cpu.push(began.elapsed().as_secs_f64() * 1000.0);
            garment_cpu.push(harness.renderer.garment_cost().1);
            harness.gpu.wait();
            whole.push(began.elapsed().as_secs_f64() * 1000.0);
            continue;
        }
        let due = stills.iter().position(|at| (clock - at).abs() < STEP / 2.0);
        let measured = options.text("measure").is_some();
        if video.is_some() || due.is_some() {
            let (_, pixels) = harness.render(&camera);
            if let Some(video) = &mut video {
                video
                    .stdin
                    .as_mut()
                    .expect("a pipe")
                    .write_all(&pixels)
                    .expect("ffmpeg takes the frame");
            }
            if let Some(still) = due {
                let png = render_wgpu::encode_png(width, height, &pixels).expect("a PNG");
                let path = options.text("out").unwrap_or("still");
                std::fs::write(format!("{path}-{}.png", stills[still]), png).expect("the still");
            }
        } else {
            harness.renderer.render_offscreen(&camera, &harness.target);
        }
        if measured {
            let now = cloth(&harness, mode, &walkers[0], &loose);
            let posed = posed_cloth(&harness, &walkers[0], &loose);
            report.push(measure(
                &harness,
                &surface,
                &walkers[0],
                &loose,
                clock,
                &now,
                &posed,
                &before,
                frame % 6 == 0,
            ));
            before = now;
        }
    }
    if let Some(mut video) = video {
        drop(video.stdin.take());
        assert!(video.wait().expect("ffmpeg ends").success());
    }
    if let Some(path) = options.text("state") {
        let (vertices, rows) = harness.renderer.read_garment_state().expect("a solve");
        let mut bytes = vertices.to_le_bytes().to_vec();
        bytes.extend(rows.iter().flatten().flat_map(|value| value.to_le_bytes()));
        std::fs::write(path, bytes).expect("the state");
    }
    if let Some(path) = options.text("measure") {
        std::fs::write(path, serde_json::to_vec(&report).expect("JSON")).expect("the report");
        summarize(&report);
    }
    if timed > 0 {
        let middle = |times: &[f64]| {
            let mut times = times[times.len().min(30)..].to_vec();
            times.sort_by(f64::total_cmp);
            (
                times.get(times.len() / 2).copied().unwrap_or(0.0),
                times.get(times.len() * 95 / 100).copied().unwrap_or(0.0),
            )
        };
        let gpu = harness.renderer.garment_timing();
        println!(
            "{}",
            serde_json::json!({
                "mode": options.text("mode"), "count": count, "garments": loose.len(),
                "substeps": settings.substeps, "iterations": settings.iterations,
                "self": settings.self_contact, "body": options.text("body"),
                "whole_ms": middle(&whole), "cpu_ms": middle(&cpu),
                "garment_cpu_ms": middle(&garment_cpu), "rapier_ms": middle(&rapier_ms),
                "garment_gpu_ms": gpu.map(|gpu| gpu.median_gpu_ms),
                "dispatches": harness.renderer.garment_cost().0,
            })
        );
        if options.text("profile").is_some() {
            for (kernel, ms) in harness.renderer.profile_garments() {
                println!("  kernel {kernel} {:.1} us", ms * 1000.0);
            }
        }
        for pass in harness.renderer.gpu_readout().passes {
            if pass.timed_frames > 0 && pass.median_gpu_ms > 0.02 {
                println!("  {} {:.3} ms", pass.pass, pass.median_gpu_ms);
            }
        }
    }
}

/// An identity as resources are named by it.
fn plain(identity: &str) -> &str {
    identity.trim_start_matches("sha256:")
}

/// Lights, a floor, a seat and the characters.
fn stage(
    harness: &mut Harness,
    body: &Body,
    bytes: &[u8],
    pack: &[u8],
    legs: &[Leg],
    count: usize,
    seated: bool,
) -> Vec<Walker> {
    let mut asset = open_glb(bytes);
    let clips = open_glb(pack);
    let hash = asset.identity.clone().expect("an identity");
    let clip_hash = clips.identity.clone().expect("an identity");
    asset.asset = "animated-mesh/trial".to_owned();
    harness.resources.insert(
        &format!("animated-mesh-resource/{}", plain(&hash)),
        bytes.to_vec(),
    );
    harness.resources.insert(
        &format!("clip-pack-resource/{}", plain(&clip_hash)),
        pack.to_vec(),
    );
    let clip_hips = animation_pose::Rig::decode(pack)
        .ok()
        .and_then(|rig| {
            let (joints, _) = rig.rest_joints();
            joints
                .into_iter()
                .find(|joint| joint.name == "mixamorig:Hips")
                .map(|joint| joint.translation[1])
        })
        .expect("the clips' hips");
    let hips = body.rest["mixamorig:Hips"].w_axis.y;
    let scale = hips / clip_hips;
    let mut names: Vec<&str> = legs.iter().map(|leg| leg.clip).collect();
    names.sort_unstable();
    names.dedup();
    asset.clip_packs.push(AnimationClipPack {
        asset: format!("animation-clip-pack/{}", plain(&clip_hash)),
        runtime_format: clips.runtime_format,
        identity: clip_hash.clone(),
        rig: clips.rig.clone().expect("a rig"),
        clips: clips.clips.clone(),
        provenance: AnimationClipPackProvenance {
            producer: "garment_trial".to_owned(),
            source_identity: clip_hash,
            target_identity: hash,
            license: "local".to_owned(),
        },
        binding: AnimationClipPackBinding::JointNames,
        translation_fits: names
            .iter()
            .map(|clip| AnimationClipTranslationFit {
                clip: (*clip).to_owned(),
                joint: "mixamorig:Hips".to_owned(),
                scale: [scale; 3],
                offset: [0.0; 3],
            })
            .collect(),
    });
    let directional =
        |handle, color, intensity, direction, shadow_intent| RenderDiff::CreateLight {
            handle: RenderHandle::new(handle),
            parent: None,
            light: LightDescriptor::Directional {
                color,
                intensity,
                enabled: true,
                direction,
                range: Some(14.0),
                shadow_intent,
                shadow: Default::default(),
            },
        };
    let mut ops = vec![
        RenderDiff::Environment(EnvironmentOp::SetRendererSettings {
            settings: RendererSettingsDescriptor {
                shadows: true,
                ..RendererSettingsDescriptor::DEFAULT
            },
        }),
        directional(
            60,
            [1.0, 0.97, 0.92],
            2.8,
            [-0.35, -0.78, -0.52],
            LightShadowIntent::Requested,
        ),
        directional(
            61,
            [0.85, 0.90, 1.0],
            1.15,
            [0.40, -0.45, 0.80],
            LightShadowIntent::Disabled,
        ),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(62),
            parent: None,
            light: LightDescriptor::Hemisphere {
                color: [0.62, 0.68, 0.82],
                ground_color: [0.34, 0.32, 0.30],
                intensity: 0.72,
                enabled: true,
            },
        },
        RenderDiff::DefineMaterial {
            material: material("material/floor", [0.36, 0.38, 0.42, 1.0], None),
        },
        RenderDiff::DefineMaterial {
            material: material("material/tile", [0.30, 0.32, 0.36, 1.0], None),
        },
        static_mesh(
            "mesh/floor",
            box_mesh([-40.0, -0.1, -40.0], [40.0, 0.0, 40.0], |_| 0),
            "material/floor",
        ),
        instance(90, None, "mesh/floor", Transform::IDENTITY),
        static_mesh(
            "mesh/tile",
            box_mesh([-0.5, 0.0, -0.5], [0.5, 0.002, 0.5], |_| 0),
            "material/tile",
        ),
        RenderDiff::DefineAnimatedMesh {
            asset: asset.clone(),
        },
    ];
    // Every other metre of floor darker, to see the character go by it.
    for x in -8..8 {
        for z in -8..8 {
            if (x + z) % 2 == 0 {
                ops.push(instance(
                    100 + ((x + 8) * 16 + z + 8) as u64,
                    None,
                    "mesh/tile",
                    Transform {
                        translation: [x as f32, 0.0, z as f32],
                        ..Transform::IDENTITY
                    },
                ));
            }
        }
    }
    if seated {
        ops.push(static_mesh(
            "mesh/seat",
            box_mesh([-0.35, 0.0, SEAT[0]], [0.35, SEAT_HEIGHT, SEAT[1]], |_| 0),
            "material/tile",
        ));
    }
    let across = (count as f64).sqrt().ceil() as usize;
    let mut walkers = Vec::new();
    for index in 0..count {
        let place = Vec3::new(
            1.6 * ((index % across) as f32 - (across - 1) as f32 / 2.0),
            0.0,
            -1.6 * (index / across) as f32,
        );
        let handle = FIRST_CHARACTER + index as u64;
        if seated {
            ops.push(instance(
                500 + index as u64,
                None,
                "mesh/seat",
                Transform {
                    translation: place.to_array(),
                    ..Transform::IDENTITY
                },
            ));
        }
        ops.push(RenderDiff::CreateAnimatedMeshInstance {
            handle: RenderHandle::new(handle),
            parent: None,
            instance: AnimatedMeshInstanceDescriptor {
                inspection: AnimatedMeshInspection::default(),
                splat: SplatAppearance::default(),
                splat_groups: Vec::new(),
                splat_color_set: 0,
                instance_parameter: [0.0; 4],
                asset: asset.asset.clone(),
                transform: Transform {
                    translation: place.to_array(),
                    ..Transform::IDENTITY
                },
                visible: true,
                material_overrides: Vec::new(),
                metadata: RenderMetadata {
                    source_entity: Some(handle),
                    ..RenderMetadata::default()
                },
                layer: RenderLayer::Scene,
                shadow_casting: ShadowCasting::Cast,
            },
        });
        walkers.push(Walker {
            handle,
            place,
            heading: 0.0,
            speed: 0.0,
            leg: usize::MAX,
            behind: 0.0,
            late: index as f64 * 0.13,
        });
    }
    harness.apply(ops);
    for walker in &mut walkers {
        play(harness, walker.handle, &legs[0], walker.late);
        walker.leg = 0;
    }
    walkers
}

fn play(harness: &mut Harness, handle: u64, leg: &Leg, offset: f64) {
    harness.play(
        handle,
        AnimatedMeshPlaybackCommand::Play {
            clip: leg.clip.to_owned(),
            r#loop: AnimationLoopMode::Repeat,
            speed: 1.0,
            weight: 1.0,
            restart: true,
            fade_seconds: (leg.fade > 0.0).then_some(leg.fade),
            start_offset_seconds: Some(offset),
            start_normalized_time: 0.0,
            start_paused: false,
        },
    );
}

/// Bring a walker along its script to `clock`; a timed run repeats it.
fn walk(
    harness: &mut Harness,
    walker: &mut Walker,
    legs: &[Leg],
    clock: f64,
    length: f64,
    again: bool,
) {
    let along = (clock - walker.late).max(0.0);
    let along = if again { along % length } else { along };
    let leg = legs
        .iter()
        .position(|leg| along < leg.until)
        .unwrap_or(legs.len() - 1);
    let row = &legs[leg];
    if leg != walker.leg {
        if walker.leg == usize::MAX || legs[walker.leg].clip != row.clip {
            play(harness, walker.handle, row, 0.0);
        }
        walker.leg = leg;
    }
    // Speed follows the clips' fade.
    let rate = STEP as f32 / row.fade.max(0.2);
    walker.speed += (row.speed - walker.speed).clamp(-rate * HURRY, rate * HURRY);
    walker.heading += row.turn * STEP as f32;
    walker.behind += (walker.heading - walker.behind) * 0.04;
    let ahead = Quat::from_rotation_y(walker.heading) * Vec3::Z;
    walker.place += ahead * walker.speed * STEP as f32;
    harness.apply(vec![RenderDiff::Update {
        handle: RenderHandle::new(walker.handle),
        transform: Some(Transform {
            translation: walker.place.to_array(),
            rotation: Quat::from_rotation_y(walker.heading).to_array(),
            scale: [1.0; 3],
        }),
        material: None,
        visible: None,
        metadata: None,
    }]);
}

/// A camera beside the first walker, or over them all.
fn view(
    walkers: &[Walker],
    which: Option<&str>,
    _clock: f64,
) -> render_host_contracts::RendererCompositionCamera {
    let which = which.unwrap_or("front");
    let (around, pitch, distance, up): (f64, f64, f64, f64) = match which {
        "front" => (35.0, 6.0, 3.0, 0.85),
        "side" => (90.0, 4.0, 3.0, 0.85),
        "back" => (150.0, 8.0, 3.0, 0.95),
        "close" => (35.0, 0.0, 1.6, 0.55),
        // Behind and to the side, turning after the character.
        "chase" => (
            152.0 + f64::from(walkers[0].behind).to_degrees(),
            8.0,
            3.0,
            0.95,
        ),
        "crowd" => (30.0, 22.0, 11.0, 0.6),
        other => panic!("no view {other}"),
    };
    let middle = if which == "crowd" {
        walkers.iter().map(|walker| walker.place).sum::<Vec3>() / walkers.len() as f32
    } else {
        walkers[0].place
    };
    let target = [f64::from(middle.x), up, f64::from(middle.z)];
    let (turn, tilt) = (around.to_radians(), pitch.to_radians());
    let position = [
        target[0] + distance * tilt.cos() * turn.sin(),
        target[1] + distance * tilt.sin(),
        target[2] + distance * tilt.cos() * turn.cos(),
    ];
    let mut camera = camera(position, -around, -pitch);
    camera.projection = render_host_contracts::RendererCameraProjection::Perspective {
        fov_y_degrees: 38.0,
        near: 0.05,
        far: 100.0,
    };
    camera
}

/// Rapier's soft garments and the capsules they rest on: the cones, each as
/// thick as its ends' mean. The cloth is `CsharpCloakComparison`'s.
fn rapier(
    harness: &Harness,
    walkers: &[Walker],
    loose: &[Loose],
    fabric: Fabric,
    options: &Options,
) -> Soft {
    let mut solver = DynamicsSolver::new([0.0, -9.81, 0.0]);
    solver
        .configure_soft_bodies(DynamicsSoftBodySettings {
            substeps: options.number("soft-substeps", 2.0) as u32,
            ..solver.soft_body_settings()
        })
        .expect("settings");
    let thickness = options.number("thickness", 0.02);
    let mut capsules = Vec::new();
    let mut joints = Vec::new();
    for (which, _) in walkers.iter().enumerate() {
        let ends = harness
            .renderer
            .garment_cones(which * loose.len())
            .expect("cones");
        for (cone, part) in
            (0..ends.len() / 2 * CONE_PARTS).map(|index| (index / CONE_PARTS, index % CONE_PARTS))
        {
            let (a, b, radius) = cone_part(&ends[cone * 2..], part);
            solver
                .insert_body(DynamicsBodyInput {
                    id: DynamicsBodyId(capsules.len() as u64),
                    translation: doubles((a + b) / 2.0),
                    rotation: quarter(a, b),
                    shape: DynamicsShape::CapsuleY {
                        half_height: f64::from(a.distance(b)) / 2.0,
                        radius: f64::from(radius),
                    },
                    mass: 5.0,
                    mass_properties: None,
                    linear_velocity: [0.0; 3],
                    angular_velocity: [0.0; 3],
                    locked_translation_axes: [false; 3],
                    locked_rotation_axes: [false; 3],
                    linear_damping: 0.0,
                    angular_damping: 0.0,
                    gravity_scale: 0.0,
                    friction: 0.5,
                    restitution: 0.0,
                    collision_groups: 1,
                    // The body's own cones overlap; only cloth meets them.
                    collision_mask: 2,
                    enabled: true,
                    sleeping: false,
                    continuous_collision: false,
                    sleep: DynamicsSleep::default(),
                })
                .expect("a capsule");
            solver
                .set_body_kinematic(
                    DynamicsBodyId(capsules.len() as u64),
                    Some((doubles((a + b) / 2.0), quarter(a, b))),
                )
                .expect("a moved capsule");
            capsules.push((which, cone, part));
        }
        for (number, garment) in loose.iter().enumerate() {
            let posed = posed_garment(harness, &walkers[which], garment);
            let id = DynamicsSoftBodyId((which * loose.len() + number) as u64);
            let area: f32 = garment
                .mesh
                .triangles
                .iter()
                .map(|triangle| {
                    let [a, b, c] = triangle.map(|vertex| garment.mesh.positions[vertex as usize]);
                    (b - a).cross(c - a).length() / 2.0
                })
                .sum();
            solver
                .insert_soft_body(DynamicsSoftBodyInput {
                    id,
                    shape: DynamicsSoftBodyShape::Surface {
                        positions: posed.iter().map(|at| doubles(*at)).collect(),
                        uvs: vec![[0.0; 2]; posed.len()],
                        triangles: garment.mesh.triangles.clone(),
                        skin: None,
                    },
                    mass: f64::from(area * fabric.density),
                    particle_radius: Some(thickness / 2.0),
                    linear_damping: 0.5,
                    gravity_scale: 1.0,
                    cell_model: Default::default(),
                    solver: Default::default(),
                    material: DynamicsSoftBodyMaterial {
                        edge: DynamicsSoftness {
                            frequency: options.number("soft-edge", 60.0),
                            damping_ratio: 1.0,
                        },
                        bend: DynamicsSoftness {
                            frequency: options.number("soft-bend", 8.0),
                            damping_ratio: 1.0,
                        },
                        ..DynamicsSoftBodyMaterial::default()
                    },
                    volume_preservation: false,
                    volume_factor: 1.0,
                    shape_matching: false,
                    self_contacts: options.text("self").is_some(),
                    collision_groups: 2,
                    collision_mask: if options.text("self").is_some() { 3 } else { 1 },
                    friction: 0.5,
                    restitution: 0.0,
                    extra_substeps: 0,
                    extra_iterations: 0,
                    can_sleep: false,
                    pinned: Vec::new(),
                })
                .expect("a soft garment");
            let held: Vec<u32> = (0..posed.len() as u32)
                .filter(|vertex| garment.mesh.held[*vertex as usize] >= 1.0)
                .collect();
            solver
                .set_soft_body_joint_particles(id, &held)
                .expect("held vertices");
            joints.push(held);
        }
    }
    Soft {
        solver,
        capsules,
        joints,
    }
}

fn step_rapier(harness: &mut Harness, soft: &mut Soft, walkers: &[Walker], loose: &[Loose]) {
    let ends: Vec<Vec<[f32; 4]>> = (0..walkers.len())
        .map(|which| {
            harness
                .renderer
                .garment_cones(which * loose.len())
                .expect("cones")
        })
        .collect();
    for (body, (which, cone, part)) in soft.capsules.iter().enumerate() {
        let (a, b, _) = cone_part(&ends[*which][cone * 2..], *part);
        soft.solver
            .set_body_kinematic(
                DynamicsBodyId(body as u64),
                Some((doubles((a + b) / 2.0), quarter(a, b))),
            )
            .expect("a moved capsule");
    }
    for (index, held) in soft.joints.iter().enumerate() {
        let (which, garment) = (index / loose.len(), &loose[index % loose.len()]);
        let posed = posed_garment(harness, &walkers[which], garment);
        let targets: Vec<Option<[f64; 3]>> = held
            .iter()
            .map(|vertex| Some(doubles(posed[*vertex as usize])))
            .collect();
        soft.solver
            .set_soft_body_joint_targets(DynamicsSoftBodyId(index as u64), &targets)
            .expect("targets");
    }
    soft.solver.step(STEP, 1, &[]).expect("a step");
    for index in 0..soft.joints.len() {
        let particles = soft
            .solver
            .soft_body_particles(DynamicsSoftBodyId(index as u64))
            .expect("particles");
        harness.renderer.supply_garment(
            index,
            particles
                .iter()
                .map(|particle| Vec3::from(particle.position.map(|axis| axis as f32)))
                .collect(),
        );
    }
}

/// A garment's cloth where the pose puts it.
fn posed_garment(harness: &Harness, walker: &Walker, garment: &Loose) -> Vec<Vec3> {
    let posed = harness
        .renderer
        .posed_primitive(RenderHandle::new(walker.handle), garment.key)
        .expect("a posed garment");
    garment
        .mesh
        .drawn
        .iter()
        .map(|vertex| posed[*vertex as usize])
        .collect()
}

fn posed_cloth(harness: &Harness, walker: &Walker, loose: &[Loose]) -> Vec<Vec<Vec3>> {
    loose
        .iter()
        .map(|garment| posed_garment(harness, walker, garment))
        .collect()
}

/// Where the first walker's cloth is drawn.
fn cloth(harness: &Harness, mode: Mode, walker: &Walker, loose: &[Loose]) -> Vec<Vec<Vec3>> {
    if mode == Mode::Skin {
        return posed_cloth(harness, walker, loose);
    }
    (0..loose.len())
        .map(|index| harness.renderer.read_garment(index).expect("the cloth"))
        .collect()
}

/// A frame's figures for each of the first walker's garments: stretch of
/// its edges and of its seam's, how fast it moves over its pose, and how
/// much of it is inside the body.
#[allow(clippy::too_many_arguments, reason = "a trial")]
fn measure(
    harness: &Harness,
    surface: &[((u32, u32), Vec<u32>)],
    walker: &Walker,
    loose: &[Loose],
    clock: f64,
    now: &[Vec<Vec3>],
    posed: &[Vec<Vec3>],
    before: &[Vec<Vec3>],
    inside: bool,
) -> serde_json::Value {
    const CELL: f32 = 0.04;
    let cell = |p: Vec3| (p / CELL).floor().as_ivec3();
    let mut grid: HashMap<glam::IVec3, Vec<(Vec3, Vec3)>> = HashMap::new();
    for (key, triangles) in surface.iter().filter(|_| inside) {
        let key = *key;
        let skin = harness
            .renderer
            .posed_primitive(RenderHandle::new(walker.handle), key)
            .expect("the posed skin");
        let mut normals = vec![Vec3::ZERO; skin.len()];
        for triangle in triangles.as_chunks::<3>().0 {
            let [a, b, c] = triangle.map(|vertex| skin[vertex as usize]);
            for vertex in triangle {
                normals[*vertex as usize] += (b - a).cross(c - a);
            }
        }
        for (at, normal) in skin.iter().zip(normals) {
            if normal != Vec3::ZERO {
                grid.entry(cell(*at))
                    .or_default()
                    .push((*at, normal.normalize()));
            }
        }
    }
    let garments: Vec<_> = loose
        .iter()
        .enumerate()
        .map(|(index, garment)| {
            let now = &now[index];
            let mut stretch = Vec::new();
            let mut seam = Vec::new();
            // The few edges of a millimetre or so say nothing of the cloth.
            for ([a, b], joins, rest) in garment.edges.iter().filter(|edge| edge.2 > 0.008) {
                let ratio = now[*a as usize].distance(now[*b as usize]) / rest;
                stretch.push(ratio);
                if *joins {
                    seam.push(ratio);
                }
            }
            let share = |mut values: Vec<f32>, share: f32| {
                values.sort_by(f32::total_cmp);
                values
                    .get((values.len() as f32 * share) as usize)
                    .copied()
                    .unwrap_or(0.0)
            };
            let speeds: Vec<f32> = before
                .get(index)
                .map(|before| {
                    now.iter()
                        .zip(before)
                        .zip(&garment.mesh.held)
                        .filter(|(_, held)| **held < 1.0)
                        .map(|((now, before), _)| now.distance(*before) / STEP as f32)
                        .collect()
                })
                .unwrap_or_default();
            let off = now
                .iter()
                .zip(&posed[index])
                .map(|(now, posed)| now.distance(*posed))
                .fold(0.0, f32::max);
            let mut deep = Vec::new();
            if inside {
                let samples = garment
                    .mesh
                    .triangles
                    .iter()
                    .filter(|triangle| {
                        triangle
                            .iter()
                            .any(|vertex| garment.mesh.held[*vertex as usize] < 1.0)
                    })
                    .map(|triangle| {
                        triangle
                            .iter()
                            .map(|vertex| now[*vertex as usize])
                            .sum::<Vec3>()
                            / 3.0
                    });
                for at in samples {
                    let middle = cell(at);
                    let mut nearest = (CELL, 0.0);
                    for n in 0..27 {
                        let near = middle + glam::IVec3::new(n % 3, n / 3 % 3, n / 9) - 1;
                        for (skin, normal) in grid.get(&near).into_iter().flatten() {
                            let far = at.distance(*skin);
                            if far < nearest.0 {
                                nearest = (far, (at - *skin).dot(*normal));
                            }
                        }
                    }
                    deep.push(-nearest.1);
                }
            }
            let through = deep.iter().filter(|deep| **deep > 0.003).count();
            serde_json::json!({
                "stretch_p99": share(stretch.clone(), 0.99),
                "stretch_most": share(stretch.clone(), 1.0 - f32::EPSILON),
                "squeeze_p01": share(stretch, 0.01),
                "seam_p99": share(seam, 0.99),
                "speed": (speeds.iter().map(|speed| speed * speed).sum::<f32>()
                    / speeds.len().max(1) as f32).sqrt(),
                "off_pose_most": off,
                "hem": share(now.iter().map(|at| at.y).collect(), 0.05),
                "inside": inside.then(|| through as f32 / deep.len().max(1) as f32),
                "deepest": inside.then(|| deep.iter().copied().fold(0.0, f32::max)),
            })
        })
        .collect();
    serde_json::json!({ "at": clock, "garments": garments })
}

fn summarize(report: &[serde_json::Value]) {
    let garments = report[0]["garments"].as_array().map_or(0, Vec::len);
    for garment in 0..garments {
        let series = |name: &str, since: f64| -> Vec<f64> {
            report
                .iter()
                .filter(|row| row["at"].as_f64() >= Some(since))
                .filter_map(|row| row["garments"][garment][name].as_f64())
                .collect()
        };
        let mean = |values: &[f64]| values.iter().sum::<f64>() / values.len().max(1) as f64;
        let most = |values: &[f64]| values.iter().copied().fold(0.0, f64::max);
        let inside = series("inside", 0.5);
        let hem = |at: f64| series("hem", at).first().copied().unwrap_or(0.0);
        println!(
            "garment {garment}: stretch p99 mean {:.3} worst {:.3}, seam p99 worst {:.3}, squeezed p01 mean {:.3}, \
             inside mean {:.2}% worst {:.2}%, deepest {:.1} mm, off pose {:.0} mm, hem {:.0} mm standing, {:.0} at 5 s, {:.0} running, {:.0} half a second and {:.0} two after, last speed {:.1} mm/s",
            mean(&series("stretch_p99", 0.5)),
            most(&series("stretch_p99", 0.5)),
            most(&series("seam_p99", 0.5)),
            mean(&series("squeeze_p01", 0.5)),
            100.0 * mean(&inside),
            100.0 * most(&inside),
            1000.0 * most(&series("deepest", 0.5)),
            1000.0 * most(&series("off_pose_most", 0.5)),
            1000.0 * hem(0.9),
            1000.0 * hem(5.0),
            1000.0 * hem(7.2),
            1000.0 * hem(7.9),
            1000.0 * hem(9.4),
            1000.0 * series("speed", 0.0).last().copied().unwrap_or(0.0),
        );
    }
}
