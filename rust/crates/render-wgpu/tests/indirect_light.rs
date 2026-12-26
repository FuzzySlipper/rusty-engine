//! Indirect light (`probes.rs`): one probe volume baked from the scene's own
//! triangles and lights, standing in for the ambient rows and the sky's
//! light where it covers a surface. Same harness as `tests/screenshots.rs`.

mod support;

use render_model::RendererSettingsDescriptor;
use render_model::*;
use render_wgpu::{OffscreenTarget, RendererOptions};
use support::splat_glb::{splat_glb, Gaussian};
use support::*;

/// The scene's own lights only.
fn own_lights() -> Harness {
    Harness::new(RendererOptions {
        default_world_lights: false,
        ..RendererOptions::default()
    })
}

/// A room 8 m wide and deep and 4 m tall around the origin, its floor at
/// y = 0, each wall a slab whose inner face is the room's, with a
/// half-height divider across its middle. `roof` closes it.
fn room(harness: &mut Harness, roof: bool) {
    let mut stone = material("material/stone", [0.7, 0.7, 0.7, 1.0], None);
    stone.roughness = 1.0;
    let mut ops = vec![RenderDiff::DefineMaterial { material: stone }];
    let slabs: [([f32; 3], [f32; 3]); 7] = [
        ([-5.0, -1.0, -5.0], [5.0, 0.0, 5.0]),
        ([-5.0, 4.0, -5.0], [5.0, 5.0, 5.0]),
        ([-5.0, 0.0, -5.0], [-4.0, 4.0, 5.0]),
        ([4.0, 0.0, -5.0], [5.0, 4.0, 5.0]),
        ([-5.0, 0.0, -5.0], [5.0, 4.0, -4.0]),
        ([-5.0, 0.0, 4.0], [5.0, 4.0, 5.0]),
        ([-3.0, 0.0, 0.0], [3.0, 2.0, 0.2]),
    ];
    for (index, (min, max)) in slabs.iter().enumerate() {
        if index == 1 && !roof {
            continue;
        }
        let asset = format!("mesh/slab{index}");
        ops.push(static_mesh(
            &asset,
            box_mesh(*min, *max, |_| 0),
            "material/stone",
        ));
        ops.push(instance(
            10 + index as u64,
            None,
            &asset,
            transform([0.0; 3], 0.0, [1.0; 3]),
        ));
    }
    harness.apply(ops);
}

fn ambient(intensity: f32) -> RenderDiff {
    RenderDiff::CreateLight {
        handle: RenderHandle::new(1),
        parent: None,
        light: LightDescriptor::Ambient {
            color: [1.0, 1.0, 1.0],
            intensity,
            enabled: true,
            range: None,
            shadow_intent: LightShadowIntent::Disabled,
            shadow: Default::default(),
        },
    }
}

/// A torch under the roof on the far side of the divider from the camera.
fn torch() -> RenderDiff {
    RenderDiff::CreateLight {
        handle: RenderHandle::new(2),
        parent: None,
        light: LightDescriptor::Point {
            color: [1.0, 0.8, 0.6],
            intensity: 30.0,
            enabled: true,
            position: [0.0, 3.0, 2.5],
            range: Some(12.0),
            decay: 2.0,
            shadow_intent: LightShadowIntent::Disabled,
            shadow: Default::default(),
        },
    }
}

fn volume(ambient: IndirectAmbient, bounces: u32) -> RenderDiff {
    RenderDiff::Environment(EnvironmentOp::SetIndirectLight {
        indirect_light: Some(IndirectLightDescriptor {
            center: [0.0, 2.0, 0.0],
            extent: [3.5, 1.5, 3.5],
            spacing: 1.0,
            bounces,
            ambient,
            origin: [0; 3],
        }),
    })
}

const NO_VOLUME: RenderDiff = RenderDiff::Environment(EnvironmentOp::SetIndirectLight {
    indirect_light: None,
});

/// From the near half of the room, looking at the divider's near face,
/// which faces away from the torch.
fn at_the_divider() -> render_host_contracts::RendererCompositionCamera {
    camera([0.0, 1.0, -2.5], 180.0, 0.0)
}

const DIVIDER: (u32, u32) = (WIDTH / 2, HEIGHT / 2);

/// Bake the requested volume now and give its readout.
fn bake(harness: &mut Harness) -> render_wgpu::IndirectLightReadout {
    harness
        .renderer
        .bake_indirect_light_now()
        .expect("a volume is requested")
}

#[test]
fn a_closed_room_loses_the_ambient_sky_to_the_volume_a_floor_keeps_it_and_off_restores_the_frame() {
    let mut harness = own_lights();
    room(&mut harness, true);
    harness.apply(vec![ambient(0.6)]);
    let (_, before) = harness.render(&at_the_divider());
    let lit = rgb(&before, DIVIDER);
    assert!(lit[0] > 60, "the ambient light lights the divider: {lit:?}");

    harness.apply(vec![volume(IndirectAmbient::Sky, 1)]);
    let readout = bake(&mut harness);
    assert_eq!(readout.probes, 512 * readout.bricks);
    assert!(readout.triangles >= 7 * 12, "{readout:?}");
    assert_eq!(readout.bakes, 1);
    let dark = rgb(&harness.render(&at_the_divider()).1, DIVIDER);
    assert!(
        dark.iter().all(|c| *c <= 4),
        "no sky reaches a closed room: {dark:?}"
    );

    harness.apply(vec![volume(IndirectAmbient::Floor, 1)]);
    bake(&mut harness);
    let floor = rgb(&harness.render(&at_the_divider()).1, DIVIDER);
    assert!(
        (0..3).all(|c| (floor[c] - lit[c]).abs() <= 3),
        "a floor keeps the ambient light: {floor:?} vs {lit:?}"
    );

    harness.apply(vec![NO_VOLUME]);
    let (_, after) = harness.render(&at_the_divider());
    assert_eq!(after, before, "off draws exactly as before");
    assert!(!harness.renderer.indirect_light_readout().enabled);
}

/// The sky's light reaches the probes whether the volume bakes before the
/// first frame, as a tool asks, or beside the frames, as a game's does.
#[test]
fn the_skys_light_comes_through_an_open_roof_before_the_first_frame_and_after() {
    let floor = |bake_first: bool| {
        let mut harness = own_lights();
        room(&mut harness, false);
        harness.apply(vec![
            RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
                color: [0.5, 0.5, 0.5, 1.0],
            }),
            RenderDiff::Environment(EnvironmentOp::SetSkyLight {
                sky_light: Some(SkyLightDescriptor { intensity: 1.0 }),
            }),
            volume(IndirectAmbient::Sky, 1),
        ]);
        if bake_first {
            bake(&mut harness);
        } else {
            let started = std::time::Instant::now();
            while harness.renderer.indirect_light_readout().bakes == 0 {
                assert!(started.elapsed().as_secs() < 60, "the volume bakes");
                harness.render(&at_the_divider());
            }
        }
        rgb(&harness.render(&at_the_divider()).1, DIVIDER)
    };
    let (first, beside) = (floor(true), floor(false));
    assert!(first[0] > 60, "the sky lights the room: {first:?}");
    assert_eq!(first, beside);
}

/// Another thread that waits on the device may be the one to hear that the
/// sky's light has been read; the bake waits for it all the same.
#[test]
fn a_bake_now_bakes_while_another_thread_waits_on_the_device() {
    let mut harness = own_lights();
    room(&mut harness, false);
    harness.apply(lit_sky(0.5));
    harness.apply(vec![volume(IndirectAmbient::Sky, 1)]);
    followed(&mut harness);
    let over = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                let mut other = own_lights();
                while !over.load(std::sync::atomic::Ordering::Relaxed) {
                    other.render(&over_the_ground());
                }
            });
        }
        let missed = (0..200)
            .filter(|step| {
                let before = harness.renderer.indirect_light_readout().bakes;
                harness.apply(lit_sky(if step % 2 == 0 { 0.2 } else { 0.5 }));
                bake(&mut harness).bakes == before
            })
            .count();
        over.store(true, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(missed, 0, "bakes that did not happen, of 200");
    });
}

/// The sky changes as a bake that other changes kept waiting starts. The
/// bake still sees the last sky, whose light the new one's replaces over the
/// next frames, and the volume follows once it has.
#[test]
fn a_sky_that_changes_as_a_bake_starts_lights_the_volume() {
    let sky = |level: f32| {
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [level, level, level, 1.0],
        })
    };
    let settled = |changes: &[f32]| {
        let mut harness = own_lights();
        room(&mut harness, false);
        harness.apply(vec![
            sky(changes[0]),
            RenderDiff::Environment(EnvironmentOp::SetSkyLight {
                sky_light: Some(SkyLightDescriptor { intensity: 1.0 }),
            }),
            volume(IndirectAmbient::Sky, 1),
        ]);
        bake(&mut harness);
        harness.render(&at_the_divider());
        if let [_, next, last] = *changes {
            harness.apply(vec![sky(next)]);
            // As long as a scene that keeps changing holds a bake off.
            std::thread::sleep(std::time::Duration::from_millis(2100));
            harness.apply(vec![sky(last)]);
            // The sky's light is built over a few frames, and between two of
            // them nothing may be pending.
            let started = std::time::Instant::now();
            let mut still = 0;
            while still < 10 {
                harness.render(&at_the_divider());
                let pending = harness.renderer.indirect_light_readout().pending;
                still = if pending { 0 } else { still + 1 };
                assert!(started.elapsed().as_secs() < 60, "the volume bakes");
            }
        }
        rgb(&harness.render(&at_the_divider()).1, DIVIDER)
    };
    let (changed, fresh) = (settled(&[0.1, 0.2, 0.5]), settled(&[0.5]));
    assert_eq!(changed, fresh);
}

/// The sun as a light of its own, this many degrees past noon.
fn sun_at(degrees: f32, intensity: f32) -> LightDescriptor {
    let (sin, cos) = degrees.to_radians().sin_cos();
    LightDescriptor::Directional {
        color: [1.0, 0.9, 0.8],
        intensity,
        enabled: true,
        direction: [sin, -cos, 0.0],
        range: None,
        shadow_intent: LightShadowIntent::Disabled,
        shadow: Default::default(),
    }
}

/// A sky this bright whose light is on.
fn lit_sky(level: f32) -> Vec<RenderDiff> {
    vec![
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [level, level, level, 1.0],
        }),
        RenderDiff::Environment(EnvironmentOp::SetSkyLight {
            sky_light: Some(SkyLightDescriptor { intensity: 1.0 }),
        }),
    ]
}

/// The roofless room under a sky and a sun, not yet baked.
fn sunlit_room(level: f32, degrees: f32) -> Harness {
    let mut harness = own_lights();
    room(&mut harness, false);
    harness.apply(lit_sky(level));
    harness.apply(vec![
        RenderDiff::CreateLight {
            handle: RenderHandle::new(2),
            parent: None,
            light: sun_at(degrees, 1.0),
        },
        volume(IndirectAmbient::Sky, 1),
    ]);
    harness
}

/// The picture once the sky's light, which is built over several frames, and
/// the volume follow the scene.
fn followed(harness: &mut Harness) -> Vec<u8> {
    for _ in 0..2 {
        bake(harness);
        for _ in 0..10 {
            harness.render(&at_the_divider());
        }
    }
    assert!(!harness.renderer.indirect_light_readout().pending);
    harness.render(&at_the_divider()).1
}

/// A frame after `changes`: whether the volume is to rebake.
fn rebakes_after(harness: &mut Harness, changes: Vec<RenderDiff>) -> bool {
    harness.apply(changes);
    harness.render(&at_the_divider());
    harness.renderer.indirect_light_readout().pending
}

/// A sun that turns or dims slowly and a sky that brightens slowly rebake the
/// volume each time that adds up; one that jumps rebakes it at once.
#[test]
fn a_sun_and_a_sky_that_change_slowly_rebake_as_it_adds_up_and_a_jump_at_once() {
    let turned = |degrees, intensity| {
        vec![RenderDiff::UpdateLight {
            handle: RenderHandle::new(2),
            light: sun_at(degrees, intensity),
        }]
    };
    let mut harness = sunlit_room(0.5, 0.0);
    followed(&mut harness);
    let mut steps = |change: &dyn Fn(f32) -> Vec<RenderDiff>| {
        let mut rebaked = Vec::new();
        for step in 1..=10 {
            if rebakes_after(&mut harness, change(step as f32)) {
                rebaked.push(step);
                followed(&mut harness);
            }
        }
        followed(&mut harness);
        rebaked
    };
    // Five hundredths of the light is 2.9 degrees.
    assert_eq!(steps(&|step| turned(0.7 * step, 1.0)), [5, 10]);
    assert_eq!(steps(&|step| turned(7.0, 1.0 - 0.011 * step)), [5, 10]);
    assert_eq!(steps(&|step| lit_sky(0.5 + 0.006 * step)), [5, 10]);
    for jump in [turned(60.0, 0.89), turned(60.0, 0.0), lit_sky(0.05)] {
        assert!(rebakes_after(&mut harness, jump));
        followed(&mut harness);
    }
}

/// Once the sun and the sky are still, the volume has their light, however
/// little they moved since it was last baked.
#[test]
fn a_sun_and_a_sky_that_stop_moving_leave_their_own_light() {
    let mut moved = sunlit_room(0.5, 40.0);
    followed(&mut moved);
    for step in 1..=4 {
        let mut changes = lit_sky(0.5 - 0.005 * step as f32);
        changes.push(RenderDiff::UpdateLight {
            handle: RenderHandle::new(2),
            light: sun_at(40.0 + 0.6 * step as f32, 1.0),
        });
        assert!(!rebakes_after(&mut moved, changes), "{step}");
    }
    let mut fresh = sunlit_room(0.48, 42.4);
    assert!(followed(&mut moved) == followed(&mut fresh));
}

