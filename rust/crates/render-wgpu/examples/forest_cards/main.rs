//! Measures distant trees against their own meshes: each species of the
//! forest fixture drawn from a turntable of directions at the sizes a level
//! takes over at, front and back lit, as its mesh and as a card, both
//! compared with the mesh drawn at many samples a pixel.
//!
//! `cargo run --release --example forest_cards -- --content
//! ../../../fixtures/csharp-forest/content --out DIR [--species oak,pine]
//! [--sizes 64,128,256] [--cards 8x64@0-nearest,12x96@30] [--reference 8] [--few]`
//!
//! A card is its views a side, texels a view and lowest elevation, then
//! `-nearest` for one view a pixel and `-depth` to write the mesh's depth.
//! `light:0.25/0.35` among them is a lighter mesh (`lighter_foliage`) keeping
//! those shares of the leaf cards and of the branches. The film-quality trees
//! (`jacaranda,fir-tall,fir,sapling`) are measured only when named.
//!
//! `--shadows` compares instead what each casts on level ground, at shadow
//! maps of 2048, 512 and 256 texels a side: there `opaque:0.25/0.2` is a
//! lighter mesh drawn opaque.
//!
//! Writes `turntable.csv` (a row a view), prints the means, and leaves
//! contact sheets of chosen views: reference, mesh, each card.

#[path = "../../tests/support/mod.rs"]
mod support;

mod measure;
mod shadows;
mod trees;

use std::path::PathBuf;

use measure::{difference, mean, Difference, Drawn};
use render_host_contracts::{RendererCameraProjection, RendererCompositionCamera};
use render_model::*;
use render_wgpu::encode_png;
use render_wgpu::{OffscreenTarget, RendererOptions};
use support::{named_camera, Harness};
use trees::Tree;

/// The output a tree's size is stated for, and its vertical field of view.
const OUTPUT_HEIGHT: f64 = 1080.0;
const FOV_Y_DEGREES: f64 = 60.0;
/// Samples a side the reference averages into a pixel, each of 4x MSAA.
const REFERENCE_SCALE: usize = 8;
const AZIMUTHS: usize = 16;
const ELEVATIONS: [f64; 6] = [-25.0, -10.0, 0.0, 15.0, 35.0, 60.0];
/// The grid whose halfway directions are added to the turntable: today's.
const HALFWAY_GRID: usize = 8;
const SKY: [f32; 3] = [0.25, 0.4, 0.65];
const PATCH: u64 = 20;
const SUN: u64 = 30;
const SUN_ELEVATION: f64 = 35.0;

struct Arguments {
    content: PathBuf,
    out: PathBuf,
    species: Vec<&'static str>,
    sizes: Vec<usize>,
    cards: Vec<(String, Stand)>,
    shadows: bool,
    reference: usize,
    few: bool,
}

/// What stands in for the tree's mesh.
#[derive(Clone, Copy)]
enum Stand {
    Card(ScatterImpostor),
    Light(LighterFoliage),
}

impl Stand {
    /// The mesh it draws `tree` as.
    fn mesh(&self, tree: &Tree) -> String {
        match self {
            Self::Card(_) => tree.mesh(),
            Self::Light(light) => format!(
                "{}-{}-{}-{}",
                tree.mesh(),
                light.leaves,
                light.branches,
                light.cover > 0.0
            ),
        }
    }

    fn impostor(&self) -> Option<ScatterImpostor> {
        match self {
            Self::Card(card) => Some(*card),
            Self::Light(_) => None,
        }
    }

