//! The shared voxel bodies scene (`voxel-bodies-fixture`) in this renderer's
//! terms, and the one path every drawing method plays a replay through: a
//! method turns body changes into `RenderDiff`s, and the retained world and
//! the renderer take them as they take a product's.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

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
    voxel_material_id, VoxelBodyChoiceReadout, VoxelBodyConditions, VoxelBodyDrawing,
    VoxelBodyDrawings, VoxelBodyEye, VoxelBodyLook, VoxelBodyMeshReadout, VoxelProjectionInstance,
    VoxelRenderProjector,
};
use svc_volume::{VoxelBodies, VoxelBody, VoxelBodyId, VoxelBodyPlan, VoxelBodyPose};
use voxel_bodies_fixture::{
    material::{palette, Material as Entry},
    paint::{sky, PATTERNS},
    replay::{Event, Stage, Staged},
    shots::Edit,
    staging::{Camera, Light, LightKind, Part, BLOOM, CORNER_OCCLUSION, EXPOSURE, PROPS},
    Grid, Pose, VOXEL_SIZE,
};

use super::support::{box_mesh, coloured_mesh, instance, plain_payload, Harness, Resources};

/// Handles of the scene's own nodes, below every namespace a projector
/// allocates in (`StableHandleRegistry`).
const FIRST_LIGHT: u64 = 1;
const FIRST_PROP: u64 = 1000;

/// One way to draw voxel bodies. Changes gather until `publish`, which gives
/// the ops that bring the retained world up to them, so several edits before
/// one refresh all show.
pub trait BodyDrawing {
    fn create(&mut self, body: u32, staged: &Staged);
    /// A body that broke off `parent`, at `offset` of its cells.
    fn split(&mut self, body: u32, staged: &Staged, parent: u32, offset: [u32; 3]) {
        let _ = (parent, offset);
        self.create(body, staged);
    }
    /// The edit to come takes a body's last support.
    fn free(&mut self, _body: u32) {}
    /// That edit is made: the body is loose, and drawn as the pieces are.
    fn freed(&mut self, _body: u32) {}
    /// `edit` as a replay records it; `grid` is the body after it.
    fn edit(&mut self, body: u32, edit: &Edit, grid: &Grid);
    fn place(&mut self, body: u32, pose: &Pose);
    fn destroy(&mut self, body: u32);
    /// The view the bodies are drawn in from now on.
    fn watch(&mut self, _camera: &Camera) {}
    /// What the last `publish` changed of how bodies are drawn.
    fn choice(&self) -> VoxelBodyChoiceReadout {
        VoxelBodyChoiceReadout::default()
    }
    fn publish(&mut self) -> Vec<RenderDiff>;
}