/// Draws until the volume has nothing left to bake.
fn drawn_until_baked(harness: &mut Harness) {
    let started = std::time::Instant::now();
    loop {
        harness.render(&at_the_divider());
        if !harness.renderer.indirect_light_readout().pending {
            return;
        }
        assert!(started.elapsed().as_secs() < 60, "the volume bakes");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// A bake that starts while the sky's light is still an earlier one's leaves
/// the volume with that light: the sky's next step adds to the one it missed.
#[test]
fn a_sky_that_drifts_as_a_bake_starts_counts_from_the_light_the_bake_read() {
    drifts_as_a_bake_starts(Vec::new());
}

/// The same where the sky's light is taken from a capture of the sky with its
/// clouds, which comes some frames after the sky.
#[test]
fn a_clouded_sky_that_drifts_as_a_bake_starts_counts_from_the_light_the_bake_read() {
    drifts_as_a_bake_starts(vec![RenderDiff::Environment(EnvironmentOp::SetClouds {
        clouds: Some(CloudsDescriptor {
            coverage: 0.5,
            drift: [0.0, 0.0],
            altitude: 1500.0,
            scale: 600.0,
            color: [1.0; 3],
            thickness: 0.0,
            kind: CloudKind::Stratus,
            twilight_degrees: 0.0,
            pixel_metres: 0.0,
            shade_steps: 0,
            edge_sharpness: 0.0,
            detail_erosion: 0.0,
            ..Default::default()
        }),
    })]);
}

fn drifts_as_a_bake_starts(over_the_sky: Vec<RenderDiff>) {
    let mut harness = sunlit_room(0.5, 0.0);
    harness.apply(over_the_sky);
    followed(&mut harness);
    let turn = |degrees| {
        vec![RenderDiff::UpdateLight {
            handle: RenderHandle::new(2),
            light: sun_at(degrees, 1.0),
        }]
    };
    assert!(rebakes_after(&mut harness, turn(60.0)));
    // The bake is due in the frame that first shows the next sky.
    std::thread::sleep(std::time::Duration::from_millis(400));
    harness.apply(lit_sky(0.524));
    drawn_until_baked(&mut harness);
    assert!(!rebakes_after(&mut harness, lit_sky(0.525)));
    assert!(rebakes_after(&mut harness, lit_sky(0.548)));
    // Once more, and the sky stays there: it is still to be baked.
    followed(&mut harness);
    assert!(rebakes_after(&mut harness, turn(0.0)));
    std::thread::sleep(std::time::Duration::from_millis(400));
    harness.apply(lit_sky(0.53));
    drawn_until_baked(&mut harness);
    let bakes = |harness: &mut Harness| {
        for _ in 0..10 {
            harness.render(&at_the_divider());
        }
        bake(harness).bakes
    };
    let before = harness.renderer.indirect_light_readout().bakes;
    assert_eq!(bakes(&mut harness), before + 1);
    assert_eq!(bakes(&mut harness), before + 1);
}

/// What drifted before a bake of every brick is in that bake: nothing bakes
/// again once it has kept still.
#[test]
fn a_sky_that_drifted_and_went_out_bakes_once() {
    let mut harness = sunlit_room(0.5, 0.0);
    followed(&mut harness);
    assert!(!rebakes_after(&mut harness, lit_sky(0.49)));
    let off = RenderDiff::Environment(EnvironmentOp::SetSkyLight { sky_light: None });
    assert!(rebakes_after(&mut harness, vec![off]));
    drawn_until_baked(&mut harness);
    let bakes = harness.renderer.indirect_light_readout().bakes;
    // Longer than a drift has to keep still.
    let started = std::time::Instant::now();
    while started.elapsed().as_secs() < 11 {
        assert!(!rebakes_after(&mut harness, Vec::new()));
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(harness.renderer.indirect_light_readout().bakes, bakes);
}

/// A sky with its light off lights no probe, so it rebakes none.
#[test]
fn a_sky_whose_light_is_off_rebakes_nothing() {
    let mut harness = own_lights();
    room(&mut harness, false);
    harness.apply(vec![volume(IndirectAmbient::Sky, 1)]);
    bake(&mut harness);
    let sky = RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
        color: [0.9, 0.2, 0.1, 1.0],
    });
    assert!(!rebakes_after(&mut harness, vec![sky]));
    assert!(rebakes_after(&mut harness, lit_sky(0.5)));
}

/// The texture a sky shows, defined again, rebakes by the sky's light alone.
#[test]
fn a_new_picture_in_the_sky_rebakes_only_while_its_light_is_on() {
    let mut harness = own_lights();
    room(&mut harness, false);
    let picture = |harness: &mut Harness, color: [u8; 4]| RenderDiff::DefineTexture {
        texture: (harness.resources).texture(
            "texture/sky",
            8,
            4,
            &color.repeat(8 * 4),
            TextureWrap::Clamp,
        ),
    };
    let red = picture(&mut harness, [200, 30, 30, 255]);
    harness.apply(vec![
        red,
        RenderDiff::Environment(EnvironmentOp::SetSkyBackground {
            background: Some(SkyBackgroundDescriptor {
                texture: "texture/sky".to_owned(),
                blend: None,
            }),
        }),
        volume(IndirectAmbient::Sky, 1),
    ]);
    bake(&mut harness);
    let blue = picture(&mut harness, [30, 30, 200, 255]);
    assert!(!rebakes_after(&mut harness, vec![blue]));
    harness.apply(vec![RenderDiff::Environment(EnvironmentOp::SetSkyLight {
        sky_light: Some(SkyLightDescriptor { intensity: 1.0 }),
    })]);
    followed(&mut harness);
    let green = picture(&mut harness, [30, 200, 30, 255]);
    assert!(rebakes_after(&mut harness, vec![green]));
}

/// What rebakes some probes while the sky changes slowly lights them by the
/// sky the others have, or the edge between them would show.
#[test]
fn probes_that_rebake_while_the_sky_changes_slowly_keep_the_light_of_the_others() {
    let begun = std::time::Instant::now();
    let rebaked_under = |level: f32| loop {
        assert!(begun.elapsed().as_secs() < 120, "the probes bake quickly");
        let mut harness = own_lights();
        ground_with_bricks(&mut harness);
        harness.apply(lit_sky(0.5));
        harness.apply(vec![torch_at(3, None, CORNER)]);
        let first = bake(&mut harness);
        // The first frame makes the pipelines, which may take a busy machine
        // seconds.
        harness.render(&over_the_ground());
        let started = std::time::Instant::now();
        harness.apply(lit_sky(level));
        harness.apply(vec![torch_burning(3, [-19.0, 2.0, -20.0], 1.0)]);
        while harness.renderer.indirect_light_readout().bakes == first.bakes {
            assert!(started.elapsed().as_secs() < 60, "the probes bake");
            harness.render(&over_the_ground());
        }
        let after = harness.renderer.indirect_light_readout();
        if started.elapsed().as_secs() >= 10 {
            // By then every probe bakes for what drifted. Once more.
            continue;
        }
        assert_few(&after);
        harness.apply(lit_sky(0.5));
        for _ in 0..10 {
            harness.render(&over_the_ground());
        }
        break harness.render(&camera([-13.0, 2.0, -16.0], 0.0, -40.0)).1;
    };
    assert!(rebaked_under(0.48) == rebaked_under(0.5));
}

const HALL_ROOF: u64 = 11;

/// A closed hall 80 m wide and deep and 20 m high about `x`, and the sky over
/// it; a volume of `extent` about `center`.
fn hall(harness: &mut Harness, x: f32, center: [f32; 3], extent: [f32; 3]) {
    let mut stone = material("material/stone", [0.7, 0.7, 0.7, 1.0], None);
    stone.roughness = 1.0;
    let mut ops = vec![
        RenderDiff::DefineMaterial { material: stone },
        ambient(0.6),
        RenderDiff::Environment(EnvironmentOp::SetIndirectLight {
            indirect_light: Some(IndirectLightDescriptor {
                center,
                extent,
                spacing: 2.0,
                bounces: 1,
                ambient: IndirectAmbient::Sky,
                origin: [0; 3],
            }),
        }),
    ];
    let slabs: [([f32; 3], [f32; 3]); 6] = [
        ([-40.0, 0.0, -40.0], [40.0, 1.0, 40.0]),
        ([-40.0, 20.0, -40.0], [40.0, 21.0, 40.0]),
        ([-41.0, 0.0, -40.0], [-40.0, 21.0, 40.0]),
        ([40.0, 0.0, -40.0], [41.0, 21.0, 40.0]),
        ([-40.0, 0.0, -41.0], [40.0, 21.0, -40.0]),
        ([-40.0, 0.0, 40.0], [40.0, 21.0, 41.0]),
    ];
    for (index, (min, max)) in slabs.iter().enumerate() {
        let asset = format!("mesh/hall{index}");
        let mesh = box_mesh(*min, *max, |_| 0);
        ops.push(static_mesh(&asset, mesh, "material/stone"));
        let at = transform([x, 0.0, 0.0], 0.0, [1.0; 3]);
        ops.push(instance(10 + index as u64, None, &asset, at));
    }
    harness.apply(ops);
}

/// The hall's floor as a camera in it sees it.
fn hall_floor(harness: &mut Harness, x: f64) -> [i32; 3] {
    let down = camera([x + 4.0, 6.0, 8.0], 0.0, -60.0);
    rgb(&harness.render(&down).1, (WIDTH / 2, HEIGHT / 2))
}

/// The hall is far wider than the volume's box, and keeps the bricks its box
/// has none of: a ray from the box that reaches the roof beyond it finds no
/// sky there.
#[test]
fn a_roof_that_crosses_the_edge_of_the_box_keeps_the_sky_out() {
    let mut harness = own_lights();
    hall(&mut harness, 0.0, [8.0, 9.0, 8.0], [6.0, 9.0, 6.0]);
    let readout = bake(&mut harness);
    assert_eq!(readout.bricks, readout.bricks_sheltered, "{readout:?}");
    assert!(readout.bricks >= 6 * 6 * 2, "{readout:?}");
    let floor = hall_floor(&mut harness, 0.0);
    assert!(
        floor.iter().all(|c| *c <= 4),
        "no sky reaches a closed hall: {floor:?}"
    );
}

/// The square an ambient light's sky looks down over is one more shadow
/// layer. Once the probes shade what is sheltered in it, nothing needs it, but
/// for the weather, or an ambient light that is a floor.
#[test]
fn the_skys_square_is_not_drawn_where_the_probes_shade_it() {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..Default::default()
        },
        ..RendererOptions::default()
    });
    room(&mut harness, true);
    let sky = |sky_centre| match ambient(0.6) {
        RenderDiff::CreateLight {
            handle,
            parent,
            light:
                LightDescriptor::Ambient {
                    color,
                    intensity,
                    enabled,
                    range,
                    shadow,
                    ..
                },
        } => RenderDiff::CreateLight {
            handle,
            parent,
            light: LightDescriptor::Ambient {
                color,
                intensity,
                enabled,
                range,
                shadow_intent: LightShadowIntent::Requested,
                shadow: LightShadowSettings {
                    sky_centre,
                    ..shadow
                },
            },
        },
        _ => unreachable!("an ambient light"),
    };
    harness.apply(vec![sky([0.0; 3])]);
    let mut layers = |ops: Vec<RenderDiff>| {
        harness.apply(ops);
        harness.renderer.bake_indirect_light_now();
        harness.render(&at_the_divider());
        harness.renderer.shadow_report().layers
    };
    assert_eq!(layers(Vec::new()), 1, "without a volume");
    assert_eq!(layers(vec![volume(IndirectAmbient::Sky, 1)]), 0);
    let wet = |wetness| {
        vec![RenderDiff::Environment(EnvironmentOp::SetWetness {
            wetness,
        })]
    };
    let rain = WetnessDescriptor {
        wetness: 0.5,
        puddles: 0.0,
        frozen: 0.0,
    };
    assert_eq!(layers(wet(Some(rain))), 1, "rain falls in the open");
    assert_eq!(layers(wet(None)), 0);
    assert_eq!(layers(vec![volume(IndirectAmbient::Floor, 1)]), 1);
    assert_eq!(layers(vec![volume(IndirectAmbient::Sky, 1)]), 0);
    let away = sky([2000.0, 0.0, 0.0]);
    let RenderDiff::CreateLight { handle, .. } = away else {
        unreachable!("an ambient light")
    };
    let moved = vec![RenderDiff::Destroy { handle }, away];
    assert_eq!(layers(moved), 1, "no probes where the light has its square");
}

/// The volume's box is at the player and the hall 240 m off (#12228): it is
/// dark as from inside, keeps its light while the box comes and goes, and
/// what an opened roof lets in shows from there.
#[test]
fn a_hall_far_from_the_box_is_dark_and_brightens_when_its_roof_opens() {
    let mut harness = own_lights();
    let (at, extent) = ([0.0, 9.0, 8.0], [6.0, 9.0, 6.0]);
    hall(&mut harness, 240.0, at, extent);
    let far = bake(&mut harness);
    assert!(far.bricks_sheltered > 50, "{far:?}");
    assert!(
        far.bricks > far.bricks_sheltered,
        "the box has its own: {far:?}"
    );
    let dark = hall_floor(&mut harness, 240.0);
    assert!(dark.iter().all(|c| *c <= 4), "a dark hall: {dark:?}");

    // To the hall and back: its bricks were baked and stay.
    for x in [240.0, 0.0] {
        harness.apply(vec![RenderDiff::Environment(
            EnvironmentOp::SetIndirectLight {
                indirect_light: Some(IndirectLightDescriptor {
                    center: [x, at[1], at[2]],
                    extent,
                    spacing: 2.0,
                    bounces: 1,
                    ambient: IndirectAmbient::Sky,
                    origin: [0; 3],
                }),
            },
        )]);
        let there = bake(&mut harness);
        // At the hall there is nothing left to bake, and back at the start
        // the box's own bricks.
        let baked = u32::from(x == 0.0);
        assert_eq!(there.bakes, far.bakes + baked, "x = {x}: {there:?}");
        let own = far.bricks - far.bricks_sheltered;
        assert!(x > 0.0 || there.last_batch_bricks == own, "{there:?}");
        assert_eq!(hall_floor(&mut harness, 240.0), dark, "x = {x}");
    }

    // The roof slides off by half, seen in the frames alone, as in a product.
    let bakes = harness.renderer.indirect_light_readout().bakes;
    harness.apply(vec![RenderDiff::Update {
        handle: RenderHandle::new(HALL_ROOF),
        transform: Some(transform([240.0, 0.0, 50.0], 0.0, [1.0; 3])),
        material: None,
        visible: None,
        metadata: None,
    }]);
    let started = std::time::Instant::now();
    while harness.renderer.indirect_light_readout().bakes == bakes {
        assert!(started.elapsed().as_secs() < 60, "the hall bakes");
        harness.render(&camera([0.0, 6.0, 8.0], -90.0, 0.0));
    }
    let open = hall_floor(&mut harness, 240.0);
    assert!(open.iter().all(|c| *c > 40), "the sky comes in: {open:?}");
}

#[test]
fn a_wall_thinner_than_the_spacing_keeps_the_sky_beyond_it_out_of_a_closed_room() {
    // 1 m walls under probes 2 m apart that reach past them: the probes
    // outside see the sky, and a trilinear sample at the walls' inner faces
    // would read them across the wall, a fragment's as well as a bounce's.
    let mut harness = own_lights();
    room(&mut harness, true);
    harness.apply(vec![ambient(0.6)]);
    // The probes at each metre against the walls.
    for (place, bounces) in (0..8).flat_map(|place| [(place, 1), (place, 4)]) {
        let origin = [place & 1, place >> 1 & 1, place >> 2];
        harness.apply(vec![
            NO_VOLUME,
            RenderDiff::Environment(EnvironmentOp::SetIndirectLight {
                indirect_light: Some(IndirectLightDescriptor {
                    center: [0.0, 2.0, 0.0],
                    extent: [7.0, 4.0, 7.0],
                    spacing: 2.0,
                    bounces,
                    ambient: IndirectAmbient::Sky,
                    origin,
                }),
            }),
        ]);
        if !bake(&mut harness).walls {
            // A software adapter's one-read encoding samples across walls.
            not_run::not_run("the grid of this adapter samples across walls");
            return;
        }
        // Looking into a corner: two walls, the floor and the roof.
        let (_, frame) = harness.render(&camera([2.5, 2.0, 2.5], 225.0, -10.0));
        let mean = frame
            .chunks(4)
            .map(|texel| texel[..3].iter().map(|c| f64::from(*c)).sum::<f64>() / 3.0)
            .sum::<f64>()
            / f64::from(WIDTH * HEIGHT);
        assert!(
            mean < 3.0,
            "the sky leaks through the walls: mean {mean:.2} after {bounces} bounces at {origin:?}"
        );
    }
}

