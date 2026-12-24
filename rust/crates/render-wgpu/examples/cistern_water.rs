//! Films the cistern of `flow-water`: a reservoir over a dry passage over a
//! cave, its floors shot through, the hole plugged, a drain cut.
//!
//! ```text
//! cargo run --release -p render-wgpu --example cistern_water -- --out FILE.mp4|DIR
//!     [--split Rooms|Parted|Pockets|Fraction|Blocks(4)|particles]
//!     [--camera front|passage|cave] [--from S] [--to S] [--fps N]
//!     [--size 1920x1080] [--surface skin|sheet] [--smooth PASSES]
//!     [--time FRAMES]
//! ```
//!
//! An `--out` that ends in `.mp4` is written by `ffmpeg`; any other is a
//! directory for PNGs. With `--time` it draws no film but prints what
//! `FRAMES` frames at `--from` cost without the water, with it, and with its
//! surface made again each frame.

#[path = "../tests/support/mod.rs"]
mod support;
#[path = "../tests/support/voxel_bodies.rs"]
#[allow(dead_code, reason = "a cistern has no bodies that move")]
mod voxel_bodies;

use std::{
    io::Write,
    process::{Child, Command, Stdio},
    time::Instant,
};

use flow_water::{
    flip,
    run::Run,
    scenes::{cistern, Act, Scene, GLASS, GULLY_BED},
    sheet::Sheet,
    skin::{Mesh, Skin, Splash},
    space::Split,
    Params,
};
use render_model::*;
use render_wgpu::{encode_png, OffscreenTarget, RendererOptions};
use support::{box_mesh, coloured_mesh, instance, plain_payload, transform, Harness};
use svc_water::WaterGrid;
use voxel_bodies::{camera_of, dress, settings, BodyDrawing, ChunkMeshes};
use voxel_bodies_fixture::{
    material::CONCRETE,
    replay::Staged,
    shots::Edit,
    staging::{Camera, Light, LightKind},
    Grid, Pose,
};

const WATER: u64 = 2_000;
const DROPS: u64 = 2_001;
const GROUND: u64 = 2_002;
const BODY: u32 = 1;
const VOXEL: f32 = 0.125;
/// The field outside, in cells of a metre.
const FIELD: [usize; 2] = [16, 4];
/// Drops that a cubic metre of a stream throws up where it strikes.
const DROPS_PER_CUBIC_METRE: f32 = 160.0;
const MOST_DROPS: usize = 2_500;

const CAMERAS: [Camera; 3] = [
    Camera {
        name: "front",
        eye: [10.2, 7.9, 20.4],
        target: [8.95, 5.55, 2.0],
        fov_y_degrees: 38.0,
    },
    Camera {
        name: "passage",
        eye: [2.75, 6.75, 1.5],
        target: [9.0, 5.75, 2.3],
        fov_y_degrees: 68.0,
    },
    Camera {
        name: "cave",
        eye: [10.9, 2.9, 2.3],
        target: [5.4, 1.9, 2.0],
        fov_y_degrees: 70.0,
    },
];

const fn lamp(name: &'static str, position: [f64; 3], color: [f32; 3], intensity: f32) -> Light {
    Light {
        name,
        kind: LightKind::Point {
            position,
            range: 7.0,
        },
        color,
        intensity,
        shadow: false,
    }
}

const LIGHTS: [Light; 8] = [
    Light {
        name: "fill",
        kind: LightKind::Hemisphere {
            ground: [0.30, 0.32, 0.38],
        },
        color: [0.62, 0.68, 0.78],
        intensity: 0.9,
        shadow: false,
    },
    Light {
        name: "sun",
        kind: LightKind::Directional {
            direction: [-0.34, -0.42, -0.84],
            range: 30.0,
        },
        color: [1.0, 0.90, 0.76],
        intensity: 2.6,
        shadow: true,
    },
    lamp("tank lamp", [7.5, 10.2, 2.6], [0.75, 0.88, 1.0], 3.0),
    lamp("west lamp", [3.6, 7.2, 2.6], [1.0, 0.72, 0.42], 4.0),
    lamp("middle lamp", [10.4, 7.2, 2.6], [1.0, 0.72, 0.42], 4.0),
    lamp("store lamp", [12.8, 7.2, 2.6], [1.0, 0.72, 0.42], 3.0),
    lamp("cave lamp", [4.2, 3.6, 3.0], [0.55, 0.80, 1.0], 4.0),
    lamp("lower lamp", [10.8, 2.4, 3.0], [0.55, 0.80, 1.0], 3.0),
];

