use std::ptr::{null, null_mut};

use render_model::VoxelVolume;
use runtime_diagnostics::RuntimeDiagnosticsSink;
use runtime_lifecycle::{RuntimeControlRevision, RuntimeGeneration, RuntimeInstanceId};
use runtime_ui::RuntimeUiRuntimeBinding;

use super::*;
use crate::composition::{parse_runtime_appearance_catalog, EngineServiceSet, ABI_OK};

const WOOD: u32 = 3;
const CHAR: u32 = 4;
const CELL: f64 = 0.25;
/// A beam of 12 cells, 2 by 2 across.
const BEAM: [u32; 3] = [12, 2, 2];

struct Game {
    services: EngineServiceSet,
    api: NativeEngineApi,
}

/// What a call gave the renderer: its operations ahead of the Graphics work's
/// frames, and after.
type Operations = (Vec<RenderDiff>, Vec<RenderDiff>);

impl Game {
    fn new() -> Self {
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).expect("default catalog"),
            BTreeMap::new(),
            None,
            RuntimeDiagnosticsSink::new(Default::default()).unwrap(),
        )
        .expect("service set");
        let api = services.api();
        Self { services, api }
    }

    /// A product call of `operations`, and what the renderer was given.
    fn call<T>(&mut self, operations: impl FnOnce(&Self) -> T) -> (T, Operations) {
        self.services.begin_call(RuntimeUiRuntimeBinding::new(
            RuntimeInstanceId::new(1),
            RuntimeGeneration::new(1),
            RuntimeControlRevision::new(1),
        ));
        self.api = self.services.api();
        let result = operations(self);
        let mut call = self.services.finish_call().expect("the call finishes");
        let mut output = call.take_output();
        let early = match output.appearance.first_mut() {
            Some(crate::CsharpAppearanceCallOutput::Frame(frame)) => std::mem::take(&mut frame.ops),
            _ => Vec::new(),
        };
        let late = output.frames.into_iter().flat_map(|frame| frame.ops);
        (result, (early, late.collect()))
    }

    /// The volumes the renderer has, as someone who joined now would get them.
    fn volumes(&self) -> Vec<VoxelVolume> {
        let snapshot = self.services.presentation_world().snapshot();
        let ops = snapshot.frame.ops.into_iter();
        ops.filter_map(|op| match op {
            RenderDiff::DefineVoxelVolume { volume } => Some(volume),
            _ => None,
        })
        .collect()
    }

    fn bodies(&self) -> &NativeVoxelBodiesApi {
        &self.api.voxel_bodies
    }

    fn material(&self) -> NativeMaterialHandle {
        // SAFETY: the table's context is the bridge the service set keeps.
        let appearance =
            unsafe { &mut *self.api.graphics.context.cast::<RuntimeAppearanceBridge>() };
        crate::appearance::tests::plain_material(appearance)
    }

    fn drop_material(&self, material: NativeMaterialHandle) {
        let graphics = &self.api.graphics;
        let code = unsafe { (graphics.destroy_material)(graphics.context, material, null_mut()) };
        assert_eq!(code, ABI_OK);
    }

    fn beam(&self) -> NativeVoxelBodyHandle {
        let [x, y, z] = BEAM;
        let slots = vec![WOOD; (x * y * z) as usize];
        let request = NativeVoxelBodyCreateRequest {
            size: NativeVoxelBodyCell { x, y, z },
            cell_size: CELL,
            transform: transform(0.0),
            texture_origin: NativeVoxelAddress::default(),
            material_slots: slots.as_ptr(),
            material_slots_len: slots.len(),
            states: null(),
            states_len: 0,
            support_cells: null(),
            support_cells_len: 0,
            protected_cells: null(),
            protected_cells_len: 0,
        };
        let mut body = NativeVoxelBodyHandle::default();
        let bodies = self.bodies();
        let code = unsafe { (bodies.create)(bodies.context, &request, &mut body, null_mut()) };
        assert_eq!(code, ABI_OK);
        body
    }

    fn presentation(&self, wood: NativeMaterialHandle) -> NativeVoxelBodyPresentationHandle {
        let bound = [binding(wood)];
        let mut presentation = NativeVoxelBodyPresentationHandle::default();
        let bodies = self.bodies();
        let code = unsafe {
            let request = look(&bound);
            (bodies.create_presentation)(bodies.context, &request, &mut presentation, null_mut())
        };
        assert_eq!(code, ABI_OK);
        presentation
    }

    fn show(&self, presentation: NativeVoxelBodyPresentationHandle, body: u64, visible: bool) {
        let bodies = self.bodies();
        let request = NativeVoxelBodyShowRequest {
            presentation,
            body: NativeVoxelBodyReference { value: body },
            visible,
        };
        let code = unsafe { (bodies.show)(bodies.context, &request, null_mut()) };
        assert_eq!(code, ABI_OK);
    }

    fn shown(&self, presentation: NativeVoxelBodyPresentationHandle) -> u32 {
        let mut readout = NativeVoxelBodyPresentationReadout::default();
        let bodies = self.bodies();
        let code = unsafe {
            (bodies.read_presentation)(bodies.context, presentation, &mut readout, null_mut())
        };
        assert_eq!(code, ABI_OK);
        readout.body_count
    }

    /// Cuts the beam's cells `x` out, wherever it now is; returns the pieces.
    fn cut(&self, body: u64, at: f64, x: std::ops::Range<u32>) -> Vec<u64> {
        let middle = 0.5 * f64::from(x.start + x.end) * CELL + at;
        let brush = NativeVoxelBodyBrush {
            shape: NativeVoxelBodyBrushShape::Box,
            center: NativeVec3 {
                x: middle as f32,
                y: 0.25,
                z: 0.25,
            },
            half_extents: NativeVec3 {
                x: (0.5 * f64::from(x.end - x.start) * CELL) as f32,
                y: 1.0,
                z: 1.0,
            },
            ..NativeVoxelBodyBrush::default()
        };
        let request = NativeVoxelBodyEditRequest {
            body: NativeVoxelBodyReference { value: body },
            brushes: &brush,
            brushes_len: 1,
            resistances: null(),
            resistances_len: 0,
            scorches: null(),
            scorches_len: 0,
            impulses: null(),
            impulses_len: 0,
            split: true,
            rubble_below: 0,
        };
        let bodies = self.bodies();
        let mut result = std::mem::MaybeUninit::<NativeVoxelBodyEditResult>::zeroed();
        // SAFETY: a zeroed result is one of null arrays and no body.
        let result = unsafe {
            let code = (bodies.edit)(bodies.context, &request, result.as_mut_ptr(), null_mut());
            assert_eq!(code, ABI_OK);
            result.assume_init()
        };
        assert!(result.changed);
        let pieces = unsafe { std::slice::from_raw_parts(result.pieces, result.pieces_len) };
        pieces.iter().map(|piece| piece.body.value).collect()
    }

    fn place(&self, body: u64, x: f32) {
        let bodies = self.bodies();
        let request = NativeVoxelBodyPoseRequest {
            body: NativeVoxelBodyReference { value: body },
            transform: transform(x),
        };
        let mut readout = NativeVoxelBodyReadout::default();
        let code = unsafe { (bodies.set_pose)(bodies.context, request, &mut readout, null_mut()) };
        assert_eq!(code, ABI_OK);
    }

    fn dispose(&self, body: NativeVoxelBodyHandle) {
        let bodies = self.bodies();
        let code = unsafe { (bodies.destroy)(bodies.context, body, null_mut()) };
        assert_eq!(code, ABI_OK);
    }

    fn dispose_presentation(&self, presentation: NativeVoxelBodyPresentationHandle) {
        let bodies = self.bodies();
        let code =
            unsafe { (bodies.destroy_presentation)(bodies.context, presentation, null_mut()) };
        assert_eq!(code, ABI_OK);
    }
}

