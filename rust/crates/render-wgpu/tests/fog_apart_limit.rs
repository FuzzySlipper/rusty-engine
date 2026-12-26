//! What blends in distance fog on a device that can't draw the targets it
//! leaves its share of the fog in (`target.rs` `FOG_APART_FORMATS`): nothing
//! is made for them, before a frame or in it, and it is fogged as what is
//! behind it.

mod support;

use render_model::{
    Antialiasing, EnvironmentOp, FogDescriptor, RenderDiff, RenderFrameDiff,
    RenderMaterialDescriptor,
};
use render_wgpu::{
    Gpu, NoResources, OffscreenTarget, RendererOptions, SceneCall, SceneChange, SceneDriver,
    SceneState,
};
use support::*;

/// A pane of glass before the background, drawn as an output draws it, which
/// has its pipelines made ahead.
fn pane(gpu: &Gpu, antialiasing: Antialiasing, foggy: bool) -> Vec<u8> {
    let mut options = RendererOptions::default();
    options.settings.antialiasing = antialiasing;
    let driver = SceneDriver::new(gpu.clone(), options);
    let mut ops = vec![
        RenderDiff::DefineMaterial {
            material: RenderMaterialDescriptor {
                unlit: true,
                ..material("material/glass", [0.9, 0.2, 0.2, 0.5], None)
            },
        },
        static_mesh(
            "mesh/pane",
            box_mesh([-1.0, -1.0, -4.1], [1.0, 1.0, -4.0], |_| 0),
            "material/glass",
        ),
        instance(1, None, "mesh/pane", transform([0.0; 3], 0.0, [1.0; 3])),
    ];
    if foggy {
        ops.push(RenderDiff::Environment(EnvironmentOp::SetFog {
            fog: Some(FogDescriptor::Exponential {
                color: [0.1, 0.3, 0.9],
                density: 0.5,
            }),
        }));
    }
    let eye = camera([0.0; 3], 0.0, 0.0);
    driver.apply(
        SceneCall {
            changes: vec![
                SceneChange::Frame(RenderFrameDiff { ops }),
                SceneChange::ViewComposition(composition_of(eye)),
            ],
            entities: Default::default(),
            state: SceneState {
                elapsed_seconds: 1.0,
                world_revision: 1,
                step: 1,
                held: true,
                lead: None,
                preparation_batch: 0,
                update: 0,
            },
        },
        NoResources,
    );
    driver.settle_prepared();
    let target = OffscreenTarget::new(gpu, WIDTH, HEIGHT, driver.primary_samples());
    for _ in 0..12 {
        driver.draw(|renderer, now| renderer.render_view_composition(&target, now));
        driver.settle_prepared();
    }
    target.read_rgba(gpu)
}

/// 32 bytes a sample is WebGPU's guarantee, too few beside a temporal stage's
/// motion. 16 are too few without one too, as on a software adapter.
#[test]
fn a_device_short_of_the_bytes_fogs_glass_as_what_is_behind_it() {
    let gpus = [32, 16].map(|bytes| {
        Gpu::headless_with_color_attachment_limit(bytes).expect("a limited wgpu device")
    });
    for gpu in &gpus {
        for antialiasing in [Antialiasing::Temporal, Antialiasing::Msaa4] {
            let clear = pane(gpu, antialiasing, false);
            let middle = |frame: &[u8]| {
                let at = ((HEIGHT / 2 * WIDTH + WIDTH / 2) * 4) as usize;
                [frame[at], frame[at + 1], frame[at + 2]]
            };
            let [red, green, _] = middle(&clear);
            assert!(red > green + 40, "{antialiasing:?}: the glass shows");
            // The fog leaves the background alone, and so the glass.
            let foggy = pane(gpu, antialiasing, true);
            assert_eq!(middle(&foggy), middle(&clear), "{antialiasing:?}");
        }
    }
}