struct Arguments {
    out: std::path::PathBuf,
    split: String,
    camera: String,
    from: f64,
    to: f64,
    fps: u32,
    size: (u32, u32),
    smooth: usize,
    surface: String,
    time: Option<u32>,
}

fn arguments() -> Arguments {
    let mut parsed = Arguments {
        out: Default::default(),
        split: "Rooms".into(),
        camera: "front".into(),
        from: 0.0,
        to: cistern().seconds,
        fps: 30,
        size: (1920, 1080),
        smooth: 14,
        surface: "sheet".into(),
        time: None,
    };
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        let value = args
            .next()
            .unwrap_or_else(|| panic!("{flag} takes a value"));
        let number =
            |text: &str| -> f64 { text.parse().unwrap_or_else(|_| panic!("{flag} {text}")) };
        match flag.as_str() {
            "--out" => parsed.out = value.into(),
            "--split" => parsed.split = value,
            "--camera" => parsed.camera = value,
            "--from" => parsed.from = number(&value),
            "--to" => parsed.to = number(&value),
            "--fps" => parsed.fps = number(&value) as u32,
            "--smooth" => parsed.smooth = number(&value) as usize,
            "--surface" => parsed.surface = value,
            "--time" => parsed.time = Some(number(&value) as u32),
            "--size" => {
                let (width, height) = value.split_once('x').expect("--size is WxH");
                parsed.size = (number(width) as u32, number(height) as u32);
            }
            _ => panic!("unknown flag {flag}"),
        }
    }
    parsed
}

fn split_named(name: &str) -> Split {
    match name {
        "Fraction" => Split::Fraction,
        "Pockets" => Split::Pockets,
        "Parted" => Split::Parted,
        "Rooms" => Split::Rooms,
        blocks => {
            let edge = blocks
                .strip_prefix("Blocks(")
                .and_then(|it| it.strip_suffix(')'));
            let edge = edge.and_then(|edge| edge.parse().ok());
            Split::Blocks(edge.unwrap_or_else(|| panic!("no split {blocks}")))
        }
    }
}

/// The voxels without the glass in front, or from inside with a wall there.
fn shown(grid: &Grid, front: u8) -> Grid {
    let mut grid = grid.clone();
    for cell in &mut grid.cells {
        if *cell == GLASS {
            *cell = front;
        }
    }
    grid
}

/// Water thrown up where a stream strikes: for the eye alone.
#[derive(Default)]
struct Drops {
    drops: Vec<([f32; 3], [f32; 3], f32)>,
    owed: f32,
    seed: u32,
}

impl Drops {
    fn roll(&mut self) -> f32 {
        self.seed = self
            .seed
            .wrapping_mul(747_796_405)
            .wrapping_add(2_891_336_453);
        (self.seed >> 8) as f32 / (1_u32 << 24) as f32
    }

    fn advance(
        &mut self,
        splashes: &[Splash],
        wets: impl Fn([f32; 3]) -> bool,
        grid: &Grid,
        dt: f32,
    ) {
        for (at, way, size) in &mut self.drops {
            for k in 0..3 {
                at[k] += way[k] * dt;
            }
            way[1] -= 9.81 * dt;
            *size -= 0.03 * dt;
        }
        self.drops.retain(|(at, way, size)| {
            let voxel = at.map(|at| (at / VOXEL).max(0.0) as u32);
            let inside = (0..3).all(|k| voxel[k] < grid.dims[k]);
            *size > 0.012 && inside && grid.get(voxel) == 0 && !(way[1] < 0.0 && wets(*at))
        });
        for splash in splashes {
            self.owed += splash.flow * DROPS_PER_CUBIC_METRE * dt;
            let strength = (splash.speed * 0.32).min(2.4);
            while self.owed >= 1.0 && self.drops.len() < MOST_DROPS {
                self.owed -= 1.0;
                let turn = self.roll() * std::f32::consts::TAU;
                let out = self.roll() * strength * 0.8;
                let wide = self.roll() * 0.3;
                let way = [
                    turn.cos() * out,
                    (0.4 + 0.6 * self.roll()) * strength,
                    turn.sin() * out,
                ];
                let at = [
                    splash.at[0] + turn.cos() * wide,
                    splash.at[1] + 0.1,
                    splash.at[2] + turn.sin() * wide,
                ];
                let size = 0.02 + 0.03 * self.roll();
                if !wets([at[0], at[1] + 0.25, at[2]]) {
                    self.drops.push((at, way, size));
                }
            }
            self.owed = self.owed.min(1.0);
        }
    }

