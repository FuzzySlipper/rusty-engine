//! The processor time many animated figures take when all of them walk at
//! once: the crowd demo's figures (`fixtures/csharp-crowds/content`), each
//! moved and posed every update, through the Engine services and the renderer
//! as the product host drives them (`docs/crowds.md#cost`).
//!
//! ```text
//! cargo run --release -p csharp-product-runtime --example moving_figures -- \
//!     fixtures/csharp-crowds/content [--counts 400,1600] [--frames 240]
//!     [--still] [--unlit] [--png PATH]
//! ```
//!
//! - `--still`: the figures keep their places and only their poses move.
//! - `--unlit`: no sun, so no shadow cascades.
//! - `--png`: writes the last count's last frame.
//!
//! Prints, per count, the median milliseconds of each part: `publish` (the
//! product's facts), `playback` (a tenth of the figures change their pace),
//! `settle` (the call's end, which poses everybody), `apply` (the renderer
//! takes the call) and `draw` (a frame at 1920x1080 is prepared and
//! recorded).

use std::collections::{BTreeMap, HashMap};
use std::time::Instant;

use csharp_engine_abi::*;
use csharp_engine_services::{
    parse_runtime_appearance_catalog, CsharpAppearanceCallOutput, CsharpEngineCallOutput,
    EngineServiceSet, HeldRendererResources, StagedContent,
};
use render_host_contracts::{
    RendererCameraPose, RendererCameraProjection, RendererCompositionCamera,
};
use render_model::{
    LightDescriptor, LightShadowIntent, RenderDiff, RenderFrameDiff, RenderHandle,
    RendererSettingsDescriptor,
};
use render_presentation::{SceneCall, SceneChange, SceneState};
use render_wgpu::{Gpu, OffscreenTarget, RendererOptions, ResourceSource, SceneDriver};
use runtime_diagnostics::{RuntimeDiagnosticsConfig, RuntimeDiagnosticsSink};
use runtime_lifecycle::{RuntimeControlRevision, RuntimeGeneration, RuntimeInstanceId};
use runtime_ui::RuntimeUiRuntimeBinding;

// As the host: with Servo, its crate names the allocator.
#[cfg(all(any(target_os = "linux", windows), not(feature = "servo")))]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

const NAMES: [&str; 8] = [
    "farmer", "maid", "monk", "merchant", "weaver", "guard", "soldier", "captain",
];
const FIRST: u64 = 500_000;
const STEP: f64 = 1.0 / 60.0;
const SIZE: (u32, u32) = (1920, 1080);
/// Metres between neighbours, and frames drawn before any is timed.
const SPACING: f32 = 1.1;
const WARM: usize = 60;

struct Resources(HeldRendererResources);

impl ResourceSource for Resources {
    fn bytes(&self, identity: &str) -> Option<std::borrow::Cow<'_, [u8]>> {
        self.0
            .get(identity)
            .map(|bytes| std::borrow::Cow::Borrowed(bytes.as_ref()))
    }
}

fn text(value: &str) -> NativeUtf8Slice {
    NativeUtf8Slice {
        bytes: value.as_ptr(),
        len: value.len(),
    }
}

/// Calls one of the services, which must succeed.
fn call(what: &str, serve: impl FnOnce(&mut NativeOperationErrorReceipt) -> i32) {
    let mut error = NativeOperationErrorReceipt {
        diagnostics: std::ptr::null(),
        diagnostics_len: 0,
    };
    assert_eq!(serve(&mut error), 1, "{what} was refused");
}

fn binding() -> RuntimeUiRuntimeBinding {
    RuntimeUiRuntimeBinding::new(
        RuntimeInstanceId::new(1),
        RuntimeGeneration::new(1),
        RuntimeControlRevision::new(1),
    )
}

