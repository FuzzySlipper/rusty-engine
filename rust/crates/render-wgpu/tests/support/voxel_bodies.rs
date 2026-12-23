//! The shared voxel bodies scene (`voxel-bodies-fixture`) in this renderer's
//! terms, and the one path every drawing method plays a replay through: a
//! method turns body changes into `RenderDiff`s, and the retained world and
//! the renderer take them as they take a product's.

use std::collections::{BTreeMap, BTreeSet};

use core_space::{ChunkDims, LocalVoxelCoord, WorldPos};
use core_voxel::VoxelValue;
use engine_spatial::{
    MaterialVoxel, SurfaceMeshOptions, VoxelCollisionScene, VoxelEdit, VoxelEditService,
};
use render_host_contracts::{
    RendererCameraPose, RendererCameraProjection, RendererCompositionCamera,
};
use render_model::*;
use render_projection::{
    voxel_material_id, VoxelBodyLook, VoxelBodyMeshReadout, VoxelBodyMeshes,
    VoxelProjectionInstance, VoxelRenderProjector,
};
use svc_volume::{VoxelBodies, VoxelBody, VoxelBodyId, VoxelBodyPlan, VoxelBodyPose};
use voxel_bodies_fixture::{
    material::{palette, Material as Entry},
    paint::{sky, PATTERNS},
    replay::{Event, Stage},
    shots::Edit,
    staging::{Camera, Light, LightKind, Part, BLOOM, EXPOSURE, PROPS},
    Grid, Pose, VOXEL_SIZE,
};

use super::support::{box_mesh, coloured_mesh, instance, plain_payload, Harness, Resources};

/// How strongly cube corners darken, for every method.
pub const CORNER_OCCLUSION: f32 = 0.6;
/// Handles of the scene's own nodes, below every namespace a projector
/// allocates in (`StableHandleRegistry`).
const FIRST_LIGHT: u64 = 1;
const FIRST_PROP: u64 = 1000;

/// One way to draw voxel bodies. Changes gather until `publish`, which gives
/// the ops that bring the retained world up to them, so several edits before
/// one refresh all show.
pub trait BodyDrawing {
    fn create(&mut self, body: u32, grid: &Grid, pose: &Pose);
    /// A body that broke off `parent`, at `offset` of its cells.
    fn split(&mut self, body: u32, grid: &Grid, pose: &Pose, parent: u32, offset: [u32; 3]) {
        let _ = (parent, offset);
        self.create(body, grid, pose);
    }
    /// `edit` as a replay records it; `grid` is the body after it.
    fn edit(&mut self, body: u32, edit: &Edit, grid: &Grid);
    fn place(&mut self, body: u32, pose: &Pose);
    fn destroy(&mut self, body: u32);
    fn publish(&mut self) -> Vec<RenderDiff>;
}

/// Plays events through `drawing` into `harness`, keeping `stage` as the
/// scene they have reached.
pub fn play(
    harness: &mut Harness,
    drawing: &mut dyn BodyDrawing,
    stage: &mut Stage,
    events: &[Event],
) {
    let mut ops = Vec::new();
    for event in events {
        stage.apply(event);
        match event {
            Event::Create {
                body,
                grid,
                pose,
                parent,
                ..
            } => match parent {
                Some((parent, offset)) => drawing.split(*body, grid, pose, *parent, *offset),
                None => drawing.create(*body, grid, pose),
            },
            Event::Edit { body, edit, .. } => {
                drawing.edit(*body, edit, &stage.bodies[body].grid);
            }
            Event::Move { body, pose } => drawing.place(*body, pose),
            Event::Destroy { body } => drawing.destroy(*body),
            Event::Freed { .. } => {}
            Event::MoveProp { name, pose } => {
                let index = PROPS.iter().position(|prop| prop.name == name);
                ops.push(RenderDiff::Update {
                    handle: prop_handle(index.expect("a prop of the scene")),
                    transform: Some(transform_of(pose)),
                    material: None,
                    visible: None,
                    metadata: None,
                });
            }
        }
    }
    ops.extend(drawing.publish());
    harness.apply(ops);
}