    fn mesh(&self) -> Mesh {
        let mut mesh = Mesh::default();
        for (at, _, size) in &self.drops {
            cube(&mut mesh, *at, *size);
        }
        mesh
    }
}

fn cube(mesh: &mut Mesh, at: [f32; 3], half: f32) {
    for axis in 0..3 {
        for side in [-1.0_f32, 1.0] {
            let base = (mesh.positions.len() / 3) as u32;
            let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
            for [a, b] in [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]] {
                let mut point = at;
                point[axis] += side * half;
                point[u] += a * side * half;
                point[v] += b * half;
                mesh.positions.extend(point);
                let mut normal = [0.0; 3];
                normal[axis] = side;
                mesh.normals.extend(normal);
            }
            let quad = [0, 1, 2, 0, 2, 3].map(|corner| base + corner);
            mesh.indices.extend(quad);
        }
    }
}

/// The field's water as a sheet over its cells.
fn field_mesh(mesh: &mut Mesh, field: &WaterGrid, from: f32) {
    let edge = field.cell_size();
    for z in 0..field.length() {
        for x in 0..field.width() {
            let index = field.index(x, z);
            if field.depth()[index] < 0.004 {
                continue;
            }
            let base = (mesh.positions.len() / 3) as u32;
            let y = field.surface(index);
            let (x, z) = (from + x as f32 * edge, z as f32 * edge);
            for [a, b] in [[0.0, 0.0], [0.0, edge], [edge, edge], [edge, 0.0]] {
                mesh.positions.extend([x + a, y, z + b]);
                mesh.normals.extend([0.0, 1.0, 0.0]);
            }
            let quad = [0, 1, 2, 0, 2, 3].map(|corner| base + corner);
            mesh.indices.splice(0..0, quad);
            mesh.surface += quad.len();
        }
    }
}

fn water_material(ops: &mut [RenderDiff]) {
    let RenderDiff::DefineMaterial { material } = &mut ops[0] else {
        unreachable!("a material first")
    };
    material.alpha_mode = MaterialAlphaModeDescriptor::Blend;
    material.roughness = 0.08;
    material.water = Some(MaterialWaterDescriptor {
        shallow_color: [0.10, 0.34, 0.42],
        deep_color: [0.01, 0.10, 0.20],
        depth_scale: 2.6,
        shoreline_width: 0.05,
        foam_threshold: 0.7,
        foam_scroll: [0.02, 0.01],
        normal_scroll_a: [0.05, 0.03],
        normal_scroll_b: [-0.04, 0.05],
        wave_scale: 1.6,
        foam_texture: None,
        ripple_texture: None,
        ripple_scale: 0.6,
        absorption_color: [0.30, 0.72, 0.84],
        absorption_distance: 2.2,
        refraction: 0.25,
    });
}

struct Film {
    harness: Harness,
    drawing: ChunkMeshes,
    skin: Skin,
    /// Made with the first water it is to show.
    sheet: Option<Sheet>,
    drops: Drops,
    smooth: usize,
    front: u8,
    /// Milliseconds spent on the last surface, and its bytes.
    skinned: f64,
    bytes: usize,
}

