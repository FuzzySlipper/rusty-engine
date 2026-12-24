//! Skinning on the GPU (`skin.rs`) draws what skinning on the CPU draws:
//! the same skinned character with a weapon on its hand, drawn plain, with
//! its motion, in cascaded and traced shadows, and in an output capture,
//! by a renderer that skins on the GPU and one that skins on the CPU
//! (`RendererOptions::cpu_skinning`). The two differ only by float
//! rounding: at most `TOLERANCE` levels in a channel, in a few pixels.

mod support;

use render_model::RendererSettingsDescriptor;
use render_model::*;
use render_wgpu::{Gpu, OverlayShown, RendererOptions};
use support::*;

/// The binary's one device, with ray queries, and a turn on it: every test
/// takes the turn, so one test draws at a time. The Vulkan loader before
/// 1.4.345 reads freed memory when a thread names an object (as a debug
/// build does every object) while another thread makes or destroys a device
/// (KhronosGroup/Vulkan-Loader#1863, #11065), so no test makes or drops a
/// device of its own; and tests sharing a ray-query device at once hang on
/// RADV (`ray_gi.rs`).
fn device() -> (std::sync::MutexGuard<'static, ()>, Gpu) {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    static GPU: std::sync::OnceLock<Gpu> = std::sync::OnceLock::new();
    let turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let gpu = GPU.get_or_init(|| Gpu::headless_with_ray_queries().expect("a device"));
    (turn, gpu.clone())
}

const BODY: u64 = 1;
const WEAPON: u64 = 2;
const RUNNER: u64 = 3;

/// The largest channel difference rounding may make between the two.
const TOLERANCE: u8 = 2;
/// The share of pixels that may differ at all.
const DIFFERING: f64 = 0.002;

fn sample(normalized_time: f32) -> AnimatedMeshPlaybackCommand {
    AnimatedMeshPlaybackCommand::Sample {
        clip: "run".to_owned(),
        normalized_time,
    }
}

/// The joint attachment character, running, with a weapon on its right
/// hand, over a floor in a sun's light.
fn scene(harness: &mut Harness) {
    // Another skinned asset defined first, so the body's rest data lies
    // further into the rest arenas than the start: read from where it lies.
    let mage = admit(harness, "csharp-cloak-comparison/content/mage.glb");
    let body = admit(harness, "csharp-joint-attachments/content/body.glb");
    let weapon = admit(harness, "csharp-joint-attachments/content/weapon.glb");
    harness.apply(vec![
        RenderDiff::DefineAnimatedMesh { asset: mage },
        RenderDiff::DefineAnimatedMesh {
            asset: body.clone(),
        },
        RenderDiff::DefineAnimatedMesh {
            asset: weapon.clone(),
        },
        animated(BODY, None, &body, Transform::IDENTITY),
        // A second runner, whose vertices lie further into the arena than
        // the first's: drawn, traced and copied from where they lie.
        animated(
            RUNNER,
            None,
            &body,
            transform([-1.6, 0.0, -0.8], 30.0, [1.0; 3]),
        ),
        animated(
            WEAPON,
            Some(BODY),
            &weapon,
            Transform {
                translation: [0.0; 3],
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [0.01; 3],
            },
        ),
        RenderDiff::SetParentJoint {
            handle: RenderHandle::new(WEAPON),
            joint: Some("RightHand".to_owned()),
        },
        RenderDiff::DefineMaterial {
            material: material("material/floor", [0.75, 0.75, 0.72, 1.0], None),
        },
        static_mesh(
            "mesh/floor",
            box_mesh([-4.0, -0.1, -4.0], [4.0, 0.0, 4.0], |_| 0),
            "material/floor",
        ),
        instance(20, None, "mesh/floor", Transform::IDENTITY),
        group(23, None, transform([2.5, 4.0, 1.5], 0.0, [1.0; 3])),
        RenderDiff::CreateLight {
            handle: RenderHandle::new(21),
            parent: Some(RenderHandle::new(23)),
            light: LightDescriptor::Directional {
                color: [1.0, 0.97, 0.9],
                intensity: 2.5,
                enabled: true,
                direction: [-0.5, -1.0, -0.3],
                range: None,
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(22),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [1.0; 3],
                intensity: 0.35,
                enabled: true,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
                range: None,
            },
        },
    ]);
    harness.play(BODY, sample(0.5));
    harness.play(RUNNER, sample(0.2));
}

/// From the front, and from above where the shadows fall.
fn views() -> [render_host_contracts::RendererCompositionCamera; 2] {
    [
        camera([4.0, 3.0, 6.0], -33.690_067, -11.750_674),
        camera([0.5, 5.5, 3.5], 0.0, -58.0),
    ]
}

