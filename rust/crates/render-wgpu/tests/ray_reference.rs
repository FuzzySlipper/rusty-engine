//! The offline reference (`ray_reference.rs`) against cases whose light is
//! known without it: a point light and the sun over a matt floor, a square
//! lamp by Lambert's formula for a polygon, the same behind a straight edge,
//! white furnaces, a glowing closed box, and the material's lobes by
//! numerical integration in double precision; and, for what the world pass
//! draws other than as opaque parts, that pass itself. Then its own claims: batches
//! that share no sample agree within the error it reports, and that error
//! falls as the root of the samples.

mod support;
mod terrain;

use std::f64::consts::PI;

use render_host_contracts::{RendererCameraProjection, RendererCompositionCamera};
use render_model::*;
use render_wgpu::{
    Gpu, ReferenceLight, ReferenceLobes, ReferencePart, ReferenceRequest, RendererOptions,
};
use support::*;

const WIDTH: u32 = 160;
const HEIGHT: u32 = 90;

type V = [f64; 3];
type V32 = [f32; 3];

fn add(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] + b[i])
}
fn sub(a: V, b: V) -> V {
    std::array::from_fn(|i| a[i] - b[i])
}
fn scale(a: V, s: f64) -> V {
    a.map(|v| v * s)
}
fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V, b: V) -> V {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn unit(a: V) -> V {
    scale(a, 1.0 / dot(a, a).sqrt())
}

fn request(lobes: ReferenceLobes, surfaces: u32) -> ReferenceRequest {
    ReferenceRequest {
        width: WIDTH,
        height: HEIGHT,
        samples: 16,
        batches: 16,
        seed: 7,
        surfaces,
        lobes,
    }
}

/// The reference of `scene` from `view`; `None` on a device without rays.
fn reference(
    gpu: &Gpu,
    scene: Vec<RenderDiff>,
    view: &RendererCompositionCamera,
    request: ReferenceRequest,
) -> Option<ReferenceLight> {
    let mut harness = tracing(gpu)?;
    harness.apply(scene);
    Some(reference_of(&mut harness, view, request))
}

/// A harness that makes references; `None` on a device without rays.
fn tracing(gpu: &Gpu) -> Option<Harness> {
    let harness = Harness::on(
        gpu.clone(),
        RendererOptions {
            default_world_lights: false,
            ..RendererOptions::default()
        },
    );
    if let Some((_, refused)) = harness.renderer.ray_reference_refusal() {
        eprintln!("no reference here: {refused}");
        return None;
    }
    Some(harness)
}

/// The reference of what `harness` holds from `view`.
fn reference_of(
    harness: &mut Harness,
    view: &RendererCompositionCamera,
    request: ReferenceRequest,
) -> ReferenceLight {
    harness
        .renderer
        .set_view_composition(&composition_of(view.clone()), 0.0);
    let light = harness
        .renderer
        .render_reference(request, 0.0, |_| {})
        .expect("the reference renders");
    assert!(
        light.dropped().iter().all(|share| *share == 0.0),
        "samples were not numbers"
    );
    light
}

/// The direction of the ray through a place of the picture, in pixels.
fn ray(view: &RendererCompositionCamera, x: f64, y: f64) -> V {
    let RendererCameraProjection::Perspective { fov_y_degrees, .. } = view.projection else {
        unreachable!()
    };
    let up = (fov_y_degrees.to_radians() * 0.5).tan();
    let right = up * f64::from(WIDTH) / f64::from(HEIGHT);
    let local = [
        (2.0 * x / f64::from(WIDTH) - 1.0) * right,
        (1.0 - 2.0 * y / f64::from(HEIGHT)) * up,
        -1.0,
    ];
    let (sin_pitch, cos_pitch) = view.pose.pitch_degrees.to_radians().sin_cos();
    let (sin_yaw, cos_yaw) = view.pose.yaw_degrees.to_radians().sin_cos();
    let pitched = [
        local[0],
        local[1] * cos_pitch - local[2] * sin_pitch,
        local[1] * sin_pitch + local[2] * cos_pitch,
    ];
    unit([
        pitched[0] * cos_yaw - pitched[2] * sin_yaw,
        pitched[1],
        pitched[0] * sin_yaw + pitched[2] * cos_yaw,
    ])
}

/// What a pixel looking at the floor (y = 0) should hold: the mean of
/// `radiance` over a grid of places in it, given the point and the direction
/// back to the camera.
fn on_floor(
    view: &RendererCompositionCamera,
    (x, y): (u32, u32),
    grid: u32,
    radiance: &dyn Fn(V, V) -> f64,
) -> f64 {
    let mut sum = 0.0;
    for step in 0..grid * grid {
        let at = |cell: u32| (f64::from(cell) + 0.5) / f64::from(grid);
        let direction = ray(
            view,
            f64::from(x) + at(step % grid),
            f64::from(y) + at(step / grid),
        );
        let eye = view.pose.position;
        let point = add(eye, scale(direction, -eye[1] / direction[1]));
        sum += radiance(point, scale(direction, -1.0));
    }
    sum / f64::from(grid * grid)
}

/// How the light compares with what it should be over the pixels `step`
/// apart: the whole picture's relative bias, and the root mean square of the
/// error over the error it reports, about 1 when that is honest.
#[derive(Debug)]
struct Agreement {
    bias: f64,
    sigmas: f64,
}

fn agreement(
    light: &ReferenceLight,
    channel: usize,
    step: u32,
    expected: &dyn Fn(u32, u32) -> f64,
) -> Agreement {
    let total = light.light(ReferencePart::Total);
    let (mut got, mut wanted, mut sigmas, mut count) = (0.0, 0.0, 0.0, 0.0);
    for y in (step / 2..HEIGHT).step_by(step as usize) {
        for x in (step / 2..WIDTH).step_by(step as usize) {
            let pixel = (y * WIDTH + x) as usize;
            let value = f64::from(total[pixel][channel]);
            let expected = expected(x, y);
            // The pixel's own rounding, below which its spread says nothing.
            let error = f64::from(light.total_error[pixel][channel]).max(3e-4 * expected);
            got += value;
            wanted += expected;
            sigmas += ((value - expected) / error).powi(2);
            count += 1.0;
        }
    }
    Agreement {
        bias: got / wanted - 1.0,
        sigmas: (sigmas / count).sqrt(),
    }
}

fn surface(id: &str, color: f32, roughness: f32, metalness: f32) -> RenderDiff {
    RenderDiff::DefineMaterial {
        material: RenderMaterialDescriptor {
            roughness,
            metalness,
            ..material(id, [color, color, color, 1.0], None)
        },
    }
}

fn glowing(id: &str, color: f32, emission: [f32; 3]) -> RenderDiff {
    RenderDiff::DefineMaterial {
        material: RenderMaterialDescriptor {
            emission_color: emission,
            emission_intensity: 1.0,
            ..material(id, [color, color, color, 1.0], None)
        },
    }
}

fn still(handle: u64, asset: &str) -> RenderDiff {
    instance(handle, None, asset, transform([0.0; 3], 0.0, [1.0; 3]))
}

/// A floor of `material` at y = 0.
fn ground(material: &str) -> Vec<RenderDiff> {
    vec![
        static_mesh("mesh/ground", floor(200.0), material),
        still(1, "mesh/ground"),
    ]
}

fn light(handle: u64, light: LightDescriptor) -> RenderDiff {
    RenderDiff::CreateLight {
        handle: RenderHandle::new(handle),
        parent: None,
        light,
    }
}

/// Light of radiance 1 from everywhere, met by rays alone.
fn even_light() -> RenderDiff {
    light(
        90,
        LightDescriptor::Ambient {
            color: [1.0; 3],
            intensity: std::f32::consts::PI,
            enabled: true,
            shadow_intent: LightShadowIntent::Disabled,
            shadow: Default::default(),
            range: None,
        },
    )
}

/// The same as the sky's light, which paths sample too.
fn even_sky() -> Vec<RenderDiff> {
    vec![
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor { color: [1.0; 4] }),
        RenderDiff::Environment(EnvironmentOp::SetSkyLight {
            sky_light: Some(SkyLightDescriptor { intensity: 1.0 }),
        }),
    ]
}