impl Film {
    fn new(a: &Arguments, grid: &Grid) -> Self {
        let mut harness = Harness::on(
            support::gpu(),
            RendererOptions {
                default_world_lights: false,
                settings: settings(),
                ..RendererOptions::default()
            },
        );
        harness.target = OffscreenTarget::new(&harness.gpu, a.size.0, a.size.1, 4);
        let mut ops = dress(&mut harness.resources, &LIGHTS, false);
        let nothing = || box_mesh([0.0, -5.0, 0.0], [0.01, -4.99, 0.01], |_| 0);
        let mut water = coloured_mesh("cistern-water", nothing(), [0.2, 0.5, 0.6, 0.62]);
        water_material(&mut water);
        // Foam lies where a shore is near under the surface, not on the side
        // of a stream or of the water behind glass.
        let RenderDiff::DefineMaterial { material } = &water[0] else {
            unreachable!()
        };
        let mut side = material.clone();
        side.id = "material/cistern-water-side".into();
        // The bands that roll in without a foam texture show wherever what is
        // behind lies as high as the water, however narrow the shoreline.
        let none = harness.resources.filtered_texture(
            "texture/no-foam",
            [1, 1],
            &[0, 0, 0, 255],
            TextureFilter::Nearest,
            TextureWrap::Repeat,
        );
        side.water.as_mut().expect("water").foam_texture = Some(none.id.clone());
        ops.push(RenderDiff::DefineTexture { texture: none });
        if let RenderDiff::DefineStaticMesh { asset } = &mut water[1] {
            asset.material_slots.push(MeshMaterialSlot {
                slot: 1,
                material: side.id.clone(),
            });
        }
        ops.push(RenderDiff::DefineMaterial { material: side });
        ops.extend(water);
        ops.extend(coloured_mesh("drops", nothing(), [0.78, 0.90, 0.96, 1.0]));
        // The bed that the field outside lies on.
        let bed = field();
        let mut ground = Mesh::default();
        for x in 0..FIELD[0] {
            let y = bed.bed()[bed.index(x, 0)];
            let half = 0.5;
            for z in 0..FIELD[1] {
                cube(
                    &mut ground,
                    [17.0 + x as f32 + half, y - half, z as f32 + half],
                    half,
                );
            }
        }
        ops.extend(coloured_mesh(
            "ground",
            plain_payload(ground.positions, ground.normals, ground.indices),
            [0.20, 0.18, 0.15, 1.0],
        ));
        for (handle, name) in [
            (WATER, "cistern-water"),
            (DROPS, "drops"),
            (GROUND, "ground"),
        ] {
            let mut op = instance(
                handle,
                None,
                &format!("mesh/{name}"),
                transform([0.0; 3], 0.0, [1.0; 3]),
            );
            if let RenderDiff::CreateStaticMeshInstance { instance, .. } = &mut op {
                instance.shadow_casting = ShadowCasting::None;
            }
            ops.push(op);
        }
        let front = if a.camera == "front" { 0 } else { CONCRETE };
        let mut drawing = ChunkMeshes::default();
        drawing.create(
            BODY,
            &Staged {
                name: "cistern".into(),
                grid: shown(grid, front),
                pose: Pose::at([0.0; 3]),
                fixed: true,
            },
        );
        ops.extend(drawing.publish());
        harness.apply(ops);
        Self {
            harness,
            drawing,
            skin: Skin::new(grid),
            sheet: None,
            drops: Drops::default(),
            smooth: a.smooth,
            front,
            skinned: 0.0,
            bytes: 0,
        }
    }

    /// Draws the voxels as `after` has them.
    fn edit(&mut self, before: &Grid, after: &Grid) {
        let mut edit = Edit::default();
        for index in 0..after.cells.len() {
            let (was, is) = (before.cells[index], after.cells[index]);
            if was != is {
                match is {
                    0 => edit.removed.push(index as u32),
                    _ => edit.painted.push((index as u32, is)),
                }
            }
        }
        let changed = !edit.is_empty();
        if changed {
            self.drawing.edit(BODY, &edit, &shown(after, self.front));
            let ops = self.drawing.publish();
            self.harness.apply(ops);
            self.skin.read(after);
            self.sheet = None;
        }
    }

    fn water(&mut self, grid: &Grid, dt: f32, skin: impl FnOnce(&mut Skin, usize) -> Mesh) {
        let start = Instant::now();
        let water = skin(&mut self.skin, self.smooth);
        self.skinned = start.elapsed().as_secs_f64() * 1e3;
        let skin = &self.skin;
        (self.drops).advance(&skin.splashes, |at| skin.wets(at), grid, dt);
        self.show(water);
    }