/// A harness on `gpu` that skins on the GPU, and one that skins on the CPU.
fn pair(gpu: &Gpu, options: RendererOptions) -> [Harness; 2] {
    [false, true].map(|cpu_skinning| {
        let mut harness = Harness::on(
            gpu.clone(),
            RendererOptions {
                cpu_skinning,
                ..options
            },
        );
        scene(&mut harness);
        harness
    })
}

fn pose(harnesses: &mut [Harness; 2], normalized_time: f32) {
    for harness in harnesses {
        harness.play(BODY, sample(normalized_time));
    }
}

/// The two pictures differ by rounding at most.
#[track_caller]
fn same(what: &str, gpu: &[u8], cpu: &[u8]) {
    assert_eq!(gpu.len(), cpu.len());
    let mut differing = 0;
    let mut largest = 0;
    for (a, b) in gpu.as_chunks::<4>().0.iter().zip(cpu.as_chunks::<4>().0) {
        let difference = a
            .iter()
            .zip(b)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0);
        largest = largest.max(difference);
        differing += usize::from(difference > 0);
    }
    let share = differing as f64 / (gpu.len() / 4) as f64;
    eprintln!("{what}: {differing} pixels differ, by at most {largest}");
    assert!(
        largest <= TOLERANCE && share <= DIFFERING,
        "{what}: {differing} pixels differ ({share:.4}), by at most {largest}"
    );
}

/// The GPU's pass posed the skinned meshes, and the CPU's renderer had none.
fn skinned_on_the_gpu(harnesses: &[Harness; 2]) {
    let timed = |harness: &Harness| {
        let readout = harness.renderer.gpu_readout();
        readout.timestamps.then(|| {
            readout
                .passes
                .iter()
                .find(|pass| pass.pass == "skinning")
                .map_or(0, |pass| pass.timed_frames)
        })
    };
    if let (Some(gpu), Some(cpu)) = (timed(&harnesses[0]), timed(&harnesses[1])) {
        assert!(gpu > 0, "the GPU renderer's skinning pass ran");
        assert_eq!(cpu, 0, "the CPU renderer ran no skinning pass");
    }
}

#[test]
fn a_character_skinned_on_the_gpu_draws_as_one_skinned_on_the_cpu() {
    let (_turn, gpu) = device();
    let mut harnesses = pair(
        &gpu,
        RendererOptions {
            default_world_lights: false,
            ..RendererOptions::default()
        },
    );
    for (step, normalized_time) in [0.5, 0.1, 0.35, 0.8].into_iter().enumerate() {
        pose(&mut harnesses, normalized_time);
        for (index, view) in views().iter().enumerate() {
            let [gpu, cpu] = harnesses.each_mut().map(|harness| harness.render(view).1);
            same(&format!("pose {step}, view {index}"), &gpu, &cpu);
        }
    }
    skinned_on_the_gpu(&harnesses);
}

/// `glb` with each vertex's largest weight and one more in `JOINTS_1` and
/// `WEIGHTS_1`, and the rest in the first set; `shared` of its weight goes to
/// two more joints there.
fn in_two_sets(glb: &[u8], shared: f32) -> Vec<u8> {
    let read = gltf::Gltf::from_slice(glb).expect("a GLB");
    let mut blob = read.blob.clone().expect("a binary chunk");
    let json_length = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let mut json: serde_json::Value = serde_json::from_slice(&glb[20..20 + json_length]).unwrap();
    let mut moved = 0;
    for mesh in read.meshes() {
        for primitive in mesh.primitives() {
            let reader = primitive.reader(|_| Some(&blob));
            let Some((joints, weights)) = reader.read_joints(0).zip(reader.read_weights(0)) else {
                continue;
            };
            let mut sets = [const { (Vec::new(), Vec::new()) }; 2];
            let more = [[0.0, 0.0], [shared * 0.75, shared * 0.25]];
            for (joints, weights) in joints.into_u16().zip(weights.into_f32()) {
                let mut order = [0, 1, 2, 3];
                order.sort_by(|a: &usize, b| weights[*b].total_cmp(&weights[*a]));
                let [largest, second, third, last] = order;
                moved += usize::from(weights[second] > 0.0);
                for ((set, [a, b]), more) in
                    (sets.iter_mut().zip([[second, last], [largest, third]])).zip(more)
                {
                    set.0.push([joints[a], joints[b], 1, 2]);
                    let [a, b] = [a, b].map(|at| weights[at] * (1.0 - shared));
                    set.1.push([a, b, more[0], more[1]]);
                }
            }
            for (set, (joints, weights)) in sets.iter().enumerate() {
                for (name, component, bytes) in [
                    ("JOINTS", 5123, bytemuck::cast_slice::<_, u8>(joints)),
                    ("WEIGHTS", 5126, bytemuck::cast_slice(weights)),
                ] {
                    let views = json["bufferViews"].as_array_mut().unwrap();
                    views.push(serde_json::json!({
                        "buffer": 0, "byteOffset": blob.len(), "byteLength": bytes.len()
                    }));
                    let view = views.len() - 1;
                    blob.extend(bytes);
                    let accessors = json["accessors"].as_array_mut().unwrap();
                    accessors.push(serde_json::json!({
                        "bufferView": view, "componentType": component,
                        "count": joints.len(), "type": "VEC4"
                    }));
                    let accessor = accessors.len() - 1;
                    json["meshes"][mesh.index()]["primitives"][primitive.index()]["attributes"]
                        [format!("{name}_{set}")] = accessor.into();
                }
            }
        }
    }
    assert!(moved > 100, "{moved} vertices are moved by two joints");
    json["buffers"][0]["byteLength"] = blob.len().into();
    let mut json = json.to_string().into_bytes();
    json.resize(json.len().next_multiple_of(4), b' ');
    let mut out = b"glTF\x02\0\0\0".to_vec();
    out.extend(((28 + json.len() + blob.len()) as u32).to_le_bytes());
    for (kind, chunk) in [(b"JSON", json), (b"BIN\0", blob)] {
        out.extend((chunk.len() as u32).to_le_bytes());
        out.extend(kind);
        out.extend(chunk);
    }
    out
}