const FLOOR_ALBEDO: f32 = 0.6;

#[test]
fn a_lamp_and_the_sun_light_a_matt_floor_as_lambert_says() {
    let (_turn, gpu) = ray_gpu();
    let view = camera([0.0, 1.5, 0.0], 25.0, -50.0);
    let lamp = [0.4f32, 2.0, -3.0];
    let point = |shadow_intent| LightDescriptor::Point {
        color: [1.0; 3],
        intensity: 12.0,
        enabled: true,
        position: lamp,
        range: None,
        decay: 2.0,
        shadow_intent,
        shadow: Default::default(),
    };
    let sun = [-1.0f32, -2.0, 0.5];
    let mut scene = ground("material/floor");
    scene.insert(0, surface("material/floor", FLOOR_ALBEDO, 0.9, 0.0));
    scene.push(light(90, point(LightShadowIntent::Requested)));
    scene.push(directional(sun, true));
    let Some(lit) = reference(&gpu, scene, &view, request(ReferenceLobes::Diffuse, 1)) else {
        return;
    };
    let sun_light = match directional(sun, true) {
        RenderDiff::CreateLight {
            light: LightDescriptor::Directional {
                color, intensity, ..
            },
            ..
        } => f64::from(color[0] * intensity),
        _ => unreachable!(),
    };
    let toward_sun = unit(sun.map(|v| -f64::from(v)));
    let radiance = |point: V, _: V| {
        let to_lamp = sub(lamp.map(f64::from), point);
        let squared = dot(to_lamp, to_lamp);
        let lamp = 12.0 * to_lamp[1] / squared.sqrt() / squared;
        f64::from(FLOOR_ALBEDO) / PI * (lamp + sun_light * toward_sun[1])
    };
    let found = agreement(&lit, 0, 1, &|x, y| on_floor(&view, (x, y), 2, &radiance));
    println!("lamp and sun: {found:?}");
    // Two rows, one picked a sample: noise, but no bias.
    assert!(found.bias.abs() < 2e-3 && found.sigmas < 1.3, "{found:?}");
}

/// The light a polygon of radiance 1 gives a point of the floor (Lambert).
fn polygon_light(point: V, corners: &[V]) -> f64 {
    let toward: Vec<V> = corners.iter().map(|c| unit(sub(*c, point))).collect();
    let sum: f64 = (0..toward.len())
        .map(|at| {
            let (a, b) = (toward[at], toward[(at + 1) % toward.len()]);
            let turn = cross(a, b);
            let size = dot(turn, turn).sqrt();
            size.atan2(dot(a, b)) * turn[1] / size
        })
        .sum();
    (0.5 * sum).abs()
}

const LAMP: [f32; 3] = [4.0, 2.0, 1.0];
const LAMP_HEIGHT: f64 = 2.0;
/// The lamp: x from -1 to 1, z from -3 to -1.
fn lamp_corners(most_x: f64) -> Vec<V> {
    let x = most_x.min(1.0);
    vec![
        [-1.0, LAMP_HEIGHT, -3.0],
        [x, LAMP_HEIGHT, -3.0],
        [x, LAMP_HEIGHT, -1.0],
        [-1.0, LAMP_HEIGHT, -1.0],
    ]
}

/// A floor of `material` under a square lamp, a mesh turned and scaled into
/// its place.
fn under_a_lamp(floor_material: RenderDiff) -> Vec<RenderDiff> {
    let mut scene = ground("material/floor");
    scene.insert(0, floor_material);
    scene.extend([
        glowing("material/lamp", 0.0, LAMP),
        static_mesh("mesh/lamp", floor(1.0), "material/lamp"),
        instance(
            2,
            None,
            "mesh/lamp",
            transform([0.0, LAMP_HEIGHT as f32, -2.0], 90.0, [2.0, 1.0, 2.0]),
        ),
    ]);
    scene
}

#[test]
fn a_square_lamp_lights_a_matt_floor_as_lamberts_formula_says() {
    let (_turn, gpu) = ray_gpu();
    let view = camera([0.0, 1.5, 0.0], 0.0, -50.0);
    let scene = under_a_lamp(surface("material/floor", FLOOR_ALBEDO, 0.9, 0.0));
    let Some(lit) = reference(&gpu, scene, &view, request(ReferenceLobes::Diffuse, 1)) else {
        return;
    };
    for (channel, lamp) in LAMP.into_iter().enumerate() {
        let radiance = |point: V, _: V| {
            f64::from(FLOOR_ALBEDO) / PI
                * f64::from(lamp)
                * polygon_light(point, &lamp_corners(1.0))
        };
        let found = agreement(&lit, channel, 1, &|x, y| {
            on_floor(&view, (x, y), 2, &radiance)
        });
        println!("square lamp, channel {channel}: {found:?}");
        assert!(found.bias.abs() < 2e-3 && found.sigmas < 1.3, "{found:?}");
    }
}

#[test]
fn a_straight_edge_shades_the_lamp_as_the_part_of_it_left_in_sight() {
    let (_turn, gpu) = ray_gpu();
    // Under a sheet at half the lamp's height that covers x above 0: a point
    // of the floor sees the lamp up to its own x mirrored.
    let view = camera([0.0, 0.9, 0.0], 0.0, -50.0);
    let mut scene = under_a_lamp(surface("material/floor", FLOOR_ALBEDO, 0.9, 0.0));
    let height = 0.5 * LAMP_HEIGHT as f32;
    scene.extend([
        surface("material/sheet", 0.5, 0.9, 0.0),
        static_mesh(
            "mesh/sheet",
            plain_payload(
                vec![
                    0.0, height, 50.0, 50.0, height, 50.0, 50.0, height, -50.0, 0.0, height, -50.0,
                ],
                [0.0, 1.0, 0.0].repeat(4),
                vec![0, 1, 2, 0, 2, 3],
            ),
            "material/sheet",
        ),
        still(3, "mesh/sheet"),
    ]);
    let Some(lit) = reference(&gpu, scene, &view, request(ReferenceLobes::Diffuse, 1)) else {
        return;
    };
    let radiance = |point: V, _: V| {
        if point[0] >= 1.0 {
            return 0.0;
        }
        f64::from(FLOOR_ALBEDO) / PI
            * f64::from(LAMP[0])
            * polygon_light(point, &lamp_corners(-point[0]))
    };
    let expected = |x, y| on_floor(&view, (x, y), 4, &radiance);
    let total = lit.light(ReferencePart::Total);
    // Dark where none of it is in sight, the formula's light elsewhere.
    let (mut dark, mut bias, mut wanted, mut sigmas, mut lit_pixels) = (0, 0.0, 0.0, 0.0, 0.0);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let pixel = (y * WIDTH + x) as usize;
            let (value, expected) = (f64::from(total[pixel][0]), expected(x, y));
            if expected == 0.0 {
                assert_eq!(value, 0.0, "light at {x},{y} in the sheet's shadow");
                dark += 1;
                continue;
            }
            let error = f64::from(lit.total_error[pixel][0]);
            bias += value - expected;
            wanted += expected;
            if error > 0.0 && expected > 1e-3 {
                sigmas += ((value - expected) / error).powi(2);
                lit_pixels += 1.0;
            }
        }
    }
    let sigmas = f64::sqrt(sigmas / lit_pixels);
    println!(
        "straight edge: {dark} dark pixels, bias {:.5}, sigmas {sigmas:.3}",
        bias / wanted
    );
    assert!(dark > 100 && lit_pixels > 1000.0);
    assert!((bias / wanted).abs() < 3e-3 && sigmas < 1.4);
}

