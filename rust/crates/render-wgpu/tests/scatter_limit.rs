//! Scatter copies past a device's storage binding limit (#10040): on a
//! device whose bindings hold 1 MiB (65,536 copy rows, 131,072 selection
//! entries), what does not fit is refused, drawn as nothing and counted
//! (`ScatterSelectionReadout::over_limit`), and the frame still draws.

mod support;

use render_model::*;
use render_wgpu::RendererOptions;
use support::*;

const POST: &str = "post";
const BINDING_LIMIT: u64 = 1 << 20;
/// Copies whose entries at four levels fill a binding of `BINDING_LIMIT`.
const FILLING: usize = (BINDING_LIMIT / 32) as usize;

/// `count` posts on a grid before the camera.
fn copies(count: usize) -> Vec<ScatterInstance> {
    (0..count)
        .map(|index| ScatterInstance {
            translation: [
                (index % 100) as f32 * 0.06 - 3.0,
                -1.0,
                -3.0 - (index / 100) as f32 * 0.06,
            ],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: 0.2,
            tint: [1.0; 3],
            rank: 0.5,
        })
        .collect()
}

fn patch(handle: u64, copies: Vec<ScatterInstance>, lods: usize) -> RenderDiff {
    RenderDiff::CreateScatterPatch {
        handle: RenderHandle::new(handle),
        parent: None,
        patch: ScatterPatchDescriptor {
            asset: format!("mesh/{POST}"),
            material_overrides: Vec::new(),
            instances: copies,
            fade: ScatterFade::default(),
            shadow_casting: ShadowCasting::None,
            lods: (1..=lods)
                .map(|level| ScatterLod {
                    asset: format!("mesh/{POST}"),
                    material_overrides: Vec::new(),
                    start: 10.0 * level as f32,
                    size: 0.0,
                    impostor: None,
                })
                .collect(),
            lod_band: 0.0,
            lod_size_band: 0.0,
            casters: Vec::new(),
            thinning: Default::default(),
        },
    }
}

fn harness() -> Harness {
    let mut harness = Harness::on(
        limited_gpu(BINDING_LIMIT),
        RendererOptions {
            default_world_lights: true,
            settings: RendererSettingsDescriptor {
                shadows: true,
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        },
    );
    let mut ops = vec![RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
        color: [0.0, 0.0, 0.0, 1.0],
    })];
    ops.extend(coloured_mesh(POST, post(), [0.9, 0.9, 0.9, 1.0]));
    harness.apply(ops);
    harness
}

fn readout(harness: &mut Harness) -> (render_wgpu::ScatterSelectionReadout, Vec<u8>) {
    let eye = named_camera("eye", [0.0, 0.0, 0.0], 0.0, -20.0);
    let mut frame = Vec::new();
    for _ in 0..3 {
        harness.renderer.render_offscreen(&eye, &harness.target);
        frame = harness.target.read_rgba(&harness.gpu);
    }
    (harness.renderer.gpu_readout().scatter_selection, frame)
}

fn lit(frame: &[u8]) -> usize {
    frame
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|pixel| pixel[1] > 40)
        .count()
}

#[test]
fn copies_past_the_binding_limit_are_refused_counted_and_the_frame_draws() {
    // Two patches of 40,000 posts: the first fits the copy rows, the
    // second does not, so it draws nothing until it is made again.
    let mut harness = harness();
    harness.apply(vec![patch(20, copies(40_000), 0)]);
    let (_, alone) = readout(&mut harness);
    harness.apply(vec![patch(21, copies(40_000), 0)]);
    let (selection, frame) = readout(&mut harness);
    assert_eq!(selection.over_limit, 40_000, "{selection:?}");
    if selection.enabled {
        assert_eq!(selection.copies, 40_000, "{selection:?}");
    }
    assert!(lit(&frame) > 0);
    assert_eq!(frame, alone, "the refused patch drew");
    // A refused patch stays refused when another gives its rows back, and
    // its count goes with it.
    harness.apply(vec![RenderDiff::Destroy {
        handle: RenderHandle::new(20),
    }]);
    assert_eq!(readout(&mut harness).0.over_limit, 40_000);
    harness.apply(vec![RenderDiff::Destroy {
        handle: RenderHandle::new(21),
    }]);
    assert_eq!(readout(&mut harness).0.over_limit, 0);
    // Made again with the rows free, it draws.
    harness.apply(vec![patch(21, copies(40_000), 0)]);
    let (selection, again) = readout(&mut harness);
    assert_eq!(selection.over_limit, 0, "{selection:?}");
    assert_eq!(again, alone);
}

#[test]
fn a_patch_replaced_in_one_update_takes_the_rows_it_replaces() {
    // 40,000 posts, then in one update destroyed and made again, then
    // rebuilt as their mesh is defined anew: the rows given back are free
    // for their replacement, so nothing passes the ceiling.
    let mut harness = harness();
    harness.apply(vec![patch(20, copies(40_000), 0)]);
    let (_, alone) = readout(&mut harness);
    harness.apply(vec![
        RenderDiff::Destroy {
            handle: RenderHandle::new(20),
        },
        patch(21, copies(40_000), 0),
    ]);
    let (selection, replaced) = readout(&mut harness);
    assert_eq!(selection.over_limit, 0, "{selection:?}");
    assert_eq!(replaced, alone);
    let defined = coloured_mesh(POST, post(), [0.9, 0.9, 0.9, 1.0]).remove(1);
    assert!(matches!(defined, RenderDiff::DefineStaticMesh { .. }));
    harness.apply(vec![defined]);
    let (selection, rebuilt) = readout(&mut harness);
    assert_eq!(selection.over_limit, 0, "{selection:?}");
    assert_eq!(rebuilt, alone);
}