/// The wall of a hollow tower whose roof stands out over it: the probes inside
/// under the roof meet a wall farther out than those below them do. What is
/// outside of the tower's own wall is still not behind the roof's.
#[test]
fn a_wall_under_eaves_does_not_take_the_dark_behind_it() {
    let mut harness = own_lights();
    // Four walls around the middle between two heights.
    let shell = |half: f32, thick: f32, low: f32, high: f32| {
        let inner = half - thick;
        [
            ([-half, low, -half], [-inner, high, half]),
            ([inner, low, -half], [half, high, half]),
            ([-inner, low, -half], [inner, high, -inner]),
            ([-inner, low, inner], [inner, high, half]),
        ]
    };
    let slabs = [
        shell(2.1, 0.4, 0.0, 3.0),
        shell(2.85, 1.15, 3.0, 3.2),
        shell(2.85, 0.4, 3.2, 5.0),
    ];
    let ends = [
        ([-2.1, -0.4, -2.1], [2.1, 0.0, 2.1]),
        ([-2.85, 5.0, -2.85], [2.85, 5.4, 2.85]),
    ];
    let mut stone = material("material/stone", [0.7, 0.7, 0.7, 1.0], None);
    stone.roughness = 1.0;
    let mut ops = vec![
        RenderDiff::DefineMaterial { material: stone },
        ambient(0.6),
        RenderDiff::Environment(EnvironmentOp::SetIndirectLight {
            indirect_light: Some(IndirectLightDescriptor {
                center: [0.0, 2.5, 0.0],
                extent: [4.5, 4.0, 4.5],
                spacing: 1.0,
                bounces: 1,
                ambient: IndirectAmbient::Sky,
                origin: [0; 3],
            }),
        }),
    ];
    for (index, (min, max)) in slabs.iter().flatten().chain(&ends).enumerate() {
        let asset = format!("mesh/tower{index}");
        let mesh = box_mesh(*min, *max, |_| 0);
        ops.push(static_mesh(&asset, mesh, "material/stone"));
        let at = transform([0.0; 3], 0.0, [1.0; 3]);
        ops.push(instance(10 + index as u64, None, &asset, at));
    }
    harness.apply(ops);
    if !bake(&mut harness).walls {
        not_run::not_run("the grid of this adapter samples across walls");
        return;
    }
    let (_, frame) = harness.render(&camera([9.0, 2.0, 0.0], -90.0, 0.0));
    // Down the wall from the roof to its foot.
    let wall = (66..140).map(|y| rgb(&frame, (WIDTH / 2, y))[0]);
    let (darkest, brightest) = (wall.clone().min().unwrap(), wall.max().unwrap());
    assert!(
        darkest * 3 > brightest * 2,
        "the light on the wall goes from {darkest} to {brightest}"
    );
}

#[test]
fn a_torch_bounces_off_the_room_onto_a_face_it_cannot_reach() {
    let mut harness = own_lights();
    room(&mut harness, true);
    harness.apply(vec![torch()]);
    let unlit = rgb(&harness.render(&at_the_divider()).1, DIVIDER);
    assert!(
        unlit.iter().all(|c| *c <= 2),
        "the divider faces away from the torch: {unlit:?}"
    );

    harness.apply(vec![volume(IndirectAmbient::Sky, 2)]);
    let readout = bake(&mut harness);
    let bounced = rgb(&harness.render(&at_the_divider()).1, DIVIDER);
    assert!(
        bounced[0] >= 12,
        "the torch's light bounces off the roof and walls onto it: {bounced:?} {readout:?}"
    );
    assert!(
        bounced[0] > bounced[2],
        "and keeps the torch's warmth: {bounced:?}"
    );
}

/// The world's origin moves by no whole number of bricks, and the room, its
/// torch, the volume and the camera with it: the light is where it was in the
/// next frame, nothing bakes, and what changes later still does.
#[test]
fn a_world_origin_that_moves_leaves_the_light_as_it_was() {
    const BY: f32 = 157.0;
    let mut harness = own_lights();
    room(&mut harness, true);
    let RenderDiff::Environment(EnvironmentOp::SetIndirectLight {
        indirect_light: Some(light),
    }) = volume(IndirectAmbient::Sky, 2)
    else {
        unreachable!()
    };
    let volume = |light| {
        RenderDiff::Environment(EnvironmentOp::SetIndirectLight {
            indirect_light: Some(light),
        })
    };
    let torch = |x: f32, share: f32| RenderDiff::UpdateLight {
        handle: RenderHandle::new(2),
        light: LightDescriptor::Point {
            color: [1.0, 0.8, 0.6],
            intensity: 30.0 * share,
            enabled: true,
            position: [x + 0.3, 3.0, 2.5],
            range: Some(12.0),
            decay: 2.0,
            shadow_intent: LightShadowIntent::Disabled,
            shadow: Default::default(),
        },
    };
    harness.apply(vec![self::torch(), torch(0.0, 1.0), volume(light)]);
    let baked = bake(&mut harness);
    let (_, before) = harness.render(&at_the_divider());

    let mut moved: Vec<RenderDiff> = (10..17)
        .map(|handle| RenderDiff::Update {
            handle: RenderHandle::new(handle),
            transform: Some(transform([-BY, 0.0, 0.0], 0.0, [1.0; 3])),
            material: None,
            visible: None,
            metadata: None,
        })
        .collect();
    moved.push(torch(-BY, 1.0));
    moved.push(volume(IndirectLightDescriptor {
        center: [light.center[0] - BY, light.center[1], light.center[2]],
        origin: [157, 0, 0],
        ..light
    }));
    harness.apply(moved);
    let there = camera([f64::from(-BY), 1.0, -2.5], 180.0, 0.0);
    let (_, after) = harness.render(&there);
    let apart = before.iter().zip(&after).map(|(a, b)| a.abs_diff(*b)).max();
    assert!(apart <= Some(1), "{apart:?} levels apart");
    let readout = harness.renderer.indirect_light_readout();
    assert_eq!((readout.bakes, readout.pending), (baked.bakes, false));

    // A flicker is one still, and the torch gone is a change.
    harness.apply(vec![torch(-BY, 0.95)]);
    harness.render(&there);
    assert!(!harness.renderer.indirect_light_readout().pending);
    harness.apply(vec![RenderDiff::Destroy {
        handle: RenderHandle::new(2),
    }]);
    harness.render(&there);
    assert_eq!(bake(&mut harness).bakes, baked.bakes + 1);
    let dark = rgb(&harness.render(&there).1, DIVIDER);
    assert!(dark.iter().all(|c| *c <= 4), "a closed room: {dark:?}");
}

#[test]
fn an_open_roof_lets_the_ambient_sky_into_the_room() {
    let mut harness = own_lights();
    room(&mut harness, false);
    harness.apply(vec![ambient(0.6)]);
    let lit = rgb(&harness.render(&at_the_divider()).1, DIVIDER);
    harness.apply(vec![volume(IndirectAmbient::Sky, 1)]);
    bake(&mut harness);
    let open = rgb(&harness.render(&at_the_divider()).1, DIVIDER);
    assert!(
        open[0] >= 12 && open[0] <= lit[0] - 12,
        "the divider sees part of the sky: {open:?} under an open sky of {lit:?}"
    );
}

/// What a worker had ready only after the volume baked is a change of the
/// scene when it is taken in, though nothing else is.
#[test]
fn a_roof_taken_in_after_the_bake_keeps_the_sky_out() {
    let mut harness = own_lights();
    room(&mut harness, false);
    harness.settle = false;
    let RenderDiff::DefineStaticMesh { mut asset } = static_mesh(
        "mesh/roof",
        box_mesh([-5.0, 4.0, -5.0], [5.0, 5.0, 5.0], |_| 0),
        "material/stone",
    ) else {
        unreachable!("a static mesh");
    };
    asset.deferred = true;
    harness.apply(vec![
        ambient(0.6),
        volume(IndirectAmbient::Sky, 1),
        RenderDiff::DefineStaticMesh { asset },
        instance(11, None, "mesh/roof", Transform::IDENTITY),
    ]);
    drawn_until_baked(&mut harness);
    let open = rgb(&harness.render(&at_the_divider()).1, DIVIDER);
    assert!(open[0] >= 12, "the divider sees part of the sky: {open:?}");

    assert!(harness.renderer.settle_prepared().is_empty());
    drawn_until_baked(&mut harness);
    let closed = rgb(&harness.render(&at_the_divider()).1, DIVIDER);
    assert!(
        closed.iter().all(|c| *c <= 4),
        "no sky reaches a closed room: {closed:?}"
    );
}

/// Open ground 60 m across under the ambient sky, and a volume of 32 bricks
/// (4 × 2 × 4 cells of 16 m) over its middle.
fn ground_with_bricks(harness: &mut Harness) -> IndirectLightDescriptor {
    let mut stone = material("material/ground", [0.6, 0.6, 0.6, 1.0], None);
    stone.roughness = 1.0;
    harness.apply(vec![
        RenderDiff::DefineMaterial { material: stone },
        static_mesh(
            "mesh/ground",
            box_mesh([-30.0, -1.0, -30.0], [30.0, 0.0, 30.0], |_| 0),
            "material/ground",
        ),
        instance(30, None, "mesh/ground", transform([0.0; 3], 0.0, [1.0; 3])),
        ambient(0.6),
    ]);
    let descriptor = IndirectLightDescriptor {
        center: [0.0, 2.0, 0.0],
        extent: [24.0, 4.0, 24.0],
        spacing: 2.0,
        bounces: 1,
        ambient: IndirectAmbient::Sky,
        origin: [0; 3],
    };
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::SetIndirectLight {
            indirect_light: Some(descriptor),
        },
    )]);
    descriptor
}

/// A small change baked the probes that see it alone.
fn assert_few(baked: &render_wgpu::IndirectLightReadout) {
    let probes = baked.last_batch_probes;
    assert!(
        baked.last_batch_bricks == 0 && (1..baked.probes / 8).contains(&probes),
        "{baked:?}"
    );
}

/// Looking down at the ground a few metres ahead from the volume's middle.
fn over_the_ground() -> render_host_contracts::RendererCompositionCamera {
    camera([0.0, 2.0, 2.0], 0.0, -40.0)
}

#[test]
fn an_edit_rebakes_only_the_bricks_it_reaches_and_a_torch_those_within_its_range() {
    let mut harness = own_lights();
    ground_with_bricks(&mut harness);
    let first = bake(&mut harness);
    assert_eq!(first.bricks, 32);
    assert_eq!(first.last_batch_bricks, 32, "{first:?}");
    assert!(!first.pending);
    let (_, before) = harness.render(&over_the_ground());

    // A crate in one corner: its cell and those around it rebake, 2 × 2 × 2
    // of the 4 × 2 × 4.
    harness.apply(vec![
        static_mesh(
            "mesh/crate",
            box_mesh([19.0, 0.0, 19.0], [21.0, 2.0, 21.0], |_| 0),
            "material/ground",
        ),
        instance(31, None, "mesh/crate", transform([0.0; 3], 0.0, [1.0; 3])),
    ]);
    harness.render(&over_the_ground());
    let edited = bake(&mut harness);
    assert_eq!(edited.last_batch_bricks, 8, "{edited:?}");
    assert_eq!(edited.bakes, 2);
    let (_, after) = harness.render(&over_the_ground());
    assert_eq!(
        rgb(&after, DIVIDER),
        rgb(&before, DIVIDER),
        "the ground under the camera, bricks away, is untouched"
    );

    // A torch with a 6 m range in the opposite corner: the bricks within its
    // range and one around, 3 × 2 × 3.
    harness.apply(vec![RenderDiff::CreateLight {
        handle: RenderHandle::new(3),
        parent: None,
        light: LightDescriptor::Point {
            color: [1.0, 0.7, 0.4],
            intensity: 20.0,
            enabled: true,
            position: [-20.0, 2.0, -20.0],
            range: Some(6.0),
            decay: 2.0,
            shadow_intent: LightShadowIntent::Disabled,
            shadow: Default::default(),
        },
    }]);
    harness.render(&over_the_ground());
    let lit = bake(&mut harness);
    assert_eq!(lit.last_batch_bricks, 18, "{lit:?}");
}

#[test]
fn moving_the_volume_bakes_only_what_it_newly_covers_and_keeps_drawing() {
    let mut harness = own_lights();
    let descriptor = ground_with_bricks(&mut harness);
    bake(&mut harness);
    let (_, before) = harness.render(&over_the_ground());
    // One brick east: the probes still covered keep their values and the
    // frame does not flicker while the new cells bake.
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::SetIndirectLight {
            indirect_light: Some(IndirectLightDescriptor {
                center: [16.0, 2.0, 0.0],
                ..descriptor
            }),
        },
    )]);
    let (_, during) = harness.render(&over_the_ground());
    let moved = bake(&mut harness);
    assert_eq!(moved.bricks, 32);
    assert_eq!(moved.last_batch_bricks, 8, "the new column: {moved:?}");
    let (_, after) = harness.render(&over_the_ground());
    for (name, frame) in [("during", &during), ("after", &after)] {
        let (now, was) = (rgb(frame, DIVIDER), rgb(&before, DIVIDER));
        assert!(
            (0..3).all(|c| (now[c] - was[c]).abs() <= 1),
            "{name}: {now:?} vs {was:?}"
        );
    }
}

/// A frame starts a bake once the scene has been still for a quarter of a
/// second, which any frame may come after on a busy machine. One asked for
/// then takes that one's bricks over.
#[test]
fn a_bake_asked_for_while_a_frames_own_runs_bakes_its_bricks_too() {
    let still = std::time::Duration::from_millis(250);
    let mut harness = own_lights();
    let descriptor = ground_with_bricks(&mut harness);
    bake(&mut harness);
    harness.render(&over_the_ground());
    let east = |harness: &mut Harness, x: f32| {
        harness.apply(vec![RenderDiff::Environment(
            EnvironmentOp::SetIndirectLight {
                indirect_light: Some(IndirectLightDescriptor {
                    center: [x, 2.0, 0.0],
                    ..descriptor
                }),
            },
        )]);
        std::thread::sleep(still);
        harness.render(&over_the_ground());
    };
    east(&mut harness, 16.0);
    let moved = bake(&mut harness);
    assert_eq!(moved.last_batch_bricks, 8, "{moved:?}");
    assert!(!moved.pending, "{moved:?}");

    // Bricks marked since the frame's bake began are baked with its own.
    east(&mut harness, 32.0);
    harness.apply(vec![
        static_mesh(
            "mesh/crate",
            box_mesh([19.0, 0.0, 19.0], [21.0, 2.0, 21.0], |_| 0),
            "material/ground",
        ),
        instance(31, None, "mesh/crate", transform([0.0; 3], 0.0, [1.0; 3])),
    ]);
    harness.render(&over_the_ground());
    let both = bake(&mut harness);
    assert_eq!(both.bricks_pending, 0, "{both:?}");
    assert!(!both.pending, "{both:?}");
}

#[test]
fn a_part_moving_between_bricks_rebakes_where_it_left_and_where_it_went() {
    let mut harness = own_lights();
    ground_with_bricks(&mut harness);
    harness.apply(vec![
        static_mesh(
            "mesh/crate",
            box_mesh([-1.0, 0.0, -1.0], [1.0, 2.0, 1.0], |_| 0),
            "material/ground",
        ),
        instance(
            31,
            None,
            "mesh/crate",
            transform([20.0, 0.0, 20.0], 0.0, [1.0; 3]),
        ),
    ]);
    bake(&mut harness);
    // Across the volume: the corner it left and the corner it reaches both
    // rebake, 8 bricks each.
    harness.apply(vec![RenderDiff::Update {
        handle: RenderHandle::new(31),
        transform: Some(transform([-20.0, 0.0, -20.0], 0.0, [1.0; 3])),
        material: None,
        visible: None,
        metadata: None,
    }]);
    harness.render(&over_the_ground());
    let moved = bake(&mut harness);
    assert_eq!(moved.last_batch_bricks, 16, "{moved:?}");
    // One comes on a cart in the first corner: only the bricks there do, and
    // not those in the middle, where it would stand without the cart.
    harness.apply(vec![
        group(40, None, transform([20.0, 0.0, 20.0], 0.0, [1.0; 3])),
        instance(
            41,
            Some(40),
            "mesh/crate",
            transform([0.0; 3], 0.0, [1.0; 3]),
        ),
    ]);
    harness.render(&over_the_ground());
    let came = bake(&mut harness);
    assert_eq!(came.last_batch_bricks, 8, "{came:?}");
}