/// A ball of `rings` flat facets, or with the normals of a round one.
fn ball(rings: u32, round: bool) -> MeshPayloadDescriptor {
    ball_at(0.0, rings, round)
}

/// The same around `[x, 0, 0]`.
fn ball_at(x: f32, rings: u32, round: bool) -> MeshPayloadDescriptor {
    let around = 2 * rings;
    let at = |ring: u32, step: u32| -> [f32; 3] {
        let (sin_r, cos_r) = (PI * f64::from(ring) / f64::from(rings)).sin_cos();
        let (sin_s, cos_s) = (2.0 * PI * f64::from(step) / f64::from(around)).sin_cos();
        [sin_r * cos_s, cos_r, -sin_r * sin_s].map(|v| v as f32)
    };
    let (mut positions, mut normals) = (Vec::new(), Vec::new());
    for ring in 0..rings {
        for step in 0..around {
            let quad = [
                at(ring, step),
                at(ring + 1, step),
                at(ring + 1, step + 1),
                at(ring, step + 1),
            ];
            for corners in [[0, 1, 2], [0, 2, 3]] {
                let corners = corners.map(|corner: usize| quad[corner]);
                let [a, b, c] = corners.map(|corner| corner.map(f64::from));
                let facet = cross(sub(b, a), sub(c, a));
                if dot(facet, facet) < 1e-18 {
                    continue;
                }
                for corner in corners {
                    positions.extend([corner[0] + x, corner[1], corner[2]]);
                    normals.extend(if round {
                        corner
                    } else {
                        unit(facet).map(|v| v as f32)
                    });
                }
            }
        }
    }
    let count = (positions.len() / 3) as u32;
    plain_payload(positions, normals, (0..count).collect())
}

/// The mean of the pixels wholly covered, its error and the farthest pixel.
fn covered_mean(light: &ReferenceLight) -> (f64, f64, f64) {
    let total = light.light(ReferencePart::Total);
    let (mut sum, mut error, mut farthest, mut count) = (0.0, 0.0, 0.0f64, 0.0);
    for (pixel, covered) in light.coverage().iter().enumerate() {
        if *covered < 1.0 {
            continue;
        }
        let value = f64::from(total[pixel][1]);
        sum += value;
        error += f64::from(light.total_error[pixel][1]).powi(2);
        farthest = farthest.max((value - 1.0).abs());
        count += 1.0;
    }
    assert!(count > 100.0, "{count} pixels");
    (sum / count, f64::sqrt(error) / count, farthest)
}

#[test]
fn a_white_matt_surface_vanishes_in_even_light() {
    let (_turn, gpu) = ray_gpu();
    let view = camera([0.0, 0.0, 3.0], 0.0, 0.0);
    let ball_scene = |round, lit: Vec<RenderDiff>| {
        let mut scene = vec![
            surface("material/white", 1.0, 0.9, 0.0),
            static_mesh("mesh/ball", ball(24, round), "material/white"),
            still(1, "mesh/ball"),
        ];
        scene.extend(lit);
        scene
    };
    let matt = request(ReferenceLobes::Diffuse, 64);
    let Some(rays) = reference(&gpu, ball_scene(false, vec![even_light()]), &view, matt) else {
        return;
    };
    // A lone convex shape: every ray leaves with all it carries, but the few
    // that start on one facet with the normal of the next.
    let (mean, _, farthest) = covered_mean(&rays);
    println!("white ball, light met by rays: {mean:.6}, farthest {farthest:.2e}");
    assert!(
        (mean - 1.0).abs() < 1e-4 && farthest < 1e-2,
        "{mean} {farthest}"
    );
    let sampled = reference(&gpu, ball_scene(false, even_sky()), &view, matt).unwrap();
    let (mean, error, _) = covered_mean(&sampled);
    println!("white ball, the sky sampled: {mean:.6} +- {error:.6}");
    assert!((mean - 1.0).abs() < (4.0 * error).max(5e-4));
    // Normals that are not the facets' own lose what they point below them:
    // a loss of the shading normals, not of the paths.
    let round = reference(&gpu, ball_scene(true, vec![even_light()]), &view, matt).unwrap();
    let (mean, error, _) = covered_mean(&round);
    println!("white ball with round normals on 24 rings: {mean:.6} +- {error:.6}");
    assert!((0.97..=1.001).contains(&mean));

    // A white room open to the camera's side: its light leaves after any
    // number of surfaces, and all of it does.
    let mut room = vec![surface("material/white", 1.0, 0.9, 0.0)];
    room.extend(inside_out("material/white", true));
    room.extend(even_sky());
    let inside = camera([0.0, 0.0, 0.9], 0.0, 0.0);
    let open = reference(&gpu, room, &inside, matt).unwrap();
    let (mean, error, _) = covered_mean(&open);
    println!("open white room: {mean:.6} +- {error:.6}");
    assert!((mean - 1.0).abs() < (4.0 * error).max(2e-3));
}