fn binding(material: NativeMaterialHandle) -> NativeVoxelSceneMaterialBinding {
    NativeVoxelSceneMaterialBinding {
        material_slot: WOOD,
        material,
    }
}

fn look(bound: &[NativeVoxelSceneMaterialBinding]) -> NativeVoxelBodyPresentationCreateRequest {
    NativeVoxelBodyPresentationCreateRequest {
        materials: bound.as_ptr(),
        materials_len: bound.len(),
        face_materials: null(),
        face_materials_len: 0,
        drawing: NativeVoxelBodyDrawing::Volume,
        layer: NativeRenderLayer::Scene,
        shadow_casting: NativeShadowCasting::Cast,
    }
}

fn transform(x: f32) -> NativeTransform {
    native_pose(VoxelBodyPose::at(WorldPos::new(f64::from(x), 0.0, 0.0)))
}

fn solid(volume: &VoxelVolume) -> usize {
    let [x, y, z] = volume.cells.dims();
    let cells = (0..z).flat_map(|z| (0..y).flat_map(move |y| (0..x).map(move |x| [x, y, z])));
    cells.filter(|&cell| volume.cells.get(cell) != 0).count()
}

#[test]
fn a_shown_body_follows_every_edit_and_move_of_a_call_and_its_pieces_with_it() {
    let mut game = Game::new();
    let ((body, presentation), (_, first)) = game.call(|game| {
        let body = game.beam();
        let presentation = game.presentation(game.material());
        game.show(presentation, body.value, true);
        (body, presentation)
    });
    assert_eq!(first.len(), 2, "a volume and its node: {first:?}");
    assert_eq!(game.volumes().iter().map(solid).sum::<usize>(), 48);

    // Two cuts and a move between them, in one call.
    let (pieces, (early, late)) = game.call(|game| {
        let mut pieces = game.cut(body.value, 0.0, 4..5);
        game.place(body.value, 8.0);
        // The beam kept its longer end, cells 5 to 11.
        pieces.extend(game.cut(body.value, 8.0, 7..8));
        assert_eq!(game.shown(presentation), 3);
        pieces
    });
    assert_eq!(pieces.len(), 2);
    assert!(early.is_empty());
    let defined = late
        .iter()
        .filter(|op| matches!(op, RenderDiff::DefineVoxelVolume { .. }));
    assert_eq!(
        defined.count(),
        2,
        "the pieces are new, and the beam is not"
    );
    let mut solids: Vec<_> = game.volumes().iter().map(solid).collect();
    solids.sort_unstable();
    assert_eq!(solids.iter().sum::<usize>(), 40);
    assert_eq!(solids.len(), 3);

    // A move draws the same cells somewhere else.
    let (_, (early, late)) = game.call(|game| game.place(pieces[0], 3.0));
    assert!(early.is_empty());
    assert!(
        matches!(&late[..], [RenderDiff::Update { transform: Some(to), .. }] if to.translation[0] == 3.0),
        "{late:?}"
    );
    let (_, nothing) = game.call(|_| ());
    assert_eq!(nothing, (Vec::new(), Vec::new()));

    // The last cells of a body take its drawing with them.
    game.call(|game| game.cut(pieces[0], 3.0, 0..12));
    assert_eq!(game.volumes().len(), 2);
    game.call(|game| game.dispose(body));
    assert_eq!(game.volumes().len(), 1);
}

