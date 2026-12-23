//! The ground's shadow past the sun's cascades
//! (`RendererSettingsDescriptor::heightfield_shadows`, #12193): a ridge a
//! kilometre and a half off shades the plain under a low sun just where its
//! height and the sun say, within the cascades, over their end and past them.

mod support;
mod terrain;

use render_host_contracts::{RendererCameraProjection, RendererCompositionCamera};
use render_model::*;
use render_wgpu::RendererOptions;
use support::*;
use terrain::Terrain;

/// How far the sun's rays rise over a unit's way.
const RISE: f64 = 0.1;
/// Where the ridge's crest runs, and how high.
const CREST: f64 = 1500.0;
const TALL: f64 = 160.0;

/// A plain, and across x a ridge that ends at |z| = 700.
fn ridge(x: f64, z: f64) -> f32 {
    let across = ((x - CREST) / 90.0).powi(2);
    let along = ((z.abs() - 500.0).max(0.0) / 80.0).powi(2);
    (TALL * (-across - along).exp()) as f32
}

/// How high the shadow stands over (x, z) for a sun over +x.
fn shadow(x: f64, z: f64) -> f64 {
    (1..1200)
        .map(|step| {
            let far = f64::from(step) * 2.0;
            f64::from(ridge(x + far, z)) - far * RISE
        })
        .fold(f64::NEG_INFINITY, f64::max)
}

fn harness(heightfield_shadows: bool) -> Harness {
    under([1.0, RISE as f32, 0.0], heightfield_shadows)
}

/// A renderer with the sun over `toward`.
fn under(toward: [f32; 3], heightfield_shadows: bool) -> Harness {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            heightfield_shadows,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    harness.apply(vec![
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [1.0, 0.0, 1.0, 1.0],
        }),
        directional(toward.map(|axis| -axis), true),
        RenderDiff::DefineMaterial {
            material: material("material/ground", [0.8, 0.8, 0.8, 1.0], None),
        },
    ]);
    harness
}

fn plain() -> Terrain {
    Terrain::rings(ridge, 32, &[(2.0, 200.0), (8.0, 1000.0), (32.0, 4000.0)])
}

fn above(x: f64, y: f64, z: f64) -> RendererCompositionCamera {
    let mut camera = camera([x, y, z], 0.0, -89.9);
    camera.projection = RendererCameraProjection::Perspective {
        fov_y_degrees: 60.0,
        near: 1.0,
        far: 20_000.0,
    };
    camera
}

/// Of the plain's pixels under a camera `height` over (`x`, `z`) looking
/// down: how many lie clear of the shadow's edge, and how many of those are
/// drawn otherwise than the ridge says, with the light and dark among them.
fn judge(frame: &[u8], [x, height, z]: [f64; 3], clear: f64) -> [usize; 4] {
    let mut counts = [0; 4];
    let half = height * 30f64.to_radians().tan();
    for row in 0..support::HEIGHT {
        for column in 0..WIDTH {
            let to = |at: u32, size: u32| (f64::from(at) + 0.5) / f64::from(size) * 2.0 - 1.0;
            let aspect = f64::from(WIDTH) / f64::from(support::HEIGHT);
            let at = [
                x + to(column, WIDTH) * half * aspect,
                z + to(row, support::HEIGHT) * half,
            ];
            // The plain alone: its height and light are the same everywhere.
            if ridge(at[0], at[1]) > 0.02 {
                continue;
            }
            let over = |dx: f64, dz: f64| shadow(at[0] + dx, at[1] + dz);
            let near = [
                over(0.0, 0.0),
                over(clear, 0.0),
                over(-clear, 0.0),
                over(0.0, clear),
                over(0.0, -clear),
            ];
            let dark = near.iter().all(|height| *height > clear * RISE);
            let light = near.iter().all(|height| *height < 0.0);
            if !(dark || light) {
                continue;
            }
            let lit = pixel(frame, WIDTH, column, row)[1] > 40;
            counts[0] += 1;
            counts[1] += usize::from(lit == dark);
            counts[2 + usize::from(dark)] += 1;
        }
    }
    counts
}