    /// The lighter mesh it draws, made of `whole`, a tree's.
    fn define(&self, tree: &Tree, whole: &StaticMeshAsset) -> Option<RenderDiff> {
        let Self::Light(light) = self else {
            return None;
        };
        let light = LighterFoliage {
            cover: light.cover * tree.leaf_cover,
            ..*light
        };
        let started = std::time::Instant::now();
        let payload = lighter_foliage(&whole.payload, &[tree.leaves], light)
            .expect("a lighter mesh of the tree");
        println!(
            "{}: {:?} of {} triangles, made in {:.1} ms",
            self.mesh(tree),
            (payload.groups.iter())
                .map(|group| group.count / 3)
                .collect::<Vec<_>>(),
            whole.payload.layout.index_count / 3,
            started.elapsed().as_secs_f64() * 1e3,
        );
        let mut material_slots = whole.material_slots.clone();
        if light.cover > 0.0 {
            for slot in &mut material_slots {
                slot.material = shadows::OPAQUE.to_owned();
            }
        }
        Some(RenderDiff::DefineStaticMesh {
            asset: StaticMeshAsset {
                asset: self.mesh(tree),
                payload,
                material_slots,
                ..whole.clone()
            },
        })
    }
}

/// `VIEWSxTEXELS@LOWEST[-nearest][-depth]`, or `light:` or `opaque:` and
/// `LEAVES/BRANCHES`.
fn stand(named: &str) -> (String, Stand) {
    if let Some((kind, shares)) = named.split_once(':') {
        let (leaves, branches) = shares.split_once('/').expect("LEAVES/BRANCHES");
        let light = LighterFoliage {
            leaves: leaves.parse().expect("a share of the leaves"),
            branches: branches.parse().expect("a share of the branches"),
            cover: f32::from(u8::from(kind == "opaque")),
        };
        return (named.to_owned(), Stand::Light(light));
    }
    let mut words = named.split('-');
    let grid = words.next().unwrap_or_default();
    let (views, rest) = grid.split_once('x').expect("VIEWSxTEXELS@LOWEST");
    let (texels, lowest) = rest.split_once('@').expect("VIEWSxTEXELS@LOWEST");
    let mut card = ScatterImpostor {
        views: views.parse().expect("views a side"),
        texels: texels.parse().expect("texels a view"),
        lowest_elevation: lowest.parse().expect("degrees below level"),
        blend: true,
        depth: false,
    };
    for word in words {
        match word {
            "nearest" => card.blend = false,
            "depth" => card.depth = true,
            other => panic!("no card option {other}"),
        }
    }
    (named.to_owned(), Stand::Card(card))
}

fn arguments() -> Arguments {
    let mut parsed = Arguments {
        content: PathBuf::from("fixtures/csharp-forest/content"),
        out: PathBuf::from("forest-cards"),
        species: trees::SPECIES.to_vec(),
        sizes: vec![64, 128, 256],
        cards: vec![("card".to_owned(), Stand::Card(ScatterImpostor::default()))],
        shadows: false,
        reference: REFERENCE_SCALE,
        few: false,
    };
    let mut words = std::env::args().skip(1);
    while let Some(word) = words.next() {
        let mut value = || {
            words
                .next()
                .unwrap_or_else(|| panic!("{word} takes a value"))
        };
        match word.as_str() {
            "--content" => parsed.content = value().into(),
            "--out" => parsed.out = value().into(),
            "--species" => {
                let named = value();
                parsed.species = (trees::SPECIES.into_iter())
                    .chain(trees::FILM)
                    .filter(|species| named.split(',').any(|name| name == *species))
                    .collect();
            }
            "--sizes" => {
                parsed.sizes = value()
                    .split(',')
                    .map(|size| size.parse().expect("a size in pixels"))
                    .collect();
            }
            "--few" => parsed.few = true,
            "--shadows" => parsed.shadows = true,
            "--reference" => parsed.reference = value().parse().expect("samples a side"),
            "--cards" => parsed.cards = value().split(',').map(stand).collect(),
            other => panic!("no option {other}"),
        }
    }
    parsed
}

/// A direction from the tree toward the camera.
#[derive(Clone, Copy)]
struct Looking {
    azimuth: f64,
    elevation: f64,
    halfway: bool,
}

impl Looking {
    fn direction(self) -> [f64; 3] {
        let (azimuth, elevation) = (self.azimuth.to_radians(), self.elevation.to_radians());
        [
            azimuth.sin() * elevation.cos(),
            elevation.sin(),
            azimuth.cos() * elevation.cos(),
        ]
    }
}