/// A coarser crate in a finer one's place leaves the light as it is, and
/// takes the bricks' reading over: once it goes for good, they rebake.
#[test]
fn another_level_of_detail_rebakes_nothing_until_what_it_draws_is_gone() {
    let mut harness = own_lights();
    ground_with_bricks(&mut harness);
    let at = |x| transform([x, 0.0, 20.0], 0.0, [1.0; 3]);
    let mesh = |high| box_mesh([-1.0, 0.0, -1.0], [1.0, high, 1.0], |_| 0);
    harness.apply(vec![
        static_mesh("mesh/fine", mesh(2.0), "material/ground"),
        instance(31, None, "mesh/fine", at(20.0)),
    ]);
    bake(&mut harness);
    let [fine, coarse] = [31, 32].map(RenderHandle::new);
    let rebakes = |harness: &mut Harness, changes| {
        harness.apply(changes);
        harness.render(&over_the_ground());
        harness.renderer.indirect_light_readout().pending
    };
    let coarser = || {
        vec![
            RenderDiff::ChangeDetail {
                handles: vec![fine, coarse],
                coarse: Vec::new(),
            },
            // As a scene's chunks are made: a node, and then its mesh.
            RenderDiff::Create {
                handle: coarse,
                parent: None,
                node: RenderNode {
                    transform: at(20.0),
                    ..RenderNode::new(Geometry::Cube)
                },
            },
            RenderDiff::ReplaceMeshPayload {
                handle: coarse,
                payload: mesh(2.25),
            },
            RenderDiff::Destroy { handle: fine },
        ]
    };
    assert!(!rebakes(&mut harness, coarser()));
    assert!(!rebakes(&mut harness, Vec::new()));
    assert!(rebakes(
        &mut harness,
        vec![RenderDiff::Destroy { handle: coarse }]
    ));
    let gone = bake(&mut harness);
    assert_eq!(gone.last_batch_bricks, 8, "{gone:?}");
    // Drawn finer again it changes nothing, while the light is from before
    // the coarse one came, and bakes again once the light is from that.
    let finer = |handle: u64| {
        vec![
            RenderDiff::ChangeDetail {
                handles: vec![coarse, RenderHandle::new(handle)],
                coarse: vec![coarse],
            },
            instance(handle, None, "mesh/fine", at(20.0)),
            RenderDiff::Destroy { handle: coarse },
        ]
    };
    assert!(rebakes(
        &mut harness,
        vec![instance(31, None, "mesh/fine", at(20.0))]
    ));
    bake(&mut harness);
    assert!(!rebakes(&mut harness, coarser()));
    assert!(!rebakes(&mut harness, finer(31)));
    assert!(!rebakes(&mut harness, coarser()));
    assert!(rebakes(
        &mut harness,
        vec![instance(33, None, "mesh/fine", at(20.0))]
    ));
    bake(&mut harness);
    assert!(rebakes(&mut harness, finer(31)));
    let finer = bake(&mut harness);
    assert_eq!(finer.last_batch_bricks, 8, "{finer:?}");
    harness.apply(
        [31, 33]
            .map(|one| RenderDiff::Destroy {
                handle: RenderHandle::new(one),
            })
            .into(),
    );
    harness.render(&over_the_ground());
    bake(&mut harness);
    // One that came, and changed its level before a frame drew it.
    harness.apply(vec![instance(31, None, "mesh/fine", at(20.0))]);
    assert!(rebakes(&mut harness, coarser()));
    let came = bake(&mut harness);
    assert_eq!(came.last_batch_bricks, 8, "{came:?}");
}

/// The node `handle` at `x` along x, scaled by `scale`.
fn moved(handle: u64, x: f64, scale: [f32; 3]) -> RenderDiff {
    RenderDiff::Update {
        handle: RenderHandle::new(handle),
        transform: Some(transform([x as f32, 0.0, 0.0], 0.0, scale)),
        material: None,
        visible: None,
        metadata: None,
    }
}

/// What has not moved between two frames this far apart has stood.
const STOOD: std::time::Duration = std::time::Duration::from_millis(500);

/// After `rest`, draws each of these changes in a frame of its own: what the
/// light is after each. Both again if two frames were so far apart that what
/// moves had stood, as they can be on a busy machine.
fn in_quick_frames<const N: usize>(
    harness: &mut Harness,
    rest: impl Fn(&mut Harness),
    changes: [Vec<RenderDiff>; N],
) -> [render_wgpu::IndirectLightReadout; N] {
    let started = std::time::Instant::now();
    loop {
        rest(harness);
        let (mut quick, mut drawn) = (true, None::<std::time::Instant>);
        let light = changes.clone().map(|change| {
            harness.apply(change);
            quick &= drawn.is_none_or(|drawn| drawn.elapsed() < STOOD);
            drawn = Some(std::time::Instant::now());
            harness.render(&over_the_ground());
            harness.renderer.indirect_light_readout()
        });
        if quick {
            return light;
        }
        assert!(started.elapsed().as_secs() < 60, "the frames are quick");
    }
}

/// A roof that slides to and fro by a few centimetres is out of the bake as it
/// does: the room bakes once as if it were open, however long it goes on, and
/// once more when the roof has stood for half a second.
#[test]
fn a_part_that_keeps_moving_is_left_out_of_the_bake_until_it_has_stood() {
    const ROOF: u64 = 11;
    let mut harness = own_lights();
    room(&mut harness, true);
    harness.apply(vec![ambient(1.0), volume(IndirectAmbient::Sky, 1)]);
    let mut shut = bake(&mut harness);
    let level = |harness: &mut Harness| rgb(&harness.render(&at_the_divider()).1, DIVIDER)[0];
    let dark = level(&mut harness);

    let started = std::time::Instant::now();
    // When the last frame began, and since when the room is baked as if open.
    let (mut drawn, mut open) = (started, None::<std::time::Instant>);
    let mut step = 0;
    while step % 4 > 0 || open.is_none_or(|open| open.elapsed().as_secs() < 1) {
        assert!(started.elapsed().as_secs() < 60, "the room bakes");
        step += 1;
        let slides = moved(ROOF, 0.05 * f64::from(step % 4), [1.0; 3]);
        harness.apply(vec![slides]);
        let late = drawn.elapsed() >= STOOD;
        drawn = std::time::Instant::now();
        let level = level(&mut harness);
        let light = harness.renderer.indirect_light_readout();
        if late {
            // It has stood since the last frame. Once more from the start.
            shut = bake(&mut harness);
            open = None;
        } else if open.is_some() {
            assert!(level > dark + 40, "{level} of {dark}");
            let now = (light.moving, light.bakes, light.pending);
            assert_eq!(now, (1, shut.bakes + 1, false));
        } else if light.bakes > shut.bakes {
            open = Some(drawn);
        }
    }

    while {
        level(&mut harness);
        harness.renderer.indirect_light_readout().moving > 0
    } {
        assert!(drawn.elapsed().as_secs() < 60, "it comes back");
    }
    assert!(drawn.elapsed() >= STOOD, "{:?}", drawn.elapsed());
    while harness.renderer.indirect_light_readout().pending {
        assert!(drawn.elapsed().as_secs() < 60, "the room bakes");
        level(&mut harness);
    }
    assert_eq!(level(&mut harness), dark);
    let closed = harness.renderer.indirect_light_readout();
    assert_eq!(closed.bakes, shut.bakes + 2, "{closed:?}");

    // A bake asked for has it where it is, though it moves.
    let started = std::time::Instant::now();
    while harness.renderer.indirect_light_readout().moving == 0 {
        assert!(started.elapsed().as_secs() < 60, "it moves");
        step += 1;
        let slides = moved(ROOF, 0.05 * f64::from(step % 4), [1.0; 3]);
        harness.apply(vec![slides]);
        level(&mut harness);
    }
    harness.apply(vec![moved(ROOF, 0.0, [1.0; 3])]);
    harness.render(&at_the_divider());
    let asked = bake(&mut harness);
    assert_eq!((asked.moving, asked.pending), (0, false), "{asked:?}");
    assert_eq!(level(&mut harness), dark);
}

/// Draws until nothing is to bake.
fn drawn_until_rested(harness: &mut Harness) -> render_wgpu::IndirectLightReadout {
    let started = std::time::Instant::now();
    loop {
        harness.render(&over_the_ground());
        let light = harness.renderer.indirect_light_readout();
        if !light.pending {
            return light;
        }
        assert!(started.elapsed().as_secs() < 60, "{light:?}");
    }
}

/// A crate set down bakes the probes that see it, and leaves the light that a
/// bake of all with it has. So does one asked for, however far the frame's own
/// is by then.
#[test]
fn a_part_that_comes_bakes_the_probes_that_see_it() {
    let red = [0.8, 0.1, 0.1, 1.0];
    let mut whole = own_lights();
    ground_with_bricks(&mut whole);
    let (_, bare) = whole.render(&beside_the_crate());
    crate_of(&mut whole, red);
    bake(&mut whole);
    let (_, wanted) = whole.render(&beside_the_crate());
    let apart = |frame: &[u8], other: &[u8]| {
        let channels = frame.iter().zip(other);
        channels.map(|(a, b)| a.abs_diff(*b)).max()
    };
    for asked in [false, true] {
        let mut harness = own_lights();
        ground_with_bricks(&mut harness);
        bake(&mut harness);
        harness.render(&beside_the_crate());
        crate_of(&mut harness, red);
        harness.render(&beside_the_crate());
        if asked {
            // The scene has been still for long enough: this frame starts one.
            std::thread::sleep(std::time::Duration::from_millis(300));
            harness.render(&beside_the_crate());
            let baked = bake(&mut harness);
            assert_eq!((baked.bakes, baked.pending), (2, false), "{baked:?}");
        } else {
            assert_few(&drawn_until_rested(&mut harness));
        }
        let (_, frame) = harness.render(&beside_the_crate());
        assert!(
            apart(&frame, &wanted) <= Some(1),
            "{asked}: {:?}",
            apart(&frame, &wanted)
        );
    }
    assert!(apart(&bare, &wanted) > Some(1));
}

/// A shot comes, is elsewhere in every frame after and goes where it hits: no
/// brick bakes for it.
#[test]
fn a_part_that_comes_and_flies_on_bakes_nothing() {
    const SHOT: u64 = 40;
    let mut harness = own_lights();
    ground_with_bricks(&mut harness);
    let shot = box_mesh([0.0; 3], [0.4; 3], |_| 0);
    harness.apply(vec![static_mesh("mesh/shot", shot, "material/ground")]);
    bake(&mut harness);
    let at = |x| transform([x, 1.0, 0.0], 0.0, [1.0; 3]);
    let flies = |step: u8| vec![moved(SHOT, f64::from(step), [1.0; 3])];
    let hits = RenderDiff::Destroy {
        handle: RenderHandle::new(SHOT),
    };
    let before = std::cell::Cell::new(0);
    in_quick_frames(
        &mut harness,
        |harness| before.set(drawn_until_rested(harness).bakes),
        [
            vec![instance(SHOT, None, "mesh/shot", at(0.0))],
            flies(1),
            flies(2),
            flies(3),
            flies(4),
            vec![hits],
        ],
    );
    let after = drawn_until_rested(&mut harness);
    assert_eq!((after.bakes, after.moving), (before.get(), 0), "{after:?}");
}

/// What shines for a moment and fades, as a shot does where it hits, bakes
/// nothing. A lamp switched on is taken in once it has kept its light for a
/// quarter of a second, and one switched off is out at once.
#[test]
fn a_flash_bakes_nothing_and_a_lamp_that_stays_on_does() {
    let mut harness = own_lights();
    ground_with_bricks(&mut harness);
    bake(&mut harness);
    let view = camera([-13.0, 2.0, -16.0], 0.0, -40.0);
    let dark = harness.render(&view).1;
    let draw = |harness: &mut Harness, change: RenderDiff| {
        harness.apply(vec![change]);
        harness.render(&over_the_ground());
        harness.renderer.indirect_light_readout()
    };
    let out = || RenderDiff::Destroy {
        handle: RenderHandle::new(3),
    };
    // One that goes on changing for two seconds is taken in as well: longer
    // than four quick frames, and not than slow ones.
    let before = std::cell::Cell::new(0);
    in_quick_frames(
        &mut harness,
        |harness| before.set(drawn_until_rested(harness).bakes),
        [
            vec![torch_at(3, None, CORNER)],
            vec![torch_burning(3, CORNER, 0.5)],
            vec![torch_burning(3, CORNER, 0.2)],
            vec![out()],
        ],
    );
    let after = drawn_until_rested(&mut harness);
    let baked = before.get();
    assert_eq!(after.bakes, baked, "{after:?}");

    let on = std::time::Instant::now();
    draw(&mut harness, torch_at(3, None, CORNER));
    let lit = drawn_until_rested(&mut harness);
    assert!(on.elapsed().as_millis() >= 250, "{:?}", on.elapsed());
    assert_eq!(lit.bakes, baked + 1, "{lit:?}");
    assert_few(&lit);
    draw(&mut harness, out());
    let unlit = drawn_until_rested(&mut harness);
    assert_eq!(unlit.bakes, baked + 2, "{unlit:?}");
    assert!(harness.render(&view).1 == dark);
}

/// A part moved, or given another shape, once stays in the bake, and so does
/// one that somebody can be inside of however often it is: a ship's hold keeps
/// the sky out as it sails.
#[test]
fn a_part_placed_once_or_with_room_inside_stays_in_the_bake() {
    let (hull, plank, cloth) = ((31, [2.5; 3]), (32, [2.5, 2.5, 1.0]), (33, [1.0; 3]));
    let mut harness = own_lights();
    ground_with_bricks(&mut harness);
    let cube = |lift: f32| box_mesh([0.0; 3], [1.0, 1.0 + lift, 1.0], |_| 0);
    harness.apply(vec![static_mesh("mesh/cube", cube(0.0), "material/ground")]);
    for (handle, scale) in [hull, plank, cloth] {
        let at = transform([0.0; 3], 0.0, scale);
        harness.apply(vec![instance(handle, None, "mesh/cube", at)]);
    }
    bake(&mut harness);
    let draw = |harness: &mut Harness, ops: Vec<RenderDiff>| {
        harness.apply(ops);
        harness.render(&over_the_ground());
        harness.renderer.indirect_light_readout().moving
    };
    let placed = |(handle, scale): (u64, [f32; 3]), x: f64| moved(handle, x, scale);
    let waved = |step: u32| RenderDiff::ReplaceMeshPayload {
        handle: RenderHandle::new(cloth.0),
        payload: cube(0.1 * step as f32),
    };
    // The first shape of its own takes a mesh from its asset's: it comes.
    draw(&mut harness, vec![waved(0)]);
    let stand = || std::thread::sleep(std::time::Duration::from_millis(600));
    let step = |step| {
        let x = 0.1 * f64::from(step);
        vec![placed(hull, x), placed(plank, x), waved(step)]
    };
    let stood = |harness: &mut Harness| {
        stand();
        assert_eq!(draw(harness, Vec::new()), 0, "they stand");
    };
    let light = in_quick_frames(&mut harness, stood, [step(1), step(2), step(3)]);
    let moving = light.map(|light| light.moving);
    assert_eq!(moving, [0, 2, 2], "the plank and the cloth");

    // Placed, and placed again once it has stood, though nothing was drawn
    // meanwhile: twice placed once.
    stood(&mut harness);
    assert_eq!(draw(&mut harness, vec![placed(plank, 0.6)]), 0);
    stand();
    assert_eq!(draw(&mut harness, vec![placed(plank, 0.9)]), 0);
}

/// A crate in one corner of the ground, drawn with its own material.
fn crate_of(harness: &mut Harness, color: [f32; 4]) {
    let mut paint = material("material/crate", color, None);
    paint.roughness = 1.0;
    harness.apply(vec![
        RenderDiff::DefineMaterial { material: paint },
        static_mesh(
            "mesh/crate",
            box_mesh([19.0, 0.0, 19.0], [21.0, 2.0, 21.0], |_| 0),
            "material/crate",
        ),
        instance(31, None, "mesh/crate", transform([0.0; 3], 0.0, [1.0; 3])),
    ]);
}

/// Looking down past the crate at the ground beside it.
fn beside_the_crate() -> render_host_contracts::RendererCompositionCamera {
    camera([16.0, 3.0, 16.0], 135.0, -30.0)
}

