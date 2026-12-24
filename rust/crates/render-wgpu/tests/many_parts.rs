//! A town that is left and entered again, its content staying: what the frame
//! that takes it up costs the processor (#12519). And a wood of chunks, each a
//! mesh of its own, some of which change: what listing the sun's casters costs.
//!
//! The benches are ignored; run them with
//! `cargo test --release -p render-wgpu --test many_parts -- --ignored --nocapture`.

mod support;

use std::time::Instant;

use render_model::*;
use render_wgpu::{OffscreenTarget, RendererOptions};
use support::*;

/// The town's things, of three parts each, and the meshes and materials they
/// share, as in the `townsfolk` demo.
const THINGS: usize = 15_600;
const MESHES: usize = 400;
const MATERIALS: usize = 40;
/// How many things stand along a side of it, and how far apart.
const ALONG: usize = 125;
const APART: f32 = 5.0;

fn content() -> Vec<RenderDiff> {
    let materials = (0..MATERIALS).map(|index| {
        let shade = 0.3 + 0.6 * index as f32 / MATERIALS as f32;
        RenderDiff::DefineMaterial {
            material: material(
                &format!("material/{index}"),
                [shade, 0.6, 1.0 - shade, 1.0],
                None,
            ),
        }
    });
    let meshes = (0..MESHES).map(|index| {
        let wide = 0.5 + 0.3 * (index % 7) as f32;
        let tall = 0.5 + 0.4 * (index % 13) as f32;
        let sides =
            |normal: [f32; 3]| normal.iter().position(|along| *along != 0.0).unwrap() as u16;
        RenderDiff::DefineStaticMesh {
            asset: StaticMeshAsset {
                asset: format!("mesh/{index}"),
                payload: box_mesh([-wide, 0.0, -wide], [wide, tall, wide], sides),
                material_slots: (0..3)
                    .map(|slot| MeshMaterialSlot {
                        slot,
                        material: format!(
                            "material/{}",
                            (index * 3 + usize::from(slot) * 7) % MATERIALS
                        ),
                    })
                    .collect(),
                collision: MeshCollisionPolicy::VisualOnly,
                deferred: false,
            },
        }
    });
    materials.chain(meshes).collect()
}

/// The town's things, under handles no visit before had.
fn town(visit: usize) -> Vec<RenderDiff> {
    let place = |index: usize| {
        let along = |at: usize| (at as f32 - ALONG as f32 / 2.0) * APART;
        transform(
            [along(index % ALONG), 0.0, along(index / ALONG)],
            (index % 4) as f32 * 90.0,
            [1.0; 3],
        )
    };
    (0..THINGS)
        .map(|index| {
            let mesh = format!("mesh/{}", index * 131 % MESHES);
            instance(handle(visit, index), None, &mesh, place(index))
        })
        .collect()
}

fn handle(visit: usize, index: usize) -> u64 {
    (1000 + visit * THINGS + index) as u64
}

fn median(times: &mut [f64]) -> f64 {
    times.sort_by(f64::total_cmp);
    times[times.len() / 2]
}