/// Today's drawing: a cube scene a body, meshed by its chunks.
#[derive(Default)]
pub struct ChunkMeshes {
    bodies: BTreeMap<u32, (VoxelCollisionScene, Transform)>,
    projector: VoxelRenderProjector,
}

impl BodyDrawing for ChunkMeshes {
    fn create(&mut self, body: u32, grid: &Grid, pose: &Pose) {
        let options = SurfaceMeshOptions {
            vertex_occlusion: CORNER_OCCLUSION,
            ..SurfaceMeshOptions::default()
        };
        let solids = (0..grid.cells.len())
            .filter(|&index| grid.cells[index] != 0)
            .map(|index| MaterialVoxel {
                address: grid.cell(index).map(i64::from),
                material_slot: u16::from(grid.cells[index]),
                state: 0,
            });
        let scene = VoxelCollisionScene::from_material_voxels_with_mesh_options(
            VOXEL_SIZE, 32, solids, options,
        )
        .expect("a body's cells make a scene");
        self.bodies.insert(body, (scene, transform_of(pose)));
    }

    fn edit(&mut self, body: u32, edit: &Edit, grid: &Grid) {
        let address = |index: u32| grid.cell(index as usize).map(i64::from);
        let cleared = edit.removed.iter().map(|&index| VoxelEdit::Clear {
            address: address(index),
        });
        let painted = edit
            .painted
            .iter()
            .map(|&(index, material)| VoxelEdit::Set {
                address: address(index),
                material_slot: u16::from(material),
            });
        let edits: Vec<_> = cleared.chain(painted).collect();
        let (scene, _) = self.bodies.get_mut(&body).expect("a drawn body");
        VoxelEditService::apply(scene, &edits).expect("a recorded edit applies");
    }

    fn place(&mut self, body: u32, pose: &Pose) {
        self.bodies.get_mut(&body).expect("a drawn body").1 = transform_of(pose);
    }

    fn destroy(&mut self, body: u32) {
        self.bodies.remove(&body);
    }

    fn publish(&mut self) -> Vec<RenderDiff> {
        let instances: Vec<_> = self
            .bodies
            .iter()
            .map(|(body, (scene, transform))| VoxelProjectionInstance {
                instance_id: format!("body-{body}"),
                asset_id: format!("body-{body}"),
                transform: *transform,
                scene,
            })
            .collect();
        // `dress` defined the palette, so the projector defines none.
        let result = self.projector.project(&instances, &BTreeMap::new());
        result.frame.ops
    }
}

/// A volume a body, drawn from its cells (`render-shaders` `rusty::volume`).
/// Palette entry `n` is material `n` on every face.
#[derive(Default)]
pub struct Volumes {
    ops: Vec<RenderDiff>,
}

/// Volume nodes, above the scene's own.
const FIRST_VOLUME: u64 = 10_000;

impl Volumes {
    fn volume(body: u32) -> String {
        format!("body-{body}")
    }

    fn handle(body: u32) -> RenderHandle {
        RenderHandle::new(FIRST_VOLUME + u64::from(body))
    }
}

/// The box around a grid's solid cells.
fn occupied(grid: &Grid) -> Option<VolumeBox> {
    let mut held: Option<VolumeBox> = None;
    for index in (0..grid.cells.len()).filter(|&index| grid.cells[index] != 0) {
        around(&mut held, grid.cell(index));
    }
    held
}

fn around(held: &mut Option<VolumeBox>, cell: [u32; 3]) {
    let held = held.get_or_insert(VolumeBox {
        min: cell,
        max: cell,
    });
    for axis in 0..3 {
        held.min[axis] = held.min[axis].min(cell[axis]);
        held.max[axis] = held.max[axis].max(cell[axis] + 1);
    }
}

