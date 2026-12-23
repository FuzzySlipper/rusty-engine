//! What casting from both faces must do, and must not: shade the foot of a
//! block, and not the surface that casts.

mod support;

use render_model::{
    LightDescriptor, LightShadowIntent, LightShadowSettings, RenderDiff, RenderHandle,
    RendererSettingsDescriptor, Transform,
};
use render_wgpu::{OffscreenTarget, RendererOptions};
use support::{box_mesh, camera, coloured_mesh, floor, instance, Harness, HEIGHT, WIDTH};

/// How far the camera stands off the sheet.
const STAND: f64 = 12.0;

/// A light over the sheet's middle, by name.
type Lit = (&'static str, fn(LightShadowIntent) -> LightDescriptor);

fn sun(shadow_intent: LightShadowIntent, soft: bool) -> LightDescriptor {
    LightDescriptor::Directional {
        color: [1.0; 3],
        intensity: 1.5,
        enabled: true,
        direction: [0.0, -1.0, 0.0],
        range: None,
        shadow_intent,
        shadow: LightShadowSettings {
            soft,
            ..Default::default()
        },
    }
}

fn lamp(shadow_intent: LightShadowIntent, soft: bool) -> LightDescriptor {
    LightDescriptor::Point {
        color: [1.0; 3],
        intensity: 60.0,
        enabled: true,
        position: [0.0, 6.0, 0.0],
        range: Some(40.0),
        decay: 2.0,
        shadow_intent,
        shadow: LightShadowSettings {
            soft,
            ..Default::default()
        },
    }
}

const LIGHTS: [Lit; 6] = [
    ("sky", |shadow_intent| LightDescriptor::Ambient {
        color: [1.0; 3],
        intensity: 1.0,
        enabled: true,
        shadow_intent,
        shadow: Default::default(),
        range: None,
    }),
    ("sun", |shadows| sun(shadows, false)),
    ("soft sun", |shadows| sun(shadows, true)),
    ("lamp", |shadows| lamp(shadows, false)),
    ("soft lamp", |shadows| lamp(shadows, true)),
    ("spot", |shadow_intent| LightDescriptor::Spot {
        color: [1.0; 3],
        intensity: 60.0,
        enabled: true,
        position: [0.0, 6.0, 0.0],
        direction: [0.0, -1.0, 0.0],
        range: Some(40.0),
        decay: 2.0,
        outer_angle_radians: 1.0,
        penumbra: 0.2,
        shadow_intent,
        shadow: Default::default(),
    }),
];

/// A sheet of ground tilted from level to nearly upright under each light
/// draws the same with shadows as without: nothing stands over it, so its
/// own depth must not shade it, in the narrow filter, the soft one or the
/// sky's wide one.
#[test]
fn a_tilted_sheet_does_not_shade_itself() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    let mut worst = Vec::new();
    for (name, light) in LIGHTS {
        for tilt in (5..=85).step_by(10) {
            let angle = (tilt as f32).to_radians();
            let mut render = |shadows| {
                harness.clear();
                let half = angle * 0.5;
                let mut ops = vec![RenderDiff::CreateLight {
                    handle: RenderHandle::new(90),
                    parent: None,
                    light: light(shadows),
                }];
                ops.extend(coloured_mesh("sheet", floor(60.0), [0.5, 0.5, 0.5, 1.0]));
                ops.push(instance(
                    1,
                    None,
                    "mesh/sheet",
                    Transform {
                        translation: [0.0; 3],
                        rotation: [half.sin(), 0.0, 0.0, half.cos()],
                        scale: [1.0; 3],
                    },
                ));
                harness.apply(ops);
                let angle = f64::from(tilt).to_radians();
                harness
                    .render(&camera(
                        [0.0, STAND * angle.cos(), STAND * angle.sin()],
                        0.0,
                        f64::from(tilt) - 90.0,
                    ))
                    .1
            };
            let open = render(LightShadowIntent::Disabled);
            let cast = render(LightShadowIntent::Requested);
            let mut darker = 0u8;
            let mut count = 0;
            for (a, b) in open.as_chunks::<4>().0.iter().zip(cast.as_chunks::<4>().0) {
                darker = darker.max(a[1].saturating_sub(b[1]));
                count += usize::from(a[1].saturating_sub(b[1]) > 2);
            }
            let middle = open[((HEIGHT / 2 * WIDTH + WIDTH / 2) * 4 + 1) as usize];
            if count > 0 {
                worst.push(format!(
                    "{name} at {tilt} degrees: {darker} of {middle}, {count} pixels"
                ));
            }
        }
    }
    assert!(worst.is_empty(), "{}", worst.join("\n"));
}

/// The block's height, and the sun's as the rise of its rays over a unit's
/// way: the block shades 1.5 m of the floor behind it.
const TALL: f32 = 0.5;
const RISE: f32 = 0.325;