/// A vertex may be moved by eight joints (#12382): a character whose
/// weights are spread over two sets, the largest in the second, draws as it
/// does with one, on the GPU and on the CPU; and moved by up to six at once,
/// it draws alike on both, and otherwise than before.
#[test]
fn a_character_with_its_weights_in_two_sets_draws_as_with_one() {
    let (_turn, gpu) = device();
    let one = fixture("csharp-joint-attachments/content/body.glb");
    let two = in_two_sets(&one, 0.0);
    let drawn = |glb: &[u8], cpu_skinning| {
        let options = RendererOptions {
            cpu_skinning,
            ..RendererOptions::default()
        };
        let mut harness = Harness::on(gpu.clone(), options);
        let body = admit_bytes(&mut harness, glb.to_vec());
        harness.apply(vec![
            RenderDiff::DefineAnimatedMesh {
                asset: body.clone(),
            },
            animated(BODY, None, &body, Transform::IDENTITY),
        ]);
        harness.play(BODY, sample(0.35));
        views().map(|view| harness.render(&view).1)
    };
    let expected = drawn(&one, false);
    for cpu_skinning in [false, true] {
        for (view, (one, two)) in expected.iter().zip(drawn(&two, cpu_skinning)).enumerate() {
            same(
                &format!("two sets, cpu {cpu_skinning}, view {view}"),
                &two,
                one,
            );
        }
    }
    let six = in_two_sets(&one, 0.4);
    let [gpu, cpu] = [false, true].map(|cpu_skinning| drawn(&six, cpu_skinning));
    for (view, (gpu, cpu)) in gpu.iter().zip(&cpu).enumerate() {
        same(&format!("six joints, view {view}"), gpu, cpu);
        let moved = gpu.iter().zip(&expected[view]).filter(|(a, b)| a != b);
        assert!(moved.count() > 1000, "the two more joints move it");
    }
}