impl BodyDrawing for Volumes {
    fn create(&mut self, body: u32, grid: &Grid, pose: &Pose) {
        let last = palette().map(|(id, _)| id).max().unwrap_or(0);
        self.ops.push(RenderDiff::DefineVoxelVolume {
            volume: VoxelVolume {
                id: Self::volume(body),
                cell_size: VOXEL_SIZE as f32,
                texture_origin: [0; 3],
                corner_occlusion: CORNER_OCCLUSION,
                materials: (0..=last)
                    .map(|id| voxel_material_id(u16::from(id)))
                    .collect(),
                palette: (0..=u16::from(last))
                    .map(|id| VolumePaletteEntry {
                        faces: [id; 6],
                        turns: 0,
                    })
                    .collect(),
                occupied: occupied(grid),
                cells: VolumeCells::from_fn(grid.dims, |cell| u16::from(grid.get(cell))),
            },
        });
        self.ops.push(RenderDiff::CreateVoxelVolumeInstance {
            handle: Self::handle(body),
            parent: None,
            instance: VoxelVolumeInstanceDescriptor {
                volume: Self::volume(body),
                transform: transform_of(pose),
                visible: true,
                layer: RenderLayer::Scene,
                shadow_casting: ShadowCasting::Cast,
                metadata: RenderMetadata::default(),
                split_from: None,
            },
        });
    }

    fn split(&mut self, body: u32, grid: &Grid, pose: &Pose, parent: u32, offset: [u32; 3]) {
        self.create(body, grid, pose);
        if let Some(RenderDiff::CreateVoxelVolumeInstance { instance, .. }) = self.ops.last_mut() {
            instance.split_from = Some(VolumeSplit {
                node: Self::handle(parent),
                offset: offset.map(|cells| cells as f32 * VOXEL_SIZE as f32),
            });
        }
    }

    fn edit(&mut self, body: u32, edit: &Edit, grid: &Grid) {
        // The changed cells of each tile, as one box of bricks.
        let mut changed: BTreeMap<[u32; 3], Option<VolumeBox>> = BTreeMap::new();
        for &index in edit
            .removed
            .iter()
            .chain(edit.painted.iter().map(|(index, _)| index))
        {
            let cell = grid.cell(index as usize);
            let tile = cell.map(|at| at / VOLUME_TILE_CELLS);
            around(changed.entry(tile).or_default(), cell);
        }
        let patches = changed
            .into_values()
            .flatten()
            .map(|cells| {
                let region = cells.bricks(grid.dims);
                let mut entries = Vec::with_capacity(region.cells());
                for z in region.min[2]..region.max[2] {
                    for y in region.min[1]..region.max[1] {
                        for x in region.min[0]..region.max[0] {
                            entries.push(u16::from(grid.get([x, y, z])));
                        }
                    }
                }
                VolumePatch {
                    region,
                    cells: entries,
                }
            })
            .collect();
        self.ops.push(RenderDiff::UpdateVoxelVolume {
            volume: Self::volume(body),
            edit: VolumeEdit {
                occupied: occupied(grid),
                patches,
                palette: Vec::new(),
                materials: Vec::new(),
            },
        });
    }

    fn place(&mut self, body: u32, pose: &Pose) {
        self.ops.push(RenderDiff::Update {
            handle: Self::handle(body),
            transform: Some(transform_of(pose)),
            material: None,
            visible: None,
            metadata: None,
        });
    }

    fn destroy(&mut self, body: u32) {
        self.ops.push(RenderDiff::Destroy {
            handle: Self::handle(body),
        });
        self.ops.push(RenderDiff::ReleaseVoxelVolume {
            volume: Self::volume(body),
        });
    }

    fn publish(&mut self) -> Vec<RenderDiff> {
        std::mem::take(&mut self.ops)
    }
}

/// Bodies as cube meshes on a moving root, an edit sending the blocks it
/// touches.
pub struct RegionMeshes {
    bodies: VoxelBodies,
    ids: BTreeMap<u32, VoxelBodyId>,
    meshes: VoxelBodyMeshes,
    look: VoxelBodyLook,
    ops: Vec<RenderDiff>,
    materials: BTreeMap<String, RenderMaterialDescriptor>,
    /// What the last `publish` did.
    pub readout: VoxelBodyMeshReadout,
}

