//! What stands within half a metre of a lamp: a torch under its flame throws
//! a shadow, a lantern around its lamp does not shut it in, and a wall or a
//! floor beside a lamp stays lit.

mod support;

use render_model::{
    LightDescriptor, LightShadowIntent, LightShadowSettings, RenderDiff, RenderHandle,
    RendererSettingsDescriptor, Transform,
};
use render_wgpu::{OffscreenTarget, RendererOptions};
use support::{box_mesh, camera, coloured_mesh, instance, transform, Harness};

const SIZE: (u32, u32) = (1280, 720);
/// The lamp's height over the floor.
const LAMP: f32 = 2.0;

const GREY: [f32; 4] = [0.5, 0.5, 0.5, 1.0];

type Box3 = ([f32; 3], [f32; 3]);

/// The green of a floor seen from straight over it.
struct Floor {
    picture: Vec<u8>,
}

impl Floor {
    /// The camera's height over the origin.
    const UP: f64 = 1.6;

    fn at(&self, x: f32, z: f32) -> u8 {
        let across = Self::UP * 2.0 * 30.0f64.to_radians().tan() / f64::from(SIZE.1);
        let column = f64::from(SIZE.0) / 2.0 + f64::from(x) / across;
        let row = f64::from(SIZE.1) / 2.0 + f64::from(z) / across;
        self.picture[((row as u32 * SIZE.0 + column as u32) * 4 + 1) as usize]
    }
}

fn harness() -> Harness {
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    harness.target = OffscreenTarget::new(&harness.gpu, SIZE.0, SIZE.1, 1);
    harness
}

fn point(at: [f32; 3], shadow_intent: LightShadowIntent, soft: bool) -> LightDescriptor {
    LightDescriptor::Point {
        color: [1.0; 3],
        intensity: 6.0,
        enabled: true,
        position: at,
        range: Some(20.0),
        decay: 2.0,
        shadow_intent,
        shadow: LightShadowSettings {
            soft,
            ..Default::default()
        },
    }
}

fn show(harness: &mut Harness, light: LightDescriptor, boxes: &[Box3]) {
    harness.clear();
    let mut ops = vec![RenderDiff::CreateLight {
        handle: RenderHandle::new(90),
        parent: None,
        light,
    }];
    for (index, &(low, high)) in boxes.iter().enumerate() {
        let name = format!("box{index}");
        ops.extend(coloured_mesh(&name, box_mesh(low, high, |_| 0), GREY));
        ops.push(instance(
            index as u64 + 1,
            None,
            &format!("mesh/{name}"),
            Transform::IDENTITY,
        ));
    }
    harness.apply(ops);
}

fn floor(harness: &mut Harness, light: LightDescriptor, boxes: &[Box3]) -> Floor {
    const GROUND: Box3 = ([-8.0, -0.5, -8.0], [8.0, 0.0, 8.0]);
    show(harness, light, &[&[GROUND], boxes].concat());
    look(harness)
}

fn look(harness: &mut Harness) -> Floor {
    let picture = harness
        .render(&camera([0.0, Floor::UP, 0.0], 0.0, -89.99))
        .1;
    Floor { picture }
}

/// A box of `half` about the point `below` the lamp.
fn under(below: f32, half: f32) -> Box3 {
    let middle = LAMP - below;
    ([-half, middle - half, -half], [half, middle + half, half])
}

/// A flame's block 30 cm under its lamp shades the floor below it, as one a
/// metre under does; the floor outside its shadow is lit as if alone.
#[test]
fn what_stands_right_by_a_lamp_throws_its_shadow() {
    let mut harness = harness();
    let lamp = |shadows| point([0.0, LAMP, 0.0], shadows, false);
    let open = floor(&mut harness, lamp(LightShadowIntent::Requested), &[]);
    assert!(open.at(0.0, 0.0) > 60, "lit: {}", open.at(0.0, 0.0));
    // Its shadow's half width on the floor: 0.05 at 0.25 from the lamp.
    let cast = floor(
        &mut harness,
        lamp(LightShadowIntent::Requested),
        &[under(0.3, 0.05)],
    );
    for (x, z) in [(0.0, 0.0), (0.3, 0.0), (0.0, -0.3)] {
        assert_eq!(cast.at(x, z), 0, "in its shadow at {x}, {z}");
    }
    for (x, z) in [(0.6, 0.0), (0.0, 0.6), (-0.9, 0.4)] {
        assert_eq!(cast.at(x, z), open.at(x, z), "past its shadow at {x}, {z}");
    }
}