#[test]
fn a_ridge_shades_the_plain_as_far_as_the_sun_is_low() {
    let mut harness = harness(true);
    harness.apply(plain().settle([0.0, 0.0]));
    // Within the cascades' 100 m, over their end, and kilometres off.
    for (name, eye, clear) in [
        ("near", [0.0, 60.0, 0.0], 6.0),
        ("edge", [-40.0, 104.0, 560.0], 12.0),
        ("far", [300.0, 1500.0, 0.0], 40.0),
    ] {
        let frame = harness.render(&above(eye[0], eye[1], eye[2])).1;
        keep(&format!("ridge-{name}"), &frame);
        let [judged, wrong, light, dark] = judge(&frame, eye, clear);
        eprintln!("{name}: {wrong} of {judged} wrong, {light} light, {dark} dark");
        assert!(judged > 4000, "{name}: {judged}");
        assert!(wrong * 200 < judged, "{name}: {wrong} of {judged}");
        assert!(name == "near" || (light > 500 && dark > 500), "{name}");
    }
    let readout = harness.renderer.gpu_readout().terrain_shadows;
    eprintln!("{readout:?}");
    assert_eq!(readout.refusal, None);
    assert!(readout.reach > 3000.0 && readout.ground > 3000.0);
}

#[test]
fn without_the_setting_the_plain_is_lit() {
    let mut harness = harness(false);
    harness.apply(plain().settle([0.0, 0.0]));
    let eye = [300.0, 1500.0, 0.0];
    let frame = harness.render(&above(eye[0], eye[1], eye[2])).1;
    let [_, wrong, _, dark] = judge(&frame, eye, 40.0);
    assert_eq!(wrong, dark);
    let readout = harness.renderer.gpu_readout().terrain_shadows;
    assert_eq!((readout.levels, readout.drawn), (0, 0));
}

/// The maps follow the camera a map a frame, and end as they would drawn at
/// once. The camera looks down on the shadow's side.
#[test]
fn the_maps_follow_the_camera_to_what_a_fresh_renderer_draws() {
    let place = |x: f64| ([x, 540.0], above(x, 300.0, 540.0));
    let mut walked = harness(true);
    let mut terrain = plain();
    for step in 0..40 {
        let (focus, camera) = place(f64::from(step) * 8.0);
        walked.apply(terrain.settle(focus));
        walked.render(&camera);
    }
    let drawn = walked.renderer.gpu_readout().terrain_shadows.drawn;
    let (focus, camera) = place(312.0);
    for _ in 0..12 {
        walked.render(&camera);
    }
    let settled = walked.renderer.gpu_readout().terrain_shadows;
    let frame = walked.render(&camera).1;
    keep("ridge-walked", &frame);
    // Standing still draws nothing more, and walking a map a frame at most.
    let after = walked.renderer.gpu_readout().terrain_shadows.drawn;
    assert_eq!(after, settled.drawn);
    assert!(drawn <= u64::from(settled.levels) + 40, "{drawn}");
    let mut fresh = harness(true);
    fresh.apply(plain().settle(focus));
    let expected = fresh.render(&camera).1;
    let dark = |frame: &[u8]| {
        frame
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[1] < 40)
            .count()
    };
    assert!(
        (5_000..50_000).contains(&dark(&expected)),
        "{}",
        dark(&expected)
    );
    let differing = differing_pixels(&frame, &expected);
    assert!(differing < 40, "{differing}");
}

/// How the picture's shadows compare with the ground's as the picker knows
/// it: drawn, morph included, and followed to the sun from each pixel.
#[derive(Debug, Default)]
struct Verdict {
    light: usize,
    dark: usize,
    /// Lit in the picture though the ground hides the sun.
    missed: usize,
    /// Drawn less than wholly lit though it is.
    dimmed: usize,
}

impl Verdict {
    fn judged(&self) -> usize {
        self.light + self.dark
    }

    fn wrong(&self) -> usize {
        self.dimmed + self.missed
    }
}