impl RegionMeshes {
    /// `dressed` are the operations of [`dress`], whose palette the bodies draw
    /// with.
    pub fn new(region_edge: u32, dressed: &[RenderDiff]) -> Self {
        let materials = dressed.iter().filter_map(|op| match op {
            RenderDiff::DefineMaterial { material } => {
                Some((material.id.clone(), material.clone()))
            }
            _ => None,
        });
        let options = SurfaceMeshOptions {
            vertex_occlusion: CORNER_OCCLUSION,
            ..SurfaceMeshOptions::default()
        };
        Self {
            bodies: VoxelBodies::default(),
            ids: BTreeMap::new(),
            meshes: VoxelBodyMeshes::new(region_edge, options),
            ops: Vec::new(),
            look: VoxelBodyLook {
                materials: palette()
                    .map(|(id, _)| (u16::from(id), voxel_material_id(u16::from(id))))
                    .collect(),
                ..VoxelBodyLook::default()
            },
            materials: materials.collect(),
            readout: VoxelBodyMeshReadout::default(),
        }
    }
}

impl BodyDrawing for RegionMeshes {
    fn create(&mut self, body: u32, grid: &Grid, pose: &Pose) {
        let [x, y, z] = grid.dims;
        let dims = ChunkDims::new(x, y, z).expect("a body has cells");
        let values: Vec<_> = grid
            .cells
            .iter()
            .map(|&material| match material {
                0 => VoxelValue::EMPTY,
                _ => VoxelValue::solid_raw(u16::from(material)),
            })
            .collect();
        let made = VoxelBody::new(dims, VOXEL_SIZE, &values).expect("a value for every cell");
        let id = self.bodies.insert(made.with_pose(body_pose(pose)));
        self.ids.insert(body, id);
        let made = self.bodies.get(id).expect("the body just made");
        self.ops
            .extend(self.meshes.show(id, made, self.look.clone(), None));
    }

    fn edit(&mut self, body: u32, edit: &Edit, grid: &Grid) {
        let cell = |index: u32| {
            let [x, y, z] = grid.cell(index as usize);
            LocalVoxelCoord::new(x, y, z)
        };
        let paint = |&(index, material): &(u32, u8)| {
            (cell(index), VoxelValue::solid_raw(u16::from(material)))
        };
        let plan = VoxelBodyPlan {
            destroyed: edit.removed.iter().map(|&index| cell(index)).collect(),
            repainted: edit.painted.iter().map(paint).collect(),
            ..VoxelBodyPlan::default()
        };
        if let Some(edit) = self.bodies.commit(self.ids[&body], &plan) {
            self.ops.extend(self.meshes.edit(&edit, &self.bodies));
        }
    }

    fn place(&mut self, body: u32, pose: &Pose) {
        let (id, pose) = (self.ids[&body], body_pose(pose));
        if let Some(body) = self.bodies.get_mut(id) {
            body.set_pose(pose);
            self.ops.extend(self.meshes.place(id, pose));
        }
    }

    fn destroy(&mut self, body: u32) {
        if let Some(id) = self.ids.remove(&body) {
            self.bodies.remove(id);
            self.ops.extend(self.meshes.release(id));
        }
    }

    fn publish(&mut self) -> Vec<RenderDiff> {
        let drawn = self
            .meshes
            .draw(&self.bodies, |id| self.materials.get(id))
            .expect("a body's blocks mesh");
        self.readout = drawn.1;
        self.ops.extend(drawn.0);
        std::mem::take(&mut self.ops)
    }
}

fn body_pose(pose: &Pose) -> VoxelBodyPose {
    let [x, y, z] = pose.translation;
    VoxelBodyPose {
        translation: WorldPos::new(x, y, z),
        rotation: pose.rotation,
    }
}