/// Plays events through `drawing` into `harness`, keeping `stage` as the
/// scene they have reached. Returns the vertex and index bytes of the meshes
/// it published.
pub fn play(
    harness: &mut Harness,
    drawing: &mut dyn BodyDrawing,
    stage: &mut Stage,
    events: &[Event],
) -> u64 {
    let mut ops = Vec::new();
    for event in events {
        if let Event::Freed { body } = event {
            drawing.free(*body);
        }
    }
    for event in events {
        stage.apply(event);
        match event {
            Event::Create { body, parent, .. } => {
                let staged = &stage.bodies[body];
                match parent {
                    Some((parent, offset)) => drawing.split(*body, staged, *parent, *offset),
                    None => drawing.create(*body, staged),
                }
            }
            Event::Edit { body, edit, .. } => {
                drawing.edit(*body, edit, &stage.bodies[body].grid);
            }
            Event::Move { body, pose } => drawing.place(*body, pose),
            Event::Destroy { body } => drawing.destroy(*body),
            Event::Freed { body } => drawing.freed(*body),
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
    let bytes = ops.iter().map(mesh_bytes).sum();
    harness.apply(ops);
    bytes
}

fn mesh_bytes(op: &RenderDiff) -> u64 {
    let layout = match op {
        RenderDiff::ReplaceMeshPayload { payload, .. } => &payload.layout,
        RenderDiff::DefineStaticMesh { asset } => &asset.payload.layout,
        _ => return 0,
    };
    let floats: u64 = (layout.attributes.iter())
        .map(|attribute| u64::from(attribute.components))
        .sum();
    4 * (u64::from(layout.vertex_count) * floats + u64::from(layout.index_count))
}

/// Today's drawing: a cube scene a body, meshed by its chunks.
#[derive(Default)]
pub struct ChunkMeshes {
    bodies: BTreeMap<u32, (VoxelCollisionScene, Transform)>,
    projector: VoxelRenderProjector,
}

impl BodyDrawing for ChunkMeshes {
    fn create(&mut self, body: u32, Staged { grid, pose, .. }: &Staged) {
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

/// How long a publish goes on changing drawings, as a service call does.
const CHOICE_TIME: Duration = Duration::from_micros(500);

/// The Engine's ways of drawing a voxel body, through the projector the voxel
/// body service drives. The bodies a replay starts with are drawn one way, and
/// what is loose, a piece that broke off or a body that lost its last support,
/// the same way or another.
pub struct Projected {
    whole: VoxelBodyDrawing,
    pieces: VoxelBodyDrawing,
    bodies: VoxelBodies,
    ids: BTreeMap<u32, VoxelBodyId>,
    drawings: VoxelBodyDrawings,
    eye: Option<VoxelBodyEye>,
    choice: VoxelBodyChoiceReadout,
    pub choice_time: Duration,
    look: VoxelBodyLook,
    ops: Vec<RenderDiff>,
    materials: BTreeMap<String, RenderMaterialDescriptor>,
}

impl Projected {
    /// `region_edge` is the mesh blocks'; `dressed` are the operations of
    /// [`dress`], whose palette the bodies draw with.
    pub fn new(
        whole: VoxelBodyDrawing,
        pieces: VoxelBodyDrawing,
        region_edge: u32,
        dressed: &[RenderDiff],
    ) -> Self {
        let materials: BTreeMap<_, _> = (dressed.iter())
            .filter_map(|op| match op {
                RenderDiff::DefineMaterial { material } => {
                    Some((material.id.clone(), material.clone()))
                }
                _ => None,
            })
            .collect();
        // What light goes through hides nothing beside it.
        let clear = |slot: &u16| {
            let surface = materials[&voxel_material_id(*slot)].voxel_surface.as_ref();
            surface.is_some_and(|it| it.alpha_mode != VoxelSurfaceAlphaModeDescriptor::Opaque)
        };
        let options = SurfaceMeshOptions::default();
        let mut drawn = Self {
            whole,
            pieces,
            bodies: VoxelBodies::default(),
            ids: BTreeMap::new(),
            drawings: VoxelBodyDrawings::new("corridor", region_edge, options),
            eye: None,
            choice: VoxelBodyChoiceReadout::default(),
            choice_time: CHOICE_TIME,
            look: VoxelBodyLook {
                materials: palette()
                    .map(|(id, _)| (u16::from(id), voxel_material_id(u16::from(id))))
                    .collect(),
                see_through: palette().map(|(id, _)| id.into()).filter(clear).collect(),
                corner_occlusion: CORNER_OCCLUSION,
                ..VoxelBodyLook::default()
            },
            ops: Vec::new(),
            materials,
        };
        // As a presentation has them (`VoxelBodyLook::swatch`).
        let ways = match (whole, pieces) {
            (VoxelBodyDrawing::Automatic, _) | (_, VoxelBodyDrawing::Automatic) => {
                BTreeSet::from([VoxelBodyDrawing::Volume, VoxelBodyDrawing::Meshes])
            }
            ways => BTreeSet::from([ways.0, ways.1]),
        };
        for way in ways {
            let swatch = drawn.look.swatch().expect("a palette has materials");
            let id = drawn.bodies.insert(swatch);
            drawn.draw(id, way, None);
            drawn.ops.extend(drawn.drawings.set_visible(id, false));
        }
        drawn
    }

    fn draw(&mut self, id: VoxelBodyId, way: VoxelBodyDrawing, in_place_of: Option<InPlaceOf>) {
        let (body, look) = (self.bodies.get(id).expect("a body"), self.look.clone());
        let materials = &self.materials;
        let shown = (self.drawings).show(id, body, look, way, in_place_of, |id| {
            is_by_volumes(materials.get(id))
        });
        self.ops.extend(shown);
    }

    fn show(
        &mut self,
        body: u32,
        staged: &Staged,
        way: VoxelBodyDrawing,
        in_place_of: Option<InPlaceOf>,
    ) {
        let grid = &staged.grid;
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
        let mut made = VoxelBody::new(dims, VOXEL_SIZE, &values).expect("a value for every cell");
        if staged.fixed {
            // Until the replay says it is free, whichever cells it loses.
            let all: Vec<_> = made.solid().iter().collect();
            made = made.with_support(all);
        }
        let id = self.bodies.insert(made.with_pose(body_pose(&staged.pose)));
        self.ids.insert(body, id);
        self.draw(id, way, in_place_of);
    }
}

impl BodyDrawing for Projected {
    fn create(&mut self, body: u32, staged: &Staged) {
        self.show(body, staged, self.whole, None);
    }

    fn split(&mut self, body: u32, staged: &Staged, parent: u32, offset: [u32; 3]) {
        // A replay records the piece beside its parent's edit, not in it, so
        // what the drawings say of a piece in an edit is said here.
        let node = self.drawings.handle(self.ids[&parent]);
        let of = node.map(|node| InPlaceOf::Node {
            node,
            offset: offset.map(|cells| cells as f32 * VOXEL_SIZE as f32),
        });
        self.show(body, staged, self.pieces, of);
    }

    fn free(&mut self, body: u32) {
        if let Some(body) = self.bodies.get_mut(self.ids[&body]) {
            *body = body.clone().with_support([]);
        }
    }

    fn freed(&mut self, body: u32) {
        if self.whole != self.pieces {
            self.draw(self.ids[&body], self.pieces, Some(InPlaceOf::Scene));
        }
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
            self.ops.extend(self.drawings.edit(&edit, &self.bodies));
        }
    }

    fn place(&mut self, body: u32, pose: &Pose) {
        let (id, pose) = (self.ids[&body], body_pose(pose));
        if let Some(body) = self.bodies.get_mut(id) {
            body.set_pose(pose);
            self.ops.extend(self.drawings.place(id, pose));
        }
    }

    fn destroy(&mut self, body: u32) {
        if let Some(id) = self.ids.remove(&body) {
            self.bodies.remove(id);
            self.ops.extend(self.drawings.release(id));
        }
    }

    fn watch(&mut self, camera: &Camera) {
        let [x, y, z] = camera.eye;
        self.eye = Some(VoxelBodyEye {
            position: WorldPos::new(x, y, z),
            half_height: (0.5 * camera.fov_y_degrees.to_radians()).tan(),
            relief: 0.0,
            orthographic: false,
        });
    }

    fn choice(&self) -> VoxelBodyChoiceReadout {
        self.choice
    }

    fn publish(&mut self) -> Vec<RenderDiff> {
        let materials = &self.materials;
        let material = |id: &str| materials.get(id);
        let (begun, time) = (Instant::now(), self.choice_time);
        let conditions = VoxelBodyConditions {
            scene: self.eye,
            backdrop: None,
            by_volumes: &|id| is_by_volumes(material(id)),
            // A body at rest has no more moves in a replay.
            asleep: &|_| true,
            more: &mut |beyond| begun.elapsed() < time + beyond,
        };
        let mut meshed = VoxelBodyMeshReadout::default();
        self.choice = (self.drawings)
            .choose(
                &self.bodies,
                material,
                conditions,
                &mut self.ops,
                &mut meshed,
            )
            .expect("a body's blocks mesh");
        let drawn = self.drawings.draw(&self.bodies, material);
        self.ops.extend(drawn.expect("a body's blocks mesh").0);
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

/// Whether volumes show a material as meshes do. The scenes' shaders only light
/// what they are handed.
fn is_by_volumes(material: Option<&RenderMaterialDescriptor>) -> bool {
    material.is_none_or(|material| material.volumes_show(|_| true))
}
