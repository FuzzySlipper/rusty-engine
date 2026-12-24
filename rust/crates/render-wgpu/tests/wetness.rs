//! Wet surfaces (`lighting.wgsl` `wetted`, `CameraView.SetWetness`): a wet
//! scene darkens and smooths what faces up, walls less, puddles gather on
//! flat ground, and wetness 0 draws exactly as dry. Same harness as
//! `tests/screenshots.rs`.

mod support;

use render_model::RendererSettingsDescriptor;
use render_model::*;
use render_wgpu::RendererOptions;
use support::*;

/// A sunlit sandy ground with a wall standing on it, lit by a sun and a
/// hemisphere fill. Shadows are on, for the sky's occlusion layer.
fn scene() -> Harness {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    harness.apply(vec![
        RenderDiff::DefineMaterial {
            material: material("material/sand", [0.8, 0.7, 0.5, 1.0], None),
        },
        static_mesh(
            "mesh/ground",
            box_mesh([-60.0, -1.0, -60.0], [60.0, 0.0, 60.0], |_| 0),
            "material/sand",
        ),
        static_mesh(
            "mesh/wall",
            box_mesh([-4.0, 0.0, -10.0], [4.0, 6.0, -9.0], |_| 0),
            "material/sand",
        ),
        instance(20, None, "mesh/ground", transform([0.0; 3], 0.0, [1.0; 3])),
        instance(21, None, "mesh/wall", transform([0.0; 3], 0.0, [1.0; 3])),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(10),
            parent: None,
            light: LightDescriptor::Directional {
                color: [1.0, 0.97, 0.9],
                intensity: 2.0,
                enabled: true,
                direction: [-0.3, -0.8, -0.5],
                range: None,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(11),
            parent: None,
            light: LightDescriptor::Hemisphere {
                color: [0.6, 0.7, 0.9],
                ground_color: [0.3, 0.25, 0.2],
                intensity: 0.6,
                enabled: true,
            },
        },
    ]);
    harness
}

fn wet(wetness: f32, puddles: f32) -> RenderDiff {
    RenderDiff::Environment(EnvironmentOp::SetWetness {
        wetness: Some(WetnessDescriptor {
            wetness,
            puddles,
            frozen: 0.0,
        }),
    })
}

/// Toward the wall across the ground, from a little above it.
fn look(harness: &mut Harness) -> Vec<u8> {
    harness.render(&camera([0.0, 3.0, 6.0], 0.0, -12.0)).1
}

/// Mean brightness of a pixel rectangle (x0..x1, y0..y1), and its spread.
fn region(rgba: &[u8], x: std::ops::Range<u32>, y: std::ops::Range<u32>) -> (f64, f64) {
    let mut values = Vec::new();
    for row in y {
        for column in x.clone() {
            let at = ((row * WIDTH + column) * 4) as usize;
            values.push(
                (f64::from(rgba[at]) + f64::from(rgba[at + 1]) + f64::from(rgba[at + 2])) / 3.0,
            );
        }
    }
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    let spread = (values
        .iter()
        .map(|value| (value - mean).powi(2))
        .sum::<f64>()
        / values.len() as f64)
        .sqrt();
    (mean, spread)
}

/// The ground near the camera (bottom of the frame) and the wall's face
/// (middle of the frame).
fn ground(rgba: &[u8]) -> (f64, f64) {
    region(rgba, 20..WIDTH - 20, HEIGHT - 40..HEIGHT - 4)
}
fn wall(rgba: &[u8]) -> (f64, f64) {
    region(
        rgba,
        WIDTH / 2 - 30..WIDTH / 2 + 30,
        HEIGHT / 2 - 25..HEIGHT / 2 - 5,
    )
}

#[test]
fn zero_wetness_draws_as_dry() {
    let mut harness = scene();
    let dry = look(&mut harness);
    harness.apply(vec![wet(0.0, 1.0)]);
    assert_eq!(look(&mut harness), dry);
    harness.apply(vec![RenderDiff::Environment(EnvironmentOp::SetWetness {
        wetness: None,
    })]);
    assert_eq!(look(&mut harness), dry);
}