fn facts(step: u64) -> NativeProductUpdateFacts {
    NativeProductUpdateFacts {
        lifecycle_state: NativeProductLifecycleState::Running,
        generation: 1,
        control_revision: 1,
        observed_host_time_nanoseconds: (step as f64 * STEP * 1e9) as u64,
        simulation_step: step,
        fixed_step_hz: 60,
        admitted_step_count: 1,
        dropped_step_count: 0,
        fixed_delta_seconds: STEP,
        gameplay_time_selected: false,
        gameplay_rate: 1.0,
        gameplay_advance_remaining_steps: 0,
        host_elapsed_seconds: STEP,
    }
}

/// What the host hands the renderer of a finished call.
fn scene_call(services: &EngineServiceSet, output: CsharpEngineCallOutput, step: u64) -> SceneCall {
    let mut changes: Vec<SceneChange> = output
        .appearance
        .into_iter()
        .map(|item| match item {
            CsharpAppearanceCallOutput::Frame(frame) => SceneChange::Frame(frame),
            CsharpAppearanceCallOutput::Presentation(frame) => SceneChange::Presentation(frame),
        })
        .collect();
    changes.extend(output.frames.into_iter().map(SceneChange::Frame));
    SceneCall {
        changes,
        entities: HashMap::new(),
        state: SceneState {
            elapsed_seconds: services.presentation_elapsed_seconds(),
            world_revision: services.presentation_world_revision(),
            step,
            held: false,
            lead: None,
            preparation_batch: services.preparation_batch(),
            update: 0,
        },
    }
}

struct Crowd {
    services: EngineServiceSet,
    looks: Vec<NativeAppearanceHandle>,
    instances: Vec<NativeAnimationInstanceHandle>,
    count: usize,
}