/// The turntable, then the directions halfway between the grid's views.
fn directions() -> Vec<Looking> {
    let mut all: Vec<Looking> = ELEVATIONS
        .into_iter()
        .flat_map(|elevation| {
            (0..AZIMUTHS).map(move |turn| Looking {
                azimuth: turn as f64 * 360.0 / AZIMUTHS as f64,
                elevation,
                halfway: false,
            })
        })
        .collect();
    for y in 1..HALFWAY_GRID {
        for x in 1..HALFWAY_GRID {
            let f = [x, y].map(|at| at as f64 / HALFWAY_GRID as f64 * 2.0 - 1.0);
            let p = [(f[0] + f[1]) * 0.5, (f[0] - f[1]) * 0.5];
            let up = 1.0 - p[0].abs() - p[1].abs();
            let length = (p[0] * p[0] + up * up + p[1] * p[1]).sqrt();
            all.push(Looking {
                azimuth: p[0].atan2(p[1]).to_degrees(),
                elevation: (up / length).asin().to_degrees(),
                halfway: true,
            });
        }
    }
    all
}

/// A camera looking at the middle of `tree` from `looking`, as far off as
/// makes the tree `pixels` tall in the stated output, its field of view
/// narrowed to a square crop of `crop` pixels of that output.
fn camera(tree: &Tree, looking: Looking, pixels: usize, crop: usize) -> RendererCompositionCamera {
    let focal = OUTPUT_HEIGHT * 0.5 / (FOV_Y_DEGREES.to_radians() * 0.5).tan();
    let distance = f64::from(tree.height()) * focal / pixels as f64;
    let toward = looking.direction();
    let center = tree.center();
    let position = std::array::from_fn(|axis| f64::from(center[axis]) + toward[axis] * distance);
    let yaw = (-toward[0]).atan2(toward[2]).to_degrees();
    RendererCompositionCamera {
        projection: RendererCameraProjection::Perspective {
            fov_y_degrees: (crop as f64 * 0.5 / focal).atan().to_degrees() * 2.0,
            near: 0.5,
            far: distance + 100.0,
        },
        ..named_camera("eye", position, yaw, -looking.elevation)
    }
}

/// The sun behind the camera, or facing it.
fn sun(looking: Looking, back: bool) -> LightDescriptor {
    let side: f64 = if back { 180.0 } else { 25.0 };
    let from = Looking {
        azimuth: looking.azimuth + side,
        elevation: SUN_ELEVATION,
        halfway: false,
    }
    .direction();
    LightDescriptor::Directional {
        color: [1.0, 0.95, 0.85],
        intensity: 2.2,
        enabled: true,
        direction: from.map(|axis| -axis as f32),
        range: None,
        shadow_intent: LightShadowIntent::Disabled,
        shadow: Default::default(),
    }
}

/// One copy of the tree, as its mesh or as its stand-in however near.
fn planted(tree: &Tree, stand: Option<Stand>) -> RenderDiff {
    RenderDiff::CreateScatterPatch {
        handle: RenderHandle::new(PATCH),
        parent: None,
        patch: ScatterPatchDescriptor {
            asset: tree.mesh(),
            material_overrides: Vec::new(),
            instances: vec![ScatterInstance {
                translation: [0.0; 3],
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: 1.0,
                tint: [1.0; 3],
                rank: 0.5,
            }],
            fade: ScatterFade::default(),
            shadow_casting: ShadowCasting::None,
            lods: stand
                .map(|stand| ScatterLod {
                    asset: stand.mesh(tree),
                    material_overrides: Vec::new(),
                    start: 0.01,
                    size: 0.0,
                    impostor: stand.impostor(),
                })
                .into_iter()
                .collect(),
            lod_band: 0.0,
            lod_size_band: 0.0,
            casters: Vec::new(),
            thinning: Default::default(),
        },
    }
}

fn background(color: [f32; 3]) -> RenderDiff {
    RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
        color: [color[0], color[1], color[2], 1.0],
    })
}