    /// Draws the water of a run, with the surface that was asked for.
    fn of_run(&mut self, run: &Run, dt: f32, surface: &str, field: bool) {
        let beyond = run.beyond.as_ref().filter(|_| field);
        let outside = |mesh: &mut Mesh| {
            if let Some(beyond) = beyond {
                field_mesh(mesh, &beyond.field, 17.0);
            }
        };
        if surface == "skin" {
            self.water(&run.grid, dt, |skin, smooth| {
                let mut mesh = skin.of_run(run, smooth);
                outside(&mut mesh);
                mesh
            });
            return;
        }
        let sheet = (self.sheet).get_or_insert_with(|| Sheet::new(&run.space, &run.grid));
        let start = Instant::now();
        let mut water = sheet.of(&run.space, &run.water);
        self.skinned = start.elapsed().as_secs_f64() * 1e3;
        let wets = |at| sheet.wets(&run.space, at);
        self.drops.advance(&sheet.splashes, wets, &run.grid, dt);
        outside(&mut water);
        self.show(water);
    }

    fn show(&mut self, water: Mesh) {
        self.bytes = 4 * (water.positions.len() + water.normals.len() + water.indices.len());
        let drops = self.drops.mesh();
        let ops = [(WATER, water), (DROPS, drops)].map(|(handle, mesh)| {
            let count = mesh.indices.len();
            let payload = if count == 0 {
                box_mesh([0.0, -5.0, 0.0], [0.01, -4.99, 0.01], |_| 0)
            } else {
                let mut payload = plain_payload(mesh.positions, mesh.normals, mesh.indices);
                if mesh.surface > 0 && mesh.surface < count {
                    let group = |material_slot, start: usize, end: usize| MeshGroupDescriptor {
                        material_slot,
                        start: start as u32,
                        count: (end - start) as u32,
                    };
                    payload.groups = vec![group(0, 0, mesh.surface), group(1, mesh.surface, count)];
                }
                payload
            };
            RenderDiff::ReplaceMeshPayload {
                handle: RenderHandle::new(handle),
                payload,
            }
        });
        self.harness.apply(ops.into());
    }
}

/// The ground outside: `cistern`'s own.
fn field() -> WaterGrid {
    let [width, length] = FIELD;
    let bed = (0..width * length)
        .map(|i| {
            let x = i % width;
            GULLY_BED as f32 * VOXEL - 0.03 * x as f32 - if x > 12 { 0.6 } else { 0.0 }
        })
        .collect();
    WaterGrid::new(width, length, 1.0, bed)
}

enum Out {
    Film(Child),
    Frames(std::path::PathBuf, u32),
}

impl Out {
    fn new(a: &Arguments) -> Self {
        if a.out.extension().is_none_or(|end| end != "mp4") {
            std::fs::create_dir_all(&a.out).expect("a directory for the frames");
            return Self::Frames(a.out.clone(), 0);
        }
        let size = format!("{}x{}", a.size.0, a.size.1);
        let film = Command::new("ffmpeg")
            .args(["-loglevel", "error", "-y", "-f", "rawvideo"])
            .args(["-pix_fmt", "rgba", "-s", &size, "-r", &a.fps.to_string()])
            .args(["-i", "-", "-c:v", "libx264", "-crf", "17"])
            .args(["-pix_fmt", "yuv420p", "-movflags", "+faststart"])
            .arg(&a.out)
            .stdin(Stdio::piped())
            .spawn()
            .expect("ffmpeg starts");
        Self::Film(film)
    }

    fn frame(&mut self, a: &Arguments, rgba: &[u8]) {
        match self {
            Self::Film(film) => {
                let to = film.stdin.as_mut().expect("piped");
                to.write_all(rgba).expect("ffmpeg takes the frame");
            }
            Self::Frames(to, count) => {
                let png = encode_png(a.size.0, a.size.1, rgba).expect("encode the frame");
                std::fs::write(to.join(format!("frame-{count:04}.png")), png)
                    .expect("write the frame");
                *count += 1;
            }
        }
    }

    fn end(self) {
        if let Self::Film(mut film) = self {
            drop(film.stdin.take());
            assert!(film.wait().expect("ffmpeg ends").success());
        }
    }
}