impl Crowd {
    fn new(content: &BTreeMap<String, csharp_engine_services::ContentBytes>, count: usize) -> Self {
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).expect("the default catalog"),
            StagedContent::hashing(content.clone()),
            None,
            RuntimeDiagnosticsSink::new(RuntimeDiagnosticsConfig::default()).expect("diagnostics"),
        )
        .expect("the services");
        services.begin_call(binding());
        let api = services.api();
        let animation = &api.animation;
        let mut pack = NativeRenderResourceHandle::default();
        let request = NativeAnimationClipPackResourceRequest {
            path: text("clips.glb"),
        };
        // SAFETY: every call names a live service of the open call, and
        // memory that outlives it.
        call("the clips", |error| unsafe {
            (animation.open_animation_clip_pack)(animation.context, &request, &mut pack, error)
        });
        let looks = NAMES.map(|name| {
            let path = format!("{name}.glb");
            let mut mesh = NativeRenderResourceHandle::default();
            let request = NativeAnimatedMeshResourceRequest {
                path: text(&path),
                deferred: false,
            };
            // SAFETY: as above.
            call(name, |error| unsafe {
                (animation.open_animated_mesh)(animation.context, &request, &mut mesh, error)
            });
            let pair = NativeAnimationClipPackAssociationRequest {
                primary_mesh: mesh,
                clip_pack: pack,
                producer: text("generate-people.py"),
                license: text("CC0-1.0"),
            };
            // SAFETY: as above.
            call("the clips' figure", |error| unsafe {
                (animation.associate_animation_clip_pack_by_joint_names)(
                    animation.context,
                    &pair,
                    error,
                )
            });
            let mut look = NativeAppearanceHandle::default();
            let request = NativeAnimatedMeshAppearanceRequest { resource: mesh };
            // SAFETY: as above.
            call("the appearance", |error| unsafe {
                (animation.create_animated_mesh_appearance)(
                    animation.context,
                    &request,
                    &mut look,
                    error,
                )
            });
            look
        });
        let mut crowd = Self {
            services,
            looks: looks.to_vec(),
            instances: Vec::new(),
            count,
        };
        crowd.publish(0.0);
        let api = crowd.services.api();
        for index in 0..count {
            let request = NativeAnimationInstanceRequest {
                appearance: crowd.looks[index % NAMES.len()],
                object_id: FIRST + index as u64,
            };
            let mut instance = NativeAnimationInstanceHandle::default();
            // SAFETY: as above.
            call("an instance", |error| unsafe {
                (api.animation.create_instance)(
                    api.animation.context,
                    &request,
                    &mut instance,
                    error,
                )
            });
            crowd.instances.push(instance);
        }
        for index in 0..count {
            crowd.play(index, 1.0, true);
        }
        crowd
    }

    /// Everybody's place `walked` metres on.
    fn publish(&mut self, walked: f32) {
        let columns = (self.count as f32 * 1.5).sqrt().ceil() as usize;
        let facts: Vec<NativeAppearanceFact> = (0..self.count)
            .map(|index| {
                let (row, column) = (index / columns, index % columns);
                let turn = (index as f32 * 0.7).sin() * 0.4;
                NativeAppearanceFact {
                    object_id: FIRST + index as u64,
                    has_parent_object: false,
                    parent_object_id: 0,
                    transform: NativeTransform {
                        translation: NativeVec3 {
                            x: (column as f32 - columns as f32 / 2.0) * SPACING
                                + (walked + index as f32).sin() * 0.3,
                            y: 0.0,
                            z: -(row as f32) * SPACING + walked,
                        },
                        rotation: NativeQuat {
                            x: 0.0,
                            y: (turn / 2.0).sin(),
                            z: 0.0,
                            w: (turn / 2.0).cos(),
                        },
                        scale: NativeVec3 {
                            x: 1.0,
                            y: 1.0,
                            z: 1.0,
                        },
                    },
                    appearance: self.looks[index % NAMES.len()],
                    visible: true,
                    layer: NativeRenderLayer::Scene,
                    shadow_casting: NativeShadowCasting::Cast,
                }
            })
            .collect();
        let request = NativeAppearanceChangesRequest {
            upserts: facts.as_ptr(),
            upserts_len: facts.len(),
            removals: std::ptr::null(),
            removals_len: 0,
            attachments: std::ptr::null(),
            attachments_len: 0,
        };
        let api = self.services.api();
        // SAFETY: the open call's services read the facts before returning.
        call("the facts", |error| unsafe {
            (api.graphics.publish_changes)(api.graphics.context, &request, error)
        });
    }

    fn play(&mut self, index: usize, speed: f32, start: bool) {
        let api = self.services.api();
        let request = NativeAnimationPlaybackRequest {
            instance: self.instances[index],
            kind: NativeAnimationPlaybackKind::Play,
            clip: text("walk"),
            loop_mode: NativeAnimationLoopMode::Repeat,
            speed,
            weight: 1.0,
            restart: start,
            fade_seconds: 0.22,
            has_fade: false,
            normalized_time: index as f32 * 0.37 % 1.0,
        };
        // SAFETY: the open call's services read the request before returning.
        call("the playback", |error| unsafe {
            (api.animation.set_playback)(api.animation.context, &request, error)
        });
    }
}

fn median(mut times: Vec<f64>) -> f64 {
    times.sort_by(f64::total_cmp);
    times[times.len() / 2]
}