#[test]
fn a_material_rebakes_only_the_bricks_of_the_parts_drawing_it() {
    let mut harness = own_lights();
    ground_with_bricks(&mut harness);
    crate_of(&mut harness, [0.6, 0.6, 0.6, 1.0]);
    let first = bake(&mut harness);
    let (_, grey) = harness.render(&beside_the_crate());

    // A material nothing draws yet, as a streamed chunk's new terrain
    // palette defines one: nothing rebakes.
    harness.apply(vec![RenderDiff::DefineMaterial {
        material: material("material/unused", [0.2, 0.4, 0.8, 1.0], None),
    }]);
    harness.render(&beside_the_crate());
    let unused = bake(&mut harness);
    assert_eq!(unused.bakes, first.bakes, "{unused:?}");
    assert!(!unused.pending, "{unused:?}");

    // The crate painted red: its cell and the cells around
    // it rebake, 2 × 2 × 2 of the 4 × 2 × 4, and the light settles as a
    // volume baked with the red crate from the start does.
    crate_of(&mut harness, [0.9, 0.1, 0.1, 1.0]);
    harness.render(&beside_the_crate());
    let red = bake(&mut harness);
    assert_eq!(red.bakes, first.bakes + 1, "{red:?}");
    assert_eq!(red.last_batch_bricks, 8, "{red:?}");
    let (_, repainted) = harness.render(&beside_the_crate());
    let mut fresh = own_lights();
    ground_with_bricks(&mut fresh);
    crate_of(&mut fresh, [0.9, 0.1, 0.1, 1.0]);
    bake(&mut fresh);
    let (_, baked_red) = fresh.render(&beside_the_crate());
    assert_ne!(repainted, grey);
    assert_eq!(repainted, baked_red);
}

/// Copies of `asset` at these places and scales, near mesh and far.
fn planted(handle: u64, asset: &str, copies: &[([f32; 3], f32)]) -> RenderDiff {
    let instances = copies.iter().map(|(translation, scale)| ScatterInstance {
        translation: *translation,
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: *scale,
        tint: [1.0; 3],
        rank: 0.5,
    });
    RenderDiff::CreateScatterPatch {
        handle: RenderHandle::new(handle),
        parent: None,
        patch: ScatterPatchDescriptor {
            asset: asset.to_owned(),
            material_overrides: Vec::new(),
            instances: instances.collect(),
            fade: Default::default(),
            shadow_casting: ShadowCasting::Cast,
            lods: vec![ScatterLod {
                asset: asset.to_owned(),
                material_overrides: Vec::new(),
                start: 20.0,
                size: 0.0,
                impostor: None,
            }],
            lod_band: 0.0,
            lod_size_band: 0.0,
            casters: Vec::new(),
            thinning: Default::default(),
        },
    }
}

/// [`planted`], with another mesh from 200 m on.
fn planted_with_far(asset: &str, far: &str, copies: &[([f32; 3], f32)]) -> RenderDiff {
    let mut planted = planted(40, asset, copies);
    if let RenderDiff::CreateScatterPatch { patch, .. } = &mut planted {
        patch.lods[0].asset = far.to_owned();
        patch.lods[0].start = 200.0;
    }
    planted
}

/// The crown of a tree, 6 m wide and 3 m above its root.
fn tree() -> Vec<RenderDiff> {
    let mut leaves = material("material/tree", [0.3, 0.4, 0.2, 1.0], None);
    leaves.roughness = 1.0;
    let crown = box_mesh([-3.0, 3.0, -3.0], [3.0, 5.0, 3.0], |_| 0);
    vec![
        RenderDiff::DefineMaterial { material: leaves },
        static_mesh("mesh/tree", crown, "material/tree"),
    ]
}

#[test]
fn planted_trees_shade_the_ground_as_trees_of_their_own_do_and_one_that_goes_lights_its_place() {
    const TREES: [([f32; 3], f32); 3] = [
        ([20.0, 0.0, 20.0], 1.0),
        ([14.0, 0.0, 22.0], 0.8),
        ([-20.0, 0.0, -20.0], 1.0),
    ];
    let under_the_crown = camera([16.0, 1.5, 16.0], 135.0, -30.0);
    let scene = |trees: Vec<RenderDiff>| {
        let mut harness = own_lights();
        ground_with_bricks(&mut harness);
        harness.apply(tree());
        harness.apply(trees);
        bake(&mut harness);
        harness
    };
    let shot = |mut harness: Harness| harness.render(&under_the_crown).1;
    let open = shot(scene(Vec::new()));
    let own = (TREES.iter().zip(40..))
        .map(|((at, scale), handle)| {
            instance(handle, None, "mesh/tree", transform(*at, 0.0, [*scale; 3]))
        })
        .collect();
    let own = shot(scene(own));
    let planted_there = |trees: &[([f32; 3], f32)]| planted(40, "mesh/tree", trees);
    let field = shot(scene(vec![planted_there(&TREES)]));
    let differs = |a: &[u8], b: &[u8]| a.iter().zip(b).filter(|(a, b)| a.abs_diff(**b) > 1).count();
    assert!(differs(&own, &open) > own.len() / 10, "the trees shade it");
    assert_eq!(differs(&own, &field), 0);

    // The patch made again without the last: only the bricks round that one.
    let mut harness = scene(vec![planted_there(&TREES)]);
    harness.apply(vec![
        RenderDiff::Destroy {
            handle: RenderHandle::new(40),
        },
        planted_there(&TREES[..2]),
    ]);
    harness.render(&under_the_crown);
    let readout = bake(&mut harness);
    assert_eq!(readout.last_batch_bricks, 8, "{readout:?}");
}

/// A sprite far off is no mesh to bake from, however few its triangles are.
#[test]
fn a_tree_of_many_triangles_that_ends_in_a_sprite_shades_the_ground_as_without_it() {
    const TREES: [([f32; 3], f32); 1] = [([20.0, 0.0, 20.0], 1.0)];
    // More than the bake asks for of a level it need not take.
    const ACROSS: u32 = 225;
    let line = |at: u32| at as f32 / ACROSS as f32 * 6.0 - 3.0;
    let points = (0..=ACROSS).flat_map(|z| (0..=ACROSS).map(move |x| [line(x), 3.0, line(z)]));
    let row = ACROSS + 1;
    let squares = (0..ACROSS).flat_map(|z| (0..ACROSS).map(move |x| z * row + x));
    let crown = plain_payload(
        points.flatten().collect(),
        [0.0, -1.0, 0.0].repeat((row * row) as usize),
        (squares.flat_map(|at| [at, at + 1, at + row + 1, at, at + row + 1, at + row])).collect(),
    );
    let mut sprite = floor(4.0);
    sprite.billboard = true;
    let under_the_crown = camera([16.0, 1.5, 16.0], 135.0, -30.0);
    let shot = |trees: Option<RenderDiff>| {
        let mut harness = own_lights();
        ground_with_bricks(&mut harness);
        harness.apply(tree());
        harness.apply(vec![
            static_mesh("mesh/fine", crown.clone(), "material/tree"),
            static_mesh("mesh/sprite", sprite.clone(), "material/tree"),
        ]);
        harness.apply(trees.into_iter().collect());
        bake(&mut harness);
        harness.render(&under_the_crown).1
    };
    let of = |near, far| shot(Some(planted_with_far(near, far, &TREES)));
    let alone = of("mesh/fine", "mesh/fine");
    let differs = |a: &[u8], b: &[u8]| a.iter().zip(b).filter(|(a, b)| a.abs_diff(**b) > 1).count();
    assert!(differs(&alone, &shot(None)) > alone.len() / 10, "it shades");
    assert_eq!(differs(&alone, &of("mesh/fine", "mesh/sprite")), 0);
}

#[test]
fn a_change_the_bake_does_not_read_rebakes_nothing() {
    let mut harness = own_lights();
    ground_with_bricks(&mut harness);
    crate_of(&mut harness, [0.6, 0.6, 0.6, 1.0]);
    // Held in the hand: placed about the camera, not in the world.
    let mut held = instance(32, None, "mesh/crate", transform([0.0; 3], 0.0, [0.1; 3]));
    if let RenderDiff::CreateStaticMeshInstance { instance, .. } = &mut held {
        instance.layer = RenderLayer::Viewmodel;
    }
    harness.apply(vec![held]);
    harness.render(&over_the_ground());
    bake(&mut harness);
    let update = |handle, at: [f32; 3], visible| RenderDiff::Update {
        handle: RenderHandle::new(handle),
        transform: Some(transform(at, 0.0, [1.0; 3])),
        material: None,
        visible,
        metadata: None,
    };
    let mut flipbook = material("material/crate", [0.6, 0.6, 0.6, 1.0], None);
    flipbook.roughness = 1.0;
    flipbook.texture_transform = Some(MaterialTextureTransformDescriptor {
        scale: [0.25, 1.0],
        offset: [0.5, 0.0],
    });
    let scattered = planted(33, "mesh/crate", &[([10.0, 0.0, 10.0], 0.5)]);
    let mut sprite = floor(4.0);
    sprite.billboard = true;
    let look = "material/bush";
    harness.apply(vec![
        RenderDiff::DefineMaterial {
            material: material(look, [0.3, 0.4, 0.2, 1.0], None),
        },
        static_mesh("mesh/bush", sprite, look),
    ]);
    let sprites = planted(34, "mesh/bush", &[([10.0, 0.0, 10.0], 1.0)]);
    for (what, change) in [
        ("held, it sways", update(32, [0.0, 0.1, 0.0], None)),
        ("placed where it is", update(31, [0.0; 3], None)),
        (
            "its texture steps on",
            RenderDiff::DefineMaterial { material: flipbook },
        ),
        ("scattered, too small to shade a place", scattered),
        ("scattered sprites, however large", sprites),
    ] {
        harness.apply(vec![change]);
        harness.render(&over_the_ground());
        let readout = harness.renderer.indirect_light_readout();
        assert!(!readout.pending, "{what}: {readout:?}");
    }
    for (what, change) in [
        ("hidden", update(31, [0.0; 3], Some(false))),
        ("shown", update(31, [0.0; 3], Some(true))),
        ("moved a little", update(31, [0.0, 0.1, 0.0], None)),
    ] {
        harness.apply(vec![change]);
        harness.render(&over_the_ground());
        let readout = bake(&mut harness);
        assert_eq!(readout.last_batch_bricks, 8, "{what}: {readout:?}");
    }
}

#[test]
fn removing_one_of_two_identical_torches_rebakes_their_bricks() {
    let mut harness = own_lights();
    ground_with_bricks(&mut harness);
    let torch = |handle: u64| RenderDiff::CreateLight {
        handle: RenderHandle::new(handle),
        parent: None,
        light: LightDescriptor::Point {
            color: [1.0, 0.7, 0.4],
            intensity: 20.0,
            enabled: true,
            position: [-20.0, 2.0, -20.0],
            range: Some(6.0),
            decay: 2.0,
            shadow_intent: LightShadowIntent::Disabled,
            shadow: Default::default(),
        },
    };
    harness.apply(vec![torch(3), torch(4)]);
    bake(&mut harness);
    harness.apply(vec![RenderDiff::Destroy {
        handle: RenderHandle::new(4),
    }]);
    harness.render(&over_the_ground());
    let dimmed = bake(&mut harness);
    assert_eq!(dimmed.last_batch_bricks, 18, "{dimmed:?}");
}

#[test]
fn the_upload_bytes_are_the_last_frames_and_zero_when_nothing_uploaded() {
    let mut harness = own_lights();
    ground_with_bricks(&mut harness);
    bake(&mut harness);
    harness.render(&over_the_ground());
    let uploaded = harness.renderer.indirect_light_readout();
    assert!(uploaded.upload_bytes > 0, "{uploaded:?}");
    harness.render(&over_the_ground());
    let idle = harness.renderer.indirect_light_readout();
    assert_eq!(idle.upload_bytes, 0, "{idle:?}");
}

/// A torch with a 6 m range, by itself or under `parent`.
fn torch_at(handle: u64, parent: Option<u64>, position: [f32; 3]) -> RenderDiff {
    RenderDiff::CreateLight {
        handle: RenderHandle::new(handle),
        parent: parent.map(RenderHandle::new),
        light: LightDescriptor::Point {
            color: [1.0, 0.7, 0.4],
            intensity: 20.0,
            enabled: true,
            position,
            range: Some(6.0),
            decay: 2.0,
            shadow_intent: LightShadowIntent::Disabled,
            shadow: Default::default(),
        },
    }
}

#[test]
fn a_torch_its_parent_moves_or_hides_rebakes_where_it_was_and_where_it_is() {
    let mut harness = own_lights();
    ground_with_bricks(&mut harness);
    harness.apply(vec![
        group(40, None, transform([0.0; 3], 0.0, [1.0; 3])),
        torch_at(3, Some(40), [-20.0, 2.0, -20.0]),
        torch_at(4, None, [20.0, 2.0, -20.0]),
    ]);
    harness.render(&over_the_ground());
    bake(&mut harness);
    // The parent carries the torch from one corner to the opposite one:
    // 3 × 2 × 3 bricks around each, sharing the middle 2 × 2 × 2. The other
    // torch is not a change.
    harness.apply(vec![RenderDiff::Update {
        handle: RenderHandle::new(40),
        transform: Some(transform([40.0, 0.0, 40.0], 0.0, [1.0; 3])),
        material: None,
        visible: None,
        metadata: None,
    }]);
    harness.render(&over_the_ground());
    let moved = bake(&mut harness);
    assert_eq!(moved.last_batch_bricks, 28, "{moved:?}");
    // Hidden with its parent, it no longer lights its bricks.
    harness.apply(vec![RenderDiff::Update {
        handle: RenderHandle::new(40),
        transform: None,
        material: None,
        visible: Some(false),
        metadata: None,
    }]);
    harness.render(&over_the_ground());
    let hidden = bake(&mut harness);
    assert_eq!(hidden.last_batch_bricks, 18, "{hidden:?}");
}

const CORNER: [f32; 3] = [-20.0, 2.0, -20.0];

/// A torch of [`torch_at`] moved to `position`, as bright as `share` of it.
fn torch_burning(handle: u64, position: [f32; 3], share: f32) -> RenderDiff {
    RenderDiff::UpdateLight {
        handle: RenderHandle::new(handle),
        light: LightDescriptor::Point {
            color: [1.0, 0.7, 0.4],
            intensity: 20.0 * share,
            enabled: true,
            position,
            range: Some(6.0),
            decay: 2.0,
            shadow_intent: LightShadowIntent::Disabled,
            shadow: Default::default(),
        },
    }
}

/// A frame after the torch in the corner burns as bright as `share`: whether
/// its bricks are to rebake.
fn rebakes(harness: &mut Harness, share: f32) -> bool {
    harness.apply(vec![torch_burning(3, CORNER, share)]);
    harness.render(&over_the_ground());
    harness.renderer.indirect_light_readout().pending
}

#[test]
fn a_torch_that_flickers_rebakes_nothing_and_one_that_changes_rebakes_its_bricks() {
    let mut harness = own_lights();
    ground_with_bricks(&mut harness);
    harness.apply(vec![torch_at(3, None, [-20.0, 2.0, -20.0])]);
    // Baked at its dimmest, the flame is 24% of a level away at its brightest.
    for baked_at in [0.88, 1.12, 1.0] {
        rebakes(&mut harness, baked_at);
        bake(&mut harness);
        for step in 0..60 {
            let share = 1.0 + 0.12 * (step as f32 * 0.7).sin();
            assert!(!rebakes(&mut harness, share), "{baked_at} to {share}");
        }
        rebakes(&mut harness, 2.0);
        bake(&mut harness);
    }
    // Dimmed for good, put out, lit and recoloured: each rebakes its bricks.
    rebakes(&mut harness, 1.0);
    bake(&mut harness);
    for share in [0.7, 0.0, 1.0] {
        assert!(rebakes(&mut harness, share), "{share}");
        let baked = bake(&mut harness);
        assert_eq!(baked.last_batch_bricks, 18, "{share}: {baked:?}");
    }
    let mut blue = torch_burning(3, CORNER, 1.0);
    if let RenderDiff::UpdateLight {
        light: LightDescriptor::Point { color, .. },
        ..
    } = &mut blue
    {
        *color = [0.4, 0.7, 1.0];
    }
    harness.apply(vec![blue]);
    harness.render(&over_the_ground());
    assert_eq!(bake(&mut harness).last_batch_bricks, 18);
}