/// The floor right behind a block that stands on it is dark under a low sun,
/// up to the block's foot, in a map whose texels are centimetres wide.
#[test]
fn a_low_sun_does_not_shine_in_at_a_blocks_foot() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    let mut ops = vec![RenderDiff::CreateLight {
        handle: RenderHandle::new(90),
        parent: None,
        light: LightDescriptor::Directional {
            color: [1.0; 3],
            intensity: 6.0,
            enabled: true,
            // From over -x.
            direction: [1.0, -RISE, 0.0],
            range: None,
            shadow_intent: LightShadowIntent::Requested,
            shadow: LightShadowSettings {
                resolution: 256,
                ..Default::default()
            },
        },
    }];
    ops.extend(coloured_mesh("floor", floor(40.0), [0.5, 0.5, 0.5, 1.0]));
    ops.extend(coloured_mesh(
        "block",
        box_mesh([-1.0, 0.0, -1.5], [0.0, TALL, 1.5], |_| 0),
        [0.5, 0.5, 0.5, 1.0],
    ));
    ops.push(instance(1, None, "mesh/floor", Transform::IDENTITY));
    ops.push(instance(2, None, "mesh/block", Transform::IDENTITY));
    harness.apply(ops);
    // From straight over the floor behind the block: the picture's right is
    // +x.
    let (over, up) = (0.8, 2.0);
    let picture = harness.render(&camera([over, up, 0.0], 0.0, -89.9)).1;
    let across = up * 2.0 * 30.0f64.to_radians().tan() / f64::from(HEIGHT);
    let green = |x: f32| {
        let column = f64::from(WIDTH) / 2.0 + (f64::from(x) - over) / across;
        picture[((HEIGHT / 2 * WIDTH + column as u32) * 4 + 1) as usize]
    };
    let lit = green(2.2);
    assert!(lit > 60, "the open floor is lit: {lit}");
    let row: Vec<u8> = (1..=50).map(|step| green(step as f32 * 0.02)).collect();
    assert!(row.iter().all(|&green| green < lit / 8), "{row:?} of {lit}");
}

/// How much darker a pixel along a join may draw, of its brightness.
const JOIN_SHARE: f32 = 0.1;

/// Where two walls and a floor meet, a lamp in the room draws the same with
/// shadows as without. A pixel on the join takes a point that lies on the
/// next wall, or with several samples a pixel a little behind it.
#[test]
fn a_rooms_joins_do_not_darken() {
    // With four samples a pixel some points lie farther behind the next wall
    // than the lookup steps toward the light: two or so a picture.
    for (samples, allowed) in [(1, 0), (4, 40)] {
        let mut harness = Harness::new(RendererOptions {
            default_world_lights: false,
            settings: RendererSettingsDescriptor {
                shadows: true,
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        });
        // Fine enough for a pixel to be narrower than the lamp's texels, as
        // on a screen.
        harness.target = OffscreenTarget::new(&harness.gpu, 1280, 720, samples);
        let slabs = [
            ("floor", [-4.5, -0.5, -4.5], [4.0, 0.0, 4.0]),
            ("left", [-4.5, -0.5, -4.5], [-4.0, 4.0, 4.0]),
            ("back", [-4.5, -0.5, -4.5], [4.0, 4.0, -4.0]),
        ];
        let mut render = |shadow_intent, yaw: f64| {
            harness.clear();
            let mut ops = vec![RenderDiff::CreateLight {
                handle: RenderHandle::new(90),
                parent: None,
                light: LightDescriptor::Point {
                    color: [1.0; 3],
                    intensity: 25.0,
                    enabled: true,
                    position: [-0.7, 1.9, -1.1],
                    range: Some(20.0),
                    decay: 2.0,
                    shadow_intent,
                    shadow: Default::default(),
                },
            }];
            for (index, (name, low, high)) in slabs.into_iter().enumerate() {
                ops.extend(coloured_mesh(
                    name,
                    box_mesh(low, high, |_| 0),
                    [0.5, 0.5, 0.5, 1.0],
                ));
                ops.push(instance(
                    index as u64 + 1,
                    None,
                    &format!("mesh/{name}"),
                    Transform::IDENTITY,
                ));
            }
            harness.apply(ops);
            harness.render(&camera([0.5, 1.6, 0.7], yaw, -14.0)).1
        };
        // A turn of the camera at a time, so the joins cross the pixels
        // differently.
        let mut dark = 0;
        for turn in 0..12 {
            let yaw = -46.0 + f64::from(turn) * 0.23;
            let open = render(LightShadowIntent::Disabled, yaw);
            let cast = render(LightShadowIntent::Requested, yaw);
            for (a, b) in open.as_chunks::<4>().0.iter().zip(cast.as_chunks::<4>().0) {
                dark += usize::from(f32::from(b[1]) < f32::from(a[1]) * (1.0 - JOIN_SHARE) - 1.0);
            }
        }
        assert!(
            dark <= allowed,
            "{dark} dark pixels, {samples} samples a pixel"
        );
    }
}
