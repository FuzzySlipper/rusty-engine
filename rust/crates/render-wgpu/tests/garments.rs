//! Garments solved as cloth (`garments.rs`): a skirt over a hip and legs,
//! its waist held. What it does is read off pictures, the skirt red.

mod support;

use render_host_contracts::{RendererCameraInterpolation, RendererCameraMotion};
use render_model::*;
use render_wgpu::{GarmentsDrawn, RendererOptions};
use serde_json::json;
use support::*;

const AROUND: usize = 20;
const DOWN: usize = 10;
const STEP: f64 = 1.0 / 60.0;
/// How far the clip "swing" turns the pillar towards the camera.
const SWUNG: f32 = 0.6;

/// A character: a pillar of 24 cm to stand in for hips and
/// legs, all of it outermost, and a skirt around it from 1 m down to 0.4,
/// whose first two rows of vertices are held.
fn skirted() -> Vec<u8> {
    wearing(0, (8, AROUND), None)
}

/// The same with `under` shorter green skirts listed before it and worn
/// under it, over a pillar of so many rows and vertices around; on a joint of
/// its own, at its top, where `follows` is how much the skirt is on it too.
fn wearing(under: usize, pillar: (usize, usize), follows: Option<f32>) -> Vec<u8> {
    let ring = |radius: f32, y: f32, around: usize| {
        (0..around).map(move |at| {
            let turn = at as f32 / around as f32 * std::f32::consts::TAU;
            (
                [radius * turn.sin(), y, radius * turn.cos()],
                [turn.sin(), 0.0, turn.cos()],
            )
        })
    };
    let tube = |(rows, around): (usize, usize), shape: &dyn Fn(f32) -> (f32, f32)| {
        let vertices: Vec<([f32; 3], [f32; 3])> = (0..rows)
            .flat_map(|row| {
                let (radius, y) = shape(row as f32 / (rows - 1) as f32);
                ring(radius, y, around)
            })
            .collect();
        let at = |row: usize, column: usize| (row * around + column % around) as u32;
        let indices: Vec<u32> = (0..rows - 1)
            .flat_map(|row| (0..around).map(move |column| (row, column)))
            .flat_map(|(row, column)| {
                let [a, b] = [at(row, column), at(row, column + 1)];
                let [c, d] = [at(row + 1, column), at(row + 1, column + 1)];
                [a, c, b, b, c, d]
            })
            .collect();
        (vertices, indices)
    };
    let pillar = tube(pillar, &|down| (0.12, 1.1 - 1.1 * down));
    let skirt = |out: f32, long: f32| {
        tube((DOWN, AROUND), &|down| {
            (out + 0.15 * long * down, 1.0 - long * down)
        })
    };
    let held: Vec<f32> = (0..DOWN * AROUND)
        .map(|vertex| if vertex < 2 * AROUND { 1.0 } else { 0.0 })
        .collect();

    let mut bin: Vec<u8> = Vec::new();
    let mut views = Vec::new();
    let mut accessors = Vec::new();
    let mut add =
        |bytes: Vec<u8>, component: u32, count: usize, kind: &str, more: serde_json::Value| {
            views.push(json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": bytes.len()}));
            bin.extend(bytes);
            bin.resize(bin.len().next_multiple_of(4), 0);
            let mut accessor = json!({"bufferView": views.len() - 1, "componentType": component,
            "count": count, "type": kind});
            accessor
                .as_object_mut()
                .unwrap()
                .extend(more.as_object().cloned().unwrap_or_default());
            accessors.push(accessor);
            accessors.len() - 1
        };
    let mut primitives = Vec::new();
    let mut worn = vec![(pillar, None, 0)];
    for inner in 0..under {
        worn.push((
            skirt(0.125 + 0.001 * inner as f32, 0.3),
            Some(held.clone()),
            2,
        ));
    }
    worn.push((skirt(0.13, 0.6), Some(held), 1));
    for ((vertices, indices), held, material) in worn {
        let count = vertices.len();
        let positions: Vec<f32> = vertices
            .iter()
            .flat_map(|(position, _)| *position)
            .collect();
        let normals: Vec<f32> = vertices.iter().flat_map(|(_, normal)| *normal).collect();
        let on_leg = match held {
            Some(_) => follows.unwrap_or(0.0),
            None => f32::from(follows.is_some()),
        };
        let mut attributes = json!({
            "POSITION": add(floats(&positions), 5126, count, "VEC3",
                json!({"min": [-0.5, 0.0, -0.5], "max": [0.5, 1.1, 0.5]})),
            "NORMAL": add(floats(&normals), 5126, count, "VEC3", json!({})),
            "JOINTS_0": add([0, 1, 0, 0].repeat(count), 5121, count, "VEC4", json!({})),
            "WEIGHTS_0": add(floats(&[1.0 - on_leg, on_leg, 0.0, 0.0].repeat(count)), 5126, count, "VEC4", json!({})),
        });
        let extra = match &held {
            Some(held) => ("_HELD", floats(held)),
            None => ("_OUTSIDE", floats(&vec![1.0; count])),
        };
        attributes[extra.0] = add(extra.1, 5126, count, "SCALAR", json!({})).into();
        let index = indices
            .iter()
            .flat_map(|index| index.to_le_bytes())
            .collect();
        let index = add(index, 5125, indices.len(), "SCALAR", json!({}));
        primitives.push(json!({"attributes": attributes, "indices": index, "material": material}));
    }
    let inverses = [0.0, -1.1].map(|y| glam::Mat4::from_translation(glam::vec3(0.0, y, 0.0)));
    let inverses = inverses.map(|inverse| inverse.to_cols_array());
    let inverse = add(floats(inverses.as_flattened()), 5126, 2, "MAT4", json!({}));
    let time = add(
        floats(&[0.0, 1.0]),
        5126,
        2,
        "SCALAR",
        json!({"min": [0.0], "max": [1.0]}),
    );
    let still = add(
        floats(&[0.0, 0.0, 0.0, 1.0].repeat(2)),
        5126,
        2,
        "VEC4",
        json!({}),
    );
    let forward = glam::Quat::from_rotation_x(-SWUNG).to_array();
    let swung = add(
        floats(&[[0.0, 0.0, 0.0, 1.0], forward].concat()),
        5126,
        2,
        "VEC4",
        json!({}),
    );
    let document = json!({
        "asset": {"version": "2.0"},
        "scene": 0,
        "scenes": [{"nodes": [0, 1]}],
        "nodes": [
            {"mesh": 0, "skin": 0},
            {"name": "root", "children": [2]},
            {"name": "leg", "translation": [0.0, 1.1, 0.0]},
        ],
        "skins": [{"joints": [1, 2], "inverseBindMatrices": inverse}],
        "animations": [{
            "name": "rest",
            "samplers": [{"input": time, "output": still}],
            "channels": [{"sampler": 0, "target": {"node": 1, "path": "rotation"}}],
        }, {
            "name": "swing",
            "samplers": [{"input": time, "output": swung}],
            "channels": [{"sampler": 0, "target": {"node": 2, "path": "rotation"}}],
        }],
        "materials": [
            {"pbrMetallicRoughness": {"baseColorFactor": [0.05, 0.05, 1.0, 1.0]}},
            {"name": "red", "pbrMetallicRoughness": {"baseColorFactor": [1.0, 0.05, 0.05, 1.0]}, "doubleSided": true},
            {"name": "green", "pbrMetallicRoughness": {"baseColorFactor": [0.05, 1.0, 0.05, 1.0]}, "doubleSided": true},
        ],
        "meshes": [{"primitives": primitives}],
        "accessors": accessors,
        "bufferViews": views,
        "buffers": [{"byteLength": bin.len()}],
    });
    let mut json = serde_json::to_vec(&document).unwrap();
    json.resize(json.len().next_multiple_of(4), b' ');
    let mut glb = Vec::new();
    for word in [0x4654_6c67_u32, 2, (28 + json.len() + bin.len()) as u32] {
        glb.extend_from_slice(&word.to_le_bytes());
    }
    glb.extend_from_slice(&(json.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"JSON");
    glb.extend(json);
    glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"BIN\0");
    glb.extend(bin);
    glb
}

/// The skirted character `1`, shown from the front.
struct Scene {
    harness: Harness,
    asset: AnimatedMeshAsset,
    time: f64,
}

impl Scene {
    /// None on an adapter without 16-bit floats.
    fn new(on: bool) -> Option<Self> {
        Self::of(on, skirted())
    }

    fn of(on: bool, bytes: Vec<u8>) -> Option<Self> {
        let mut harness = Harness::new(RendererOptions {
            default_world_lights: true,
            settings: RendererSettingsDescriptor {
                garment_solving: on,
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        });
        harness.renderer.solve_garments_in_software();
        if harness
            .renderer
            .settings_readout()
            .garment_solving
            .is_some()
        {
            not_run::not_run("no garments are solved on this device");
            return None;
        }
        let asset = open_glb(&bytes);
        let hash = asset.identity.clone().expect("identity");
        harness.resources.insert(
            &format!(
                "animated-mesh-resource/{}",
                hash.trim_start_matches("sha256:")
            ),
            bytes,
        );
        harness.apply(vec![
            RenderDiff::DefineAnimatedMesh {
                asset: asset.clone(),
            },
            animated(1, None, &asset, at(0.0)),
        ]);
        harness.play(1, sample("rest", 0.0));
        harness.renderer.wait_for_garments();
        Some(Self {
            harness,
            asset,
            time: 1.0,
        })
    }

    fn place(&mut self, x: f32) {
        self.harness.apply(vec![RenderDiff::Update {
            handle: RenderHandle::new(1),
            transform: Some(at(x)),
            material: None,
            visible: None,
            metadata: None,
        }]);
    }

    /// A frame `STEP` later, seen from in front of `x`.
    fn frame(&mut self, x: f32) -> Vec<u8> {
        self.time += STEP;
        self.again(x)
    }

    fn again(&mut self, x: f32) -> Vec<u8> {
        self.harness.renderer.set_presentation_time(self.time);
        self.harness
            .render(&camera([f64::from(x), 0.7, 1.6], 0.0, 0.0))
            .1
    }

    /// Walks to `to` in `frames`, then answers the last picture.
    fn walk(&mut self, from: f32, to: f32, frames: u32) -> Vec<u8> {
        let mut picture = Vec::new();
        for frame in 1..=frames {
            let x = from + (to - from) * frame as f32 / frames as f32;
            self.place(x);
            picture = self.frame(x);
        }
        picture
    }

    /// Stands, then walks until its skirt trails; answers where it is then.
    fn trailing(&mut self) -> f32 {
        self.walk(0.0, 0.0, 30);
        (1..=40)
            .map(|frame| frame as f32 / 40.0)
            .find(|x| swing(&self.walk(x - 1.0 / 40.0, *x, 1)) < -3.0)
            .expect("it trails")
    }
}

fn at(x: f32) -> Transform {
    transform([x, 0.0, 0.0], 0.0, [1.0; 3])
}

/// The least and most column of the skirt in the row `y` of the picture.
fn skirt(rgba: &[u8], y: u32) -> Option<(u32, u32)> {
    let red: Vec<u32> = (0..WIDTH)
        .filter(|&x| {
            let [r, _, b, _] = pixel(rgba, WIDTH, x, y);
            r > 60 && r > b.saturating_mul(2)
        })
        .collect();
    Some((*red.first()?, *red.last()?))
}

/// The lowest row the skirt is in.
fn hem(rgba: &[u8]) -> u32 {
    (0..HEIGHT)
        .rev()
        .find(|&y| skirt(rgba, y).is_some())
        .expect("a skirt")
}

/// How far the middle of the skirt near its hem is from the picture's, to
/// the right.
fn swing(rgba: &[u8]) -> f32 {
    let (least, most) = skirt(rgba, hem(rgba) - 6).unwrap();
    (least + most) as f32 / 2.0 - (WIDTH - 1) as f32 / 2.0
}

/// How many pixels of the leg show with cloth both above and below them.
fn bare(rgba: &[u8]) -> usize {
    (0..WIDTH)
        .map(|x| {
            let cloth = |y: &u32| {
                let [r, _, b, _] = pixel(rgba, WIDTH, x, *y);
                r > 60 && r > b.saturating_mul(2)
            };
            let (Some(first), Some(last)) =
                ((0..HEIGHT).find(cloth), (0..HEIGHT).rev().find(cloth))
            else {
                return 0;
            };
            (first..last)
                .filter(|&y| {
                    let [r, _, b, _] = pixel(rgba, WIDTH, x, y);
                    b > 60 && b > r.saturating_mul(2)
                })
                .count()
        })
        .sum()
}

#[test]
fn a_skirt_trails_a_walk_and_swings_on_past_its_stop() {
    let Some(mut scene) = Scene::new(true) else {
        return;
    };
    let hanging = scene.walk(0.0, 0.0, 30);
    assert!(swing(&hanging).abs() < 2.5, "it hangs: {}", swing(&hanging));
    let mut trails = 0.0f32;
    let mut walking = Vec::new();
    for frame in 0..40 {
        let x = frame as f32 / 40.0;
        walking = scene.walk(x, x + 1.0 / 40.0, 1);
        trails = trails.min(swing(&walking));
    }
    assert!(trails < -3.0, "it trails: {trails}");
    let most = (0..40)
        .map(|_| swing(&scene.frame(1.0)))
        .fold(f32::MIN, f32::max);
    assert!(most > 1.0, "it swings past: {most}");
    let settled = scene.walk(1.0, 1.0, 90);
    assert!(
        swing(&settled).abs() < 2.5,
        "it hangs again: {}",
        swing(&settled)
    );
    let mut skinned = Scene::new(false).unwrap();
    let skinned = skinned.walk(0.0, 1.0, 40);
    assert!(
        swing(&skinned).abs() < 1.0,
        "the skinned one follows: {}",
        swing(&skinned)
    );
    // Its waist is where the pose has it.
    let waist = (0..HEIGHT).find(|&y| skirt(&skinned, y).is_some()).unwrap() + 1;
    assert_eq!(skirt(&walking, waist), skirt(&skinned, waist));
}

/// A leg of 1 cm triangles, a hundred and more to a cell of the contacts'
/// grid, holds the cloth off as one of a few large ones does.
#[test]
fn a_leg_of_small_triangles_does_not_come_through() {
    let Some(mut scene) = Scene::of(true, wearing(0, (110, 76), None)) else {
        return;
    };
    scene.walk(0.0, 0.0, 30);
    let bare: Vec<usize> = (0..40)
        .map(|frame| frame as f32 / 20.0)
        .map(|x| bare(&scene.walk(x, x + 1.0 / 20.0, 1)))
        .collect();
    assert!(bare.iter().sum::<usize>() < 8, "{bare:?}");
}

/// Contacts looked up once a frame let it.
#[test]
fn a_leg_does_not_come_through_in_a_quick_turn() {
    // One turn shows from 5 to 66 bare pixels, by how far it goes in a frame.
    let turns = [17.0, 18.0, 19.0].map(|degrees: f32| {
        let mut scene = Scene::new(true)?;
        scene.walk(0.0, 0.0, 30);
        let bare = (1..=30).map(|frame| {
            let x = frame as f32 / 20.0;
            let turned = degrees * frame.min(10) as f32;
            scene.harness.apply(vec![RenderDiff::Update {
                handle: RenderHandle::new(1),
                transform: Some(transform([x, 0.0, 0.0], turned, [1.0; 3])),
                material: None,
                visible: None,
                metadata: None,
            }]);
            bare(&scene.frame(x))
        });
        Some(bare.sum::<usize>())
    });
    let [Some(a), Some(b), Some(c)] = turns else {
        return;
    };
    assert!(a + b + c < 200, "{turns:?}");
}

/// A skirt holds a leg it is worn round, however far that swings ahead of the
/// pose, and lets through a limb it is not: an arm would hold it up.
#[test]
fn cloth_holds_the_limbs_it_is_worn_round() {
    let swings = |follows: f32| {
        let mut scene = Scene::of(true, wearing(0, (8, AROUND), Some(follows)))?;
        scene.walk(0.0, 0.0, 30);
        let bare = (1..=60).map(|frame| {
            let share = (frame as f32 / 12.0).min(1.0);
            scene.harness.play(1, sample("swing", share * 0.999));
            bare(&scene.frame(0.0))
        });
        Some(bare.collect::<Vec<usize>>())
    };
    let (Some(worn), Some(not)) = (swings(0.15), swings(0.0)) else {
        return;
    };
    assert!(worn.iter().sum::<usize>() < 40, "{worn:?}");
    assert!(not.iter().sum::<usize>() > 400, "{not:?}");
}

#[test]
fn cloth_taken_up_in_a_run_goes_as_fast_as_its_character() {
    let Some(mut scene) = Scene::new(true) else {
        return;
    };
    // From the first frame it is solved.
    let left = (0..6)
        .map(|frame| swing(&scene.walk(frame as f32 / 20.0, (frame + 1) as f32 / 20.0, 1)))
        .fold(0.0f32, f32::min);
    assert!(left > -4.0, "it is left behind: {left}");
}

#[test]
fn a_frame_without_a_new_time_draws_the_cloth_where_it_was() {
    let Some(mut scene) = Scene::new(true) else {
        return;
    };
    let walking = scene.walk(0.0, 1.0, 40);
    // Skinned again without a step of time, as a second view or a capture
    // beside a paused game has it.
    scene.harness.play(1, sample("rest", 0.5));
    assert_eq!(differing_pixels(&walking, &scene.again(1.0)), 0);
}

#[test]
fn cloth_starts_from_the_pose_when_its_character_is_placed_elsewhere() {
    let Some(mut scene) = Scene::new(true) else {
        return;
    };
    scene.trailing();
    scene.place(40.0);
    for frame in 0..10 {
        let after = swing(&scene.frame(40.0));
        assert!(after.abs() < 1.5, "frame {frame} after: {after}");
    }
}

#[test]
fn cloth_starts_from_the_pose_at_a_camera_cut() {
    let Some(mut scene) = Scene::new(true) else {
        return;
    };
    let x = f64::from(scene.trailing());
    let seen = |scene: &mut Scene, sample: u32, cut: bool| {
        scene.time += STEP;
        scene.harness.renderer.set_presentation_time(scene.time);
        let mut view = camera([x, 0.7, 1.6], 0.0, 0.0);
        view.motion = Some(RendererCameraMotion {
            sample_id: sample.to_string(),
            sample_time_seconds: scene.time,
            delay_seconds: 0.0,
            interpolation: RendererCameraInterpolation::Pose,
            cut,
        });
        swing(&scene.harness.render(&view).1)
    };
    let kept = seen(&mut scene, 0, false);
    assert!(kept < -1.5, "another view of the same shot: {kept}");
    let cut = seen(&mut scene, 1, true);
    assert!(cut.abs() < 1.0, "another shot: {cut}");
}

/// Two garments of a character are solved, the first its GLB lists.
#[test]
fn a_garment_over_the_limit_follows_the_pose_and_is_named() {
    for (under, over_limit) in [(1, vec![]), (2, vec!["red".to_owned()])] {
        let Some(mut scene) = Scene::of(true, wearing(under, (8, AROUND), None)) else {
            return;
        };
        scene.walk(0.0, 0.0, 30);
        let trails = (0..40)
            .map(|frame| frame as f32 / 40.0)
            .map(|x| swing(&scene.walk(x, x + 1.0 / 40.0, 1)))
            .fold(0.0, f32::min);
        if over_limit.is_empty() {
            assert!(trails < -3.0, "the second is solved: {trails}");
        } else {
            assert!(trails > -1.5, "the third is not: {trails}");
        }
        let readout = scene.harness.renderer.garment_readout();
        assert_eq!(readout.len(), 1);
        assert_eq!(readout[0].garments, under + 1);
        assert_eq!(readout[0].drawn, GarmentsDrawn::Solved);
        assert_eq!(readout[0].over_limit, over_limit);
    }
}

#[test]
fn a_severed_characters_garments_follow_the_pose_and_say_so() {
    let Some(mut scene) = Scene::new(true) else {
        return;
    };
    scene.walk(0.0, 0.0, 2);
    let drawn = |scene: &Scene| scene.harness.renderer.garment_readout()[0].drawn;
    assert_eq!(drawn(&scene), GarmentsDrawn::Solved);
    scene.harness.controls(
        1,
        AnimatedMeshPose {
            cuts: vec![JointCut {
                joint: 0,
                pose: vec![Transform::IDENTITY],
                placement: Transform::IDENTITY,
            }],
            ..AnimatedMeshPose::default()
        },
    );
    scene.walk(0.0, 0.0, 2);
    assert_eq!(drawn(&scene), GarmentsDrawn::Severed);
}

#[test]
fn the_nearest_characters_garments_are_solved_and_the_rest_follow_the_pose() {
    let Some(mut scene) = Scene::new(true) else {
        return;
    };
    let view = |x: f64| composition_of(camera([x, 0.7, 1.6], 0.0, 0.0));
    let drawn = |scene: &Scene| -> Vec<(u64, GarmentsDrawn)> {
        let readout = scene.harness.renderer.garment_readout();
        readout
            .iter()
            .map(|one| (one.character.raw(), one.drawn))
            .collect()
    };
    let asset = scene.asset.clone();
    scene.harness.apply(vec![
        animated(2, None, &asset, at(5.0)),
        animated(3, None, &asset, at(40.0)),
    ]);
    let from = |scene: &mut Scene, x: f64| {
        scene.time += STEP;
        scene
            .harness
            .renderer
            .set_view_composition(&view(x), scene.time);
        scene.harness.composition(scene.time);
        scene.harness.renderer.wait_for_garments();
        scene.harness.composition(scene.time);
        drawn(scene)
    };
    use GarmentsDrawn::{AnotherNearer, Far, Solved};
    assert_eq!(
        from(&mut scene, 0.0),
        [(1, Solved), (2, AnotherNearer), (3, Far)]
    );
    // Nearly as near is not enough to take it over.
    assert_eq!(
        from(&mut scene, 2.6),
        [(1, Solved), (2, AnotherNearer), (3, Far)]
    );
    assert_eq!(
        from(&mut scene, 4.5),
        [(1, AnotherNearer), (2, Solved), (3, Far)]
    );
}

#[test]
fn a_software_adapter_draws_garments_as_posed_and_says_so() {
    let harness = Harness::new(RendererOptions {
        settings: RendererSettingsDescriptor {
            garment_solving: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    let readout = harness.renderer.settings_readout();
    if harness.gpu.is_software() {
        assert_eq!(
            readout.garment_solving,
            Some(SettingRefusal::SoftwareAdapter)
        );
    }
    assert_eq!(
        readout.effective.garment_solving,
        readout.garment_solving.is_none()
    );
}