#[test]
fn a_torch_that_fades_slowly_rebakes_though_another_rebakes_some_of_its_bricks() {
    let mut harness = own_lights();
    ground_with_bricks(&mut harness);
    harness.apply(vec![
        torch_at(3, None, [-20.0, 2.0, -20.0]),
        torch_at(4, None, [20.0, 2.0, -20.0]),
    ]);
    harness.render(&over_the_ground());
    bake(&mut harness);
    // Each step is within a flicker of the one before it.
    let mut rebaked = Vec::new();
    for step in 1..=10 {
        let share = 1.0 - 0.05 * step as f32;
        if rebakes(&mut harness, share) {
            rebaked.push(step);
            bake(&mut harness);
        }
        // The other torch moves a little and rebakes the bricks between them.
        let beside = [20.0, 2.0 + 0.1 * step as f32, -20.0];
        harness.apply(vec![torch_burning(4, beside, 1.0)]);
        harness.render(&over_the_ground());
        let beside = bake(&mut harness);
        assert!(beside.last_batch_bricks == 18, "{beside:?}");
    }
    // 0.7 of 1.0, then 0.5 of 0.7.
    assert_eq!(rebaked, [6, 10]);
}

/// A rebake of some of a lamp's bricks bakes them from the level the others
/// have, so what is measured against that level holds for all of them.
#[test]
fn a_flicker_caught_by_a_partial_rebake_leaves_no_brick_at_its_level() {
    let dimmed_after = |caught: f32| {
        let mut harness = own_lights();
        ground_with_bricks(&mut harness);
        harness.apply(vec![
            torch_at(3, None, CORNER),
            torch_at(4, None, [20.0, 2.0, -20.0]),
        ]);
        harness.render(&over_the_ground());
        bake(&mut harness);
        assert!(!rebakes(&mut harness, caught), "{caught} is a flicker");
        // The other torch moves a little and rebakes the bricks between them.
        harness.apply(vec![torch_burning(4, [20.0, 2.1, -20.0], 1.0)]);
        harness.render(&over_the_ground());
        assert_eq!(bake(&mut harness).last_batch_bricks, 18);
        rebakes(&mut harness, 0.8);
        bake(&mut harness);
        harness.render(&camera([-13.0, 2.0, -16.0], 0.0, -40.0)).1
    };
    assert!(dimmed_after(1.3) == dimmed_after(1.0));
}

/// A glowing panel, upright, its low x side at `x`, this thick.
fn panel(x: f32, thick: f32) -> Vec<RenderDiff> {
    glowing_box(x, [thick, 3.0, 4.0])
}

/// A box of this size glowing as brightly as a panel, its low x side at `x`.
fn glowing_box(x: f32, [wide, tall, deep]: [f32; 3]) -> Vec<RenderDiff> {
    let mut glow = material("material/glow", [0.5, 0.5, 0.5, 1.0], None);
    glow.emission_color = [1.0, 0.5, 0.2];
    glow.emission_intensity = 8.0;
    let mesh = box_mesh([0.0, 0.0, 4.0], [wide, tall, 4.0 + deep], |_| 0);
    vec![
        RenderDiff::DefineMaterial { material: glow },
        static_mesh("mesh/panel", mesh, "material/glow"),
        instance(
            32,
            None,
            "mesh/panel",
            transform([x, 0.0, 0.0], 0.0, [1.0; 3]),
        ),
    ]
}

/// The frame from `view` of the ground and `parts` under an ambient light of
/// this level, once the volume has come to rest from `scrolled` metres away:
/// its last brick toward +x is another one then.
fn after_a_scroll(
    parts: Vec<RenderDiff>,
    scrolled: f32,
    level: f32,
    view: &render_host_contracts::RendererCompositionCamera,
) -> Vec<u8> {
    let mut harness = own_lights();
    let descriptor = ground_with_bricks(&mut harness);
    let at = |x: f32| {
        RenderDiff::Environment(EnvironmentOp::SetIndirectLight {
            indirect_light: Some(IndirectLightDescriptor {
                center: [x, 2.0, 0.0],
                ..descriptor
            }),
        })
    };
    harness.apply(vec![at(-scrolled)]);
    harness.apply(parts);
    harness.render(&over_the_ground());
    bake(&mut harness);
    // Another light of the sky rebakes every brick of the moved volume.
    let RenderDiff::CreateLight { handle, light, .. } = ambient(level) else {
        unreachable!()
    };
    harness.apply(vec![at(0.0), RenderDiff::UpdateLight { handle, light }]);
    harness.render(&over_the_ground());
    bake(&mut harness);
    harness.render(view).1
}

/// A glowing box whose side lies on the volume's own upper face, where no
/// brick lies beyond it, lights the ground as one that stands a little inside.
#[test]
fn a_part_on_the_volumes_own_upper_face_lights_it() {
    let ground = |x: Option<f32>, scrolled: f32| {
        let parts = x.map_or_else(Vec::new, |x| panel(x, 1.0));
        after_a_scroll(
            parts,
            scrolled,
            0.3,
            &camera([29.0, 2.0, 6.0], -90.0, -35.0),
        )
    };
    let most = |a: &[u8], b: &[u8]| a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max();
    let inside = ground(Some(31.99), 0.0);
    let lit = most(&inside, &ground(None, 0.0));
    assert!(lit > Some(20), "{lit:?}");
    for scrolled in [0.0, 16.0, -16.0] {
        let on = ground(Some(32.0), scrolled);
        let off = most(&on, &inside);
        assert!(off < Some(8), "scrolled {scrolled}: {off:?}");
    }
}