/// The scene from `view`, over black and over white, as coverage and colour.
fn draw(
    harness: &mut Harness,
    view: &RendererCompositionCamera,
    size: usize,
    scale: usize,
) -> Drawn {
    let wide = (size * scale) as u32;
    let target = OffscreenTarget::new(&harness.gpu, wide, wide, harness.renderer.samples());
    let [black, white] = [[0.0; 3], [1.0; 3]].map(|behind| {
        harness.apply(vec![background(behind)]);
        harness.renderer.render_offscreen(view, &target);
        target.read_rgba(&harness.gpu)
    });
    Drawn::of(&black, &white, size, scale)
}

/// One measured view.
struct Row {
    looking: Looking,
    back: bool,
    /// The mesh's, then each card's.
    drawn: Vec<Difference>,
}

/// A strip of pictures side by side, each pixel drawn `zoom` a side.
struct Sheet {
    cell: usize,
    zoom: usize,
    rows: Vec<Vec<Vec<u8>>>,
}

impl Sheet {
    fn write(&self, path: &std::path::Path) {
        let cell = self.cell * self.zoom;
        let columns = self.rows.iter().map(Vec::len).max().unwrap_or(0);
        let (width, height) = (columns * cell, self.rows.len() * cell);
        let mut rgba = vec![255u8; width * height * 4];
        for (row, pictures) in self.rows.iter().enumerate() {
            for (column, picture) in pictures.iter().enumerate() {
                for y in 0..cell {
                    for x in 0..cell {
                        let from = (y / self.zoom * self.cell + x / self.zoom) * 4;
                        let to = ((row * cell + y) * width + column * cell + x) * 4;
                        rgba[to..to + 4].copy_from_slice(&picture[from..from + 4]);
                    }
                }
            }
        }
        let png = encode_png(width as u32, height as u32, &rgba).expect("encode a sheet");
        std::fs::write(path, png).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    }
}

/// The views the contact sheets show.
fn shown(looking: Looking) -> bool {
    !looking.halfway
        && [0.0, 112.5].contains(&looking.azimuth)
        && [-25.0, 0.0, 35.0].contains(&looking.elevation)
}