/// A lantern's shell about the lamp, 30 cm across, leaves the floor as lit as
/// without it, whether its material is double-sided or it is mirrored; a
/// flame's block under the lamp shades the floor all the same.
#[test]
fn a_lantern_does_not_shut_its_lamp_in() {
    let mut harness = harness();
    let lamp = || point([0.0, LAMP, 0.0], LightShadowIntent::Requested, false);
    let open = floor(&mut harness, lamp(), &[]);
    for double_sided in [false, true] {
        for mirrored in [false, true] {
            // Each lies the same on both sides of the plane it is mirrored in.
            let mut beside = |(low, high): Box3| {
                floor(&mut harness, lamp(), &[]);
                let mut ops = coloured_mesh("shell", box_mesh(low, high, |_| 0), GREY);
                let Some(RenderDiff::DefineMaterial { material }) = ops.first_mut() else {
                    unreachable!("a coloured mesh starts with its material");
                };
                material.double_sided = double_sided;
                let across = if mirrored { -1.0 } else { 1.0 };
                let placed = transform([0.0; 3], 0.0, [across, 1.0, 1.0]);
                ops.push(instance(50, None, "mesh/shell", placed));
                harness.apply(ops);
                look(&mut harness)
            };
            let which = format!("double-sided {double_sided}, mirrored {mirrored}");
            let shut = beside(under(0.0, 0.15));
            for (x, z) in [(0.0, 0.0), (0.4, 0.2), (-0.9, 0.5)] {
                assert_eq!(shut.at(x, z), open.at(x, z), "at {x}, {z}: {which}");
            }
            let block = beside(under(0.3, 0.05));
            assert_eq!(block.at(0.0, 0.0), 0, "under the block: {which}");
        }
    }
}

/// A wall close to the lamp keeps its light from what stands behind it.
#[test]
fn a_lamp_does_not_shine_through_the_wall_beside_it() {
    let mut harness = harness();
    // 20 cm to the lamp's left, from 35 cm below it up: light that would
    // reach the floor past 1.14 m meets it.
    let wall = ([-0.3, LAMP - 0.35, -4.0], [-0.2, LAMP + 2.0, 4.0]);
    let lamp = || point([0.0, LAMP, 0.0], LightShadowIntent::Requested, false);
    let open = floor(&mut harness, lamp(), &[]);
    let cast = floor(&mut harness, lamp(), &[wall]);
    for x in [0.6, -0.4, -1.0] {
        assert_eq!(cast.at(x, 0.1), open.at(x, 0.1), "past its foot at {x}");
    }
    for x in [-1.25, -1.4, -1.55] {
        assert_eq!(cast.at(x, 0.1), 0, "behind the wall at {x}");
    }
}

/// A shadow is whole where two faces of its lamp's map meet: here a line
/// along the floor at x 0.4, as far across from the lamp as below it.
#[test]
fn no_light_comes_between_two_faces_of_a_lamps_map() {
    let mut harness = harness();
    // Shades the floor from x -0.3 to 1.5.
    let beam = ([-0.9, 0.9, -2.0], [-0.5, 1.3, 2.0]);
    for soft in [false, true] {
        let lamp = point([-1.6, LAMP, 0.0], LightShadowIntent::Requested, soft);
        let cast = floor(&mut harness, lamp, &[beam]);
        let lit = (0..1200)
            .map(|step| step as f32 * 0.001)
            .filter(|&x| cast.at(x, 0.1) > 0)
            .collect::<Vec<_>>();
        assert!(lit.is_empty(), "soft {soft}: lit at {lit:?}");
    }
}

/// The most of a pixel's light the filter may lose where the wall meets the
/// floor. A map that held them against themselves would take a third.
const LOST: f32 = 0.2;
/// A soft light's wide filter takes more from a few pixels of the join.
const JOIN_PIXELS: usize = 10;

/// A lamp close to a wall and a floor draws them with shadows as without,
/// across the half metre where one view of its map hands over to the other.
#[test]
fn a_wall_and_a_floor_beside_a_lamp_stay_lit() {
    let mut harness = harness();
    let slabs = [
        ([-6.5, -0.5, -6.5], [6.0, 0.0, 6.0]),
        ([-6.5, -0.5, -6.5], [6.0, 5.0, -6.0]),
    ];
    let mut worst = Vec::new();
    for off in [0.1, 0.2, 0.4, 0.49, 0.6] {
        for soft in [false, true] {
            let mut picture = |shadows| {
                show(
                    &mut harness,
                    point([0.3, off, -6.0 + off], shadows, soft),
                    &slabs,
                );
                harness.render(&camera([0.0, 1.9, -3.2], 0.0, -25.0)).1
            };
            let open = picture(LightShadowIntent::Disabled);
            let cast = picture(LightShadowIntent::Requested);
            let count = (open.as_chunks::<4>().0.iter())
                .zip(cast.as_chunks::<4>().0)
                .filter(|(a, b)| f32::from(b[1]) < f32::from(a[1]) * (1.0 - LOST) - 1.0)
                .count();
            if count > JOIN_PIXELS {
                worst.push(format!("{off} m off, soft {soft}: {count} pixels darker"));
            }
        }
    }
    assert!(worst.is_empty(), "{}", worst.join("\n"));
}