/// A box that does not glow, its side on that face, keeps the light of a lamp
/// behind it from the ground. What is looked at is a wall's side that faces
/// away from the lamp, which only the light off the ground reaches.
#[test]
fn a_part_on_the_volumes_own_upper_face_blocks_a_lamp_behind_it() {
    let block = |handle: u64, asset: &str, min: [f32; 3], max: [f32; 3]| {
        vec![
            static_mesh(asset, box_mesh(min, max, |_| 0), "material/ground"),
            instance(handle, None, asset, transform([0.0; 3], 0.0, [1.0; 3])),
        ]
    };
    let wall_side = |blocker: Option<f32>, scrolled: f32| {
        let mut parts = block(33, "mesh/wall", [19.0, 0.0, 4.2], [21.0, 3.0, 5.0]);
        parts.push(RenderDiff::CreateLight {
            handle: RenderHandle::new(3),
            parent: None,
            light: LightDescriptor::Point {
                color: [1.0; 3],
                intensity: 4000.0,
                enabled: true,
                position: [36.0, 4.0, 4.0],
                range: Some(60.0),
                decay: 2.0,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        });
        if let Some(x) = blocker {
            let (min, max) = ([x, 0.0, -6.0], [x + 1.0, 6.0, 14.0]);
            parts.extend(block(32, "mesh/blocker", min, max));
        }
        let view = camera([20.0, 1.5, 8.0], 0.0, 0.0);
        let frame = after_a_scroll(parts, scrolled, 0.0, &view);
        rgb(&frame, (WIDTH / 2, HEIGHT / 2))
    };
    let open = wall_side(None, 0.0);
    assert!(open.iter().all(|c| *c > 40), "{open:?}");
    for scrolled in [0.0, 16.0, -16.0] {
        let blocked = wall_side(Some(32.0), scrolled);
        assert!(
            blocked.iter().zip(&open).all(|(b, o)| b * 4 < *o),
            "scrolled {scrolled}: {blocked:?} of {open:?}"
        );
    }
}

/// The ground beside where a panel stood, once it has gone.
fn after_a_panel(stood: &[f32], thick: f32) -> Vec<u8> {
    let mut harness = own_lights();
    ground_with_bricks(&mut harness);
    if let [first, ..] = stood {
        harness.apply(panel(*first, thick));
    }
    harness.render(&over_the_ground());
    bake(&mut harness);
    for x in stood.iter().skip(1) {
        harness.apply(vec![RenderDiff::Update {
            handle: RenderHandle::new(32),
            transform: Some(transform([*x, 0.0, 0.0], 0.0, [1.0; 3])),
            material: None,
            visible: None,
            metadata: None,
        }]);
        harness.render(&over_the_ground());
        assert!(!harness.renderer.indirect_light_readout().pending);
    }
    // Something else comes to the brick beyond x = 16, which reads its parts.
    harness.apply(vec![
        static_mesh(
            "mesh/crate",
            box_mesh([22.0, 0.0, 5.0], [24.0, 2.0, 7.0], |_| 0),
            "material/ground",
        ),
        instance(31, None, "mesh/crate", transform([0.0; 3], 0.0, [1.0; 3])),
    ]);
    harness.render(&over_the_ground());
    bake(&mut harness);
    if !stood.is_empty() {
        harness.apply(vec![RenderDiff::Destroy {
            handle: RenderHandle::new(32),
        }]);
    }
    harness.render(&over_the_ground());
    bake(&mut harness);
    harness.render(&camera([16.0, 3.0, 12.0], 0.0, -30.0)).1
}

#[test]
fn a_part_that_crept_into_another_brick_leaves_nothing_there_when_it_goes() {
    let never = after_a_panel(&[], 0.002);
    for stood in [&[15.994][..], &[15.994, 16.003]] {
        let left = after_a_panel(stood, 0.002);
        let most = left.iter().zip(&never).map(|(a, b)| a.abs_diff(*b)).max();
        assert!(most < Some(8), "{stood:?}: {most:?}");
    }
}

/// A part whose side lies on the line between two bricks.
#[test]
fn a_part_on_the_line_between_two_bricks_leaves_nothing_when_it_goes() {
    let (never, left) = (after_a_panel(&[], 1.0), after_a_panel(&[16.0], 1.0));
    let most = left.iter().zip(&never).map(|(a, b)| a.abs_diff(*b)).max();
    assert!(most < Some(8), "{most:?}");
}

/// The ground more than a brick from x = 16, z = 6 seen from above once a
/// glowing box of this size has come (or, `went`, gone), and the bricks the
/// change rebaked; with `change` false the box never came (stood all along).
fn far_ground(size: [f32; 3], went: bool, change: bool) -> (Vec<Vec<u8>>, u32) {
    let mut harness = own_lights();
    ground_with_bricks(&mut harness);
    if went {
        harness.apply(glowing_box(15.5, size));
    }
    harness.render(&over_the_ground());
    bake(&mut harness);
    let mut bricks = 0;
    if change {
        harness.apply(if went {
            vec![RenderDiff::Destroy {
                handle: RenderHandle::new(32),
            }]
        } else {
            glowing_box(15.5, size)
        });
        harness.render(&over_the_ground());
        bricks = bake(&mut harness).last_batch_bricks;
    }
    let views = [(4.0, -20.0), (16.0, -20.0)].map(|(x, z)| camera([x, 8.0, z], 0.0, -89.0));
    (views.map(|view| harness.render(&view).1).into(), bricks)
}

/// A bright part's glow reaches probes more than a brick away: when it goes
/// or comes they rebake too, and the ground there is lit as if it had never
/// stood or had stood all along. A small glow reaches no farther than any
/// change does.
#[test]
fn a_glowing_part_relights_the_far_ground_when_it_goes_or_comes() {
    for went in [true, false] {
        let (changed, bricks) = far_ground([1.0, 3.0, 4.0], went, true);
        assert_eq!(bricks, 32);
        let (unchanged, _) = far_ground([1.0, 3.0, 4.0], !went, false);
        for (changed, unchanged) in changed.iter().zip(&unchanged) {
            let most = changed
                .iter()
                .zip(unchanged)
                .map(|(a, b)| a.abs_diff(*b))
                .max();
            assert!(most < Some(3), "went {went}: {most:?}");
        }
        assert_eq!(far_ground([0.4; 3], went, true).1, 18);
    }
}

/// The ground beside the panel of `glowing_box(15.5, ..)` glowing at
/// `intensity`, through an emission map lit on `lit` of its 64 texels or
/// through none, once the volume is baked.
fn beside_a_glow(intensity: f32, lit: Option<usize>) -> Vec<u8> {
    let mut harness = own_lights();
    ground_with_bricks(&mut harness);
    let mut parts = glowing_box(15.5, [1.0, 3.0, 4.0]);
    let RenderDiff::DefineMaterial { material } = &mut parts[0] else {
        unreachable!()
    };
    material.emission_intensity = intensity;
    if let Some(lit) = lit {
        material.emission_map = Some(MaterialEmissionMapDescriptor {
            texture: "texture/glow".to_owned(),
        });
        let texels: Vec<u8> = (0..64)
            .flat_map(|at| if at < lit { [255; 4] } else { [0, 0, 0, 255] })
            .collect();
        let texture =
            (harness.resources).texture("texture/glow", 8, 8, &texels, TextureWrap::Repeat);
        parts.insert(0, RenderDiff::DefineTexture { texture });
    }
    harness.apply(parts);
    harness.render(&over_the_ground());
    bake(&mut harness);
    // The ground in front of the panel, which this view does not see.
    harness.render(&camera([16.0, 8.0, -6.0], 0.0, -89.0)).1
}

/// A part that glows through a map lit on an eighth of it lends the volume
/// an eighth of its light: the ground beside it is lit as by a part glowing
/// an eighth as brightly with no map.
#[test]
fn a_part_glowing_through_a_mostly_dark_map_lends_the_maps_share_of_its_light() {
    let most = |a: &[u8], b: &[u8]| a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max();
    let mapped = beside_a_glow(8.0, Some(8));
    let eighth = beside_a_glow(1.0, None);
    let whole = beside_a_glow(8.0, None);
    assert!(
        most(&mapped, &eighth) < Some(3),
        "{:?}",
        most(&mapped, &eighth)
    );
    assert!(
        most(&mapped, &whole) > Some(20),
        "{:?}",
        most(&mapped, &whole)
    );
}

/// A wall far beyond the volume, where it stands.
fn far_panel(x: f32) -> Transform {
    transform([x, 0.0, 0.0], 0.0, [20.0; 3])
}

/// Something that does not glow moves beyond the volume all the time: no
/// probe rebakes for it, and the next bake, whatever started it, sees it
/// where it is by then, hiding some of the sky.
#[test]
fn a_part_that_moves_far_outside_starts_no_bake_and_the_next_one_sees_it() {
    let light = |level: f32| {
        let RenderDiff::CreateLight { handle, light, .. } = ambient(level) else {
            unreachable!()
        };
        RenderDiff::UpdateLight { handle, light }
    };
    let moves = |x: f32| RenderDiff::Update {
        handle: RenderHandle::new(32),
        transform: Some(far_panel(x)),
        material: None,
        visible: None,
        metadata: None,
    };
    let stood = |at: &[f32]| {
        let mut harness = own_lights();
        ground_with_bricks(&mut harness);
        harness.apply(vec![
            static_mesh(
                "mesh/panel",
                box_mesh([0.0, 0.0, 4.0], [0.1, 3.0, 8.0], |_| 0),
                "material/ground",
            ),
            instance(32, None, "mesh/panel", far_panel(at[0])),
        ]);
        harness.render(&over_the_ground());
        let first = bake(&mut harness);
        for x in &at[1..] {
            harness.apply(vec![moves(*x)]);
            harness.render(&over_the_ground());
            let after = bake(&mut harness);
            assert_eq!((after.bakes, after.pending), (first.bakes, false), "{x}");
        }
        harness.apply(vec![light(0.3)]);
        harness.render(&over_the_ground());
        assert_eq!(bake(&mut harness).last_batch_bricks, 32);
        harness.render(&over_the_ground()).1
    };
    let there = stood(&[200.0]);
    assert!(stood(&[70.0]) != there);
    assert!(stood(&[70.0, 90.0, 200.0]) == there);
}

/// Boxes that share faces, some of them glowing, bake to the same light
/// whatever order they were made in.
#[test]
fn a_scene_bakes_the_same_in_whatever_order_its_parts_were_made() {
    let baked = |order: [u64; 6]| {
        let mut harness = own_lights();
        ground_with_bricks(&mut harness);
        let mut glow = material("material/glow", [0.5, 0.5, 0.5, 1.0], None);
        glow.emission_color = [1.0, 0.5, 0.2];
        glow.emission_intensity = 8.0;
        let cube = |name: &str, of: &str| {
            static_mesh(name, box_mesh([0.0; 3], [2.0, 2.0, 2.0], |_| 0), of)
        };
        harness.apply(vec![
            RenderDiff::DefineMaterial { material: glow },
            cube("mesh/stone", "material/ground"),
            cube("mesh/glow", "material/glow"),
        ]);
        for at in order {
            // Two to a place, the one in the other's stead.
            let place = transform([-3.0 + 2.0 * (at / 2) as f32, 0.0, -2.0], 0.0, [1.0; 3]);
            let mesh = ["mesh/stone", "mesh/glow"][at as usize % 2];
            harness.apply(vec![instance(40 + at, None, mesh, place)]);
        }
        harness.render(&over_the_ground());
        bake(&mut harness);
        harness.apply(
            (0..6)
                .map(|at| RenderDiff::Destroy {
                    handle: RenderHandle::new(40 + at),
                })
                .collect(),
        );
        harness.render(&over_the_ground()).1
    };
    let first = baked([0, 1, 2, 3, 4, 5]);
    for order in [[5, 4, 3, 2, 1, 0], [1, 0, 2, 3, 5, 4], [3, 5, 1, 4, 2, 0]] {
        assert!(baked(order) == first, "{order:?}");
    }
}

/// A mesh defined again under the same name is another mesh to the bake.
#[test]
fn a_mesh_defined_again_is_baked_as_it_is_now() {
    let crate_mesh = |height: f32| {
        static_mesh(
            "mesh/crate",
            box_mesh([3.0, 0.0, -4.0], [7.0, height, 4.0], |_| 0),
            "material/ground",
        )
    };
    let baked = |heights: &[f32]| {
        let mut harness = own_lights();
        ground_with_bricks(&mut harness);
        harness.apply(vec![
            crate_mesh(heights[0]),
            instance(31, None, "mesh/crate", transform([0.0; 3], 0.0, [1.0; 3])),
        ]);
        harness.render(&over_the_ground());
        bake(&mut harness);
        for height in &heights[1..] {
            harness.apply(vec![crate_mesh(*height)]);
            harness.render(&over_the_ground());
            bake(&mut harness);
        }
        // The ground beside it, and not the crate itself.
        harness.render(&camera([0.0, 2.0, 0.0], 0.0, -89.0)).1
    };
    let tall = baked(&[7.0]);
    assert!(baked(&[0.2]) != tall);
    assert!(baked(&[0.2, 7.0]) == tall);
}

#[test]
fn an_option_change_marks_only_the_rig_lights_it_changes() {
    let mut harness = own_lights();
    ground_with_bricks(&mut harness);
    harness.apply(vec![torch_at(3, None, [-20.0, 2.0, -20.0])]);
    harness.render(&over_the_ground());
    bake(&mut harness);
    // Another setting rebuilds the light rows, but no light changed.
    harness.renderer.set_options(RendererOptions {
        settings: RendererSettingsDescriptor {
            clustered_lighting: !harness.renderer.options().settings.clustered_lighting,
            ..harness.renderer.options().settings
        },
        ..harness.renderer.options()
    });
    harness.render(&over_the_ground());
    let unchanged = harness.renderer.indirect_light_readout();
    assert!(!unchanged.pending, "{unchanged:?}");
    // The neutral rig's ambient rows reach every brick.
    harness.renderer.set_options(RendererOptions {
        default_world_lights: true,
        ..harness.renderer.options()
    });
    harness.render(&over_the_ground());
    let rigged = bake(&mut harness);
    assert_eq!(rigged.last_batch_bricks, 32, "{rigged:?}");
}

/// Cells of half a metre: `entry` of each names its material, one past its
/// place in `materials`.
fn cells(
    id: &str,
    dims: [u32; 3],
    materials: &[&str],
    entry: impl FnMut([u32; 3]) -> u16,
) -> VoxelVolume {
    let mut palette = vec![VolumePaletteEntry::default()];
    palette.extend((0..materials.len() as u16).map(|face| VolumePaletteEntry {
        faces: [face; 6],
        ..VolumePaletteEntry::default()
    }));
    let cells = VolumeCells::from_fn(dims, entry);
    VoxelVolume {
        id: id.to_owned(),
        cell_size: 0.5,
        texture_origin: [0; 3],
        half_cells: false,
        corner_occlusion: 0.0,
        materials: materials.iter().map(|&id| id.to_owned()).collect(),
        palette,
        occupied: occupied(&cells),
        cells,
    }
}

/// The smallest box holding every solid cell.
fn occupied(cells: &VolumeCells) -> Option<VolumeBox> {
    let [width, height, _] = cells.dims();
    let entries = cells.region(cells.bounds());
    (0u32..)
        .zip(entries)
        .filter(|(_, entry)| *entry != 0)
        .map(|(at, _)| [at % width, at / width % height, at / width / height])
        .fold(None, |held: Option<VolumeBox>, cell| {
            let VolumeBox { min, max } = held.unwrap_or(VolumeBox {
                min: cell,
                max: cell,
            });
            Some(VolumeBox {
                min: [0, 1, 2].map(|axis| min[axis].min(cell[axis])),
                max: [0, 1, 2].map(|axis| max[axis].max(cell[axis] + 1)),
            })
        })
}

fn cells_at(handle: u64, volume: &VoxelVolume, transform: Transform) -> Vec<RenderDiff> {
    vec![
        RenderDiff::DefineVoxelVolume {
            volume: volume.clone(),
        },
        RenderDiff::CreateVoxelVolumeInstance {
            handle: RenderHandle::new(handle),
            parent: None,
            instance: VoxelVolumeInstanceDescriptor {
                volume: volume.id.clone(),
                transform,
                visible: true,
                layer: RenderLayer::Scene,
                shadow_casting: Default::default(),
                metadata: RenderMetadata::default(),
                in_place_of: None,
            },
        },
    ]
}

/// Fill the cells from `min` to `max`, which are whole bricks, with `entry`.
fn fill(volume: &mut VoxelVolume, min: [u32; 3], max: [u32; 3], entry: u16) -> RenderDiff {
    let region = VolumeBox { min, max };
    let patch = VolumePatch {
        region,
        cells: vec![entry; region.cells()],
    };
    volume.cells.apply(&patch);
    volume.occupied = occupied(&volume.cells);
    RenderDiff::UpdateVoxelVolume {
        volume: volume.id.clone(),
        edit: VolumeEdit {
            occupied: volume.occupied,
            patches: vec![patch],
            palette: Vec::new(),
            materials: Vec::new(),
        },
    }
}

/// A box of the closed room below, in cells.
type Block = ([u32; 3], [u32; 3]);

/// The room of [`room`] with its roof, in cells of half a metre: its corner
/// is 5 m out and 1 m down.
const BLOCKS: [Block; 7] = [
    ([0, 0, 0], [20, 2, 20]),
    ([0, 10, 0], [20, 12, 20]),
    ([0, 2, 0], [2, 10, 20]),
    ([18, 2, 0], [20, 10, 20]),
    ([2, 2, 0], [18, 10, 2]),
    ([2, 2, 18], [18, 10, 20]),
    ([4, 2, 10], [16, 6, 11]),
];
/// Its roof with a hole of 2 m square in it, over the near half.
const BREACHED: [Block; 4] = [
    ([0, 10, 0], [20, 12, 4]),
    ([0, 10, 8], [20, 12, 20]),
    ([0, 10, 4], [8, 12, 8]),
    ([12, 10, 4], [20, 12, 8]),
];

/// Off the probes' lattice: one in the very middle of a wall would be as near
/// to both of its faces, and rounding would say which side's light it takes.
const ROOM_AT: [f32; 3] = [-4.75, -0.75, -4.75];

/// The closed room as meshes, or its roof breached.
fn blocks(first: u64, blocks: &[Block]) -> Vec<RenderDiff> {
    let metres = |[x, y, z]: [u32; 3]| {
        let [x, y, z] = [x, y, z].map(|at| at as f32 * 0.5);
        [x + ROOM_AT[0], y + ROOM_AT[1], z + ROOM_AT[2]]
    };
    (first..)
        .zip(blocks)
        .flat_map(|(handle, &(min, max))| {
            let asset = format!("mesh/block{handle}");
            [
                static_mesh(
                    &asset,
                    box_mesh(metres(min), metres(max), |_| 0),
                    "material/stone",
                ),
                instance(handle, None, &asset, transform([0.0; 3], 0.0, [1.0; 3])),
            ]
        })
        .collect()
}

fn stone() -> RenderDiff {
    let mut stone = material("material/stone", [0.7, 0.7, 0.7, 1.0], None);
    stone.roughness = 1.0;
    RenderDiff::DefineMaterial { material: stone }
}

/// A voxel volume blocks the sky and bounces what comes in as the same room
/// of meshes does: closed it is dark, and a hole broken in its roof lights it.
#[test]
fn a_room_of_cells_is_dark_until_its_roof_is_breached_as_one_of_meshes_is() {
    let inside = |cell: [u32; 3], (min, max): &Block| {
        (0..3).all(|axis| (min[axis]..max[axis]).contains(&cell[axis]))
    };
    let mut walls = cells("volume/room", [20, 12, 20], &["material/stone"], |cell| {
        u16::from(BLOCKS.iter().any(|block| inside(cell, block)))
    });
    let mut of_cells = vec![stone()];
    of_cells.extend(cells_at(10, &walls, transform(ROOM_AT, 0.0, [1.0; 3])));
    let mut of_meshes = vec![stone()];
    of_meshes.extend(blocks(10, &BLOCKS));
    let breach = fill(&mut walls, [8, 8, 4], [12, 12, 8], 0);
    // The roof is the second of the blocks.
    let mut reroofed = vec![RenderDiff::Destroy {
        handle: RenderHandle::new(11),
    }];
    reroofed.extend(blocks(20, &BREACHED));

    let software = own_lights().gpu.is_software();
    let [cells, meshes] =
        [(of_cells, vec![breach]), (of_meshes, reroofed)].map(|(room, breach)| {
            let mut harness = own_lights();
            // A volume's edges are not multisampled.
            harness.target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, 1);
            harness.apply(room);
            harness.apply(vec![ambient(0.6), volume(IndirectAmbient::Sky, 2)]);
            bake(&mut harness);
            let (_, closed) = harness.render(&at_the_divider());
            harness.apply(breach);
            harness.render(&at_the_divider());
            let rebaked = bake(&mut harness);
            assert_eq!(rebaked.bakes, 2, "{rebaked:?}");
            let (_, open) = harness.render(&at_the_divider());
            (closed, open)
        });
    for (what, cells, meshes) in [
        ("closed", &cells.0, &meshes.0),
        ("breached", &cells.1, &meshes.1),
    ] {
        // The compact encoding keeps no walls, so light comes through a
        // software adapter's ceiling, and unlike where blocks of meshes touch.
        let ceiling = if software { 20 * WIDTH as usize * 4 } else { 0 };
        let apart = (cells.iter().zip(meshes))
            .skip(ceiling)
            .map(|(a, b)| a.abs_diff(*b))
            .max();
        assert!(apart <= Some(1), "{what}: {apart:?} levels apart");
    }
    let dark = rgb(&cells.0, DIVIDER);
    assert!(dark.iter().all(|c| *c <= 4), "a closed room: {dark:?}");
    let lit = rgb(&cells.1, DIVIDER);
    // 11 levels on a GPU, 7 by a software adapter's one-read encoding.
    assert!(lit[0] >= dark[0] + 5, "through the breach: {lit:?}");
}

/// A wall of cells across the ground, at the edge of the bricks over it.
fn wall_of_cells(materials: &[&str], entry: impl FnMut([u32; 3]) -> u16) -> VoxelVolume {
    cells("volume/wall", [80, 4, 4], materials, entry)
}

const ALONG_THE_EDGE: [f32; 3] = [-20.0, 0.0, 19.0];

/// An edit rebakes the bricks around the cells it changed and not those
/// around all of the volume, though the volume's box shrinks with it, and
/// leaves the light a bake of the volume as it now is does.
#[test]
fn an_edit_of_a_volume_rebakes_the_bricks_around_its_cells_alone() {
    let place = || transform(ALONG_THE_EDGE, 0.0, [1.0; 3]);
    let mut wall = wall_of_cells(&["material/ground"], |_| 1);
    let mut harness = own_lights();
    ground_with_bricks(&mut harness);
    harness.apply(cells_at(31, &wall, place()));
    let first = bake(&mut harness);
    harness.render(&beside_the_crate());

    // Two metres off its end in the corner: 2 × 2 × 2 of the 4 × 2 × 4.
    harness.apply(vec![fill(&mut wall, [76, 0, 0], [80, 4, 4], 0)]);
    harness.render(&beside_the_crate());
    let edited = bake(&mut harness);
    assert_eq!(edited.bakes, first.bakes + 1, "{edited:?}");
    assert_eq!(edited.last_batch_bricks, 8, "{edited:?}");
    let mut fresh = own_lights();
    ground_with_bricks(&mut fresh);
    fresh.apply(cells_at(31, &wall, place()));
    bake(&mut fresh);
    assert_eq!(
        harness.render(&beside_the_crate()).1,
        fresh.render(&beside_the_crate()).1
    );

    // Moved a quarter of a metre, it rebakes along all of it; and gone, too.
    harness.apply(vec![RenderDiff::Update {
        handle: RenderHandle::new(31),
        transform: Some(transform([-20.0, 0.25, 19.0], 0.0, [1.0; 3])),
        material: None,
        visible: None,
        metadata: None,
    }]);
    harness.render(&beside_the_crate());
    assert_eq!(bake(&mut harness).last_batch_bricks, 16);
    harness.apply(vec![RenderDiff::Destroy {
        handle: RenderHandle::new(31),
    }]);
    harness.render(&beside_the_crate());
    assert_eq!(bake(&mut harness).last_batch_bricks, 16);
}