#[test]
fn a_patch_whose_groups_do_not_all_fit_is_refused_whole() {
    // Posts of two blended mesh groups, drawn whole, take two rows a group:
    // the groups' rows fit beside the posts already there, their copies' own
    // do not, so the patch draws nothing and counts its copies once.
    let mut harness = harness();
    let mut split = post();
    split.groups = vec![
        MeshGroupDescriptor {
            material_slot: 0,
            start: 0,
            count: 18,
        },
        MeshGroupDescriptor {
            material_slot: 1,
            start: 18,
            count: 18,
        },
    ];
    let material = "material/glass".to_owned();
    harness.apply(vec![
        RenderDiff::DefineMaterial {
            material: RenderMaterialDescriptor {
                alpha_mode: MaterialAlphaModeDescriptor::Blend,
                color: [1.0, 1.0, 1.0, 0.5],
                ..RenderMaterialDescriptor::plain(material.clone())
            },
        },
        RenderDiff::DefineStaticMesh {
            asset: StaticMeshAsset {
                asset: "mesh/split".into(),
                payload: split,
                material_slots: vec![
                    MeshMaterialSlot {
                        slot: 0,
                        material: material.clone(),
                    },
                    MeshMaterialSlot { slot: 1, material },
                ],
                collision: MeshCollisionPolicy::VisualOnly,
                deferred: false,
            },
        },
        patch(20, copies(20_000), 0),
    ]);
    let (_, alone) = readout(&mut harness);
    let mut split = patch(21, copies(10_000), 0);
    if let RenderDiff::CreateScatterPatch { patch, .. } = &mut split {
        patch.asset = "mesh/split".into();
    }
    harness.apply(vec![split]);
    let (selection, frame) = readout(&mut harness);
    assert_eq!(selection.over_limit, 10_000, "{selection:?}");
    assert_eq!(frame, alone, "a part of the refused patch drew");
    harness.apply(vec![RenderDiff::Destroy {
        handle: RenderHandle::new(21),
    }]);
    assert_eq!(readout(&mut harness).0.over_limit, 0);
}

#[test]
fn a_run_past_the_selections_entries_is_left_out_and_counted() {
    // Copies at four levels take every entry a binding holds, and the view
    // regions before them leave less, so the selection leaves the run out.
    let mut harness = harness();
    harness.apply(vec![patch(20, copies(FILLING), 3)]);
    let selection = readout(&mut harness).0;
    if !selection.enabled {
        return;
    }
    assert_eq!(selection.over_limit, FILLING as u64, "{selection:?}");
    assert_eq!(selection.copies, 0, "{selection:?}");
    // At one level it is selected.
    harness.apply(vec![
        RenderDiff::Destroy {
            handle: RenderHandle::new(20),
        },
        patch(21, copies(FILLING), 0),
    ]);
    let (selection, frame) = readout(&mut harness);
    assert_eq!(selection.over_limit, 0, "{selection:?}");
    assert_eq!(selection.copies, FILLING as u32, "{selection:?}");
    assert!(lit(&frame) > 0);
}

#[test]
fn shadow_maps_past_their_entries_leave_runs_out_and_the_view_none() {
    // A run that fits what the camera sees casts into a sun's four cascades,
    // which have room for the first three's: the picture still shows every
    // post, and the readout counts those a cascade went without.
    let mut harness = harness();
    let count = (BINDING_LIMIT / 8 / 4) as usize + 1;
    let mut casting = patch(20, copies(count), 0);
    if let RenderDiff::CreateScatterPatch { patch, .. } = &mut casting {
        patch.shadow_casting = ShadowCasting::Cast;
    }
    harness.apply(vec![casting]);
    let (_, unshaded) = readout(&mut harness);
    harness.apply(vec![RenderDiff::CreateLight {
        handle: RenderHandle::new(9),
        parent: None,
        light: LightDescriptor::Directional {
            color: [1.0; 3],
            intensity: 1.0,
            enabled: true,
            direction: [-0.3, -1.0, -0.3],
            range: None,
            shadow_intent: LightShadowIntent::Requested,
            shadow: Default::default(),
        },
    }]);
    let (selection, frame) = readout(&mut harness);
    if !selection.enabled {
        return;
    }
    assert_eq!(selection.over_limit, count as u64, "{selection:?}");
    let maps: Vec<u32> = selection.shadow_maps.iter().map(|map| map.copies).collect();
    assert_eq!(maps[3], 0, "{maps:?}");
    assert!(maps[..3].iter().all(|copies| *copies > 0), "{maps:?}");
    assert_eq!(selection.copies, count as u32, "{selection:?}");
    assert!(lit(&frame) >= lit(&unshaded) / 2, "the posts still show");
}