/// Judge every third pixel of `frame`, seen by `above(eye)`, that lies
/// farther than `clear` from a shadow's edge. `open` is the same picture
/// without the ground's shadows.
fn against_the_ground(
    terrain: &Terrain,
    toward: [f32; 3],
    frame: &[u8],
    open: &[u8],
    eye: [f64; 3],
    clear: f32,
) -> Verdict {
    let half = 30f64.to_radians().tan();
    let aspect = f64::from(WIDTH) / f64::from(support::HEIGHT);
    let (sin, cos) = 89.9f64.to_radians().sin_cos();
    let shaded = |[x, y, z]: [f32; 3]| terrain.pick([x, y + 0.05, z], toward).is_some();
    let ground = |x: f32, z: f32| terrain.pick([x, 5000.0, z], [0.0, -1.0, 0.0]);
    let mut verdict = Verdict::default();
    for row in (1..support::HEIGHT).step_by(3) {
        for column in (1..WIDTH).step_by(3) {
            let to = |at: u32, size: u32| (f64::from(at) + 0.5) / f64::from(size) * 2.0 - 1.0;
            let (right, down) = (
                to(column, WIDTH) * half * aspect,
                to(row, support::HEIGHT) * half,
            );
            let look = [right, -sin - down * cos, -cos + down * sin];
            let [lit, drawn] =
                [open, frame].map(|picture| u32::from(pixel(picture, WIDTH, column, row)[1]));
            // Turned from the sun, it says nothing of a shadow.
            if lit < 24 {
                continue;
            }
            let Some(far) = terrain.pick(eye.map(|at| at as f32), look.map(|at| at as f32)) else {
                continue;
            };
            let at: [f32; 3] = std::array::from_fn(|axis| (eye[axis] + look[axis] * far) as f32);
            let dark = shaded(at);
            let edge = [[clear, 0.0], [-clear, 0.0], [0.0, clear], [0.0, -clear]]
                .iter()
                .any(|by| {
                    let (x, z) = (at[0] + by[0], at[2] + by[1]);
                    ground(x, z).is_none_or(|down| shaded([x, 5000.0 - down as f32, z]) != dark)
                });
            if edge {
                continue;
            }
            verdict.dimmed += usize::from(!dark && drawn * 20 < lit * 19);
            verdict.light += usize::from(!dark);
            verdict.dark += usize::from(dark);
            verdict.missed += usize::from(dark && 2 * drawn >= lit);
        }
    }
    verdict
}

/// A crest 20 high, a cell to either side of x = 976 and so between the
/// vertices of the ring beyond, whose ground there is flat.
fn melting(x: f64, _z: f64) -> f32 {
    20.0 * (1.0 - ((x - 976.0) / 8.0).abs()).max(0.0) as f32
}

