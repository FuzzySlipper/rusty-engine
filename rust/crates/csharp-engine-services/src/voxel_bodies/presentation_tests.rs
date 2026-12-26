use std::ptr::{null, null_mut};

use render_model::VoxelVolume;
use render_presentation::{DebrisGround, DebrisProjectionOp, DebrisThrow};
use runtime_diagnostics::RuntimeDiagnosticsSink;
use runtime_lifecycle::{RuntimeControlRevision, RuntimeGeneration, RuntimeInstanceId};
use runtime_ui::RuntimeUiRuntimeBinding;

use super::*;
use crate::composition::{parse_runtime_appearance_catalog, EngineServiceSet, ABI_OK};

#[path = "firefight_tests.rs"]
mod firefight;
#[path = "saved_tests.rs"]
mod saved;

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
        Self::of(BTreeMap::new())
    }

    fn of(content: BTreeMap<String, crate::ContentBytes>) -> Self {
        let mut services = EngineServiceSet::new(
            parse_runtime_appearance_catalog(None).expect("default catalog"),
            content,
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

    /// The scene the renderer has, as someone who joined now would get it,
    /// without the swatch of each presentation.
    fn scene(&self) -> Vec<RenderDiff> {
        let mut ops = self.services.presentation_world().snapshot().frame.ops;
        let swatches = ops.iter().filter_map(|op| {
            let (handle, metadata, volume) = match op {
                RenderDiff::Create { handle, node, .. } => (handle, &node.metadata, None),
                RenderDiff::CreateStaticMeshInstance {
                    handle, instance, ..
                } => (handle, &instance.metadata, None),
                RenderDiff::CreateVoxelVolumeInstance {
                    handle, instance, ..
                } => (handle, &instance.metadata, Some(instance.volume.clone())),
                _ => return None,
            };
            let swatch = metadata.label.as_deref() == Some(SWATCH_LABEL);
            swatch.then_some((*handle, volume))
        });
        let (nodes, volumes): (Vec<_>, Vec<_>) = swatches.unzip();
        ops.retain(|op| match op {
            RenderDiff::DefineVoxelVolume { volume } => !volumes.contains(&Some(volume.id.clone())),
            RenderDiff::Create { handle, .. }
            | RenderDiff::CreateStaticMeshInstance { handle, .. }
            | RenderDiff::CreateVoxelVolumeInstance { handle, .. }
            | RenderDiff::ReplaceMeshPayload { handle, .. } => !nodes.contains(handle),
            _ => true,
        });
        ops
    }

    /// The volumes the renderer has.
    fn volumes(&self) -> Vec<VoxelVolume> {
        let ops = self.scene().into_iter();
        ops.filter_map(|op| match op {
            RenderDiff::DefineVoxelVolume { volume } => Some(volume),
            _ => None,
        })
        .collect()
    }

    /// Whether every volume tells the renderer of relief, for the player's switch.
    fn tells_of_relief(&self) -> bool {
        let ops = self.scene();
        let mut tags = ops.iter().filter_map(|op| match op {
            RenderDiff::CreateVoxelVolumeInstance { instance, .. } => Some(&instance.metadata.tags),
            _ => None,
        });
        tags.all(|tags| tags.iter().any(|tag| tag == render_model::CUBE_RELIEF_TAG))
    }

    /// The meshes the renderer has of voxel bodies.
    fn meshes(&self) -> usize {
        (self.scene().iter())
            .filter(|op| matches!(op, RenderDiff::CreateStaticMeshInstance { .. }))
            .count()
    }

    /// The renderer's settings, as a product reads them.
    fn settings(&self) -> NativeRendererSettingsReadout {
        let settings = &self.api.renderer_settings;
        let mut readout = std::mem::MaybeUninit::uninit();
        // SAFETY: a readout is plain values, which the call writes.
        unsafe {
            let code = (settings.read)(settings.context, readout.as_mut_ptr(), null_mut());
            assert_eq!(code, ABI_OK);
            readout.assume_init()
        }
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

    /// A material of the shader at `path`.
    fn shaded(&self, path: &'static str) -> NativeMaterialHandle {
        // SAFETY: the table's context is the bridge the service set keeps.
        let appearance =
            unsafe { &mut *self.api.graphics.context.cast::<RuntimeAppearanceBridge>() };
        crate::appearance::tests::shaded_material(appearance, path)
    }

    /// Gives the cubes of `material` the relief of `picture`.
    fn cut_relief(&self, material: NativeMaterialHandle, picture: &str) {
        let request = NativeCubeReliefRequest {
            material,
            picture: NativeUtf8Slice {
                bytes: picture.as_ptr(),
                len: picture.len(),
            },
            border: 0,
            wear: 0.0,
        };
        let graphics = &self.api.graphics;
        let code = unsafe { (graphics.set_cube_relief)(graphics.context, &request, null_mut()) };
        assert_eq!(code, ABI_OK);
    }

    /// Someone looks along the beam from two metres before it.
    fn look_on(&self) {
        let vector = |x, y, z| NativeVec3 { x, y, z };
        let descriptor = NativeCameraDescriptor {
            pose: NativeCameraPose {
                position: vector(1.5, 0.25, 2.5),
                pitch_degrees: 0.0,
                yaw_degrees: 0.0,
            },
            basis_mode: NativeCameraBasisMode::Derived,
            basis: NativeCameraBasis::default(),
            projection: NativeCameraProjection {
                kind: NativeCameraProjectionKind::Perspective,
                fov_y_degrees: 60.0,
                vertical_size: 10.0,
                near: 0.1,
                far: 100.0,
            },
            viewport: NativeCameraViewport {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            },
            viewmodel_fov_y_degrees: 0.0,
        };
        let view = &self.api.camera_view;
        let mut camera = NativeCameraHandle::default();
        unsafe {
            let code = (view.create_camera)(view.context, &descriptor, &mut camera, null_mut());
            assert_eq!(code, ABI_OK);
            let code = (view.set_active_camera)(view.context, camera, null_mut());
            assert_eq!(code, ABI_OK);
        }
    }

    /// Calls until the volumes are cut in halves, or whole again.
    #[track_caller]
    fn wait_for_halves(&mut self, halves: bool) {
        for _ in 0..5_000 {
            self.call(|_| ());
            if self.volumes().iter().all(|one| one.half_cells == halves) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        panic!("never in halves: {halves}");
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
            surface_session: NativeOptionalSpatialSession::default(),
            densities: null(),
            densities_len: 0,
            crossings: null(),
            crossings_len: 0,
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

    /// Gives a presentation the look of `wood`, drawn as `drawing`.
    fn update(
        &self,
        presentation: NativeVoxelBodyPresentationHandle,
        wood: NativeMaterialHandle,
        drawing: NativeVoxelBodyDrawing,
    ) {
        self.update_shaded(presentation, wood, drawing, 0.0);
    }

    fn update_shaded(
        &self,
        presentation: NativeVoxelBodyPresentationHandle,
        wood: NativeMaterialHandle,
        drawing: NativeVoxelBodyDrawing,
        corner_occlusion: f32,
    ) {
        let bound = [binding(wood)];
        let look = look(&bound);
        let request = NativeVoxelBodyPresentationUpdateRequest {
            presentation,
            materials: look.materials,
            materials_len: look.materials_len,
            face_materials: look.face_materials,
            face_materials_len: look.face_materials_len,
            see_through_slots: null(),
            see_through_slots_len: 0,
            drawing,
            layer: look.layer,
            shadow_casting: look.shadow_casting,
            corner_occlusion,
        };
        let bodies = self.bodies();
        let code = unsafe { (bodies.update_presentation)(bodies.context, &request, null_mut()) };
        assert_eq!(code, ABI_OK);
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
        self.read(presentation).body_count
    }

    fn read(
        &self,
        presentation: NativeVoxelBodyPresentationHandle,
    ) -> NativeVoxelBodyPresentationReadout {
        let mut readout = NativeVoxelBodyPresentationReadout::default();
        let bodies = self.bodies();
        let code = unsafe {
            (bodies.read_presentation)(bodies.context, presentation, &mut readout, null_mut())
        };
        assert_eq!(code, ABI_OK);
        readout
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
            cells: std::ptr::null(),
            cells_len: 0,
            shatters: std::ptr::null(),
            shatters_len: 0,
            jolts: std::ptr::null(),
            jolts_len: 0,
            burst: 0.0,
            split: true,
            rubble_below: 0,
            ..Default::default()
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
        see_through_slots: null(),
        see_through_slots_len: 0,
        drawing: NativeVoxelBodyDrawing::Volume,
        layer: NativeRenderLayer::Scene,
        shadow_casting: NativeShadowCasting::Cast,
        corner_occlusion: 0.0,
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
    // A volume and its node, and those of the presentation's swatch, hidden.
    assert_eq!(first.len(), 2 + 3, "{first:?}");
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
    assert_eq!(early.len(), 2 + 2, "the swatch's too: {early:?}");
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
        let material = game.material();
        game.update(presentation, material, NativeVoxelBodyDrawing::Volume);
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

#[test]
fn a_presentation_changes_how_it_draws_on_a_running_game() {
    let mut game = Game::new();
    let ((body, material, presentation), _) = game.call(|game| {
        let (body, material) = (game.beam(), game.material());
        let presentation = game.presentation(material);
        game.show(presentation, body.value, true);
        (body, material, presentation)
    });
    assert_eq!((game.volumes().len(), game.meshes()), (1, 0));

    // Cut and changed in one call: what it drew goes first, and what is left
    // is drawn the other way.
    let (pieces, (early, _)) = game.call(|game| {
        let pieces = game.cut(body.value, 0.0, 4..5);
        game.update(presentation, material, NativeVoxelBodyDrawing::Meshes);
        pieces
    });
    assert_eq!(early.len(), 2 + 2, "the swatch's too: {early:?}");
    assert_eq!((game.volumes().len(), game.meshes()), (0, 2));

    // Two cuts of one block, meshed once, and a piece for each.
    let (_, (_, late)) = game.call(|game| {
        game.cut(body.value, 0.0, 6..7);
        game.cut(body.value, 0.0, 9..10);
    });
    let meshed = |op: &&RenderDiff| matches!(op, RenderDiff::ReplaceMeshPayload { .. });
    assert_eq!(late.iter().filter(meshed).count(), 3, "{late:?}");
    assert_eq!((game.volumes().len(), game.meshes()), (0, 4));
    let (_, (early, late)) = game.call(|game| game.place(pieces[0], 3.0));
    assert!(early.is_empty());
    assert!(
        matches!(&late[..], [RenderDiff::Update { transform: Some(to), .. }] if to.translation[0] == 3.0),
        "{late:?}"
    );

    game.call(|game| game.update(presentation, material, NativeVoxelBodyDrawing::Volume));
    assert_eq!((game.volumes().len(), game.meshes()), (4, 0));
    game.call(|game| game.update(presentation, material, NativeVoxelBodyDrawing::Meshes));
    assert_eq!((game.volumes().len(), game.meshes()), (0, 4));
    game.call(|game| game.dispose_presentation(presentation));
    assert_eq!((game.volumes().len(), game.meshes()), (0, 0));
}

#[test]
fn an_automatic_presentation_draws_each_body_as_what_it_does_makes_cheaper() {
    let mut game = Game::new();
    let ((body, presentation), _) = game.call(|game| {
        let (body, material) = (game.beam(), game.material());
        let presentation = game.presentation(material);
        game.update(presentation, material, NativeVoxelBodyDrawing::Automatic);
        game.show(presentation, body.value, true);
        (body, presentation)
    });
    // Nothing holds it up, so it is about to move for all the Engine knows.
    assert_eq!((game.volumes().len(), game.meshes()), (1, 0));

    // It lies still, and a few calls later it is meshes.
    let mut calls = 0;
    while game.meshes() == 0 {
        game.call(|_| ());
        calls += 1;
        assert!(calls < 100);
    }
    assert!(calls > 10, "{calls}");
    assert_eq!((game.volumes().len(), game.meshes()), (0, 1));

    // Cut, both halves are loose, and volumes in that call.
    let (piece, _) = game.call(|game| game.cut(body.value, 0.0, 4..5)[0]);
    assert_eq!((game.volumes().len(), game.meshes()), (2, 0));
    game.call(|game| {
        let readout = game.read(presentation);
        assert_eq!(readout.drawing, NativeVoxelBodyDrawing::Automatic);
        assert_eq!((readout.body_count, readout.meshed_count), (2, 0));
    });

    // What moves on stays one, beside what comes to rest.
    for step in 0..100 {
        game.call(|game| game.place(piece, step as f32));
    }
    let (readout, _) = game.call(|game| game.read(presentation));
    assert_eq!((readout.body_count, readout.meshed_count), (2, 1));
    assert_eq!((game.volumes().len(), game.meshes()), (1, 1));
    game.call(|game| game.dispose_presentation(presentation));
    assert_eq!((game.volumes().len(), game.meshes()), (0, 0));
}

/// The player's Low preset draws every body as meshes, one the product wants as
/// a volume too.
#[test]
fn without_volumes_in_effect_a_volume_presentation_draws_meshes() {
    let mut game = Game::new();
    let settings = game.settings();
    let mut without = settings;
    without.effective.voxel_volumes = false;
    game.services.ingest_renderer_settings(without);
    let (body, _) = game.call(|game| {
        let (body, material) = (game.beam(), game.material());
        let presentation = game.presentation(material);
        game.update(presentation, material, NativeVoxelBodyDrawing::Volume);
        game.show(presentation, body.value, true);
        body
    });
    assert_eq!((game.volumes().len(), game.meshes()), (0, 1));
    game.call(|game| game.cut(body.value, 0.0, 4..5));
    assert_eq!((game.volumes().len(), game.meshes()), (0, 2));

    game.services.ingest_renderer_settings(settings);
    while game.meshes() > 0 {
        game.call(|_| ());
    }
    assert_eq!(game.volumes().len(), 2);
}

/// A loose body with a product's shader on it is a volume like any other, but
/// for a shader that does more than light what a volume shows, and for a
/// renderer that cannot bind what the cells need.
#[test]
fn an_automatic_body_is_meshes_for_the_shaders_only_they_show() {
    const SHADE: &str = "#import rusty::types::Surface
#import rusty::shade::standard_shade

fn shade(surface: Surface) -> vec4<f32> {
#ifdef NEVER
    discard;
#endif
    return standard_shade(surface); // not discard
}
";
    let dissolves = SHADE.replace("#ifdef NEVER", "#ifndef NEVER");
    let sways = format!(
        "#import rusty::types::Vertex
fn displace(vertex: Vertex) -> vec3<f32> {{ return vertex.world_position; }}
{SHADE}"
    );
    let content = [
        ("rim.wgsl", SHADE),
        ("dissolve.wgsl", &dissolves),
        ("sway.wgsl", &sways),
    ];
    let mut game = Game::of(
        content
            .map(|(path, text)| {
                let text = crate::ContentBytes::from(text.as_bytes().to_vec());
                (path.to_owned(), text)
            })
            .into(),
    );
    for (path, volumes, meshes) in [
        ("rim.wgsl", 1, 0),
        ("dissolve.wgsl", 0, 1),
        ("sway.wgsl", 0, 1),
    ] {
        let (presentation, _) = game.call(|game| {
            let (body, material) = (game.beam(), game.shaded(path));
            let presentation = game.presentation(material);
            game.update(presentation, material, NativeVoxelBodyDrawing::Automatic);
            game.show(presentation, body.value, true);
            presentation
        });
        assert_eq!(
            (game.volumes().len(), game.meshes()),
            (volumes, meshes),
            "{path}"
        );
        game.call(|game| game.dispose_presentation(presentation));
    }

    let readout = game.settings();
    game.services
        .ingest_renderer_settings(NativeRendererSettingsReadout {
            voxel_volume_shaders_refusal: NativeRendererSettingRefusal::TooFewTextureBindings,
            ..readout
        });
    game.call(|game| {
        let (body, material) = (game.beam(), game.shaded("rim.wgsl"));
        let presentation = game.presentation(material);
        game.update(presentation, material, NativeVoxelBodyDrawing::Automatic);
        game.show(presentation, body.value, true);
    });
    assert_eq!((game.volumes().len(), game.meshes()), (0, 1));
}

#[test]
fn a_presentation_shades_the_corners_of_its_bodies() {
    let mut game = Game::new();
    let ((material, presentation), _) = game.call(|game| {
        let material = game.material();
        let presentation = game.presentation(material);
        game.show(presentation, game.beam().value, true);
        (material, presentation)
    });
    let volume = NativeVoxelBodyDrawing::Volume;
    for (asked, drawn) in [(0.5, 0.5), (3.0, 1.0), (f32::NAN, 0.0)] {
        game.call(|game| game.update_shaded(presentation, material, volume, asked));
        let shades: Vec<_> = game.volumes().iter().map(|v| v.corner_occlusion).collect();
        assert_eq!(shades, [drawn], "{asked}");
    }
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

/// What the new bodies among `ops` take the place of.
fn in_place(ops: &[RenderDiff]) -> Vec<InPlaceOf> {
    ops.iter()
        .filter_map(|op| match op {
            RenderDiff::Create { node, .. } => node.in_place_of,
            RenderDiff::CreateVoxelVolumeInstance { instance, .. } => instance.in_place_of,
            _ => None,
        })
        .collect()
}

/// A post on a floor, in a scene the game draws.
const TOP: i64 = 4;

impl Game {
    fn post(
        &self,
        mode: NativeVoxelSurfaceMode,
    ) -> (
        NativeSpatialSessionHandle,
        NativeVoxelScenePresentationHandle,
        NativeVoxelBodyPresentationHandle,
    ) {
        let (spatial, voxel) = (&self.api.spatial, &self.api.voxel);
        let mut session = NativeSpatialSessionHandle::default();
        let config = NativeSpatialSessionConfig {
            collision_voxel_size: 1.0,
            collision_chunk_size: 8,
            voxel_surface_mode: mode,
        };
        let code =
            unsafe { (spatial.create_session)(spatial.context, config, &mut session, null_mut()) };
        assert_eq!(code, ABI_OK);
        let set = |x, y, z| NativeVoxelEdit {
            state: 0,
            kind: NativeVoxelEditKind::Set,
            address: NativeVoxelAddress { x, y, z },
            material_slot: WOOD,
        };
        let floor = (0..16).map(|at| set(at % 4, 0, at / 4));
        let edits: Vec<_> = floor.chain((1..TOP).map(|y| set(1, y, 1))).collect();
        let request = NativeVoxelEditTransaction {
            session,
            edits: edits.as_ptr(),
            edits_len: edits.len(),
            ..Default::default()
        };
        let mut receipt = NativeVoxelEditReceipt::default();
        let code =
            unsafe { (voxel.apply_edits)(voxel.context, &request, &mut receipt, null_mut()) };
        assert_eq!(code, ABI_OK);

        let material = self.material();
        let bound = [binding(material)];
        let scenes = &self.api.voxel_scene_presentation;
        let mut drawn = NativeVoxelScenePresentationHandle::default();
        let code = unsafe {
            let request = NativeProjectVoxelSceneRequest {
                session,
                materials: bound.as_ptr(),
                materials_len: bound.len(),
            };
            (scenes.project_scene)(scenes.context, &request, &mut drawn, null_mut())
        };
        assert_eq!(code, ABI_OK);
        (session, drawn, self.presentation(material))
    }

    fn refresh(&self, drawn: NativeVoxelScenePresentationHandle) {
        let scenes = &self.api.voxel_scene_presentation;
        let mut readout = NativeVoxelScenePresentationReadout::default();
        let code =
            unsafe { (scenes.refresh_scene)(scenes.context, drawn, &mut readout, null_mut()) };
        assert_eq!(code, ABI_OK);
    }

    fn detach(
        &self,
        session: NativeSpatialSessionHandle,
        drawn: NativeVoxelScenePresentationHandle,
        min: NativeVoxelAddress,
        max: NativeVoxelAddress,
    ) -> NativeVoxelBodyReference {
        let region = NativeVoxelBodySceneRegion { min, max };
        let request = NativeVoxelBodyDetachRequest {
            session,
            addresses: null(),
            addresses_len: 0,
            regions: &region,
            regions_len: 1,
            material_slots: null(),
            material_slots_len: 0,
            support_regions: null(),
            support_regions_len: 0,
            protected_regions: null(),
            protected_regions_len: 0,
        };
        let bodies = self.bodies();
        let mut receipt = NativeVoxelBodyDetachReceipt::default();
        let code = unsafe { (bodies.detach)(bodies.context, &request, &mut receipt, null_mut()) };
        assert_eq!(code, ABI_OK);
        self.refresh(drawn);
        receipt.body
    }

    fn settle(&self, session: NativeSpatialSessionHandle, body: NativeVoxelBodyReference) {
        let request = NativeVoxelBodySettleRequest {
            body,
            session,
            drop_blocked: false,
        };
        let bodies = self.bodies();
        let mut result = std::mem::MaybeUninit::<NativeVoxelBodySettleResult>::zeroed();
        // SAFETY: a zeroed result is one of null arrays that settled nothing.
        let result = unsafe {
            let code = (bodies.settle)(bodies.context, &request, result.as_mut_ptr(), null_mut());
            assert_eq!(code, ABI_OK);
            result.assume_init()
        };
        assert!(result.settled);
    }
}

/// Taken out of the scene the post is a volume and nothing of it is left in the
/// scene's meshes, and put back it is the other way round. Each happens within
/// one call.
#[test]
fn a_piece_of_a_scene_is_drawn_once_wherever_it_is() {
    let mut game = Game::new();
    let ((session, drawn, presentation), _) =
        game.call(|game| game.post(NativeVoxelSurfaceMode::GreedyCubes));
    // How high the scene's meshes reach, and how many cells volumes draw.
    let on_screen = |game: &Game| {
        let scene = game.scene();
        let height = scene.iter().filter_map(|op| match op {
            RenderDiff::ReplaceMeshPayload { payload, .. } => Some(payload.bounds.max[1]),
            _ => None,
        });
        let cells: usize = game.volumes().iter().map(solid).sum();
        (height.fold(0.0, f32::max), cells)
    };
    assert_eq!(on_screen(&game), (TOP as f32, 0));

    let at = |x, y, z| NativeVoxelAddress { x, y, z };
    let (body, (_, late)) = game.call(|game| {
        let body = game.detach(session, drawn, at(1, 1, 1), at(2, TOP, 2));
        game.show(presentation, body.value, true);
        body
    });
    // The scene drew it until now, so it is not to wait for its shaders.
    assert_eq!(in_place(&late), [InPlaceOf::Scene]);
    assert_eq!(on_screen(&game), (1.0, 3));

    game.call(|game| {
        game.settle(session, body);
        game.refresh(drawn);
    });
    assert_eq!(on_screen(&game), (TOP as f32, 0));

    // A row of the floor, cut as it is taken out: the scene drew both ends.
    let (_, (_, late)) = game.call(|game| {
        let row = game.detach(session, drawn, at(0, 0, 0), at(4, 1, 1));
        game.show(presentation, row.value, true);
        let end = game.cut(row.value, 1.5 - 0.5 * CELL, 0..1);
        game.show(game.presentation(game.material()), end[0], true);
    });
    assert_eq!(in_place(&late), [InPlaceOf::Scene; 2]);
    assert_eq!(on_screen(&game), (TOP as f32, 3));
}

/// The same post in a smooth scene is a mesh on its surface, in the call that
/// takes it out, whatever way of drawing is asked for, and so are its halves.
#[test]
fn a_piece_of_a_smooth_scene_is_drawn_with_its_surface() {
    let mut game = Game::new();
    let ((session, drawn, presentation), _) =
        game.call(|game| game.post(NativeVoxelSurfaceMode::DualContouring));
    let at = |x, y, z| NativeVoxelAddress { x, y, z };
    let (body, (_, late)) = game.call(|game| {
        let body = game.detach(session, drawn, at(1, 1, 1), at(2, TOP, 2));
        game.show(presentation, body.value, true);
        body
    });
    assert_eq!(in_place(&late), [InPlaceOf::Scene]);
    assert_eq!((game.volumes().len(), game.meshes()), (0, 1));
    let slanting = |ops: &[RenderDiff]| {
        let normals = ops.iter().filter_map(|op| match op {
            RenderDiff::ReplaceMeshPayload { payload, .. } => match &payload.source {
                render_model::MeshPayloadSource::Inline { normals, .. } => Some(normals.to_vec()),
                _ => None,
            },
            _ => None,
        });
        normals
            .flatten()
            .any(|part| (0.2..0.8).contains(&part.abs()))
    };
    assert!(slanting(&late));
    game.call(|game| {
        game.settle(session, body);
        game.refresh(drawn);
    });
    assert_eq!((game.volumes().len(), game.meshes()), (0, 0));

    // A row of the floor, cut as it is taken out.
    let (_, (_, late)) = game.call(|game| {
        let row = game.detach(session, drawn, at(0, 0, 0), at(4, 1, 1));
        game.show(presentation, row.value, true);
        let end = game.cut(row.value, 1.5 - 0.5 * CELL, 0..1);
        game.show(game.presentation(game.material()), end[0], true);
    });
    assert_eq!(in_place(&late), [InPlaceOf::Scene; 2]);
    assert_eq!((game.volumes().len(), game.meshes()), (0, 2));
}

/// The shaders a presentation's bodies draw with are asked for as it is made,
/// by a body nobody sees and the product hears nothing of.
#[test]
fn a_presentation_has_its_shaders_made_before_it_shows_a_body() {
    let mut game = Game::new();
    for drawing in [
        NativeVoxelBodyDrawing::Volume,
        NativeVoxelBodyDrawing::Meshes,
    ] {
        let batch = |game: &Game| {
            // SAFETY: the table's context is the bridge the service set keeps.
            let appearance =
                unsafe { &*game.api.graphics.context.cast::<RuntimeAppearanceBridge>() };
            appearance.resource_preparation().last_batch
        };
        let before = batch(&game);
        let (presentation, (_, late)) = game.call(|game| {
            let material = game.material();
            let presentation = game.presentation(material);
            game.update_shaded(presentation, material, drawing, 0.5);
            assert_eq!(game.shown(presentation), 0);
            presentation
        });
        assert_eq!(batch(&game), before + 1);
        let drawn = |op: &RenderDiff| match op {
            RenderDiff::DefineVoxelVolume { volume } => volume.corner_occlusion == 0.5,
            RenderDiff::ReplaceMeshPayload { payload, .. } => payload.vertex_occlusion,
            _ => false,
        };
        assert_eq!(late.iter().filter(|op| drawn(op)).count(), 1, "{late:?}");
        let hidden = |op: &RenderDiff| {
            matches!(
                op,
                RenderDiff::Update {
                    visible: Some(false),
                    ..
                }
            )
        };
        assert!(late.iter().any(hidden), "{late:?}");
        assert_eq!((game.volumes().len(), game.meshes()), (0, 0));

        game.call(|game| game.dispose_presentation(presentation));
        let left = game.services.presentation_world().snapshot().frame.ops;
        let nodes = left
            .iter()
            .filter(|op| matches!(op, RenderDiff::Create { .. }));
        assert_eq!(nodes.count(), 0);
    }
}

/// A body whose presentation changes how it draws, or that moves to another
/// one, was on the screen until then: it does not wait for its shaders.
#[test]
fn a_body_drawn_anew_is_drawn_in_place_of_what_it_was() {
    let mut game = Game::new();
    let ((body, material, presentation), (_, late)) = game.call(|game| {
        let (body, material) = (game.beam(), game.material());
        let presentation = game.presentation(material);
        game.show(presentation, body.value, true);
        (body, material, presentation)
    });
    assert_eq!(in_place(&late), [], "a new body");
    let (_, (_, late)) =
        game.call(|game| game.update(presentation, material, NativeVoxelBodyDrawing::Meshes));
    assert_eq!(in_place(&late), [InPlaceOf::Scene]);
    let (other, (_, late)) = game.call(|game| {
        let other = game.presentation(material);
        game.show(other, body.value, true);
        other
    });
    assert_eq!(in_place(&late), [InPlaceOf::Scene]);
    let (_, (_, late)) = game.call(|game| game.cut(body.value, 0.0, 4..5));
    let [InPlaceOf::Node { offset, .. }] = in_place(&late)[..] else {
        panic!("{late:?}")
    };
    assert_eq!(offset, [0.0; 3], "the beam kept its longer end");

    game.call(|game| game.show(other, body.value, false));
    let (_, (_, late)) =
        game.call(|game| game.update(other, material, NativeVoxelBodyDrawing::Meshes));
    let shown: Vec<_> = in_place(&late);
    assert_eq!(
        shown,
        [InPlaceOf::Scene],
        "the piece, and not the hidden beam"
    );

    // Drawn another way and cut in one call.
    let (body, _) = game.call(|game| {
        let body = game.beam();
        game.show(presentation, body.value, true);
        body
    });
    let (_, (_, late)) = game.call(|game| {
        game.cut(body.value, 0.0, 4..5);
        game.update(presentation, material, NativeVoxelBodyDrawing::Volume);
        game.cut(body.value, 0.0, 6..7);
    });
    assert_eq!(in_place(&late), [InPlaceOf::Scene; 3]);
}

#[test]
fn a_body_has_the_relief_of_its_material_until_the_player_or_the_game_takes_it() {
    let mut game = Game::new();
    let ((body, wood, presentation), _) = game.call(|game| {
        game.look_on();
        let wood = game.material();
        // Every other half cube, in rows.
        game.cut_relief(wood, "#.\n#.");
        let presentation = game.presentation(wood);
        let body = game.beam();
        game.show(presentation, body.value, true);
        (body, wood, presentation)
    });
    game.wait_for_halves(true);
    let volume = &game.volumes()[0];
    assert_eq!(volume.cells.dims(), BEAM.map(|edge| 2 * edge));
    assert!(solid(volume) < 48 * 8 && volume.cell_size == 0.5 * CELL as f32);

    // Its pieces have it, in this call or soon.
    let (pieces, _) = game.call(|game| game.cut(body.value, 0.0, 4..5));
    assert_eq!((pieces.len(), game.volumes().len()), (1, 2));
    game.wait_for_halves(true);

    // As the renderer reports it after the player chose.
    let switch = |game: &mut Game, surface_relief: bool| {
        let mut readout = game.settings();
        readout.effective.surface_relief = surface_relief;
        game.services.ingest_renderer_settings(readout);
    };
    assert!(game.tells_of_relief());
    switch(&mut game, false);
    game.wait_for_halves(false);
    assert!(game.tells_of_relief(), "so that it can be switched on");
    switch(&mut game, true);
    game.wait_for_halves(true);

    // Taken from the material, it goes when the presentation next takes that.
    game.call(|game| {
        game.cut_relief(wood, "");
        game.update(presentation, wood, NativeVoxelBodyDrawing::Volume);
    });
    game.wait_for_halves(false);
    assert!(!game.tells_of_relief());
    game.call(|game| {
        game.cut_relief(wood, "#.\n#.");
        game.update(presentation, wood, NativeVoxelBodyDrawing::Volume);
    });
    game.wait_for_halves(true);
    assert!(game.tells_of_relief());
}
/// Where debris was thrown from in a call, and what of the ground went along.
fn debris(output: &[render_presentation::PresentationFrameDiff]) -> Vec<DebrisProjectionOp> {
    (output.iter().flat_map(|frame| &frame.ops))
        .filter_map(|op| match op {
            render_presentation::PresentationOp::Debris { op, .. } => Some(op.clone()),
            _ => None,
        })
        .collect()
}

fn throws(ops: &[DebrisProjectionOp]) -> Vec<&render_presentation::DebrisThrow> {
    (ops.iter())
        .filter_map(|op| match op {
            DebrisProjectionOp::Throw(throw) => Some(throw),
            _ => None,
        })
        .collect()
}

fn grounds(ops: &[DebrisProjectionOp]) -> Vec<&render_presentation::DebrisGround> {
    (ops.iter())
        .filter_map(|op| match op {
            DebrisProjectionOp::Ground(ground) => Some(ground),
            _ => None,
        })
        .collect()
}

const FLIES: NativeVoxelDebris = NativeVoxelDebris {
    most: 100,
    share: 1.0,
    speed: 2.0,
    spread: 0.5,
    push: NativeVec3 {
        x: 0.0,
        y: 0.0,
        z: 0.0,
    },
    gravity: NativeVec3 {
        x: 0.0,
        y: -9.81,
        z: 0.0,
    },
    seconds: 3.0,
    tumble: 12.0,
};

impl Game {
    /// A product call of `operations` that took `seconds`, and the debris of it.
    fn debris_of(
        &mut self,
        seconds: f64,
        operations: impl FnOnce(&Self),
    ) -> Vec<DebrisProjectionOp> {
        self.services.begin_update_call(
            RuntimeUiRuntimeBinding::new(
                RuntimeInstanceId::new(1),
                RuntimeGeneration::new(1),
                RuntimeControlRevision::new(1),
            ),
            NativeProductUpdateFacts {
                fixed_delta_seconds: seconds,
                ..crate::ocean::tests::update(1, 1)
            },
        );
        self.api = self.services.api();
        operations(self);
        let mut call = self.services.finish_call().expect("the call finishes");
        debris(&call.take_output().presentation)
    }

    /// Sets cells of a session to wood.
    fn fill(
        &self,
        session: NativeSpatialSessionHandle,
        cells: impl Iterator<Item = NativeVoxelAddress>,
    ) {
        let edits: Vec<_> = cells
            .map(|address| NativeVoxelEdit {
                state: 0,
                kind: NativeVoxelEditKind::Set,
                address,
                material_slot: WOOD,
            })
            .collect();
        let request = NativeVoxelEditTransaction {
            session,
            edits: edits.as_ptr(),
            edits_len: edits.len(),
            ..Default::default()
        };
        let voxel = &self.api.voxel;
        let mut receipt = NativeVoxelEditReceipt::default();
        let code =
            unsafe { (voxel.apply_edits)(voxel.context, &request, &mut receipt, null_mut()) };
        assert_eq!(code, ABI_OK);
    }

    /// Clears cells of a session, each pushed one way.
    fn shoot(
        &self,
        session: NativeSpatialSessionHandle,
        cells: impl Iterator<Item = NativeVoxelAddress>,
        debris: NativeVoxelDebris,
        push: NativeVec3,
    ) {
        let edits: Vec<_> = cells
            .map(|address| NativeVoxelEdit {
                state: 0,
                kind: NativeVoxelEditKind::Clear,
                address,
                material_slot: 0,
            })
            .collect();
        let hits = vec![NativeVoxelDebrisHit { push, ..HIT }; edits.len()];
        self.shoot_so(session, &edits, debris, &hits);
    }

    fn shoot_so(
        &self,
        session: NativeSpatialSessionHandle,
        edits: &[NativeVoxelEdit],
        debris: NativeVoxelDebris,
        hits: &[NativeVoxelDebrisHit],
    ) {
        let request = NativeVoxelEditTransaction {
            session,
            edits: edits.as_ptr(),
            edits_len: edits.len(),
            debris,
            debris_hits: hits.as_ptr(),
            debris_hits_len: hits.len(),
            ..Default::default()
        };
        let voxel = &self.api.voxel;
        let mut receipt = NativeVoxelEditReceipt::default();
        let code =
            unsafe { (voxel.apply_edits)(voxel.context, &request, &mut receipt, null_mut()) };
        assert_eq!(code, ABI_OK);
    }

    /// Takes cells out of a body, and what then hangs on nothing as rubble.
    fn chip(&self, body: u64, cells: &[u32], debris: NativeVoxelDebris) {
        let cells: Vec<_> = (cells.iter())
            .flat_map(|x| (0..4).map(move |at| (*x, at % 2, at / 2)))
            .map(|(x, y, z)| NativeVoxelBodyCellEdit {
                cell: NativeVoxelBodyCell { x, y, z },
                material_slot: 0,
                state: 0,
            })
            .collect();
        self.edit_body(NativeVoxelBodyEditRequest {
            body: NativeVoxelBodyReference { value: body },
            cells: cells.as_ptr(),
            cells_len: cells.len(),
            split: true,
            rubble_below: 9,
            debris,
            ..Default::default()
        });
    }

    fn edit_body(&self, request: NativeVoxelBodyEditRequest) {
        let bodies = self.bodies();
        let mut result = std::mem::MaybeUninit::<NativeVoxelBodyEditResult>::zeroed();
        let code =
            unsafe { (bodies.edit)(bodies.context, &request, result.as_mut_ptr(), null_mut()) };
        assert_eq!(code, ABI_OK);
    }
}

/// What a shot takes out of a scene flies off as it was drawn, on past the
/// solid cells around it; and once it is gone the renderer holds nothing of
/// the ground.
#[test]
fn what_an_edit_clears_of_a_scene_flies_off() {
    let mut game = Game::new();
    let ((session, ..), _) = game.call(|game| game.post(NativeVoxelSurfaceMode::GreedyCubes));
    let at = |x, y, z| NativeVoxelAddress { x, y, z };
    let push = NativeVec3 {
        x: 50.0,
        y: 0.0,
        z: 0.0,
    };
    // Nobody asked for any.
    let none = game.debris_of(0.0, |game| {
        game.shoot(
            session,
            std::iter::once(at(3, 0, 3)),
            Default::default(),
            push,
        );
    });
    assert!(none.is_empty(), "{none:?}");
    // Two of the post, one that was empty, and the post stands on.
    let gone = [at(1, 2, 1), at(1, 3, 1), at(5, 5, 5)];
    let ops = game.debris_of(0.0, |game| {
        game.shoot(session, gone.into_iter(), FLIES, push);
    });
    let thrown = throws(&ops);
    let [throw] = thrown[..] else {
        panic!("{thrown:?}");
    };
    assert_eq!(throw.pieces.len(), 2);
    assert_eq!(throw.pose.position, [1.0, 2.0, 1.0]);
    assert_eq!(throw.cell_size, 1.0);
    let [look] = &throw.looks[..] else {
        panic!("{:?}", throw.looks);
    };
    // As the scene draws it.
    let scene = game.scene();
    let drawn = |id: &str| {
        (scene.iter())
            .any(|op| matches!(op, RenderDiff::DefineMaterial { material } if *material.id == *id))
    };
    assert!(look.materials.iter().all(|id| drawn(id)), "{look:?}");
    let ground = grounds(&ops);
    let [ground] = ground[..] else {
        panic!("{ground:?}");
    };
    // The floor but for the cell the first shot took, and the post's foot.
    let solid: u32 = ground.cells.iter().map(|word| word.count_ones()).sum();
    assert_eq!((ground.pose.position, solid), ([0.0; 3], 15 + 1));
    // Shot at again, only what changed is told of.
    let ops = game.debris_of(0.1, |game| {
        game.shoot(
            session,
            std::iter::once(at(1, 1, 1)),
            Default::default(),
            push,
        );
    });
    let ground = grounds(&ops);
    assert_eq!(ground.len(), 1);
    let solid: u32 = ground[0].cells.iter().map(|word| word.count_ones()).sum();
    assert_eq!((ground[0].bricks.len(), solid), (1, 15));
    // Nothing is left to say while it flies, and it is let go of after.
    assert!(game.debris_of(1.0, |_| ()).is_empty());
    let ops = game.debris_of(2.5, |_| ());
    assert!(
        matches!(ops[..], [DebrisProjectionOp::DropGround { .. }]),
        "{ops:?}"
    );
    assert!(game.debris_of(0.1, |_| ()).is_empty());
}

/// Of a body the cells that were shot out fly, and what was left hanging on
/// nothing too, slower; a body no one sees throws nothing.
#[test]
fn what_an_edit_takes_out_of_a_body_flies_off() {
    let mut game = Game::new();
    let ((body, presentation), _) = game.call(|game| {
        let body = game.beam();
        let presentation = game.presentation(game.material());
        (body, presentation)
    });
    let unseen = game.debris_of(0.0, |game| game.chip(body.value, &[11], FLIES));
    assert!(unseen.is_empty(), "{unseen:?}");
    let ops = game.debris_of(0.0, |game| {
        game.show(presentation, body.value, true);
        // Of 11 slices the third goes; the two before it are rubble.
        game.chip(body.value, &[2], FLIES);
    });
    let thrown = throws(&ops);
    let [shot, rubble] = thrown[..] else {
        panic!("{thrown:?}");
    };
    assert_eq!((shot.pieces.len(), rubble.pieces.len()), (4, 8));
    assert!(rubble.tumble < shot.tumble);
    assert_eq!(shot.cell_size, CELL as f32);
    // What stands is what it bounces off, where it stands.
    let ground = grounds(&ops);
    assert_eq!(ground.len(), 1);
    let solid: u32 = ground[0].cells.iter().map(|word| word.count_ones()).sum();
    assert_eq!(solid, 8 * 4);
    let ops = game.debris_of(0.1, |game| game.place(body.value, 0.5));
    let ground = grounds(&ops);
    assert_eq!(ground.len(), 1, "{ops:?}");
    assert!(ground[0].bricks.is_empty());
    assert_eq!(ground[0].pose.position[0], 0.5);
    // Out of its reach it is let go of.
    let ops = game.debris_of(0.1, |game| game.place(body.value, 30.0));
    assert!(
        matches!(ops[..], [DebrisProjectionOp::DropGround { .. }]),
        "{ops:?}"
    );
}

/// What lies behind bricks that are solid all through is not told of, until an
/// edit opens them; and what only debris that is gone had come to is let go.
#[test]
fn the_ground_is_followed_through_what_is_open() {
    const EDGE: i64 = 16;
    const WIDE: i64 = 3 * EDGE;
    let mut game = Game::new();
    let cells = |low: i64, high: i64| {
        let level = move |y| {
            (0..WIDE * WIDE).map(move |at| NativeVoxelAddress {
                x: at % WIDE - EDGE,
                y,
                z: at / WIDE - EDGE,
            })
        };
        (low..high).flat_map(level)
    };
    let (session, _) = game.call(|game| {
        let (spatial, voxel) = (&game.api.spatial, &game.api.voxel);
        let config = NativeSpatialSessionConfig {
            collision_voxel_size: 0.25,
            collision_chunk_size: 8,
            voxel_surface_mode: NativeVoxelSurfaceMode::GreedyCubes,
        };
        let mut session = NativeSpatialSessionHandle::default();
        let code =
            unsafe { (spatial.create_session)(spatial.context, config, &mut session, null_mut()) };
        assert_eq!(code, ABI_OK);
        // A block two bricks deep and too wide to come round, and a layer
        // under it.
        let edits: Vec<_> = cells(-2 * EDGE, 0)
            .chain(cells(-2 * EDGE - 1, -2 * EDGE))
            .map(|address| NativeVoxelEdit {
                state: 0,
                kind: NativeVoxelEditKind::Set,
                address,
                material_slot: WOOD,
            })
            .collect();
        let request = NativeVoxelEditTransaction {
            session,
            edits: edits.as_ptr(),
            edits_len: edits.len(),
            ..Default::default()
        };
        let mut receipt = NativeVoxelEditReceipt::default();
        let code =
            unsafe { (voxel.apply_edits)(voxel.context, &request, &mut receipt, null_mut()) };
        assert_eq!(code, ABI_OK);
        let bound = [binding(game.material())];
        let scenes = &game.api.voxel_scene_presentation;
        let mut drawn = NativeVoxelScenePresentationHandle::default();
        let code = unsafe {
            let request = NativeProjectVoxelSceneRequest {
                session,
                materials: bound.as_ptr(),
                materials_len: bound.len(),
            };
            (scenes.project_scene)(scenes.context, &request, &mut drawn, null_mut())
        };
        assert_eq!(code, ABI_OK);
        session
    });
    let deep = |y| NativeVoxelAddress { x: 8, y, z: 8 };
    // The bricks told of right under the hole, and what each is, by how far
    // down it is.
    let told = |ops: &[DebrisProjectionOp]| {
        let mut bricks: Vec<_> = (grounds(ops).iter())
            .flat_map(|ground| {
                let from = ground.pose.position.map(|along| (along / 4.0) as i32);
                (ground.bricks.iter()).filter_map(move |[x, y, z, kind]| {
                    let [x, y, z] = [
                        from[0] + *x as i32,
                        from[1] + *y as i32,
                        from[2] + *z as i32,
                    ];
                    (x == 0 && z == 0).then_some((y, *kind))
                })
            })
            .collect();
        bricks.sort_unstable();
        bricks
    };
    // They read as long as they may, and that may be more than one call.
    let settled = |game: &mut Game, first: Vec<DebrisProjectionOp>, seconds: f64| {
        let mut bricks = told(&first);
        for _ in 0..200 {
            bricks.extend(told(&game.debris_of(seconds / 200.0, |_| ())));
        }
        bricks.sort_unstable();
        bricks
    };
    let still = NativeVec3::default();
    let first = game.debris_of(0.0, |game| {
        game.shoot(session, std::iter::once(deep(-1)), FLIES, still);
    });
    let (open, solid, cells) = (DebrisGround::OPEN, DebrisGround::SOLID, DebrisGround::CELLS);
    assert_eq!(settled(&mut game, first, 1.2), [(-2, solid), (-1, cells)]);
    // In a chunk of the scene's that is in the middle of the brick's side.
    let second = game.debris_of(0.0, |game| {
        let cell = NativeVoxelAddress { z: 3, ..deep(-20) };
        game.shoot(session, std::iter::once(cell), Default::default(), still);
    });
    assert_eq!(settled(&mut game, second, 0.5), [(-3, cells), (-2, cells)]);
    // Another breaks out higher up and to the side as the first is about to go.
    let third = game.debris_of(1.2, |game| {
        let slow = NativeVoxelDebris {
            speed: 0.5,
            ..FLIES
        };
        let cell = NativeVoxelAddress { x: 18, ..deep(-3) };
        game.shoot(session, std::iter::once(cell), slow, still);
    });
    let after = settled(&mut game, third, 0.4);
    assert!(after.contains(&(-3, open)), "{after:?}");
    assert!(!after.contains(&(-1, open)), "{after:?}");
}

/// The game as a whole can have less debris than its edits ask for, or more,
/// of its scenes and its bodies, and only so many cubes at once.
#[test]
fn the_game_says_how_much_debris_there_is() {
    let mut game = Game::new();
    let ((session, body, presentation), _) = game.call(|game| {
        let (session, ..) = game.post(NativeVoxelSurfaceMode::GreedyCubes);
        (session, game.beam(), game.presentation(game.material()))
    });
    let mut layer = 0;
    // Of 16 voxels of the scene and 4 of a body.
    let mut flown = |game: &mut Game, share, most| {
        let ops = game.debris_of(10.0, |game| {
            let settings = NativeVoxelDebrisSettings { share, most };
            let voxel = &game.api.voxel;
            let code = unsafe { (voxel.configure_debris)(voxel.context, &settings, null_mut()) };
            assert_eq!(code, ABI_OK);
            game.show(presentation, body.value, true);
            let cells = (0..16).map(|at| NativeVoxelAddress {
                x: 4 + at % 4,
                y: 0,
                z: at / 4,
            });
            game.fill(session, cells.clone());
            game.shoot(session, cells, FLIES, NativeVec3::default());
            game.chip(body.value, &[11 - layer], FLIES);
        });
        layer += 1;
        let pieces = throws(&ops).into_iter().flat_map(|throw| &throw.pieces);
        let (halves, whole): (Vec<_>, Vec<_>) = pieces
            .map(|piece| render_presentation::DebrisPiece::unpack(*piece).half)
            .partition(Option::is_some);
        (whole.len(), halves.len())
    };
    assert_eq!(flown(&mut game, 1.0, 1_000), (20, 0));
    assert_eq!(flown(&mut game, 0.5, 1_000), (10, 0));
    assert_eq!(flown(&mut game, 4.0, 1_000), (0, 80));
    assert_eq!(flown(&mut game, 0.0, 1_000), (0, 0));
    // The body's take 4 of the first 5, the scene's half of the 6 left.
    assert_eq!(flown(&mut game, 1.0, 10), (7, 0));
}

/// However edits follow each other, there are never more cubes than the game
/// wants, by how long the renderer has each: the oldest go early, and there is
/// room for the next.
#[test]
fn there_are_never_more_than_the_game_wants() {
    let mut game = Game::new();
    let ((session, ..), _) = game.call(|game| game.post(NativeVoxelSurfaceMode::GreedyCubes));
    let set = |game: &Game, most| {
        let settings = NativeVoxelDebrisSettings { share: 1.0, most };
        let voxel = &game.api.voxel;
        let code = unsafe { (voxel.configure_debris)(voxel.context, &settings, null_mut()) };
        assert_eq!(code, ABI_OK);
    };
    // Rows of cells apart from each other, cleared one after the other.
    let row = |at: i64, count: i64| {
        (0..count).map(move |x| NativeVoxelAddress {
            x: 20 + x,
            y: 0,
            z: 4 * at,
        })
    };
    for (most, waits, counts) in [
        (8, 3.0, &[4, 2, 1][..]),
        (8, 0.3, &[4, 2, 1]),
        (40, 0.1, &[12, 1, 9]),
        (1, 1.5, &[3, 1]),
    ] {
        game.debris_of(10.0, |game| set(game, most));
        // Each that there is, and when it goes.
        let mut there = Vec::<((u64, u32), f64, f64)>::new();
        let (mut now, mut without) = (0.0, 0.0);
        for _ in 0..60 {
            let ops = game.debris_of(waits, |game| {
                for (at, count) in (0..).zip(counts) {
                    game.fill(session, row(at, *count));
                }
                for (at, count) in (0..).zip(counts) {
                    game.shoot(session, row(at, *count), FLIES, NativeVec3::default());
                }
            });
            now += waits;
            for op in &ops {
                match op {
                    DebrisProjectionOp::Hurry { throw, pieces } => {
                        for (which, seconds, ends) in &mut there {
                            if which.0 == *throw && pieces.contains(&which.1) {
                                let goes_in = DebrisThrow::goes_in(*seconds as f32);
                                *ends = ends.min(now + f64::from(goes_in));
                            }
                        }
                    }
                    DebrisProjectionOp::Throw(throw) => {
                        there.extend((0..throw.pieces.len() as u32).map(|piece| {
                            let seconds = f64::from(throw.seconds_of(piece));
                            ((throw.throw, piece), seconds, now + seconds)
                        }));
                    }
                    _ => {}
                }
            }
            there.retain(|(.., ends)| *ends > now);
            assert!(there.len() <= most as usize, "{} of {most}", there.len());
            without = if throws(&ops).is_empty() {
                without + waits
            } else {
                0.0
            };
            // One alone stays its time.
            assert!(without < if most == 1 { 4.1 } else { 0.9 }, "{without}");
        }
    }
}

/// Of a transaction what it takes out in the end flies, once and as the edit
/// that holds says.
#[test]
fn only_edits_that_hold_throw_anything() {
    let mut game = Game::new();
    let ((session, ..), _) = game.call(|game| game.post(NativeVoxelSurfaceMode::GreedyCubes));
    let edit = |kind, x| NativeVoxelEdit {
        state: 0,
        kind,
        address: NativeVoxelAddress { x, y: 0, z: 0 },
        material_slot: WOOD,
    };
    let clear = |x| edit(NativeVoxelEditKind::Clear, x);
    let set = |x| edit(NativeVoxelEditKind::Set, x);
    let none = NativeVoxelDebrisHit { share: 0.0, ..HIT };
    let mut flown = |edits: &[NativeVoxelEdit], hits: &[NativeVoxelDebrisHit]| {
        let ops = game.debris_of(0.0, |game| {
            game.fill(session, (0..4).map(|x| set(x).address));
            game.shoot_so(session, edits, FLIES, hits);
        });
        let pieces = throws(&ops).into_iter().flat_map(|throw| &throw.pieces);
        pieces.count()
    };
    assert_eq!(flown(&[clear(0), clear(0)], &[]), 1);
    assert_eq!(flown(&[clear(0), set(0)], &[]), 0);
    let mixed = [
        clear(0),
        clear(1),
        set(1),
        set(2),
        clear(2),
        clear(0),
        clear(3),
    ];
    assert_eq!(flown(&mixed, &[]), 3);
    // The last one's hit counts.
    assert_eq!(flown(&[clear(0), clear(0)], &[none, HIT]), 1);
    assert_eq!(flown(&[clear(0), clear(0)], &[HIT, none]), 0);
}

/// What a brush takes flies as that brush's hit says, however few cells it is
/// over and whatever other brush is nearer.
#[test]
fn a_hit_is_of_all_that_its_brush_takes() {
    let mut game = Game::new();
    let ((body, presentation), _) = game.call(|game| {
        let body = game.beam();
        (body, game.presentation(game.material()))
    });
    let cell = CELL as f32;
    // In cells of the beam, which stands with its low corner at the origin.
    let brush = |x: f32, radius: f32| NativeVoxelBodyBrush {
        center: NativeVec3 {
            x: x * cell,
            y: 0.5 * cell,
            z: 0.5 * cell,
        },
        radius: radius * cell,
        power: 1.0,
        scorch: -1.0,
        ..Default::default()
    };
    let up = |y| NativeVoxelDebrisHit {
        push: NativeVec3 { x: 0.0, y, z: 0.0 },
        ..HIT
    };
    let none = NativeVoxelDebrisHit { share: 0.0, ..HIT };
    let mut flown = |brushes: &[NativeVoxelBodyBrush], hits: &[NativeVoxelDebrisHit]| {
        let ops = game.debris_of(0.0, |game| {
            game.show(presentation, body.value, true);
            game.edit_body(NativeVoxelBodyEditRequest {
                body: NativeVoxelBodyReference { value: body.value },
                brushes: brushes.as_ptr(),
                brushes_len: brushes.len(),
                debris: FLIES,
                debris_hits: hits.as_ptr(),
                debris_hits_len: hits.len(),
                ..Default::default()
            });
        });
        let pieces = throws(&ops).into_iter().flat_map(|throw| &throw.pieces);
        let mut pieces: Vec<_> = pieces
            .map(|piece| render_presentation::DebrisPiece::unpack(*piece))
            .map(|piece| (piece.cell[0], piece.velocity[1] > 25.0))
            .collect();
        pieces.sort_unstable();
        pieces
    };
    // Over the middles of two cells, from the edge between them.
    assert_eq!(flown(&[brush(1.0, 0.75)], &[none]), []);
    assert_eq!(
        flown(&[brush(3.0, 0.75)], &[up(50.0)]),
        [(2, true), (3, true)]
    );
    // The second is nearer the cells about it, and takes one alone.
    let (wide, narrow) = (brush(6.0, 1.6), brush(8.5, 0.4));
    assert_eq!(
        flown(&[wide, narrow], &[up(50.0), HIT])
            .into_iter()
            .filter(|(_, pushed)| !pushed)
            .collect::<Vec<_>>(),
        [(8, false)]
    );
}

/// Of more voxels than are to fly, those that do are of all of them.
#[test]
fn a_budget_is_spent_evenly() {
    let mut game = Game::new();
    let ((session, ..), _) = game.call(|game| game.post(NativeVoxelSurfaceMode::GreedyCubes));
    let floor = |game: &Game| {
        let cells = (0..16).map(|at| NativeVoxelAddress {
            x: at % 4,
            y: 0,
            z: at / 4,
        });
        let few = NativeVoxelDebris { most: 4, ..FLIES };
        game.shoot(session, cells, few, NativeVec3::default());
    };
    let ops = game.debris_of(0.0, floor);
    let throw = throws(&ops)[0];
    assert_eq!(throw.pieces.len(), 4);
    let mut rows: Vec<_> = (throw.pieces.iter())
        .map(|piece| render_presentation::DebrisPiece::unpack(*piece).cell[2])
        .collect();
    rows.sort_unstable();
    rows.dedup();
    assert_eq!(rows, [0, 1, 2, 3]);
}