fn main() {
    let arguments = arguments();
    std::fs::create_dir_all(&arguments.out).expect("create the output directory");
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: arguments.shadows,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    println!("{:?}", harness.gpu.adapter_summary());
    let mut csv = String::from(
        "species,pixels,azimuth,elevation,halfway,light,drawn,overlap,lost,added,color,brightness,red,yellow\n",
    );
    println!(
        "{:<6} {:>4} {:<9} {:<5} {:<16} {:>7} {:>6} {:>6} {:>6} {:>7} {:>6} {:>6}",
        "tree",
        "px",
        "views",
        "light",
        "as",
        "overlap",
        "lost",
        "added",
        "colour",
        "bright",
        "red",
        "yellow"
    );
    for name in &arguments.species {
        harness.clear();
        let (tree, ops) = trees::define(&mut harness.resources, &arguments.content, name);
        let stands: Vec<_> = (ops.iter())
            .filter_map(|op| match op {
                RenderDiff::DefineStaticMesh { asset } => Some(asset),
                _ => None,
            })
            .flat_map(|whole| {
                (arguments.cards.iter()).filter_map(|(_, stand)| stand.define(&tree, whole))
            })
            .collect();
        harness.apply(ops);
        if arguments.shadows {
            shadows::compare(&mut harness, &tree, stands, &arguments);
            continue;
        }
        harness.apply(stands);
        harness.apply(vec![RenderDiff::CreateLight {
            handle: RenderHandle::new(SUN + 1),
            parent: None,
            light: LightDescriptor::Hemisphere {
                color: [0.55, 0.7, 1.0],
                ground_color: [0.3, 0.27, 0.2],
                intensity: 0.8,
                enabled: true,
            },
        }]);
        for &pixels in &arguments.sizes {
            let crop = (pixels * 3 / 2).next_multiple_of(16);
            let mut rows = Vec::new();
            let mut sheet = Sheet {
                cell: crop,
                zoom: (384 / crop).max(1),
                rows: Vec::new(),
            };
            let mut looking = directions();
            if arguments.few {
                looking.retain(|looking| shown(*looking) && looking.elevation >= 0.0);
            }
            // Everything as the mesh, then everything as each card, so the
            // patch is made once for each and not once a view.
            let mut drawn: Vec<Vec<(Drawn, Drawn)>> = Vec::new();
            let cards = arguments.cards.iter().map(|(_, card)| Some(*card));
            for card in std::iter::once(None).chain(cards) {
                harness.apply(vec![planted(&tree, card)]);
                let mut pictures = Vec::new();
                for &looking in &looking {
                    let view = camera(&tree, looking, pixels, crop);
                    for back in [false, true] {
                        harness.apply(vec![RenderDiff::CreateLight {
                            handle: RenderHandle::new(SUN),
                            parent: None,
                            light: sun(looking, back),
                        }]);
                        let once = draw(&mut harness, &view, crop, 1);
                        let many = if card.is_some() {
                            once.clone()
                        } else {
                            draw(&mut harness, &view, crop, arguments.reference)
                        };
                        pictures.push((once, many));
                        harness.apply(vec![RenderDiff::Destroy {
                            handle: RenderHandle::new(SUN),
                        }]);
                    }
                }
                drawn.push(pictures);
                harness.apply(vec![RenderDiff::Destroy {
                    handle: RenderHandle::new(PATCH),
                }]);
            }
            let names: Vec<&str> = std::iter::once("mesh")
                .chain(arguments.cards.iter().map(|(name, _)| name.as_str()))
                .collect();
            for (index, (_, reference)) in drawn[0].iter().enumerate() {
                let pictures: Vec<&Drawn> =
                    drawn.iter().map(|pictures| &pictures[index].0).collect();
                let (looking, back) = (looking[index / 2], index % 2 == 1);
                let row = Row {
                    looking,
                    back,
                    drawn: (pictures.iter())
                        .map(|picture| difference(reference, picture, SKY))
                        .collect(),
                };
                for (named, one) in names.iter().zip(&row.drawn) {
                    csv.push_str(&format!(
                        "{name},{pixels},{:.2},{:.2},{},{},{named},{:.4},{:.4},{:.4},{:.3},{:.4},{:.2},{:.2}\n",
                        looking.azimuth,
                        looking.elevation,
                        looking.halfway,
                        if back { "back" } else { "front" },
                        one.overlap,
                        one.lost,
                        one.added,
                        one.color,
                        one.brightness,
                        one.tint[0],
                        one.tint[1],
                    ));
                }
                if shown(looking) {
                    let strip = std::iter::once(reference)
                        .chain(pictures)
                        .map(|picture| picture.over(SKY));
                    if back {
                        sheet
                            .rows
                            .last_mut()
                            .expect("the front view's row")
                            .extend(strip);
                    } else {
                        sheet.rows.push(strip.collect());
                    }
                }
                rows.push(row);
            }
            sheet.write(&arguments.out.join(format!("{name}-{pixels}.png")));
            let groups: [(&str, &dyn Fn(Looking) -> bool); 4] = [
                ("level", &|l| {
                    !l.halfway && (0.0..=20.0).contains(&l.elevation)
                }),
                ("above", &|l| !l.halfway && l.elevation > 20.0),
                ("below", &|l| !l.halfway && l.elevation < 0.0),
                ("halfway", &|l| l.halfway),
            ];
            for (group, within) in groups {
                for back in [false, true] {
                    let of = |pick: &dyn Fn(&Row) -> Difference| {
                        mean(
                            rows.iter()
                                .filter(|row| row.back == back && within(row.looking))
                                .map(pick),
                        )
                    };
                    for (at, named) in names.iter().enumerate() {
                        let one = of(&|row| row.drawn[at]);
                        println!(
                            "{name:<6} {pixels:>4} {group:<9} {:<5} {named:<16} {:>7.3} {:>6.3} {:>6.3} {:>6.2} {:>+7.3} {:>+6.2} {:>+6.2}",
                            if back { "back" } else { "front" },
                            one.overlap,
                            one.lost,
                            one.added,
                            one.color,
                            one.brightness,
                            one.tint[0],
                            one.tint[1],
                        );
                    }
                }
            }
        }
    }
    std::fs::write(arguments.out.join("turntable.csv"), csv).expect("write the rows");
}