#[test]
fn shadows_cast_by_a_character_skinned_on_the_gpu_fall_as_the_cpus_do() {
    let (_turn, gpu) = device();
    let mut harnesses = pair(
        &gpu,
        RendererOptions {
            default_world_lights: false,
            settings: RendererSettingsDescriptor {
                shadows: true,
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        },
    );
    let view = &views()[1];
    for (step, normalized_time) in [0.5, 0.0, 0.6].into_iter().enumerate() {
        pose(&mut harnesses, normalized_time);
        let [gpu, cpu] = harnesses.each_mut().map(|harness| harness.render(view).1);
        same(&format!("shadowed pose {step}"), &gpu, &cpu);
    }
}

#[test]
fn traced_shadows_of_a_character_skinned_on_the_gpu_fall_as_the_cpus_do() {
    let (_turn, gpu) = device();
    let mut harnesses = pair(
        &gpu,
        RendererOptions {
            default_world_lights: false,
            settings: RendererSettingsDescriptor {
                shadows: true,
                ray_traced_shadows: true,
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        },
    );
    if harnesses[0]
        .renderer
        .settings_readout()
        .ray_traced_shadows
        .is_some()
    {
        eprintln!("this device traces no shadows: nothing to compare");
        return;
    }
    let view = &views()[1];
    for (step, normalized_time) in [0.5, 0.0, 0.6].into_iter().enumerate() {
        pose(&mut harnesses, normalized_time);
        // The first frame of a pose builds its BLAS, the next traces it.
        let [gpu, cpu] = harnesses.each_mut().map(|harness| {
            harness.render(view);
            harness.render(view).1
        });
        same(&format!("traced pose {step}"), &gpu, &cpu);
    }
}

#[test]
fn the_motion_of_a_character_skinned_on_the_gpu_is_the_cpus() {
    let (_turn, gpu) = device();
    let mut harnesses = pair(&gpu, RendererOptions::default());
    for harness in &mut harnesses {
        harness.renderer.set_overlay_shown(OverlayShown {
            motion: true,
            ..Default::default()
        });
    }
    let view = &views()[0];
    for harness in &mut harnesses {
        harness.render(view);
        harness.render(view);
    }
    // A new pose draws its motion; held, the next frame draws none; and a
    // new pose after a held one draws its motion again.
    for (step, normalized_time) in [0.56, 0.56, 0.62, 0.1].into_iter().enumerate() {
        pose(&mut harnesses, normalized_time);
        let [gpu, cpu] = harnesses.each_mut().map(|harness| harness.render(view).1);
        same(&format!("motion step {step}"), &gpu, &cpu);
    }
}

#[test]
fn the_light_around_a_character_is_baked_in_the_pose_it_is_drawn_in() {
    let (_turn, gpu) = device();
    let mut harnesses = pair(
        &gpu,
        RendererOptions {
            default_world_lights: false,
            ..RendererOptions::default()
        },
    );
    // Only the sky lights the scene, through the volume.
    for harness in &mut harnesses {
        harness.apply(vec![
            RenderDiff::Destroy {
                handle: RenderHandle::new(21),
            },
            RenderDiff::Environment(EnvironmentOp::SetIndirectLight {
                indirect_light: Some(IndirectLightDescriptor {
                    center: [0.0, 1.0, 0.0],
                    extent: [2.0, 1.0, 2.0],
                    spacing: 0.25,
                    bounces: 1,
                    ambient: IndirectAmbient::Sky,
                    origin: [0; 3],
                }),
            }),
        ]);
    }
    let view = &views()[1];
    let baked = |harnesses: &mut [Harness; 2], bake: bool| {
        let [gpu, cpu] = harnesses.each_mut().map(|harness| {
            if bake {
                harness
                    .renderer
                    .bake_indirect_light_now()
                    .expect("a volume");
            }
            harness.render(view).1
        });
        (gpu, cpu)
    };
    baked(&mut harnesses, true);
    for (step, normalized_time) in [0.0, 0.3, 0.75].into_iter().enumerate() {
        pose(&mut harnesses, normalized_time);
        let (before, _) = baked(&mut harnesses, false);
        let (gpu, cpu) = baked(&mut harnesses, true);
        let followed = before
            .iter()
            .zip(&gpu)
            .filter(|(a, b)| a.abs_diff(**b) > 2 * TOLERANCE);
        assert!(followed.count() > 100, "the bake follows pose {step}");
        same(&format!("light in pose {step}"), &gpu, &cpu);
    }
}

#[test]
fn an_output_capture_of_a_character_skinned_on_the_gpu_is_the_cpus() {
    use render_host_contracts::{RenderOutputJob, RenderOutputOperation};
    let (_turn, gpu) = device();
    let harnesses = pair(
        &gpu,
        RendererOptions {
            default_world_lights: false,
            ..RendererOptions::default()
        },
    );
    let capture = |harness: &Harness, normalized_time: f32| {
        let mut frame = harness
            .world
            .capture_output_scene(RenderHandle::new(BODY), true)
            .expect("capture the body subtree");
        frame.push(RenderDiff::SetEvaluatedPose {
            handle: RenderHandle::new(BODY),
            pose: harness
                .poses
                .sample_clip(
                    RenderHandle::new(BODY),
                    "run",
                    normalized_time,
                    &harness.world,
                )
                .expect("the body is posed"),
        });
        let job = RenderOutputJob {
            id: 1,
            source: RenderHandle::new(BODY),
            frame,
            operation: RenderOutputOperation::Image {
                camera: Box::new(views()[0].clone()),
                width: 256,
                height: 256,
                background: [0.0; 4],
                use_camera_background: false,
                exposure: 1.0,
                aces_filmic: false,
                samples: 1,
            },
        };
        harness
            .renderer
            .capture_image(&job, &harness.resources)
            .expect("pose capture")
    };
    for normalized_time in [0.1, 0.6] {
        let [gpu, cpu] = harnesses
            .each_ref()
            .map(|harness| capture(harness, normalized_time));
        same(&format!("capture at {normalized_time}"), &gpu, &cpu);
    }
}
