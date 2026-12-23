//! Writes the corridor as files a C# product loads: `scene.json`, each
//! body's cells and the painted pictures.
//!
//! `cargo run --release -p voxel-bodies-fixture --example export_corridor -- fixtures/csharp-voxel-bodies/content`
//!
//! Lengths are metres and angles degrees, but for a body's own regions, which
//! are in its cells.

use std::{fs, path::Path};

use serde_json::{json, Value};
use voxel_bodies_fixture::{
    corridor::{corridor, DENSITY},
    material::palette,
    paint::{sky, Pattern, Picture, PATTERNS},
    replay::RUBBLE,
    shots::{hero, Cue, BLAST_POWER, HERO_TICKS, SCORCH},
    staging::{
        drone_pose, panel_pose, walk, Camera, LightKind, BLOOM, CAMERAS, CORNER_OCCLUSION, CRATE,
        DRONE, EXPOSURE, LIGHTS, PANEL_SECONDS, WALK_SECONDS,
    },
    CellBox, Pose, STEPS_PER_SECOND, VOXEL_SIZE,
};

fn metres(cells: [f64; 3]) -> [f64; 3] {
    cells.map(|edge| edge * VOXEL_SIZE)
}

fn region(part: &CellBox) -> Value {
    json!({ "min": part.min, "max": part.max })
}

fn placed(pose: Pose) -> Value {
    json!({ "position": pose.translation, "rotation": pose.rotation })
}

/// Where a moving thing is at each of `ticks` steps.
fn way(ticks: u32, pose: fn(u32) -> Pose) -> Value {
    (0..ticks).map(|tick| placed(pose(tick))).collect()
}

fn write_picture(path: &Path, picture: &Picture) {
    let file = fs::File::create(path).expect("create a picture");
    let mut encoder = png::Encoder::new(file, picture.width, picture.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::High);
    let mut writer = encoder.write_header().expect("start a picture");
    writer
        .write_image_data(&picture.rgba)
        .expect("write a picture");
}

/// A picture's mean colour, linear: what a chip of the material looks like.
fn mean(picture: &Picture) -> [f64; 3] {
    let linear = |byte: u8| {
        let share = f64::from(byte) / 255.0;
        if share <= 0.04045 {
            share / 12.92
        } else {
            ((share + 0.055) / 1.055).powf(2.4)
        }
    };
    let (texels, _) = picture.rgba.as_chunks::<4>();
    let count = texels.len() as f64;
    let mut sum = [0.0; 3];
    for texel in texels {
        for axis in 0..3 {
            sum[axis] += linear(texel[axis]);
        }
    }
    sum.map(|part| part / count)
}

/// A breath of dust for a particle: soft round lobes, white, in its alpha.
fn dust() -> Picture {
    const EDGE: u32 = 64;
    // Middle and radius of each lobe, in shares of the picture.
    const LOBES: [[f64; 3]; 5] = [
        [0.50, 0.50, 0.34],
        [0.36, 0.42, 0.24],
        [0.63, 0.38, 0.22],
        [0.58, 0.64, 0.25],
        [0.37, 0.63, 0.20],
    ];
    let share = |at: u32| (f64::from(at) + 0.5) / f64::from(EDGE);
    let texels = (0..EDGE * EDGE).flat_map(|texel| {
        let (x, y) = (share(texel % EDGE), share(texel / EDGE));
        let clear = LOBES.iter().fold(1.0, |clear, [across, down, radius]| {
            let near = (1.0 - (x - across).hypot(y - down) / radius).max(0.0);
            clear * (1.0 - 0.6 * near * near * (3.0 - 2.0 * near))
        });
        [255, 255, 255, ((1.0 - clear) * 255.0).round() as u8]
    });
    Picture {
        width: EDGE,
        height: EDGE,
        rgba: texels.collect(),
    }
}

fn view(camera: &Camera) -> Value {
    json!({
        "name": camera.name,
        "position": camera.eye,
        "pitch": camera.pitch_degrees(),
        "yaw": camera.yaw_degrees(),
        "fieldOfView": camera.fov_y_degrees,
    })
}

fn materials() -> Value {
    palette()
        .map(|(id, entry)| {
            let intensity = entry.emission.into_iter().fold(0.0, f32::max);
            json!({
                "slot": id,
                "name": entry.name,
                "picture": format!("textures/{}.png", entry.pattern.name()),
                "tileCells": entry.pattern.cells(),
                "tileTop": entry.pattern.top(),
                "roughness": entry.roughness,
                "metalness": entry.metalness,
                "emission": entry.emission.map(|part| part / intensity.max(f32::MIN_POSITIVE)),
                "emissionIntensity": intensity,
                "resistance": entry.resistance,
                "scorched": entry.scorched,
                "chip": mean(&entry.pattern.paint()),
            })
        })
        .collect()
}