#[test]
fn a_presentation_takes_its_drawing_away_ahead_of_its_materials() {
    let mut game = Game::new();
    let ((body, material, presentation), _) = game.call(|game| {
        let (body, material) = (game.beam(), game.material());
        let presentation = game.presentation(material);
        game.show(presentation, body.value, true);
        (body, material, presentation)
    });
    // Cut, then taken off the screen with the material it drew with.
    let (_, (early, late)) = game.call(|game| {
        game.cut(body.value, 0.0, 4..5);
        game.dispose_presentation(presentation);
        game.drop_material(material);
    });
    assert_eq!(early.len(), 2, "{early:?}");
    assert!(late.is_empty(), "{late:?}");
    assert!(game.volumes().is_empty());

    // What came and went within a call was never drawn.
    let (_, ops) = game.call(|game| {
        let presentation = game.presentation(game.material());
        game.show(presentation, body.value, true);
        let other = game.beam();
        game.show(presentation, other.value, true);
        game.dispose(other);
        game.dispose_presentation(presentation);
    });
    assert!(ops.1.is_empty(), "{ops:?}");
    assert!(game.volumes().is_empty());
}

#[test]
fn a_body_changes_its_look_and_its_presentation_and_hides() {
    let mut game = Game::new();
    let ((body, presentation), _) = game.call(|game| {
        let body = game.beam();
        let presentation = game.presentation(game.material());
        game.show(presentation, body.value, true);
        (body, presentation)
    });
    let shown_with = |game: &Game| {
        let volumes = game.volumes();
        assert_eq!(volumes.len(), 1);
        volumes[0].materials.clone()
    };
    let first = shown_with(&game);
    game.call(|game| {
        let bound = [binding(game.material())];
        let NativeVoxelBodyPresentationCreateRequest {
            materials,
            materials_len,
            face_materials,
            face_materials_len,
            drawing,
            layer,
            shadow_casting,
        } = look(&bound);
        let request = NativeVoxelBodyPresentationUpdateRequest {
            presentation,
            materials,
            materials_len,
            face_materials,
            face_materials_len,
            drawing,
            layer,
            shadow_casting,
        };
        let bodies = game.bodies();
        let code = unsafe { (bodies.update_presentation)(bodies.context, &request, null_mut()) };
        assert_eq!(code, ABI_OK);
    });
    let second = shown_with(&game);
    assert_ne!(first, second);

    let (other, _) = game.call(|game| {
        let other = game.presentation(game.material());
        game.show(other, body.value, true);
        assert_eq!((game.shown(presentation), game.shown(other)), (0, 1));
        other
    });
    assert_ne!(shown_with(&game), second);

    let (_, (_, late)) = game.call(|game| game.show(other, body.value, false));
    assert!(
        matches!(
            &late[..],
            [RenderDiff::Update {
                visible: Some(false),
                ..
            }]
        ),
        "{late:?}"
    );
    // A piece of a hidden body is hidden too, and still there.
    let (_, (_, late)) = game.call(|game| game.cut(body.value, 0.0, 4..5));
    assert_eq!(game.volumes().len(), 2);
    let hidden = |op: &&RenderDiff| {
        matches!(
            op,
            RenderDiff::Update {
                visible: Some(false),
                ..
            }
        ) || matches!(op, RenderDiff::CreateVoxelVolumeInstance { instance, .. } if !instance.visible)
    };
    assert_eq!(late.iter().filter(hidden).count(), 1, "{late:?}");
}

/// Which way a slot without a material draws is the renderer's; the service
/// says so once, and the body is drawn.
#[test]
fn a_cell_without_a_material_is_drawn() {
    let mut game = Game::new();
    game.call(|game| {
        let body = game.beam();
        let bound = [NativeVoxelSceneMaterialBinding {
            material_slot: CHAR,
            material: game.material(),
        }];
        let mut presentation = NativeVoxelBodyPresentationHandle::default();
        let bodies = game.bodies();
        let code = unsafe {
            let request = look(&bound);
            (bodies.create_presentation)(bodies.context, &request, &mut presentation, null_mut())
        };
        assert_eq!(code, ABI_OK);
        game.show(presentation, body.value, true);
    });
    assert_eq!(game.volumes().iter().map(solid).sum::<usize>(), 48);
}