fn main() {
    let mut args = std::env::args().skip(1);
    let root = std::path::PathBuf::from(args.next().expect("the figures' folder"));
    let (mut counts, mut frames, mut still) = (vec![400, 1600], 240usize, false);
    let (mut lit, mut png) = (true, None);
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--counts" => {
                let list = args.next().expect("counts");
                counts = list
                    .split(',')
                    .map(|n| n.parse().expect("a count"))
                    .collect();
            }
            "--frames" => frames = args.next().expect("frames").parse().expect("a number"),
            "--still" => still = true,
            "--unlit" => lit = false,
            "--png" => png = args.next(),
            other => panic!("unknown option {other}"),
        }
    }
    let content: BTreeMap<_, _> = NAMES
        .iter()
        .chain(&["clips"])
        .map(|name| {
            let file = format!("{name}.glb");
            let bytes = std::fs::read(root.join(&file)).expect("a figure");
            (file, bytes.into())
        })
        .collect();
    println!("figures publish playback settle apply draw");
    for count in counts {
        let settings = RendererSettingsDescriptor {
            shadows: lit,
            ..RendererSettingsDescriptor::DEFAULT
        };
        let gpu = Gpu::headless().expect("a graphics card");
        let driver = SceneDriver::new(
            gpu.clone(),
            RendererOptions {
                default_world_lights: !lit,
                settings,
                ..RendererOptions::default()
            },
        );
        let target = OffscreenTarget::new(&gpu, SIZE.0, SIZE.1, 1);
        let mut crowd = Crowd::new(&content, count);
        let deep = count as f64 / (count as f64 * 1.5).sqrt().ceil() * f64::from(SPACING);
        let camera = RendererCompositionCamera {
            id: "crowd".to_owned(),
            pose: RendererCameraPose {
                position: [0.0, 9.0, deep * 0.35],
                pitch_degrees: -20.0,
                yaw_degrees: 0.0,
            },
            basis: None,
            projection: RendererCameraProjection::Perspective {
                fov_y_degrees: 60.0,
                near: 0.1,
                far: 500.0,
            },
            motion: None,
            viewmodel_fov_y_degrees: 0.0,
        };
        let mut times: [Vec<f64>; 5] = Default::default();
        for frame in 0..WARM + frames {
            let mut parts = [0.0; 5];
            let mut from = Instant::now();
            let mut lap = |parts: &mut [f64; 5], part: usize| {
                parts[part] = from.elapsed().as_secs_f64() * 1000.0;
                from = Instant::now();
            };
            if frame > 0 {
                let facts = facts(frame as u64);
                crowd.services.begin_update_call(binding(), facts);
                if !still {
                    crowd.publish(frame as f32 * 0.02);
                }
                lap(&mut parts, 0);
                for index in (frame % 10..count).step_by(10) {
                    crowd.play(index, 0.8 + (frame % 40) as f32 * 0.01, false);
                }
                lap(&mut parts, 1);
            }
            let output = crowd
                .services
                .finish_call()
                .expect("the call")
                .take_output();
            let mut call = scene_call(&crowd.services, output, frame as u64);
            let held = crowd.services.held_renderer_resources();
            lap(&mut parts, 2);
            if frame == 0 && lit {
                let sun = RenderDiff::CreateLight {
                    handle: RenderHandle::new(1),
                    parent: None,
                    light: LightDescriptor::Directional {
                        color: [1.0, 0.94, 0.84],
                        intensity: 3.2,
                        enabled: true,
                        direction: [-0.5, -0.8, -0.42],
                        range: None,
                        shadow_intent: LightShadowIntent::Requested,
                        shadow: Default::default(),
                    },
                };
                let sun = RenderFrameDiff::from_ops(vec![sun]);
                call.changes.push(SceneChange::Frame(sun));
            }
            driver.apply(call, Resources(held));
            if frame == 0 {
                driver.settle_prepared();
            }
            driver.draw(|renderer, _| {
                lap(&mut parts, 3);
                renderer.render_offscreen(&camera, &target);
                lap(&mut parts, 4);
            });
            if frame >= WARM {
                for (times, part) in times.iter_mut().zip(parts) {
                    times.push(part);
                }
            }
        }
        let row = times.map(|times| format!("{:.2}", median(times)));
        println!("{count} {}", row.join(" "));
        if let Some(path) = &png {
            let rgba = target.read_rgba(&gpu);
            let bytes = render_wgpu::encode_png(SIZE.0, SIZE.1, &rgba).expect("a picture");
            std::fs::write(path, bytes).expect("write the picture");
        }
    }
}