fn lights() -> Value {
    LIGHTS
        .iter()
        .map(|light| {
            let mut value = json!({
                "name": light.name,
                "color": light.color,
                "intensity": light.intensity,
                "shadow": light.shadow,
            });
            let kind = match light.kind {
                LightKind::Hemisphere { ground } => {
                    json!({ "kind": "hemisphere", "ground": ground })
                }
                LightKind::Directional { direction, range } => {
                    json!({ "kind": "directional", "direction": direction, "range": range })
                }
                LightKind::Point { position, range } => {
                    json!({ "kind": "point", "position": position, "range": range })
                }
                LightKind::Spot {
                    position,
                    direction,
                    range,
                    outer_angle_radians,
                    penumbra,
                } => json!({
                    "kind": "spot",
                    "position": position,
                    "direction": direction,
                    "range": range,
                    "outerAngle": outer_angle_radians,
                    "penumbra": penumbra,
                }),
            };
            let fields = value.as_object_mut().expect("an object");
            fields.extend(kind.as_object().expect("an object").clone());
            value
        })
        .collect()
}

fn cues() -> Value {
    hero()
        .into_iter()
        .map(|(tick, cue)| match cue {
            Cue::Shot(shot) => json!({
                "tick": tick,
                "shot": {
                    "origin": metres(shot.origin),
                    "direction": shot.direction,
                    "radius": shot.radius * VOXEL_SIZE,
                    "bite": shot.bite() * VOXEL_SIZE,
                    "power": shot.power,
                },
            }),
            Cue::Charge(charge) => json!({
                "tick": tick,
                "charge": {
                    "body": charge.body,
                    "cut": charge.cut.map(|cut| json!({
                        "center": metres(cut.centre),
                        "radius": cut.radius * VOXEL_SIZE,
                    })),
                    "boxes": charge.boxes.iter().map(region).collect::<Vec<_>>(),
                    "impulse": charge.impulse.map(|impulse| json!({
                        "point": metres(impulse.point),
                        "newtonSeconds": impulse.newton_seconds,
                    })),
                },
            }),
        })
        .collect()
}

fn main() {
    let out = std::env::args().nth(1).expect("a directory to write");
    let out = Path::new(&out);
    for part in ["bodies", "textures"] {
        fs::create_dir_all(out.join(part)).expect("create the directories");
    }
    let bodies: Value = corridor()
        .into_iter()
        .map(|body| {
            let cells = format!("bodies/{}.cells", body.name.replace(' ', "-"));
            fs::write(out.join(&cells), &body.grid.cells).expect("write a body");
            let pose = if body.carried {
                panel_pose(0)
            } else {
                Pose::at(metres(body.origin.map(f64::from)))
            };
            json!({
                "name": body.name,
                "size": body.grid.dims,
                "cells": cells,
                "anchors": body.anchors.iter().map(region).collect::<Vec<_>>(),
                "pose": placed(pose),
                "carried": body.carried,
            })
        })
        .collect();
    for pattern in PATTERNS {
        let path = out.join(format!("textures/{}.png", pattern.name()));
        write_picture(&path, &Pattern::paint(pattern));
    }
    write_picture(&out.join("textures/sky.png"), &sky());
    write_picture(&out.join("textures/dust.png"), &dust());
    let props: Value = [CRATE, DRONE]
        .iter()
        .map(|prop| {
            let parts = prop.parts.iter().map(|part| {
                json!({ "center": part.centre, "halfExtents": part.half_extents, "color": part.color })
            });
            json!({
                "name": prop.name,
                "position": prop.position,
                "halfExtents": prop.half_extents,
                "roughness": prop.roughness,
                "density": prop.density,
                "parts": parts.collect::<Vec<_>>(),
            })
        })
        .collect();
    let walk_ticks = (WALK_SECONDS * f64::from(STEPS_PER_SECOND)) as u32;
    let walk: Value = (0..=walk_ticks)
        .map(|tick| view(&walk(f64::from(tick) / f64::from(STEPS_PER_SECOND))))
        .collect();
    let panel_ticks = (PANEL_SECONDS * f64::from(STEPS_PER_SECOND)) as u32;
    let scene = json!({
        "cellSize": VOXEL_SIZE,
        "density": DENSITY,
        "rubbleBelow": RUBBLE,
        "scorch": SCORCH * VOXEL_SIZE,
        "blastPower": BLAST_POWER,
        "exposure": EXPOSURE,
        "cornerOcclusion": CORNER_OCCLUSION,
        "bloom": BLOOM,
        "materials": materials(),
        "bodies": bodies,
        "props": props,
        "lights": lights(),
        "cameras": CAMERAS.iter().map(view).collect::<Vec<_>>(),
        "walk": walk,
        "panelWay": way(panel_ticks, panel_pose),
        "droneWay": way(HERO_TICKS, drone_pose),
        "hero": cues(),
    });
    let text = serde_json::to_string(&scene).expect("the scene as JSON");
    fs::write(out.join("scene.json"), text).expect("write the scene");
}