#[test]
#[ignore = "a timing bench: run explicitly with --release"]
fn what_a_town_entered_again_costs() {
    const VISITS: usize = 12;
    println!("adapter: {}", gpu().adapter_summary().name);
    for shadows in [true, false] {
        let mut harness = Harness::new(RendererOptions {
            default_world_lights: false,
            settings: RendererSettingsDescriptor {
                shadows,
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        });
        harness.target = OffscreenTarget::new(&harness.gpu, 1920, 1080, harness.renderer.samples());
        let mut before = content();
        before.push(directional([0.4, -0.8, -0.4], shadows));
        harness.apply(before);
        let view = camera([0.0, 2.0, 0.0], 30.0, -5.0);
        let mut times: [Vec<f64>; 5] = Default::default();
        for visit in 0..VISITS {
            harness.render(&view);
            let gone = (0..THINGS)
                .filter(|_| visit > 0)
                .map(|index| RenderDiff::Destroy {
                    handle: RenderHandle::new(handle(visit - 1, index)),
                });
            let changes = [gone.collect(), town(visit)];
            for (leg, ops) in changes.into_iter().enumerate() {
                let delta = harness
                    .world
                    .apply(RenderFrameDiff { ops })
                    .expect("admitted");
                let started = Instant::now();
                let mut issues = harness.renderer.apply(&delta, &harness.resources);
                let applied = started.elapsed().as_secs_f64() * 1e3;
                issues.extend(harness.renderer.settle_prepared());
                assert!(issues.is_empty(), "{issues:?}");
                let started = Instant::now();
                harness.renderer.render_offscreen(&view, &harness.target);
                let drawn = started.elapsed().as_secs_f64() * 1e3;
                harness.target.read_rgba(&harness.gpu);
                // The first visits make pipelines and buffers.
                if visit > 1 {
                    times[leg * 2].push(applied);
                    times[leg * 2 + 1].push(drawn);
                }
            }
            let started = Instant::now();
            harness.renderer.render_offscreen(&view, &harness.target);
            times[4].push(started.elapsed().as_secs_f64() * 1e3);
        }
        let [left, bare, entered, first, next] = times.map(|mut times| median(&mut times));
        println!(
            "{} parts, shadows {shadows}: left {left:.1} + drawn {bare:.1} ms; \
             entered {entered:.1} + drawn {first:.1} ms; the next frame {next:.1} ms",
            THINGS * 3
        );
    }
}

#[test]
#[ignore = "a timing bench: run explicitly with --release"]
fn what_a_few_changed_chunks_cost_the_sun() {
    const CHUNKS: usize = 6_000;
    const SIDE: usize = 78;
    println!("adapter: {}", gpu().adapter_summary().name);
    let mut harness = Harness::new(RendererOptions {
        default_world_lights: false,
        settings: RendererSettingsDescriptor {
            shadows: true,
            ..RendererSettingsDescriptor::DEFAULT
        },
        ..RendererOptions::default()
    });
    harness.target = OffscreenTarget::new(&harness.gpu, 1920, 1080, harness.renderer.samples());
    let name = |chunk: usize, state: usize| format!("chunk/{chunk}/{state}");
    let define = |chunk: usize, state: usize| RenderDiff::DefineStaticMesh {
        asset: StaticMeshAsset {
            asset: name(chunk, state),
            payload: box_mesh([-0.5, 0.0, -0.5], [0.5, 1.0 + state as f32, 0.5], |_| 0),
            material_slots: vec![MeshMaterialSlot {
                slot: 0,
                material: "material/chunk".to_owned(),
            }],
            collision: MeshCollisionPolicy::VisualOnly,
            deferred: false,
        },
    };
    let stand = |chunk: usize, state: usize| {
        let along = |at: usize| (at as f32 - SIDE as f32 / 2.0) * 1.2;
        let at = transform(
            [along(chunk % SIDE), 0.0, along(chunk / SIDE)],
            0.0,
            [1.0; 3],
        );
        let handle = (1000 + chunk + state * CHUNKS) as u64;
        instance(handle, None, &name(chunk, state), at)
    };
    let mut ops = vec![
        RenderDiff::DefineMaterial {
            material: material("material/chunk", [0.6, 0.6, 0.6, 1.0], None),
        },
        directional([0.4, -0.8, -0.4], true),
    ];
    for state in 0..2 {
        ops.extend((0..CHUNKS).map(|chunk| define(chunk, state)));
    }
    ops.extend((0..CHUNKS).map(|chunk| stand(chunk, 0)));
    harness.apply(ops);
    let view = camera([0.0, 3.0, 40.0], 0.0, -5.0);
    let mut state = vec![0; CHUNKS];
    for changed in [0, 100, 400] {
        let (mut times, mut casters) = (Vec::new(), 0);
        for step in 0..60 {
            let mut ops = Vec::new();
            for at in 0..changed {
                let chunk = (step * 1_009 + at * 59) % CHUNKS;
                ops.push(RenderDiff::Destroy {
                    handle: RenderHandle::new((1000 + chunk + state[chunk] * CHUNKS) as u64),
                });
                state[chunk] = 1 - state[chunk];
                ops.push(stand(chunk, state[chunk]));
            }
            if !ops.is_empty() {
                harness.apply(ops);
            }
            let (stats, _) = harness.render(&view);
            // The first frames make pipelines and buffers.
            if step > 5 {
                times.push(f64::from(stats.cpu_batch_us) / 1e3);
                casters = casters.max(stats.shadow_casters);
            }
        }
        println!(
            "{changed} of {CHUNKS} chunks changed: listing takes {:.2} ms, {:.2} at most; \
             up to {casters} casters drawn over the sun's cascades",
            median(&mut times),
            times[times.len() - 1]
        );
    }
}