#[test]
fn wet_ground_darkens_more_than_wet_walls() {
    let mut harness = scene();
    let dry = look(&mut harness);
    harness.apply(vec![wet(1.0, 0.0)]);
    let soaked = look(&mut harness);
    let (ground_dry, ground_wet) = (ground(&dry).0, ground(&soaked).0);
    let (wall_dry, wall_wet) = (wall(&dry).0, wall(&soaked).0);
    assert!(
        ground_wet < ground_dry * 0.85,
        "soaked ground darkens: {ground_dry:.1} to {ground_wet:.1}"
    );
    assert!(
        wall_wet < wall_dry && wall_dry - wall_wet < ground_dry - ground_wet,
        "a wall darkens less than the ground: wall {wall_dry:.1} to {wall_wet:.1}, ground {ground_dry:.1} to {ground_wet:.1}"
    );
    harness.apply(vec![wet(0.5, 0.0)]);
    let damp = ground(&look(&mut harness)).0;
    assert!(
        damp < ground_dry && damp > ground_wet,
        "half wet is part way: {ground_dry:.1}, {damp:.1}, {ground_wet:.1}"
    );
}

#[test]
fn puddles_gather_in_patches_on_flat_ground() {
    let mut harness = scene();
    harness.apply(vec![wet(1.0, 0.0)]);
    let plain = ground(&look(&mut harness));
    harness.apply(vec![wet(1.0, 1.0)]);
    let puddled = ground(&look(&mut harness));
    assert!(
        puddled.1 > plain.1 + 2.0 && puddled.0 < plain.0,
        "puddles darken the ground in patches: plain {plain:?}, puddled {puddled:?}"
    );
}

#[test]
fn ground_under_a_roof_stays_dry() {
    let mut harness = scene();
    // The sky's occlusion layer (an ambient light whose shadow is the open
    // sky) and a roof over the ground left of the camera.
    harness.apply(vec![
        RenderDiff::CreateLight {
            handle: RenderHandle::new(12),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [0.6, 0.7, 0.9],
                intensity: 0.1,
                enabled: true,
                range: Some(40.0),
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        },
        static_mesh(
            "mesh/roof",
            box_mesh([-12.0, 6.0, -8.0], [-1.0, 6.5, 8.0], |_| 0),
            "material/sand",
        ),
        instance(22, None, "mesh/roof", transform([0.0; 3], 0.0, [1.0; 3])),
    ]);
    let under = |rgba: &[u8]| region(rgba, 10..WIDTH / 2 - 60, HEIGHT - 40..HEIGHT - 4).0;
    let open = |rgba: &[u8]| region(rgba, WIDTH / 2 + 60..WIDTH - 10, HEIGHT - 40..HEIGHT - 4).0;
    let dry = look(&mut harness);
    harness.apply(vec![wet(1.0, 0.0)]);
    let soaked = look(&mut harness);
    let sheltered = (under(&dry) - under(&soaked)) / under(&dry);
    let exposed = (open(&dry) - open(&soaked)) / open(&dry);
    assert!(
        exposed > 0.15 && sheltered < exposed * 0.25,
        "rain darkens the open ground but not the ground under the roof: open {exposed:.3}, sheltered {sheltered:.3}"
    );
}

/// Water only smooths: a surface smoother than wet ground stays as smooth
/// (review R9744 probe: a product shader that shows its roughness).
#[test]
fn wetting_does_not_raise_an_already_smooth_materials_roughness() {
    let mut harness = Harness::new(RendererOptions::default());
    let mut smooth = material("smooth", [1.0; 4], None);
    smooth.roughness = 0.05;
    smooth.shader = Some(MaterialShaderDescriptor {
        shader: "roughness".into(),
        parameters: Default::default(),
        textures: [None, None],
        displacement_bound: 0.0,
        skinned: false,
    });
    harness.apply(vec![
        RenderDiff::DefineShader {
            shader: ShaderDescriptor {
                id: "roughness".into(),
                path: "roughness.wgsl".into(),
                keywords: vec![],
                source: "#import rusty::types::Surface\nfn shade(s: Surface) -> vec4<f32> { return vec4<f32>(vec3<f32>(s.roughness), 1.0); }".into(),
            },
        },
        RenderDiff::DefineMaterial { material: smooth },
        static_mesh("ground", box_mesh([-60.0, -1.0, -60.0], [60.0, 0.0, 60.0], |_| 0), "smooth"),
        instance(20, None, "ground", transform([0.0; 3], 0.0, [1.0; 3])),
    ]);
    let view = camera([0.0, 3.0, 6.0], 0.0, -30.0);
    let dry = harness.render(&view).1;
    harness.apply(vec![RenderDiff::Environment(EnvironmentOp::SetWetness {
        wetness: Some(WetnessDescriptor {
            wetness: 1.0,
            puddles: 0.0,
            frozen: 0.0,
        }),
    })]);
    let wet = harness.render(&view).1;
    let at = (((HEIGHT - 10) * WIDTH + WIDTH / 2) * 4) as usize;
    assert!(wet[at] <= dry[at], "dry {} wet {}", dry[at], wet[at]);
}