/// The crest sinks into the coarser ring as the focus goes, and its shadow
/// with it: a tenth of it is left where nine tenths of the morph are done.
#[test]
fn a_crest_shades_as_high_as_its_morph_leaves_it() {
    let toward = [1.0, RISE as f32, 0.0];
    let eye = [850.0, 260.0, 0.0];
    let camera = above(eye[0], eye[1], eye[2]);
    let mut terrain = Terrain::rings(melting, 32, &[(2.0, 200.0), (8.0, 1000.0), (32.0, 4000.0)]);
    let (mut shading, mut open) = (under(toward, true), under(toward, false));
    let mut darkest = 0;
    let mut wrong = Vec::new();
    for step in 0..24 {
        // From all of the crest to none.
        let focus = 520.0 - f64::from(step) * 25.0;
        let ops = terrain.settle([focus, 0.0]);
        shading.apply(ops.clone());
        open.apply(ops);
        let mut frame = shading.render(&camera).1;
        for _ in 0..7 {
            frame = shading.render(&camera).1;
        }
        keep(&format!("melting-{step:02}"), &frame);
        let open = open.render(&camera).1;
        let verdict = against_the_ground(&terrain, toward, &frame, &open, eye, 6.0);
        eprintln!("focus {focus}: {verdict:?}");
        assert!(verdict.judged() > 4000, "{verdict:?}");
        darkest = darkest.max(verdict.dark);
        if verdict.wrong() * 200 > verdict.judged() {
            wrong.push((focus, verdict));
        }
    }
    assert!(darkest > 1000, "{darkest}");
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A fence of a crest, one cell to either side of its line, 1200 off.
fn fence(x: f64, _z: f64) -> f32 {
    60.0 * (1.0 - ((x - 1200.0) / 4.0).abs()).max(0.0) as f32
}

/// The maps' texels are 8 across there, and the fence stands between their
/// middles.
#[test]
fn a_crest_between_a_maps_texels_shades() {
    let eye = [0.0, 400.0, 0.0];
    let camera = above(eye[0], eye[1], eye[2]);
    let mut terrain = Terrain::rings(fence, 32, &[(4.0, 1400.0)]);
    let ops = terrain.settle([0.0, 0.0]);
    for toward in [[1.0, 0.05, 0.0], [1.0, 0.05, 0.3]] {
        let (mut shading, mut open) = (under(toward, true), under(toward, false));
        shading.apply(ops.clone());
        open.apply(ops.clone());
        let frame = shading.render(&camera).1;
        keep(&format!("fence-{}", toward[2]), &frame);
        let open = open.render(&camera).1;
        let verdict = against_the_ground(&terrain, toward, &frame, &open, eye, 12.0);
        eprintln!("{toward:?}: {verdict:?}");
        assert!(verdict.light > 1000 && verdict.dark > 1000, "{verdict:?}");
        assert!(verdict.wrong() * 200 < verdict.judged(), "{verdict:?}");
    }
}

/// Hills over hills, some between the vertices of the farther rings.
fn hills(x: f64, z: f64) -> f32 {
    let wave = |x: f64, z: f64, long: f64| {
        (x / long * std::f64::consts::TAU).sin() * (z / long * std::f64::consts::TAU + 0.7).cos()
    };
    (90.0 * wave(x + 0.4 * z, z - 0.3 * x, 1900.0)
        + 24.0 * wave(x - 0.7 * z, z + 0.5 * x, 430.0)
        + 7.0 * wave(x + 0.2 * z, z - 0.9 * x, 110.0)) as f32
}

/// Whatever way the sun stands, and wherever the camera, so each map's edge
/// falls anywhere on the hills.
#[test]
fn hills_shade_each_other_as_they_are_drawn() {
    let rings = [(2.0, 200.0), (8.0, 1000.0), (32.0, 4000.0)];
    let mut total = Verdict::default();
    let suns = [[1.0, 0.12, 0.0], [-0.6, 0.12, 0.8], [0.3, 0.15, -1.0]];
    for (index, toward) in suns.into_iter().enumerate() {
        let (mut shading, mut open) = (under(toward, true), under(toward, false));
        let place = [index as f64 * 230.0 - 200.0, index as f64 * -170.0];
        let mut terrain = Terrain::rings(hills, 32, &rings);
        let ops = terrain.settle(place);
        shading.apply(ops.clone());
        open.apply(ops);
        for (height, clear) in [(400.0, 8.0), (1100.0, 20.0)] {
            let eye = [place[0], height, place[1]];
            let camera = above(eye[0], eye[1], eye[2]);
            let mut frame = shading.render(&camera).1;
            for _ in 0..8 {
                frame = shading.render(&camera).1;
            }
            keep(&format!("hills-{index}-{height}"), &frame);
            let open = open.render(&camera).1;
            let verdict = against_the_ground(&terrain, toward, &frame, &open, eye, clear);
            eprintln!("{toward:?} from {height}: {verdict:?}");
            total.light += verdict.light;
            total.dark += verdict.dark;
            total.dimmed += verdict.dimmed;
            total.missed += verdict.missed;
        }
    }
    eprintln!("{total:?}");
    assert!(total.light > 2000 && total.dark > 2000, "{total:?}");
    assert!(total.wrong() * 100 < total.judged(), "{total:?}");
}

/// What grows on the ground casts into the cascades, never into its maps.
#[test]
fn planting_draws_no_map_again() {
    let mut harness = harness(true);
    harness.apply(plain().settle([0.0, 0.0]));
    harness.apply(coloured_mesh("post", cube(), [0.9, 0.9, 0.9, 1.0]));
    let camera = above(0.0, 60.0, 0.0);
    harness.render(&camera);
    let drawn = |harness: &Harness| harness.renderer.gpu_readout().terrain_shadows.drawn;
    let before = drawn(&harness);
    assert!(before > 0);
    for step in 0..3u8 {
        harness.apply(vec![RenderDiff::CreateScatterPatch {
            handle: RenderHandle::new(50 + u64::from(step)),
            parent: None,
            patch: ScatterPatchDescriptor {
                asset: "mesh/post".to_owned(),
                material_overrides: Vec::new(),
                instances: vec![ScatterInstance {
                    translation: [f32::from(step) * 4.0, 0.5, 0.0],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    scale: 1.0,
                    tint: [1.0; 3],
                    rank: 0.5,
                }],
                fade: ScatterFade::default(),
                shadow_casting: ShadowCasting::Cast,
                lods: Vec::new(),
                lod_band: 0.0,
                lod_size_band: 0.0,
                casters: Vec::new(),
                thinning: Default::default(),
            },
        }]);
        harness.render(&camera);
    }
    assert_eq!(drawn(&harness), before);
}