/// A volume whose cells come in halves, and meshes that come in sight in
/// place of others, leave the light as it is where they are said to be the
/// same at another level of detail, and are what it is of from then on.
#[test]
fn relief_that_comes_and_goes_rebakes_nothing() {
    let place = || transform(ALONG_THE_EDGE, 0.0, [1.0; 3]);
    let whole = wall_of_cells(&["material/ground"], |_| 1);
    let halves = VoxelVolume {
        cell_size: 0.25,
        half_cells: true,
        ..cells(
            "volume/wall",
            [160, 8, 8],
            &["material/ground"],
            // Cut along its top.
            |[x, y, _]| u16::from(y < 7 || x % 4 > 0),
        )
    };
    let mut harness = own_lights();
    ground_with_bricks(&mut harness);
    harness.apply(cells_at(31, &whole, place()));
    let [plain, cut] = [40, 42].map(RenderHandle::new);
    let meshes = |root: RenderHandle, high, visible| {
        let mesh = RenderHandle::new(root.raw() + 1);
        vec![
            RenderDiff::Create {
                handle: root,
                parent: None,
                node: RenderNode {
                    transform: transform([20.0, 0.0, -20.0], 0.0, [1.0; 3]),
                    visible,
                    ..RenderNode::new(Geometry::Group)
                },
            },
            RenderDiff::Create {
                handle: mesh,
                parent: Some(root),
                node: RenderNode::new(Geometry::Cube),
            },
            RenderDiff::ReplaceMeshPayload {
                handle: mesh,
                payload: box_mesh([-1.0, 0.0, -1.0], [1.0, high, 1.0], |_| 0),
            },
        ]
    };
    harness.apply(meshes(plain, 2.0, true));
    bake(&mut harness);
    let rebakes = |harness: &mut Harness, changes: Vec<RenderDiff>| {
        harness.apply(changes);
        harness.render(&beside_the_crate());
        harness.renderer.indirect_light_readout().pending
    };
    let detail = |handles: &[RenderHandle]| RenderDiff::ChangeDetail {
        handles: handles.to_vec(),
        coarse: Vec::new(),
    };
    let define = |volume: &VoxelVolume| RenderDiff::DefineVoxelVolume {
        volume: volume.clone(),
    };
    let wall = RenderHandle::new(31);
    assert!(!rebakes(
        &mut harness,
        vec![detail(&[wall]), define(&halves)]
    ));
    assert!(!rebakes(
        &mut harness,
        vec![detail(&[wall]), define(&whole)]
    ));
    // Made out of sight, over some frames.
    assert!(!rebakes(&mut harness, meshes(cut, 1.75, false)));
    let swap = vec![
        detail(&[41, 43].map(RenderHandle::new)),
        RenderDiff::Update {
            handle: cut,
            transform: None,
            material: None,
            visible: Some(true),
            metadata: None,
        },
        RenderDiff::Destroy { handle: plain },
    ];
    assert!(!rebakes(&mut harness, swap));
    assert!(rebakes(
        &mut harness,
        vec![RenderDiff::Destroy { handle: cut }]
    ));
    assert_eq!(bake(&mut harness).last_batch_bricks, 8);
    // Not said to be the same, it is a change.
    assert!(rebakes(&mut harness, vec![define(&halves)]));
}

/// A volume's light follows its materials, and a change of one the bake does
/// not read is none to it.
#[test]
fn a_volumes_material_rebakes_the_volume_as_its_light_changes() {
    let paint = |color: [f32; 3], emission: f32, roughness: f32| {
        let [r, g, b] = color;
        let mut paint = material("material/paint", [r, g, b, 1.0], None);
        paint.emission_color = [1.0, 0.6, 0.2];
        paint.emission_intensity = emission;
        paint.roughness = roughness;
        RenderDiff::DefineMaterial { material: paint }
    };
    // Its last two metres are of the paint.
    let materials = ["material/ground", "material/paint"];
    let wall = wall_of_cells(&materials, |[x, ..]| if x < 76 { 1 } else { 2 });
    let start = |painted: RenderDiff| {
        let mut harness = own_lights();
        ground_with_bricks(&mut harness);
        harness.apply(vec![painted]);
        harness.apply(cells_at(
            31,
            &wall,
            transform(ALONG_THE_EDGE, 0.0, [1.0; 3]),
        ));
        bake(&mut harness);
        harness.render(&beside_the_crate());
        harness
    };
    let mut harness = start(paint([0.6; 3], 0.0, 1.0));
    let grey = harness.render(&beside_the_crate()).1;
    harness.apply(vec![paint([0.6; 3], 0.0, 0.5)]);
    harness.render(&beside_the_crate());
    let readout = harness.renderer.indirect_light_readout();
    assert!(!readout.pending, "smoother: {readout:?}");
    for (what, painted) in [
        ("red", paint([0.9, 0.1, 0.1], 0.0, 1.0)),
        ("glowing", paint([0.9, 0.1, 0.1], 4.0, 1.0)),
    ] {
        harness.apply(vec![painted.clone()]);
        harness.render(&beside_the_crate());
        let bricks = bake(&mut harness).last_batch_bricks;
        assert!(bricks >= 16, "{what}: {bricks} bricks");
        let now = harness.render(&beside_the_crate()).1;
        assert_ne!(now, grey, "{what}");
        let fresh = start(painted).render(&beside_the_crate()).1;
        assert_eq!(now, fresh, "{what}");
    }
}

/// Glowing cells light far ground, so their going rebakes far bricks; stone
/// carved from the same volume rebakes those around it.
#[test]
fn glowing_cells_that_go_rebake_as_far_as_they_lit() {
    let mut glow = material("material/glow", [0.1, 0.1, 0.1, 1.0], None);
    glow.emission_color = [1.0, 0.6, 0.2];
    glow.emission_intensity = 40.0;
    let mut wall = wall_of_cells(&["material/ground", "material/glow"], |[x, ..]| {
        if x < 76 {
            1
        } else {
            2
        }
    });
    let mut harness = own_lights();
    ground_with_bricks(&mut harness);
    harness.apply(vec![RenderDiff::DefineMaterial { material: glow }]);
    harness.apply(cells_at(
        31,
        &wall,
        transform(ALONG_THE_EDGE, 0.0, [1.0; 3]),
    ));
    harness.render(&beside_the_crate());
    bake(&mut harness);
    let mut bricks_of = |change: RenderDiff| {
        harness.apply(vec![change]);
        harness.render(&beside_the_crate());
        bake(&mut harness).last_batch_bricks
    };
    assert_eq!(bricks_of(fill(&mut wall, [0, 0, 0], [4, 4, 4], 0)), 8);
    assert_eq!(bricks_of(fill(&mut wall, [76, 0, 0], [80, 4, 4], 0)), 32);
    // What replaced it is dark.
    assert_eq!(bricks_of(fill(&mut wall, [76, 0, 0], [80, 4, 4], 1)), 8);
}

/// Where the camera stands in what a held thing is lit in.
const HELD_PLACE: glam::Vec3 = glam::Vec3::new(60.0, 0.0, -44.0);

/// A sky blue above and grey below, over a floor at `HELD_PLACE` with a
/// glowing red wall along its +x side, and a crate's mesh.
fn beside_a_red_wall(harness: &mut Harness) {
    let (width, height) = (64, 32);
    let sky: Vec<u8> = (0..width * height)
        .flat_map(|texel| match texel / width < height / 2 {
            true => [90, 140, 220, 255],
            false => [40, 40, 40, 255],
        })
        .collect();
    let texture =
        (harness.resources).texture("texture/sky", width, height, &sky, TextureWrap::Clamp);
    let mut stone = material("material/stone", [0.7, 0.7, 0.7, 1.0], None);
    stone.roughness = 1.0;
    let mut red = material("material/red", [0.5, 0.5, 0.5, 1.0], None);
    red.emission_color = [1.0, 0.1, 0.1];
    red.emission_intensity = 2.0;
    let mut ops = vec![
        RenderDiff::DefineTexture { texture },
        RenderDiff::Environment(EnvironmentOp::SetSkyBackground {
            background: Some(SkyBackgroundDescriptor {
                texture: "texture/sky".to_owned(),
                blend: None,
            }),
        }),
        RenderDiff::Environment(EnvironmentOp::SetSkyLight {
            sky_light: Some(SkyLightDescriptor { intensity: 1.0 }),
        }),
        RenderDiff::DefineMaterial { material: stone },
        RenderDiff::DefineMaterial { material: red },
        static_mesh(
            "mesh/crate",
            box_mesh([-0.2; 3], [0.2; 3], |_| 0),
            "material/stone",
        ),
    ];
    for (handle, asset, min, max, material) in [
        (
            10,
            "mesh/floor",
            [-5.0, -1.0, -5.0],
            [5.0, 0.0, 5.0],
            "material/stone",
        ),
        (
            11,
            "mesh/wall",
            [2.0, 0.0, -4.0],
            [2.5, 3.0, 4.0],
            "material/red",
        ),
    ] {
        ops.push(static_mesh(asset, box_mesh(min, max, |_| 0), material));
        let stands = transform(HELD_PLACE.to_array(), 0.0, [1.0; 3]);
        ops.push(instance(handle, None, asset, stands));
    }
    harness.apply(ops);
}

/// An indirect light volume over that place.
fn volume_at_the_wall(harness: &mut Harness) {
    harness.apply(vec![RenderDiff::Environment(
        EnvironmentOp::SetIndirectLight {
            indirect_light: Some(IndirectLightDescriptor {
                center: [HELD_PLACE.x, 2.0, HELD_PLACE.z],
                extent: [3.5, 1.5, 3.5],
                spacing: 1.0,
                bounces: 1,
                ambient: IndirectAmbient::Sky,
                origin: [0; 3],
            }),
        },
    )]);
    bake(harness);
}

/// What the player holds takes the light of the place where the camera stands,
/// turned as the camera is: a crate in the hands has the colours it has
/// standing there in the world. All of it takes the camera's own place: what
/// reaches into a wall is not lit from inside the wall.
#[test]
fn what_the_player_holds_is_lit_as_the_place_where_the_camera_stands() {
    const EYE: glam::Vec3 = glam::Vec3::new(60.0, 1.6, -44.0);
    // As near the red wall as a body gets.
    const AT_WALL: glam::Vec3 = glam::Vec3::new(61.66, 1.6, -44.0);
    // The crate, seen by a corner: the left face, the right one and the top.
    // Brought nearer and made smaller by `scale`, it covers the same pixels.
    let lit = |volume: bool, layer: RenderLayer, eye: glam::Vec3, yaw: f32, scale: f32| {
        const PITCH: f32 = -25.0;
        let mut harness = Harness::new(RendererOptions {
            default_world_lights: false,
            default_viewmodel_lights: false,
            ..RendererOptions::default()
        });
        beside_a_red_wall(&mut harness);
        let view = camera(eye.as_dvec3().to_array(), f64::from(yaw), f64::from(PITCH));
        // The sky's light is built over some frames.
        for _ in 0..10 {
            harness.render(&view);
        }
        if volume {
            volume_at_the_wall(&mut harness);
        }
        let mut at = glam::Vec3::new(0.0, 0.0, -1.2 * scale);
        let mut turn = glam::Quat::from_rotation_x(0.4) * glam::Quat::from_rotation_y(0.8);
        if layer == RenderLayer::Scene {
            // An Engine yaw turns the other way about Y.
            let camera = glam::Quat::from_rotation_y(-yaw.to_radians())
                * glam::Quat::from_rotation_x(PITCH.to_radians());
            at = eye + camera * at;
            turn = camera * turn;
        }
        let mut held = instance(
            40,
            None,
            "mesh/crate",
            Transform {
                translation: at.to_array(),
                rotation: turn.to_array(),
                scale: [scale; 3],
            },
        );
        if let RenderDiff::CreateStaticMeshInstance { instance, .. } = &mut held {
            instance.layer = layer;
        }
        harness.apply(vec![held]);
        let (_, frame) = harness.render(&view);
        let (x, y, aside) = (WIDTH / 2, HEIGHT / 2, HEIGHT / 12);
        [
            (x - aside, y + aside / 2),
            (x + aside, y + aside / 2),
            (x, y - aside),
        ]
        .map(|at| rgb(&frame, at))
    };
    for volume in [false, true] {
        let standing = lit(volume, RenderLayer::Scene, EYE, 130.0, 0.25);
        let held = lit(volume, RenderLayer::Viewmodel, EYE, 130.0, 0.25);
        println!("volume {volume}: standing {standing:?}, held {held:?}");
        for (standing, held) in standing.as_flattened().iter().zip(held.as_flattened()) {
            // The crate stands 30 cm before the camera, whose light it has
            // when it is held.
            assert!((standing - held).abs() <= 6, "{standing} beside {held}");
        }
        // Its faces differ, so that the turn is seen.
        let red = standing.map(|face| face[0] - face[2]);
        let spread = red.iter().max().unwrap() - red.iter().min().unwrap();
        assert!(spread > 8, "{standing:?}");
    }
    let near = lit(true, RenderLayer::Viewmodel, AT_WALL, 90.0, 0.25);
    let in_wall = lit(true, RenderLayer::Viewmodel, AT_WALL, 90.0, 0.5);
    println!("before the wall {near:?}, in it {in_wall:?}");
    assert_eq!(near, in_wall);
}

/// So do a lit sprite and a lit splat figure in the hands: before the red
/// wall, turned to it, they are as red as those that stand there.
#[test]
fn a_held_sprite_and_a_held_figure_are_lit_as_the_place_where_the_camera_stands() {
    const PLACE: glam::Vec3 = glam::Vec3::new(60.0, 1.6, -44.0);
    // They face the camera, which looks away from the wall.
    const YAW: f32 = 270.0;
    let lit = |figure: bool, layer: RenderLayer| {
        let mut harness = Harness::new(RendererOptions {
            default_world_lights: false,
            default_viewmodel_lights: false,
            ..RendererOptions::default()
        });
        beside_a_red_wall(&mut harness);
        // The held one has the light of the camera's place: the other stands
        // in that place, and its camera behind it.
        let at = glam::Vec3::new(0.0, 0.0, -0.3);
        let turn = glam::Quat::from_rotation_y(-YAW.to_radians());
        let (eye, placed) = match layer {
            RenderLayer::Scene => {
                let stands = Transform {
                    translation: PLACE.to_array(),
                    rotation: turn.to_array(),
                    scale: [1.0; 3],
                };
                (PLACE - turn * at, stands)
            }
            _ => (PLACE, transform(at.to_array(), 0.0, [1.0; 3])),
        };
        let view = camera(eye.as_dvec3().to_array(), f64::from(YAW), 0.0);
        for _ in 0..10 {
            harness.render(&view);
        }
        volume_at_the_wall(&mut harness);
        let mut ops = Vec::new();
        if figure {
            let disc = Gaussian {
                scale: [0.05, 0.05, 0.001],
                ..Gaussian::round([0.0; 3], 0.05, [200, 200, 200, 255])
            };
            let asset = admit_bytes(&mut harness, splat_glb(&[disc], [0.0; 3]));
            let mut figure = animated(40, None, &asset, placed);
            if let RenderDiff::CreateAnimatedMeshInstance { instance, .. } = &mut figure {
                instance.layer = layer;
                instance.splat.lighting = SplatLighting::Lit;
                instance.splat.light_floor = 0.0;
            }
            ops.extend([RenderDiff::DefineAnimatedMesh { asset }, figure]);
        } else {
            let (texture, _) = harness.resources.define_texture(
                "texture/grey",
                1,
                1,
                &[200, 200, 200, 255],
                TextureFilter::Nearest,
            );
            ops.push(texture);
            ops.push(RenderDiff::DefineSpriteAtlas {
                atlas: SpriteAtlasDescriptor {
                    id: "sprite/grey".to_owned(),
                    texture: "texture/grey".to_owned(),
                    frames: vec![SpriteFrameRect {
                        frame: 0,
                        uv_min: [0.0; 2],
                        uv_max: [1.0; 2],
                        size: None,
                    }],
                },
            });
            ops.push(RenderDiff::CreateSprite {
                handle: RenderHandle::new(40),
                parent: None,
                sprite: SpriteInstanceDescriptor {
                    asset: "sprite/grey".to_owned(),
                    frame: 0,
                    pivot: [0.5; 2],
                    size: [0.1; 2],
                    size_mode: SpriteSizeMode::World,
                    billboard: BillboardMode::Spherical,
                    tint: [1.0; 4],
                    render_order: 0,
                    depth: SpriteDepthPolicy::Default,
                    layer,
                    viewport_placement: None,
                    shading: SpriteShading::Unlit,
                    material: SpriteMaterialDescriptor {
                        lighting: SpriteLightingMode::DerivedGradient,
                        ..SpriteMaterialDescriptor::default()
                    },
                    visible: true,
                    transform: placed,
                    attachment: SpriteAttachment::default(),
                    metadata: RenderMetadata::default(),
                },
            });
        }
        harness.apply(ops);
        rgb(&harness.render(&view).1, (WIDTH / 2, HEIGHT / 2))
    };
    for figure in [false, true] {
        let standing = lit(figure, RenderLayer::Scene);
        let held = lit(figure, RenderLayer::Viewmodel);
        println!("figure {figure}: standing {standing:?}, held {held:?}");
        // The sky is blue.
        assert!(standing[0] > standing[2], "{standing:?}");
        for (standing, held) in standing.iter().zip(held) {
            assert!((standing - held).abs() <= 2, "{standing} beside {held}");
        }
    }
}