/// The scene's palette, lights, props and environment: everything but the
/// voxel bodies, the same for every drawing method.
pub fn dress(resources: &mut Resources, lights: &[Light], props: bool) -> Vec<RenderDiff> {
    let mut ops = palette_ops(resources);
    ops.extend(
        lights
            .iter()
            .zip(FIRST_LIGHT..)
            .map(|(light, handle)| RenderDiff::CreateLight {
                handle: RenderHandle::new(handle),
                parent: None,
                light: light_of(light),
            }),
    );
    if props {
        for (index, prop) in PROPS.iter().enumerate() {
            for mut op in coloured_mesh(prop.name, prop_mesh(prop.parts), [1.0; 4]) {
                if let RenderDiff::DefineMaterial { material } = &mut op {
                    material.roughness = prop.roughness;
                }
                ops.push(op);
            }
            ops.push(instance(
                prop_handle(index).raw(),
                None,
                &format!("mesh/{}", prop.name),
                transform_of(&Pose::at(prop.position)),
            ));
        }
    }
    let panorama = sky();
    let texture = resources.filtered_texture(
        "texture/voxel-bodies/sky",
        [panorama.width, panorama.height],
        &panorama.rgba,
        TextureFilter::Linear,
        TextureWrap::Repeat,
    );
    let background = SkyBackgroundDescriptor {
        texture: texture.id.clone(),
        blend: None,
    };
    ops.push(RenderDiff::DefineTexture { texture });
    ops.extend(
        [
            EnvironmentOp::SetSkyBackground {
                background: Some(background),
            },
            EnvironmentOp::SetToneMapping {
                tone_mapping: ToneMappingDescriptor {
                    operator: ToneMappingOperator::AcesFilmic,
                    exposure: EXPOSURE,
                },
            },
            EnvironmentOp::SetBloom {
                bloom: Some(BloomDescriptor {
                    threshold: BLOOM[0],
                    intensity: BLOOM[1],
                }),
            },
        ]
        .map(RenderDiff::Environment),
    );
    ops
}

/// The renderer settings every method is compared with.
pub fn settings() -> RendererSettingsDescriptor {
    RendererSettingsDescriptor {
        shadows: true,
        ..RendererSettingsDescriptor::DEFAULT
    }
}

/// The palette's textures and its materials, each under the id a voxel
/// chunk's group names (`voxel_material_id` of the cell byte).
fn palette_ops(resources: &mut Resources) -> Vec<RenderDiff> {
    let used: BTreeSet<_> = palette().map(|(_, entry)| entry.pattern).collect();
    let mut textures = BTreeMap::new();
    let mut ops = Vec::new();
    for pattern in PATTERNS
        .into_iter()
        .filter(|pattern| used.contains(pattern))
    {
        let picture = pattern.paint();
        let texture = resources.filtered_texture(
            &format!("texture/voxel-bodies/{}", pattern.name()),
            [picture.width, picture.height],
            &picture.rgba,
            TextureFilter::Linear,
            TextureWrap::Repeat,
        );
        textures.insert(pattern, texture.clone());
        ops.push(RenderDiff::DefineTexture { texture });
    }
    ops.extend(palette().map(|(id, entry)| RenderDiff::DefineMaterial {
        material: material_of(id, entry, &textures[&entry.pattern]),
    }));
    ops
}

fn material_of(id: u8, entry: &Entry, texture: &TextureDescriptor) -> RenderMaterialDescriptor {
    // Emission as a colour within 1 and the intensity that scales it back.
    let intensity = entry.emission.into_iter().fold(0.0, f32::max);
    let emission_color = if intensity > 0.0 {
        entry.emission.map(|channel| channel / intensity)
    } else {
        [0.0; 3]
    };
    RenderMaterialDescriptor {
        texture: Some(texture.id.clone()),
        roughness: entry.roughness,
        metalness: entry.metalness,
        emission_color,
        emission_intensity: intensity,
        voxel_surface: Some(VoxelSurfaceDescriptor {
            schema_version: 1,
            filter: TextureFilter::Linear,
            wrap: TextureWrap::Repeat,
            alpha_mode: VoxelSurfaceAlphaModeDescriptor::Opaque,
            mapping: VoxelSurfaceMappingDescriptor::Repeat {
                texture: texture.id.clone(),
                texture_version: texture.version,
                texture_identity: texture.identity.clone().expect("admitted"),
                tile_scale_cells: entry.pattern.cells().map(|edge| edge as f32),
                // A side face's tile runs down from its top edge.
                tile_origin_cells: [0.0, -(entry.pattern.top() as f32)],
            },
        }),
        ..RenderMaterialDescriptor::plain(voxel_material_id(u16::from(id)))
    }
}