/// The inside of a box 2 m wide, `open` at +z.
fn inside_out(material: &str, open: bool) -> Vec<RenderDiff> {
    let faces: [([f32; 3], [f32; 3], [f32; 3]); 6] = [
        ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
        ([-1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]),
        ([0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
        ([0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, -1.0]),
        ([0.0, 0.0, -1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        ([0.0, 0.0, 1.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ];
    let (mut positions, mut normals, mut indices) = (Vec::new(), Vec::new(), Vec::new());
    for (side, u, v) in faces.into_iter().take(if open { 5 } else { 6 }) {
        let base = (positions.len() / 3) as u32;
        for (su, sv) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            positions.extend((0..3).map(|axis| side[axis] + su * u[axis] + sv * v[axis]));
            normals.extend(side.map(|axis| -axis));
        }
        indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    vec![
        static_mesh(
            "mesh/room",
            plain_payload(positions, normals, indices),
            material,
        ),
        still(1, "mesh/room"),
    ]
}

#[test]
fn a_closed_glowing_box_holds_the_sum_of_its_bounces() {
    let (_turn, gpu) = ray_gpu();
    // Every wall gives off 1 and sends on half of what falls on it: 2.
    let mut scene = vec![glowing("material/glow", 0.5, [1.0, 0.5, 0.25])];
    scene.extend(inside_out("material/glow", false));
    let view = camera([0.1, 0.2, 0.3], 30.0, -20.0);
    let Some(light) = reference(&gpu, scene, &view, request(ReferenceLobes::Diffuse, 64)) else {
        return;
    };
    for (channel, expected) in [2.0, 1.0, 0.5].into_iter().enumerate() {
        let found = agreement(&light, channel, 1, &|_, _| expected);
        println!("glowing box, channel {channel}: {found:?}");
        assert!(found.bias.abs() < 2e-3 && found.sigmas < 1.3, "{found:?}");
    }
}

/// The production lobes (`rusty::lighting` `brdf_ggx` and the diffuse term),
/// written again in double precision for a grey of `base`.
fn reflectance(
    l: V,
    v: V,
    n: V,
    roughness: f64,
    base: f64,
    metalness: f64,
    lobes: ReferenceLobes,
) -> f64 {
    let (nl, nv) = (dot(n, l), dot(n, v));
    if nl <= 0.0 || nv <= 0.0 {
        return 0.0;
    }
    let mut sum = 0.0;
    if lobes != ReferenceLobes::Specular {
        sum += base * (1.0 - metalness) / PI;
    }
    if lobes != ReferenceLobes::Diffuse {
        let half = unit(add(l, v));
        let (nh, vh) = (dot(n, half), dot(v, half));
        let a2 = roughness.powi(4);
        let f0 = 0.04 * (1.0 - metalness) + base * metalness;
        let graze = f64::exp2((-5.55473 * vh - 6.98316) * vh);
        let fresnel = f0 + (1.0 - f0) * graze;
        let distribution = a2 / (PI * (nh * nh * (a2 - 1.0) + 1.0).powi(2));
        let visibility = 0.5
            / (nl * (a2 + (1.0 - a2) * nv * nv).sqrt() + nv * (a2 + (1.0 - a2) * nl * nl).sqrt());
        sum += fresnel * distribution * visibility;
    }
    sum
}

/// The share of even light a surface sends to a view at `cosine`: over the
/// half vectors, spaced as the distribution puts them.
fn directional_albedo(
    cosine: f64,
    roughness: f64,
    base: f64,
    metalness: f64,
    lobes: ReferenceLobes,
) -> f64 {
    let n = [0.0, 0.0, 1.0];
    let v = [(1.0 - cosine * cosine).sqrt(), 0.0, cosine];
    let diffuse = if lobes == ReferenceLobes::Specular {
        0.0
    } else {
        base * (1.0 - metalness)
    };
    if lobes == ReferenceLobes::Diffuse {
        return diffuse;
    }
    let a2 = roughness.powi(4);
    let (steps, turns) = (800, 400);
    let mut sum = 0.0;
    for step in 0..steps {
        let u = (f64::from(step) + 0.5) / f64::from(steps);
        let cos = 1.0 / (1.0 + a2 * u / (1.0 - u)).sqrt();
        let sin = (1.0 - cos * cos).sqrt();
        let distribution = a2 / (PI * (cos * cos * (a2 - 1.0) + 1.0).powi(2));
        for turn in 0..turns {
            let angle = PI * (f64::from(turn) + 0.5) / f64::from(turns);
            let half = [sin * angle.cos(), sin * angle.sin(), cos];
            let vh = dot(v, half);
            let l = sub(scale(half, 2.0 * vh), v);
            if vh > 0.0 && l[2] > 0.0 {
                sum += reflectance(
                    l,
                    v,
                    n,
                    roughness,
                    base,
                    metalness,
                    ReferenceLobes::Specular,
                ) * l[2]
                    * 4.0
                    * vh
                    / (distribution * cos);
            }
        }
    }
    diffuse + sum / f64::from(steps * turns)
}

/// The same over evenly spaced directions of the light.
fn directional_albedo_by_light(cosine: f64, roughness: f64, base: f64, metalness: f64) -> f64 {
    let n = [0.0, 0.0, 1.0];
    let v = [(1.0 - cosine * cosine).sqrt(), 0.0, cosine];
    let (steps, turns) = (600, 600);
    let mut sum = 0.0;
    for step in 0..steps {
        let cos = (f64::from(step) + 0.5) / f64::from(steps);
        let sin = (1.0 - cos * cos).sqrt();
        for turn in 0..turns {
            let angle = PI * (f64::from(turn) + 0.5) / f64::from(turns);
            let l = [sin * angle.cos(), sin * angle.sin(), cos];
            sum += reflectance(
                l,
                v,
                n,
                roughness,
                base,
                metalness,
                ReferenceLobes::Material,
            ) * cos;
        }
    }
    sum * 2.0 * PI / f64::from(steps * turns)
}

/// `rusty::lighting` `environment_brdf`: the live estimator's reflectance of
/// even light.
fn split_sum(f0: f64, roughness: f64, cosine: f64) -> f64 {
    let r = [
        1.0 - roughness,
        0.0425 - 0.0275 * roughness,
        1.04 - 0.572 * roughness,
        0.022 * roughness - 0.04,
    ];
    let a = (r[0] * r[0]).min(f64::exp2(-9.28 * cosine)) * r[0] + r[1];
    f0 * (-1.04 * a + r[2]) + 1.04 * a + r[3]
}

#[test]
fn the_materials_lobes_send_on_what_their_integral_says() {
    let (_turn, gpu) = ray_gpu();
    println!("roughness metal angle | integral by-light | paths +- error | split sum");
    for (roughness, metalness) in [
        (0.9f32, 1.0f32),
        (0.9, 0.0),
        (0.5, 1.0),
        (0.5, 0.0),
        (0.2, 1.0),
        (0.0525, 1.0),
    ] {
        for angle in [0.0f64, 45.0, 75.0] {
            // Far off through a narrow lens: one angle over the picture.
            let (sin, cos) = angle.to_radians().sin_cos();
            let mut view = camera([0.0, 20.0 * cos, 20.0 * sin], 0.0, angle - 90.0);
            view.projection = RendererCameraProjection::Perspective {
                fov_y_degrees: 0.5,
                near: 0.1,
                far: 100.0,
            };
            let mut scene = ground("material/lobe");
            scene.insert(0, surface("material/lobe", 1.0, roughness, metalness));
            scene.extend(even_sky());
            let Some(light) = reference(&gpu, scene, &view, request(ReferenceLobes::Material, 1))
            else {
                return;
            };
            let (mean, error, _) = covered_mean(&light);
            let (roughness, metalness) = (f64::from(roughness), f64::from(metalness));
            let integral =
                directional_albedo(cos, roughness, 1.0, metalness, ReferenceLobes::Material);
            let by_light = directional_albedo_by_light(cos, roughness, 1.0, metalness);
            let f0 = 0.04 + 0.96 * metalness;
            let live = 1.0 - metalness + split_sum(f0, roughness, cos);
            println!(
                "{roughness:.4} {metalness} {angle:>2} | {integral:.5} {by_light:.5} | {mean:.5} +- {error:.5} | {live:.5}"
            );
            if roughness >= 0.5 {
                assert!((integral - by_light).abs() < 1e-3);
            }
            assert!(
                (mean - integral).abs() < (4.0 * error).max(2e-3 * integral),
                "roughness {roughness}, metalness {metalness} at {angle} degrees"
            );
        }
    }
}

#[test]
fn a_glossy_floor_shows_the_lamp_as_the_integral_over_it_says() {
    let (_turn, gpu) = ray_gpu();
    let view = camera([0.0, 1.5, 1.0], 0.0, -50.0);
    for (roughness, metalness) in [(0.25f32, 1.0f32), (0.6, 0.0)] {
        let scene = under_a_lamp(surface(
            "material/floor",
            FLOOR_ALBEDO,
            roughness,
            metalness,
        ));
        let Some(lit) = reference(&gpu, scene, &view, request(ReferenceLobes::Material, 1)) else {
            return;
        };
        let radiance = |point: V, toward: V| {
            const CELLS: u32 = 48;
            let cell = 2.0 / f64::from(CELLS);
            let mut sum = 0.0;
            for at in 0..CELLS * CELLS {
                let x = -1.0 + (f64::from(at % CELLS) + 0.5) * cell;
                let z = -3.0 + (f64::from(at / CELLS) + 0.5) * cell;
                let ray = sub([x, LAMP_HEIGHT, z], point);
                let squared = dot(ray, ray);
                let l = unit(ray);
                sum += reflectance(
                    l,
                    toward,
                    [0.0, 1.0, 0.0],
                    f64::from(roughness),
                    f64::from(FLOOR_ALBEDO),
                    f64::from(metalness),
                    ReferenceLobes::Material,
                ) * l[1]
                    * l[1]
                    / squared;
            }
            sum * cell * cell * f64::from(LAMP[0])
        };
        let found = agreement(&lit, 0, 9, &|x, y| on_floor(&view, (x, y), 2, &radiance));
        println!("glossy floor, roughness {roughness}, metalness {metalness}: {found:?}");
        assert!(found.bias.abs() < 1e-2 && found.sigmas < 1.5, "{found:?}");
    }
}

/// Straight light on panes that are unlit, cut out, blended and behind one
/// another, and on water that shows and bends what lies under it: nothing
/// bounces, so the reference is what the world pass draws.
#[test]
fn panes_and_water_take_direct_light_as_the_world_pass_lights_them() {
    let (_turn, gpu) = ray_gpu();
    let mut harness = Harness::on(
        gpu,
        RendererOptions {
            default_world_lights: false,
            settings: RendererSettingsDescriptor {
                screen_reflections: ScreenReflectionsQuality::Off,
                specular_antialiasing: false,
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        },
    );
    // Stripes a quarter open.
    let stripes: Vec<u8> = (0..64 * 64)
        .flat_map(|at| [200, 90, 60, if at % 16 < 4 { 0 } else { 255 }])
        .collect();
    let (stripes, _) = harness.resources.define_texture(
        "texture/stripes",
        64,
        64,
        &stripes,
        TextureFilter::Linear,
    );
    let pane = |id: &str, look: RenderMaterialDescriptor| RenderDiff::DefineMaterial {
        material: RenderMaterialDescriptor {
            id: id.to_owned(),
            ..look
        },
    };
    let mut scene = ground("material/floor");
    scene.extend([
        stripes,
        surface("material/floor", 0.5, 0.9, 0.0),
        pane(
            "material/unlit",
            RenderMaterialDescriptor {
                unlit: true,
                ..material("", [0.2, 0.7, 0.4, 1.0], None)
            },
        ),
        pane(
            "material/cut",
            RenderMaterialDescriptor {
                alpha_mode: MaterialAlphaModeDescriptor::Mask { cutoff: 0.5 },
                ..material("", [1.0; 4], Some("texture/stripes"))
            },
        ),
        pane(
            "material/glass",
            RenderMaterialDescriptor {
                alpha_mode: MaterialAlphaModeDescriptor::Blend,
                ..material("", [0.8, 0.3, 0.2, 0.4], None)
            },
        ),
        pane(
            "material/tint",
            RenderMaterialDescriptor {
                alpha_mode: MaterialAlphaModeDescriptor::Blend,
                emission_color: [0.1, 0.2, 0.9],
                emission_intensity: 1.0,
                ..material("", [0.1, 0.2, 0.9, 0.7], None)
            },
        ),
        pane(
            "material/water",
            RenderMaterialDescriptor {
                alpha_mode: MaterialAlphaModeDescriptor::Blend,
                water: Some(MaterialWaterDescriptor {
                    shallow_color: [0.1, 0.4, 0.4],
                    deep_color: [0.0, 0.05, 0.2],
                    depth_scale: 1.0,
                    shoreline_width: 0.0,
                    foam_threshold: 1.0,
                    foam_scroll: [0.0; 2],
                    normal_scroll_a: [0.0; 2],
                    normal_scroll_b: [0.0; 2],
                    wave_scale: 2.0,
                    foam_texture: None,
                    ripple_texture: None,
                    ripple_scale: 0.1,
                    absorption_color: [0.7, 0.9, 0.95],
                    absorption_distance: 0.5,
                    refraction: 0.1,
                }),
                ..material("", [1.0, 1.0, 1.0, 0.3], None)
            },
        ),
        static_mesh("mesh/water", floor(1.0), "material/water"),
        instance(
            2,
            None,
            "mesh/water",
            transform([0.0, 0.3, -1.7], 0.0, [3.2, 1.0, 1.6]),
        ),
        // Low behind the camera: what stands casts its shadow away from it.
        directional([0.0, -0.4, -1.0], false),
    ]);
    let across = [-2.1f32, -0.7, 0.7, 2.1];
    let panes = [
        ("unlit", 0, 0.0),
        ("cut", 1, 0.0),
        ("glass", 2, 0.0),
        ("glass", 3, 0.0),
        ("tint", 3, -0.3),
    ];
    for (index, (look, place, back)) in panes.into_iter().enumerate() {
        let mesh = format!("mesh/pane-{index}");
        scene.push(static_mesh(
            &mesh,
            box_mesh([-0.5, 0.0, -0.02], [0.5, 1.6, 0.02], |_| 0),
            &format!("material/{look}"),
        ));
        let mut standing = instance(
            10 + index as u64,
            None,
            &mesh,
            transform([across[place], 0.4, -3.2 + back], 0.0, [1.0; 3]),
        );
        // The world pass draws no shadows here, and one would show through
        // what is cut out.
        if let RenderDiff::CreateStaticMeshInstance { instance, .. } = &mut standing {
            instance.shadow_casting = ShadowCasting::None;
        }
        scene.push(standing);
    }
    harness.apply(scene);
    let view = camera([0.0, 1.5, 1.0], 0.0, -12.0);
    let light = harness.world_light(&view);
    // Water reads the depth behind it from a pixel's first sample, which with
    // several stands off the middle it draws at: 1.5% of its light here.
    harness.target =
        render_wgpu::OffscreenTarget::new(&harness.gpu, support::WIDTH, support::HEIGHT, 1);
    let light_of_one = harness.world_light(&view);
    let Some(reference) = harness.rows_reference(&view) else {
        return;
    };
    // Where a place in the world shows, in the harness's own size.
    let shown = |[x, y, z]: V| {
        let (sin, cos) = view.pose.pitch_degrees.to_radians().sin_cos();
        let from = sub([x, y, z], view.pose.position);
        let (up, ahead) = (
            from[1] * cos + -from[2] * -sin,
            -from[2] * cos + from[1] * sin,
        );
        let half = 30f64.to_radians().tan();
        let (width, height) = (f64::from(support::WIDTH), f64::from(support::HEIGHT));
        (
            (width * 0.5 + from[0] / ahead / half * height * 0.5) as u32,
            (height * 0.5 - up / ahead / half * height * 0.5) as u32,
        )
    };
    let over = |light: &[[f32; 3]], low: V, high: V| {
        let ((left, bottom), (right, top)) = (shown(low), shown(high));
        light_apart(light, &reference, left..right, top..bottom)
    };
    let standing = |place: usize| {
        let x = f64::from(across[place]);
        over(&light, [x - 0.4, 0.6, -3.15], [x + 0.4, 1.8, -3.15])
    };
    let found = [
        ("unlit", standing(0)),
        ("cut out", standing(1)),
        ("glass", standing(2)),
        ("glass before a glowing pane", standing(3)),
        (
            "water",
            over(&light_of_one, [-1.2, 0.3, -1.3], [1.2, 0.3, -2.2]),
        ),
        ("floor", over(&light, [2.1, 0.0, -1.8], [2.6, 0.0, -2.3])),
    ];
    println!("{found:?}");
    for (what, apart) in found {
        assert!(apart.abs() < 0.01, "{what} is {apart} apart");
    }
}

#[test]
fn batches_that_share_no_sample_agree_within_the_error_they_report() {
    let (_turn, gpu) = ray_gpu();
    let view = camera([0.6, 0.0, 0.9], 0.0, 0.0);
    let scene = || {
        let mut scene = vec![surface("material/room", 0.7, 0.4, 0.0)];
        scene.extend(inside_out("material/room", true));
        scene.extend([
            glowing("material/lamp", 0.0, LAMP),
            static_mesh("mesh/lamp", floor(0.5), "material/lamp"),
            instance(
                2,
                None,
                "mesh/lamp",
                transform([0.0, 0.8, 0.0], 0.0, [1.0; 3]),
            ),
            surface("material/metal", 0.8, 0.2, 1.0),
            static_mesh("mesh/ball", ball(16, true), "material/metal"),
            instance(
                3,
                None,
                "mesh/ball",
                transform([-0.3, -0.6, -0.2], 0.0, [0.35; 3]),
            ),
        ]);
        scene
    };
    let seeded = |seed| ReferenceRequest {
        seed,
        ..request(ReferenceLobes::Material, 64)
    };
    let Some(one) = reference(&gpu, scene(), &view, seeded(1)) else {
        return;
    };
    let other = reference(&gpu, scene(), &view, seeded(2)).unwrap();
    let again = reference(&gpu, scene(), &view, seeded(1)).unwrap();
    let totals = [&one, &other, &again].map(|light| light.light(ReferencePart::Total));
    assert_eq!(totals[0], totals[2], "a seed gives its light again");

    let (mut difference, mut reported, mut bias, mut sum) = (0.0, 0.0, 0.0, 0.0);
    for (pixel, (one_total, other_total)) in totals[0].iter().zip(&totals[1]).enumerate() {
        for channel in 0..3 {
            let apart = f64::from(one_total[channel]) - f64::from(other_total[channel]);
            difference += apart * apart;
            bias += apart;
            sum += f64::from(one_total[channel]);
            reported += f64::from(one.total_error[pixel][channel]).powi(2)
                + f64::from(other.total_error[pixel][channel]).powi(2);
        }
    }
    let ratio = f64::sqrt(difference / reported);
    let steps = [&one, &other].map(|light| {
        let step = |batches: usize| light.progress[batches - 1].halves_rms;
        step(4) / step(16)
    });
    println!(
        "two seeds: apart {ratio:.3} times what they report, bias {:.2e}; the error over 4 times the samples: {steps:.3?}",
        bias / sum
    );
    assert!((0.85..1.15).contains(&ratio), "{ratio}");
    assert!((bias / sum).abs() < 5e-3);
    assert!(
        steps.iter().all(|fell| (1.6..2.5).contains(fell)),
        "{steps:?}"
    );
}

/// A yard at `[at, 0, at]` under the sun and an even sky: boxes, a ball and
/// steps of voxel cells that stand on the ground.
fn yard(at: f32) -> Vec<RenderDiff> {
    let placed = |handle, asset: &str, [x, y, z]: V32, yaw| {
        instance(
            handle,
            None,
            asset,
            transform([at + x, y, at + z], yaw, [1.0; 3]),
        )
    };
    let mut scene = even_sky();
    scene.extend([
        surface("material/ground", 0.6, 0.9, 0.0),
        surface("material/box", 0.7, 0.4, 0.0),
        surface(VOLUME_MATERIAL, 0.5, 0.9, 0.0),
        static_mesh("mesh/ground", floor(40.0), "material/ground"),
        static_mesh(
            "mesh/box",
            box_mesh([-0.25, 0.0, -0.2], [0.25, 0.3, 0.2], |_| 0),
            "material/box",
        ),
        static_mesh("mesh/ball", ball(16, true), "material/box"),
        volume("volume/steps", [8, 4, 8], |[x, y, _]| y <= 3 - x / 2),
        placed(1, "mesh/ground", [0.0; 3], 0.0),
        placed(2, "mesh/box", [-0.7, 0.0, -2.5], 25.0),
        placed(3, "mesh/box", [0.1, 0.0, -3.0], -40.0),
        instance(
            4,
            None,
            "mesh/ball",
            transform([at + 0.5, 0.25, at - 2.0], 0.0, [0.25; 3]),
        ),
        volume_instance(5, "volume/steps", [at + 0.5, 0.0, at - 3.5], None),
        directional([-1.0, -1.2, -0.5], true),
    ]);
    scene
}

/// Eleven kilometres from the origin a yard is lit as at it: what touches the
/// ground shades it up to where it stands, and nothing shades itself.
#[test]
fn far_from_the_origin_a_yard_is_lit_as_at_it() {
    let (_turn, gpu) = ray_gpu();
    let lit = |at: f32| {
        let view = camera([at.into(), 1.25, at.into()], 0.0, -25.0);
        reference(&gpu, yard(at), &view, request(ReferenceLobes::Material, 8))
    };
    let Some(near) = lit(0.0) else {
        return;
    };
    let far = lit(8192.0).unwrap();
    let [near_total, far_total] = [&near, &far].map(|light| light.light(ReferencePart::Total));
    let (mut apart, mut bias, mut sum, mut worst) = (0.0, 0.0, 0.0, 0);
    for (pixel, (near_light, far_light)) in near_total.iter().zip(&far_total).enumerate() {
        let error =
            f64::from(near.total_error[pixel][1]).hypot(f64::from(far.total_error[pixel][1]));
        let off = f64::from(far_light[1]) - f64::from(near_light[1]);
        apart += (off / error.max(1e-3 * f64::from(near_light[1])).max(1e-6)).powi(2);
        bias += off;
        sum += f64::from(near_light[1]);
        worst += usize::from(off.abs() > 0.15 * f64::from(near_light[1]));
    }
    let sigmas = (apart / near_total.len() as f64).sqrt();
    println!(
        "a far yard: {:.4} off, {sigmas:.2} times the error, {worst} pixels far off",
        bias / sum
    );
    // The same samples of the same yard, so nearer than their error.
    assert!((bias / sum).abs() < 2e-3 && sigmas < 0.6 && worst < 40);
}

/// A shape that nothing of itself stands over, alone in even light, hides none
/// of it, be it kilometres off, seen from kilometres away, built far from its
/// own origin or of triangles kilometres long: no ray that leaves a surface
/// meets that surface.
#[test]
fn nothing_shades_itself_however_far_or_large() {
    let (_turn, gpu) = ray_gpu();
    let tilted = |at: V32, degrees: f32| {
        let half = degrees.to_radians() * 0.5;
        let about = 0.5f32.sqrt() * half.sin();
        let turned = Transform {
            rotation: [about, 0.0, about, half.cos()],
            ..transform(at, 0.0, [1.0; 3])
        };
        instance(1, None, "mesh/shape", turned)
    };
    let far = 8192.0;
    let shape = |mesh, placed| vec![static_mesh("mesh/shape", mesh, "material/shape"), placed];
    let still_at = |at: V32| instance(1, None, "mesh/shape", transform(at, 30.0, [1.0; 3]));
    let block = |at: V32| {
        vec![
            volume("volume/block", [8, 8, 8], |_| true),
            volume_instance(1, "volume/block", at, None),
        ]
    };
    let slope = |x: f64, _: f64| (0.2 * x) as f32;
    let ground = |at: f32| {
        let mut ground = vec![surface("material/ground", 1.0, 0.9, 0.0)];
        let rings = terrain::Terrain::rings(slope, 32, &[(16.0, 2000.0)]);
        ground.extend(rings.placed([at, 0.0, at]).settle([0.0, 0.0]));
        ground
    };
    let cases: [(&str, V, f64, Vec<RenderDiff>); 11] = [
        (
            "a slope of 400 m",
            [0.0, 6.0, 0.0],
            -60.0,
            shape(floor(200.0), tilted([0.0; 3], 20.0)),
        ),
        (
            "a slope of 4 km",
            [0.0, 6.0, 0.0],
            -60.0,
            shape(floor(2000.0), tilted([0.0; 3], 20.0)),
        ),
        (
            "a slope far off",
            [8192.0, 6.0, 8192.0],
            -60.0,
            shape(floor(20.0), tilted([far, 0.0, far], 20.0)),
        ),
        (
            "a slope 3 km away",
            [0.0, 3000.0, 0.0],
            -80.0,
            shape(floor(2000.0), tilted([0.0; 3], 10.0)),
        ),
        ("ground of 512 m pages", [0.0, 6.0, 0.0], -60.0, ground(0.0)),
        (
            "such ground far off",
            [8192.0, 6.0, 8192.0],
            -60.0,
            ground(far),
        ),
        (
            "a ball far from its part's origin",
            [0.0, 0.0, 3.0],
            0.0,
            shape(
                ball_at(far, 16, false),
                instance(
                    1,
                    None,
                    "mesh/shape",
                    transform([-far, 0.0, 0.0], 0.0, [1.0; 3]),
                ),
            ),
        ),
        (
            "a ball",
            [0.0, 0.0, 3.0],
            0.0,
            shape(ball(16, false), still_at([0.0; 3])),
        ),
        (
            "a ball far off",
            [8192.0, 0.0, 8195.0],
            0.0,
            shape(ball(16, false), still_at([far, 0.0, far])),
        ),
        ("a block", [1.0, 4.0, 5.0], -40.0, block([0.0; 3])),
        (
            "a block far off",
            [8193.0, 4.0, 8197.0],
            -40.0,
            block([far, 0.0, far]),
        ),
    ];
    let mut lost = Vec::new();
    for (name, eye, pitch, shape) in cases {
        let mut scene = vec![
            even_light(),
            surface("material/shape", 1.0, 0.9, 0.0),
            surface(VOLUME_MATERIAL, 1.0, 0.9, 0.0),
        ];
        scene.extend(shape);
        let mut view = camera(eye, 0.0, pitch);
        if let RendererCameraProjection::Perspective { far, .. } = &mut view.projection {
            *far = 10_000.0;
        }
        let Some(mut harness) = tracing(&gpu) else {
            return;
        };
        harness.apply(scene);
        let light = reference_of(&mut harness, &view, request(ReferenceLobes::Diffuse, 1));
        let pages = harness.renderer.gpu_readout().terrain_pages.pages;
        assert_eq!(pages > 0, name.contains("ground"), "{name}: {pages} pages");
        let (mean, _, farthest) = covered_mean(&light);
        println!(
            "{name}: {:.1e} of the light lost, {farthest:.1e} at most",
            1.0 - mean
        );
        lost.push((name, 1.0 - mean));
    }
    // A sample in ten thousand at a silhouette, whatever a ray starts off by.
    assert!(lost.iter().all(|(_, lost)| *lost < 2e-4), "{lost:?}");
}

/// The clouds of a sky that lit the scene go, and the reference that comes
/// next is of the sky without them.
#[test]
fn clouds_that_went_no_longer_light_the_reference() {
    let (_turn, gpu) = ray_gpu();
    let view = camera([0.0, 1.5, 0.0], 0.0, -40.0);
    let clouds = |clouds| RenderDiff::Environment(EnvironmentOp::SetClouds { clouds });
    let scene = || {
        let mut scene = even_sky();
        scene.push(RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [0.1, 0.2, 0.6, 1.0],
        }));
        scene.push(surface("material/floor", FLOOR_ALBEDO, 0.9, 0.0));
        scene.extend(ground("material/floor"));
        scene
    };
    let few = ReferenceRequest {
        batches: 4,
        ..request(ReferenceLobes::Diffuse, 1)
    };
    let mean = |light: &ReferenceLight| {
        let total = light.light(ReferencePart::Total);
        let sum = |channel: usize| {
            total
                .iter()
                .map(|light| f64::from(light[channel]))
                .sum::<f64>()
        };
        [0, 1, 2].map(|channel| sum(channel) / total.len() as f64)
    };
    let Some(mut harness) = tracing(&gpu) else {
        return;
    };
    harness.apply(scene());
    let never = mean(&reference_of(&mut harness, &view, few));
    harness.apply(vec![clouds(Some(CloudsDescriptor {
        coverage: 0.9,
        drift: [0.0; 2],
        altitude: 1500.0,
        scale: 600.0,
        color: [1.0; 3],
        thickness: 0.0,
        kind: CloudKind::Cumulus,
        twilight_degrees: 0.0,
        pixel_metres: 0.0,
        shade_steps: 0,
        edge_sharpness: 0.0,
        detail_erosion: 0.0,
        ..Default::default()
    }))]);
    let under = mean(&reference_of(&mut harness, &view, few));
    harness.apply(vec![clouds(None)]);
    let gone = mean(&reference_of(&mut harness, &view, few));
    println!("no clouds {never:.4?}, under clouds {under:.4?}, clouds gone {gone:.4?}");
    assert!((under[0] / never[0] - 1.0).abs() > 0.1, "clouds light it");
    for channel in 0..3 {
        assert!((gone[channel] / never[channel] - 1.0).abs() < 5e-3);
    }
}

/// A leaf whose texels are far smaller than a pixel covers in the reference
/// the share of it that the world pass gives it.
#[test]
fn a_far_leaf_covers_its_share_of_a_pixel() {
    let (_turn, gpu) = ray_gpu();
    let mut harness = Harness::on(
        gpu,
        RendererOptions {
            default_world_lights: false,
            ..RendererOptions::default()
        },
    );
    // One texel in three, 256 of them across some sixty pixels.
    let texels: Vec<u8> = (0..256 * 256)
        .flat_map(|at| [255, 255, 255, if at % 256 % 3 == 0 { 255 } else { 0 }])
        .collect();
    let (stripes, _) = harness.resources.define_texture(
        "texture/stripes",
        256,
        256,
        &texels,
        TextureFilter::Linear,
    );
    let mut scene = vec![
        stripes,
        RenderDiff::DefineMaterial {
            material: RenderMaterialDescriptor {
                alpha_mode: MaterialAlphaModeDescriptor::Mask { cutoff: 0.5 },
                foliage: Some(MaterialFoliageDescriptor {
                    transmission: [0.0; 3],
                }),
                ..material(
                    "material/leaf",
                    [0.3, 0.8, 0.2, 1.0],
                    Some("texture/stripes"),
                )
            },
        },
    ];
    scene.extend([
        static_mesh(
            "mesh/leaf",
            box_mesh([-0.5, -0.5, -0.02], [0.5, 0.5, 0.02], |_| 0),
            "material/leaf",
        ),
        instance(
            1,
            None,
            "mesh/leaf",
            transform([0.0, 0.0, -4.0], 0.0, [1.0; 3]),
        ),
        directional([0.0, 0.0, -1.0], false),
    ]);
    harness.apply(scene);
    let view = named_camera("eye", [0.0; 3], 0.0, 0.0);
    let light = harness.world_light(&view);
    let Some(reference) = harness.rows_reference(&view) else {
        return;
    };
    let (width, height) = (support::WIDTH, support::HEIGHT);
    let apart = light_apart(
        &light,
        &reference,
        width / 2 - 20..width / 2 + 20,
        height / 2 - 20..height / 2 + 20,
    );
    assert!(apart.abs() < 0.02, "a far leaf is {apart} apart");
}

/// Lights and no shadows, for what the world pass draws beside what the
/// reference makes of it.
fn beside() -> Option<(std::sync::MutexGuard<'static, ()>, Harness)> {
    let (turn, gpu) = ray_gpu();
    let harness = Harness::on(
        gpu,
        RendererOptions {
            default_world_lights: false,
            settings: RendererSettingsDescriptor {
                screen_reflections: ScreenReflectionsQuality::Off,
                specular_antialiasing: false,
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        },
    );
    let traces = harness.renderer.ray_reference_refusal().is_none();
    traces.then_some((turn, harness))
}

#[test]
fn ground_drawn_from_its_page_takes_light_as_the_world_pass_lights_it() {
    let Some((_turn, mut harness)) = beside() else {
        return;
    };
    harness.apply(vec![
        surface("material/ground", 0.5, 0.9, 0.0),
        directional([-0.3, -1.0, -0.2], false),
    ]);
    let gentle = |x: f64, z: f64| (0.3 * (x * 0.5).sin() * (z * 0.4).cos()) as f32;
    let ground = terrain::Terrain::new(gentle).settle([16.0, 0.0]);
    harness.apply(ground);
    // Near ground, and out to where it morphs toward a coarser ring.
    let view = camera([16.0, 5.0, 2.0], 0.0, -30.0);
    let light = harness.world_light(&view);
    assert!(harness.renderer.gpu_readout().terrain_pages.pages > 0);
    let reference = harness.rows_reference(&view).expect("the device has rays");
    let apart = light_apart(&light, &reference, 0..support::WIDTH, 0..support::HEIGHT);
    assert!(apart.abs() < 0.005, "ground is {apart} apart");
}

#[test]
fn a_card_takes_light_as_the_world_pass_lights_it() {
    let Some((_turn, mut harness)) = beside() else {
        return;
    };
    let mut scene = coloured_mesh("post", post(), [0.8, 0.5, 0.3, 1.0]);
    scene.extend([
        group(5, None, transform([0.0, -0.5, -4.0], 0.0, [1.0; 3])),
        directional([0.4, -0.5, -0.7], false),
        RenderDiff::CreateScatterPatch {
            handle: RenderHandle::new(20),
            parent: Some(RenderHandle::new(5)),
            patch: ScatterPatchDescriptor {
                asset: "mesh/post".to_owned(),
                material_overrides: Vec::new(),
                instances: vec![ScatterInstance {
                    translation: [0.0; 3],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    scale: 1.0,
                    tint: [1.0; 3],
                    rank: 0.5,
                }],
                fade: ScatterFade::default(),
                shadow_casting: ShadowCasting::Cast,
                lods: vec![ScatterLod {
                    asset: "mesh/post".to_owned(),
                    material_overrides: Vec::new(),
                    start: 1.0,
                    size: 0.0,
                    // Fine enough for the post's edges, a few pixels apart.
                    impostor: Some(ScatterImpostor {
                        views: 10,
                        texels: 96,
                        ..ScatterImpostor::default()
                    }),
                }],
                lod_band: 0.0,
                lod_size_band: 0.0,
                casters: Vec::new(),
                thinning: Default::default(),
            },
        },
    ]);
    harness.apply(scene);
    let view = named_camera("eye", [0.0; 3], 0.0, 0.0);
    let light = harness.world_light(&view);
    assert_eq!(harness.renderer.gpu_readout().impostors.impostors, 1);
    let reference = harness.rows_reference(&view).expect("the device has rays");
    let apart = light_apart(&light, &reference, 0..support::WIDTH, 0..support::HEIGHT);
    assert!(apart.abs() < 0.03, "a card is {apart} apart");
}

/// Meshes that take several of the buffers rays read them from are lit as
/// they are out of one: by their places, normals, uvs and cut-outs, and by
/// the lamp among them. What no buffer has room for is met all the same,
/// said once, and lit as before when room falls free for it.
#[test]
fn a_scene_past_one_buffer_is_lit_as_in_one_and_past_them_all_goes_on() {
    let (_turn, gpu) = ray_gpu();
    const BALLS: std::ops::Range<u64> = 10..14;
    let gone = || {
        BALLS.map(|ball| RenderDiff::Destroy {
            handle: RenderHandle::new(ball),
        })
    };
    let view = camera([0.0, 1.5, 2.0], 0.0, -20.0);
    // A page's bytes; `None` for the device's own limit.
    let harness = |page: Option<u64>| {
        let mut harness = tracing(&gpu)?;
        // Or its readout goes with the reference.
        harness.renderer.set_ray_scene(true);
        if let Some(page) = page {
            harness.renderer.set_ray_pool_page(page);
        }
        let texels: Vec<u8> = (0..64 * 64)
            .flat_map(|at| {
                [
                    255,
                    (at % 64 * 4) as u8,
                    80,
                    if at / 4 % 2 == 0 { 255 } else { 0 },
                ]
            })
            .collect();
        let (stripes, _) = harness.resources.define_texture(
            "texture/stripes",
            64,
            64,
            &texels,
            TextureFilter::Nearest,
        );
        let cut_out = RenderMaterialDescriptor {
            alpha_mode: MaterialAlphaModeDescriptor::Mask { cutoff: 0.5 },
            ..material(
                "material/stripes",
                [0.8, 0.8, 0.8, 1.0],
                Some("texture/stripes"),
            )
        };
        let mut scene = under_a_lamp(surface("material/floor", FLOOR_ALBEDO, 0.9, 0.0));
        scene.extend([
            stripes,
            RenderDiff::DefineMaterial { material: cut_out },
            static_mesh(
                "mesh/board",
                box_mesh([-0.5, 0.0, -0.02], [0.5, 1.0, 0.02], |_| 0),
                "material/stripes",
            ),
            instance(
                3,
                None,
                "mesh/board",
                transform([1.2, 0.0, -2.0], 20.0, [1.0; 3]),
            ),
        ]);
        for ball in BALLS {
            let asset = format!("mesh/ball-{ball}");
            let x = (ball - BALLS.start) as f32 * 0.7 - 1.2;
            scene.extend([
                static_mesh(&asset, ball_at(0.0, 12, ball % 2 == 0), "material/floor"),
                instance(ball, None, &asset, transform([x, 0.3, -2.5], 0.0, [0.3; 3])),
            ]);
        }
        harness.apply(scene);
        Some(harness)
    };
    let lit = |harness: &mut Harness| {
        let asked = request(ReferenceLobes::Material, 4);
        let light = reference_of(harness, &view, asked).light(ReferencePart::Total);
        (light, ray_scene_readout(&harness.renderer))
    };

    let Some(mut one) = harness(None) else {
        return;
    };
    let (whole, _) = lit(&mut one);
    // The balls take 285 KB of vertices.
    let (split, readout) = lit(&mut harness(Some(120_000)).expect("the device traced before"));
    assert_eq!(readout.bare_parts, 0, "{readout:?}");
    assert!(readout.pooled_bytes > 3 * 119_000, "{readout:?}");
    assert!(whole == split, "the split scene is lit otherwise");

    let mut full = harness(Some(48_000)).expect("the device traced before");
    let (_, readout) = lit(&mut full);
    assert!((1..4).contains(&readout.bare_parts), "{readout:?}");
    let said = full.renderer.take_late_issues();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].detail.contains("has no room"), "{said:?}");
    let layouts = readout.full_layouts;
    let (_, still) = lit(&mut full);
    assert_eq!(
        still.full_layouts, layouts,
        "a still scene is not laid out again"
    );
    assert!(full.renderer.take_late_issues().is_empty());
    full.apply(gone().take(3).collect());
    one.apply(gone().take(3).collect());
    let (left, readout) = lit(&mut full);
    assert_eq!(readout.bare_parts, 0, "{readout:?}");
    assert!(left == lit(&mut one).0, "what is left is lit otherwise");
}