#[test]
fn a_material_that_keeps_dry_stays_dry_beside_one_that_wets() {
    // Two slabs on the ground before the camera, the same sand: the left
    // one's material wets with the scene, the right one's keeps dry.
    let mut harness = scene();
    let mut dry = material("material/dry-sand", [0.8, 0.7, 0.5, 1.0], None);
    dry.keep_dry = true;
    harness.apply(vec![
        RenderDiff::DefineMaterial {
            material: material("material/wet-sand", [0.8, 0.7, 0.5, 1.0], None),
        },
        RenderDiff::DefineMaterial { material: dry },
        static_mesh(
            "mesh/wet-slab",
            box_mesh([-3.5, 0.0, -2.0], [-0.2, 0.05, 6.0], |_| 0),
            "material/wet-sand",
        ),
        static_mesh(
            "mesh/dry-slab",
            box_mesh([0.2, 0.0, -2.0], [3.5, 0.05, 6.0], |_| 0),
            "material/dry-sand",
        ),
        instance(
            30,
            None,
            "mesh/wet-slab",
            transform([0.0; 3], 0.0, [1.0; 3]),
        ),
        instance(
            31,
            None,
            "mesh/dry-slab",
            transform([0.0; 3], 0.0, [1.0; 3]),
        ),
    ]);
    // The middle of each slab near the camera.
    let (rows, left_columns, right_columns) = (
        HEIGHT - 24..HEIGHT - 4,
        WIDTH / 4 - 15..WIDTH / 4 + 15,
        3 * WIDTH / 4 - 15..3 * WIDTH / 4 + 15,
    );
    let left = |rgba: &[u8]| region(rgba, left_columns.clone(), rows.clone());
    let right = |rgba: &[u8]| region(rgba, right_columns.clone(), rows.clone());
    let bare = look(&mut harness);
    harness.apply(vec![wet(1.0, 0.0)]);
    let soaked = look(&mut harness);
    assert!(
        left(&soaked).0 < left(&bare).0 * 0.85,
        "the wettable slab darkens: dry {:.1}, wet {:.1}",
        left(&bare).0,
        left(&soaked).0
    );
    let pixels = |rgba: &[u8]| -> Vec<u8> {
        rgba.as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .filter(|(index, _)| {
                let (x, y) = (*index as u32 % WIDTH, *index as u32 / WIDTH);
                right_columns.contains(&x) && rows.contains(&y)
            })
            .flat_map(|(_, pixel)| *pixel)
            .collect()
    };
    assert_eq!(
        pixels(&soaked),
        pixels(&bare),
        "the slab that keeps dry draws exactly as on a dry day: {:.1} vs {:.1}",
        right(&bare).0,
        right(&soaked).0
    );
}

fn frozen(puddles: f32, frozen: f32) -> RenderDiff {
    RenderDiff::Environment(EnvironmentOp::SetWetness {
        wetness: Some(WetnessDescriptor {
            wetness: 1.0,
            puddles,
            frozen,
        }),
    })
}

/// Pixels whose brightness differs between two renders by more than 3.
fn differing(a: &[u8], b: &[u8]) -> Vec<bool> {
    (0..(WIDTH * HEIGHT) as usize)
        .map(|index| {
            let at = index * 4;
            (0..3).any(|channel| a[at + channel].abs_diff(b[at + channel]) > 3)
        })
        .collect()
}

/// Each marked pixel's distance in pixels (4-connected steps) to the
/// nearest unmarked one: how far into a puddle it lies on screen.
fn depth_inside(mask: &[bool]) -> Vec<u32> {
    let mut depth: Vec<u32> = mask
        .iter()
        .map(|inside| if *inside { u32::MAX } else { 0 })
        .collect();
    let mut queue: std::collections::VecDeque<usize> =
        (0..mask.len()).filter(|index| !mask[*index]).collect();
    let (width, height) = (WIDTH as usize, HEIGHT as usize);
    while let Some(index) = queue.pop_front() {
        let (x, y) = (index % width, index / width);
        let next = depth[index] + 1;
        for (dx, dy) in [(1i32, 0i32), (-1, 0), (0, 1), (0, -1)] {
            let (nx, ny) = (x as i32 + dx, y as i32 + dy);
            if nx < 0 || ny < 0 || nx >= width as i32 || ny >= height as i32 {
                continue;
            }
            let neighbour = ny as usize * width + nx as usize;
            if depth[neighbour] > next {
                depth[neighbour] = next;
                queue.push_back(neighbour);
            }
        }
    }
    depth
}