fn main() {
    let a = arguments();
    let camera = CAMERAS.into_iter().find(|camera| camera.name == a.camera);
    let view = camera_of(&camera.unwrap_or_else(|| panic!("no camera {}", a.camera)));
    let mut scene = cistern();
    scene.seconds = a.to;
    let mut film = Film::new(&a, &scene.grid);
    if let Some(frames) = a.time {
        return time(&a, &scene, &mut film, &view, frames);
    }
    let mut out = Out::new(&a);
    let dt = 1.0 / f64::from(a.fps);
    let mut skinned = Vec::new();
    let mut draw = |film: &mut Film, time: f64| {
        skinned.push(film.skinned);
        film.harness.at(time);
        let (_, rgba) = film.harness.render(&view);
        out.frame(&a, &rgba);
    };
    let mut before = scene.grid.clone();
    if a.split == "particles" {
        flip::play(&scene, dt, |flip, grid| {
            film.edit(&before, grid);
            before.clone_from(grid);
            film.water(grid, dt as f32, |skin, smooth| {
                skin.of_particles(flip.places(), smooth.min(3))
            });
            if flip.time >= a.from {
                draw(&mut film, flip.time);
            }
        });
    } else {
        let mut run = Run::new(&scene, split_named(&a.split), Params::default());
        run.join(field());
        for frame in 0.. {
            let time = f64::from(frame) * dt;
            if time > a.to {
                break;
            }
            run.advance(time);
            film.edit(&before, &run.grid);
            before.clone_from(&run.grid);
            film.of_run(&run, dt as f32, &a.surface, true);
            if time >= a.from {
                draw(&mut film, time);
            }
        }
    }
    out.end();
    skinned.sort_by(f64::total_cmp);
    println!(
        "{} {}: {} frames, the surface {:.2} ms a frame in the middle, {:.2} at most",
        a.split,
        a.camera,
        skinned.len(),
        skinned[skinned.len() / 2],
        skinned[skinned.len() - 1]
    );
}

/// What frames cost at one moment of the story.
fn time(
    a: &Arguments,
    scene: &Scene,
    film: &mut Film,
    view: &render_host_contracts::RendererCompositionCamera,
    frames: u32,
) {
    let mut run = Run::new(scene, split_named(&a.split), Params::default());
    run.join(field());
    let mut grid = scene.grid.clone();
    for (at, act) in &scene.acts {
        let _: &Act = act;
        if *at <= a.from {
            Scene::perform(&mut grid, act);
        }
    }
    run.advance(a.from);
    film.edit(&scene.grid, &grid);
    for phase in ["dry", "still", "moving"] {
        if phase == "still" {
            film.of_run(&run, 0.0, &a.surface, false);
        }
        let (mut cpu, mut skinned, mut whole) = (Vec::new(), Vec::new(), Vec::new());
        // The first third warms the GPU's clocks and is not counted.
        for frame in 0..frames + frames / 2 {
            let start = Instant::now();
            if phase == "moving" {
                run.advance(a.from + f64::from(frame + 1) / 60.0);
                let moved = Instant::now();
                film.of_run(&run, 0.0, &a.surface, false);
                skinned.push(moved.elapsed().as_secs_f64() * 1e3);
            }
            let drawn = Instant::now();
            let harness = &mut film.harness;
            harness.renderer.render_offscreen(view, &harness.target);
            cpu.push(drawn.elapsed().as_secs_f64() * 1e3);
            harness.gpu.wait();
            whole.push(start.elapsed().as_secs_f64() * 1e3);
        }
        let middle = |mut values: Vec<f64>| {
            let mut values = values.split_off(values.len() / 3);
            values.sort_by(f64::total_cmp);
            values.get(values.len() / 2).copied().unwrap_or(0.0)
        };
        let readout = film.harness.renderer.gpu_readout();
        let passes: Vec<String> = (readout.passes.iter())
            .filter(|timing| timing.timed_frames > 0)
            .map(|timing| {
                let within = timing.within.map(|within| format!("{within}/"));
                let name = format!("{}{}", within.unwrap_or_default(), timing.pass);
                format!("{name} {:.3}", timing.median_gpu_ms)
            })
            .collect();
        println!(
            "{phase:7} frame {:.2} ms, draw calls' CPU {:.2}, surface and upload {:.2} \
             (surface {:.2}), {} KB of mesh; GPU ms: {}",
            middle(whole),
            middle(cpu),
            middle(skinned),
            film.skinned,
            film.bytes / 1024,
            passes.join(", ")
        );
    }
}