fn light_of(light: &Light) -> LightDescriptor {
    let (color, intensity, enabled) = (light.color, light.intensity, true);
    let shadow_intent = if light.shadow {
        LightShadowIntent::Requested
    } else {
        LightShadowIntent::Disabled
    };
    let shadow = LightShadowSettings {
        resolution: 1024,
        ..LightShadowSettings::default()
    };
    let single = |v: [f64; 3]| v.map(|part| part as f32);
    match light.kind {
        LightKind::Hemisphere { ground } => LightDescriptor::Hemisphere {
            color,
            ground_color: ground,
            intensity,
            enabled,
        },
        LightKind::Directional { direction, range } => LightDescriptor::Directional {
            color,
            intensity,
            enabled,
            direction: single(direction),
            range: Some(range as f32),
            shadow_intent,
            shadow: LightShadowSettings {
                resolution: 2048,
                ..shadow
            },
        },
        LightKind::Point { position, range } => LightDescriptor::Point {
            color,
            intensity,
            enabled,
            position: single(position),
            range: Some(range as f32),
            decay: 2.0,
            shadow_intent,
            shadow,
        },
        LightKind::Spot {
            position,
            direction,
            range,
            outer_angle_radians,
            penumbra,
        } => LightDescriptor::Spot {
            color,
            intensity,
            enabled,
            position: single(position),
            direction: single(direction),
            range: Some(range as f32),
            decay: 2.0,
            outer_angle_radians: outer_angle_radians as f32,
            penumbra,
            shadow_intent,
            shadow,
        },
    }
}

/// A fixture camera as the renderer takes it.
pub fn camera_of(camera: &Camera) -> RendererCompositionCamera {
    RendererCompositionCamera {
        id: camera.name.to_owned(),
        pose: RendererCameraPose {
            position: camera.eye,
            pitch_degrees: camera.pitch_degrees(),
            yaw_degrees: camera.yaw_degrees(),
        },
        basis: None,
        projection: RendererCameraProjection::Perspective {
            fov_y_degrees: camera.fov_y_degrees,
            near: 0.05,
            far: 100.0,
        },
        motion: None,
        viewmodel_fov_y_degrees: 0.0,
    }
}

pub fn transform_of(pose: &Pose) -> Transform {
    Transform {
        translation: pose.translation.map(|part| part as f32),
        rotation: pose.rotation.map(|part| part as f32),
        scale: [1.0; 3],
    }
}

/// A prop's boxes as one mesh, each in its own colour.
fn prop_mesh(parts: &[Part]) -> MeshPayloadDescriptor {
    let (mut positions, mut normals, mut colors, mut indices) = (vec![], vec![], vec![], vec![]);
    for part in parts {
        let edge = |side: f64| {
            std::array::from_fn(|axis| (part.centre[axis] + side * part.half_extents[axis]) as f32)
        };
        let MeshPayloadSource::Inline {
            positions: corners,
            normals: faces,
            indices: triangles,
            ..
        } = box_mesh(edge(-1.0), edge(1.0), |_| 0).source
        else {
            unreachable!()
        };
        let base = (positions.len() / 3) as u32;
        indices.extend(triangles.iter().map(|index| index + base));
        let [r, g, b] = part.color;
        colors.extend([r, g, b, 1.0].repeat(corners.len() / 3));
        positions.extend_from_slice(&corners);
        normals.extend_from_slice(&faces);
    }
    let mut payload = plain_payload(positions, normals, indices);
    if let MeshPayloadSource::Inline { colors: tints, .. } = &mut payload.source {
        *tints = Some(colors.into());
    }
    payload.layout.attributes.push(MeshAttribute {
        name: MeshAttributeName::Color,
        components: 4,
        kind: MeshAttributeKind::F32,
    });
    payload
}

fn prop_handle(index: usize) -> RenderHandle {
    RenderHandle::new(FIRST_PROP + index as u64)
}