#[test]
fn puddles_freeze_from_their_edges_in_and_thaw_back() {
    let mut harness = scene();
    harness.apply(vec![wet(1.0, 0.0)]);
    let plain = look(&mut harness);
    harness.apply(vec![wet(1.0, 0.6)]);
    let water = look(&mut harness);
    harness.apply(vec![frozen(0.6, 0.0)]);
    assert_eq!(look(&mut harness), water, "frozen 0 is water");
    harness.apply(vec![frozen(0.6, 0.5)]);
    let half = look(&mut harness);
    harness.apply(vec![frozen(0.6, 1.0)]);
    let ice = look(&mut harness);
    // The puddles, and where each freeze changed them.
    let pools = differing(&plain, &water);
    let half_ice = differing(&water, &half);
    let whole_ice = differing(&water, &ice);
    let count = |mask: &[bool]| mask.iter().filter(|marked| **marked).count();
    assert!(count(&pools) > 1000, "puddles show: {}", count(&pools));
    assert!(
        whole_ice
            .iter()
            .zip(&pools)
            .filter(|(iced, pool)| **iced && !**pool)
            .count()
            * 5
            < count(&whole_ice),
        "ice only where the puddles are (their soft rims aside, and far ground, where a pixel takes in some of one): {} of {}",
        whole_ice
            .iter()
            .zip(&pools)
            .filter(|(iced, pool)| **iced && !**pool)
            .count(),
        count(&whole_ice)
    );
    assert!(
        count(&whole_ice) * 10 > count(&pools) * 8,
        "frozen 1 freezes the puddles whole: {} of {}",
        count(&whole_ice),
        count(&pools)
    );
    assert!(
        count(&half_ice) * 10 > count(&whole_ice) && count(&half_ice) * 10 < count(&whole_ice) * 9,
        "frozen 0.5 freezes part: {} of {}",
        count(&half_ice),
        count(&whole_ice)
    );
    // The half freeze lies along the puddles' edges: nearer them on screen
    // than the water it leaves in their middles.
    let depth = depth_inside(&pools);
    let mean = |select: &dyn Fn(usize) -> bool| {
        let picked: Vec<u32> = (0..depth.len())
            .filter(|index| select(*index))
            .map(|index| depth[index])
            .collect();
        f64::from(picked.iter().sum::<u32>()) / picked.len().max(1) as f64
    };
    let (edge, middle) = (
        mean(&|index| half_ice[index] && pools[index]),
        mean(&|index| whole_ice[index] && !half_ice[index] && pools[index]),
    );
    assert!(
        edge < middle,
        "ice grows in from the edges: {edge:.2} px in, water left {middle:.2} px in"
    );
    // Ice is paler than water.
    let brightness = |rgba: &[u8], mask: &[bool]| {
        let picked: Vec<f64> = (0..mask.len())
            .filter(|index| mask[*index])
            .map(|index| {
                f64::from(rgba[index * 4])
                    + f64::from(rgba[index * 4 + 1])
                    + f64::from(rgba[index * 4 + 2])
            })
            .collect();
        picked.iter().sum::<f64>() / picked.len().max(1) as f64
    };
    assert!(
        brightness(&ice, &whole_ice) > brightness(&water, &whole_ice) * 1.15,
        "ice is paler than water: {:.1} to {:.1}",
        brightness(&water, &whole_ice),
        brightness(&ice, &whole_ice)
    );
    // A thaw back to 0 is water again.
    harness.apply(vec![frozen(0.6, 0.0)]);
    assert_eq!(look(&mut harness), water, "thawed");
}

#[test]
fn snow_lies_over_ice_as_over_water() {
    let mut harness = scene();
    let snow = |amount: f32| {
        RenderDiff::Environment(EnvironmentOp::SetSnow {
            snow: Some(SnowDescriptor {
                amount,
                color: [0.82, 0.86, 0.92],
                texels_per_metre: 0.0,
            }),
        })
    };
    harness.apply(vec![frozen(1.0, 0.0), snow(1.0)]);
    let over_water = look(&mut harness);
    harness.apply(vec![frozen(1.0, 1.0)]);
    let over_ice = look(&mut harness);
    // Ground the snow covers whole looks the same over ice as over water.
    let ground = |rgba: &[u8]| region(rgba, 20..WIDTH - 20, HEIGHT - 40..HEIGHT - 4);
    assert!(
        (ground(&over_water).0 - ground(&over_ice).0).abs() < 0.5,
        "snow over ice stays snow: {:?} vs {:?}",
        ground(&over_water),
        ground(&over_ice)
    );
}
