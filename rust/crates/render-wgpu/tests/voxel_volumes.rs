//! Voxel volumes (`volumes.rs`): bodies drawn by walking their cells, against
//! the same cells drawn as cube meshes, and their edits against the volume
//! defined as they left it.

mod support;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use core_space::{ChunkDims, LocalVoxelCoord, WorldPos};
use core_voxel::{VoxelState, VoxelValue};
use engine_spatial::{
    MaterialVoxel, SurfaceMeshOptions, VoxelBodies, VoxelBody, VoxelBodyId, VoxelBodyPlan,
    VoxelBodyPose, VoxelCollisionScene,
};
use glam::{Quat, Vec3};
use render_host_contracts::RendererCompositionCamera;
use render_model::*;
use render_projection::{
    voxel_material_id, VoxelBodyConditions, VoxelBodyDrawing, VoxelBodyDrawings, VoxelBodyEye,
    VoxelBodyLook, VoxelBodyMeshReadout, VoxelProjectionInstance, VoxelRenderProjector,
};
use render_wgpu::{Gpu, OffscreenTarget, RendererOptions};
use support::*;
use svc_mesh::{CubeRelief, Reliefs};

const CELL: f64 = 0.125;
const MARKED: u16 = 1;
const PLAIN: u16 = 2;
const GLOWING: u16 = 3;
/// Glass, a grate (a map with holes), a grate that shows from both sides, and
/// stone that does not hide what is beside it all the same.
const GLASS: u16 = 10;
const GRATE: u16 = 11;
const MESHWORK: u16 = 12;
const FROSTED: u16 = 13;
const SEEN_THROUGH: [u16; 4] = [GLASS, GRATE, MESHWORK, FROSTED];

/// A look whose cells of the slots above do not hide those beside them.
fn look() -> VoxelBodyLook {
    VoxelBodyLook {
        see_through: SEEN_THROUGH.into(),
        ..VoxelBodyLook::default()
    }
}

/// A cell's material and its quarter turns; none for an empty one.
type Cell = Option<(u16, u16)>;

struct Cells {
    dims: [u32; 3],
    cells: Vec<Cell>,
}

impl Cells {
    fn new(dims: [u32; 3], cell: impl Fn([u32; 3]) -> Cell) -> Self {
        let mut cells = Vec::new();
        for z in 0..dims[2] {
            for y in 0..dims[1] {
                for x in 0..dims[0] {
                    cells.push(cell([x, y, z]));
                }
            }
        }
        Self { dims, cells }
    }

    fn body(&self) -> VoxelBody {
        let [x, y, z] = self.dims;
        let values: Vec<_> = self
            .cells
            .iter()
            .map(|cell| match cell {
                Some((slot, state)) => VoxelValue::solid_raw(*slot)
                    .with_state(VoxelState::from_raw(*state).expect("a state")),
                None => VoxelValue::EMPTY,
            })
            .collect();
        VoxelBody::new(ChunkDims::new(x, y, z).expect("a grid"), CELL, &values).expect("a body")
    }
}

/// The body as a scene of cubes at the same addresses.
fn cubes(body: &VoxelBody) -> VoxelCollisionScene {
    let solids = body.cells().iter().filter_map(|(cell, value)| {
        Some(MaterialVoxel {
            address: cell.to_array().map(i64::from),
            material_slot: value.material()?.raw(),
            state: value.state().raw(),
        })
    });
    VoxelCollisionScene::from_material_voxels_with_mesh_options(
        CELL,
        32,
        solids,
        SurfaceMeshOptions {
            non_occluding: SEEN_THROUGH.into(),
            ..SurfaceMeshOptions::default()
        },
    )
    .expect("a scene of cubes")
}

/// A tile no quarter turn or mirror maps to itself.
fn marked_tile() -> Vec<u8> {
    let size = 32;
    (0..size)
        .flat_map(|y| (0..size).map(move |x| (x, y)))
        .flat_map(|(x, y)| match (x < size / 2, y < size / 2) {
            _ if x < 3 => [255, 240, 80, 255],
            (true, true) => [200, 40, 40, 255],
            (false, true) => [40, 170, 60, 255],
            (true, false) => [40, 70, 200, 255],
            (false, false) => [170, 170, 180, 255],
        })
        .collect()
}

fn marked_texture(harness: &mut Harness) -> TextureDescriptor {
    harness.resources.filtered_texture(
        "texture/marked",
        [32, 32],
        &marked_tile(),
        TextureFilter::Linear,
        TextureWrap::Repeat,
    )
}

/// The marked material, its texture over two by three cells.
fn marked(texture: &TextureDescriptor) -> RenderMaterialDescriptor {
    let mut marked = material("voxel-material/1", [1.0; 4], Some(texture.id.as_str()));
    marked.roughness = 0.6;
    marked.voxel_surface = Some(VoxelSurfaceDescriptor {
        schema_version: 1,
        filter: TextureFilter::Linear,
        wrap: TextureWrap::Repeat,
        alpha_mode: VoxelSurfaceAlphaModeDescriptor::Opaque,
        mapping: VoxelSurfaceMappingDescriptor::Repeat {
            texture: texture.id.clone(),
            texture_version: texture.version,
            texture_identity: texture.identity.clone().expect("admitted"),
            tile_scale_cells: [2.0, 3.0],
            tile_origin_cells: [1.0, 0.0],
        },
    });
    marked
}

/// The materials, a floor to be shadowed and a tilted sun.
fn stage(harness: &mut Harness) {
    let texture = marked_texture(harness);
    let marked = marked(&texture);
    let plain = material("voxel-material/2", [0.8, 0.5, 0.3, 1.0], None);
    let mut glowing = material("voxel-material/3", [0.1, 0.1, 0.1, 1.0], None);
    glowing.emission_color = [0.2, 0.8, 1.0];
    glowing.emission_intensity = 0.8;
    let mut sun = directional(SUN, true);
    if let RenderDiff::CreateLight { handle, .. } = &mut sun {
        *handle = RenderHandle::new(1);
    }
    harness.apply(vec![
        RenderDiff::DefineTexture { texture },
        RenderDiff::DefineMaterial { material: marked },
        RenderDiff::DefineMaterial { material: plain },
        RenderDiff::DefineMaterial { material: glowing },
        RenderDiff::DefineMaterial {
            material: material("material/floor", [0.6, 0.6, 0.6, 1.0], None),
        },
        static_mesh(
            "static-mesh/floor",
            box_mesh([-8.0, -1.2, -8.0], [8.0, FLOOR, 8.0], |_| 0),
            "material/floor",
        ),
        instance(
            2,
            None,
            "static-mesh/floor",
            transform([0.0; 3], 0.0, [1.0; 3]),
        ),
        sun,
        RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
            color: [0.1, 0.2, 0.5, 1.0],
        }),
    ]);
}

const SUN: [f32; 3] = [-0.4, -1.0, -0.3];
const LAMP: [f32; 3] = [0.4, 0.5, 0.4];
/// The top of the floor.
const FLOOR: f32 = -1.0;

/// A stage without multisampling: a volume's edges are smoothed only where
/// its box's are.
fn staged(shadows: bool) -> Harness {
    let settings = RendererSettingsDescriptor {
        shadows,
        ..RendererSettingsDescriptor::DEFAULT
    };
    let mut harness = Harness::new(options(settings));
    harness.target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, 1);
    stage(&mut harness);
    harness
}

fn options(settings: RendererSettingsDescriptor) -> RendererOptions {
    RendererOptions {
        default_world_lights: false,
        settings,
        ..RendererOptions::default()
    }
}

/// [`staged`] on `gpu`, which traces rays.
fn traced(gpu: &Gpu, settings: RendererSettingsDescriptor) -> Harness {
    let mut harness = Harness::on(gpu.clone(), options(settings));
    harness.target = OffscreenTarget::new(gpu, WIDTH, HEIGHT, 1);
    stage(&mut harness);
    harness
}

/// The stage with shadows, and a lamp inside the corridor of [`corridor`]
/// before its door.
fn shadowed() -> Harness {
    let mut harness = staged(true);
    harness.apply(vec![lamp()]);
    harness
}

fn lamp() -> RenderDiff {
    RenderDiff::CreateLight {
        handle: RenderHandle::new(3),
        parent: None,
        light: LightDescriptor::Point {
            color: [1.0, 0.8, 0.5],
            intensity: 6.0,
            enabled: true,
            position: LAMP,
            range: Some(9.0),
            decay: 2.0,
            shadow_intent: LightShadowIntent::Requested,
            shadow: Default::default(),
        },
    }
}

fn tilted() -> VoxelBodyPose {
    // 25° about (1, 2, 0.5).
    let axis = [1.0f64, 2.0, 0.5];
    let length = axis.iter().map(|part| part * part).sum::<f64>().sqrt();
    let (sin, cos) = 12.5f64.to_radians().sin_cos();
    let [x, y, z] = axis.map(|part| part / length * sin);
    VoxelBodyPose {
        translation: WorldPos::new(-1.1, -0.9, -1.3),
        rotation: [x, y, z, cos],
    }
}

fn transform_of(pose: VoxelBodyPose) -> Transform {
    let at = pose.translation;
    Transform {
        translation: [at.x as f32, at.y as f32, at.z as f32],
        rotation: pose.rotation.map(|part| part as f32),
        ..Transform::IDENTITY
    }
}

/// `body` drawn from each camera as cube meshes.
fn drawn_as_cubes(body: &VoxelBody, cameras: &[RendererCompositionCamera]) -> Vec<Vec<u8>> {
    cubes_on(staged(false), body, cameras)
}

fn cubes_on(
    mut harness: Harness,
    body: &VoxelBody,
    cameras: &[RendererCompositionCamera],
) -> Vec<Vec<u8>> {
    let scene = cubes(body);
    let mut projector = VoxelRenderProjector::default();
    let instances = [VoxelProjectionInstance {
        instance_id: "body".to_owned(),
        asset_id: "body".to_owned(),
        transform: transform_of(body.pose()),
        scene: &scene,
    }];
    let result = projector.project(&instances, &BTreeMap::new());
    harness.apply(result.frame.ops);
    cameras
        .iter()
        .map(|camera| harness.render(camera).1)
        .collect()
}

struct Shown {
    harness: Harness,
    bodies: VoxelBodies,
    projector: VoxelBodyDrawings,
    id: VoxelBodyId,
}

impl Shown {
    fn new(body: VoxelBody) -> Self {
        Self::on(staged(false), body)
    }

    fn on(mut harness: Harness, body: VoxelBody) -> Self {
        let mut bodies = VoxelBodies::default();
        let mut projector = VoxelBodyDrawings::new("body", 16, SurfaceMeshOptions::default());
        let id = bodies.insert(body);
        let shown = bodies.get(id).expect("inserted");
        harness.apply(projector.show(id, shown, look(), VoxelBodyDrawing::Volume, None, |_| true));
        Self {
            harness,
            bodies,
            projector,
            id,
        }
    }

    fn commit(&mut self, plan: VoxelBodyPlan) {
        let edit = self.bodies.commit(self.id, &plan).expect("an edit");
        let ops = self.projector.edit(&edit, &self.bodies);
        self.harness.apply(ops);
    }

    fn body(&self) -> &VoxelBody {
        self.bodies.get(self.id).expect("the body")
    }
}

/// A corridor along z with a door in its cross wall, one cell thick
/// throughout, its marked cells turned every way, over a grid that ends
/// within a brick.
fn corridor() -> Cells {
    Cells::new([18, 17, 35], |[x, y, z]| {
        let shell = x == 0 || x == 17 || y == 0;
        let wall = z == 20 && !((6..12).contains(&x) && y < 11);
        let turned = ((x + y * 3 + z) % 4) as u16;
        match (shell, wall) {
            (true, _) => Some((MARKED, turned)),
            (_, true) if y == 12 => Some((GLOWING, 0)),
            (_, true) => Some((PLAIN, 0)),
            _ if y == 5 && x == z => Some((PLAIN, 0)),
            _ => None,
        }
    })
}

fn views() -> Vec<RendererCompositionCamera> {
    vec![
        camera([1.2, 1.6, 4.6], 10.0, -14.0),
        camera([4.5, 0.4, 1.0], -80.0, -6.0),
        camera([-3.0, 2.8, -1.8], 100.0, -40.0),
        // Inside, looking through the door both ways, and along the floor.
        camera([0.35, 0.1, 0.0], 170.0, 0.0),
        camera([0.35, 0.3, 2.6], 8.0, -8.0),
        camera([0.2, -0.55, 1.6], -15.0, -3.0),
    ]
}

/// The largest share of pixels two drawings of one shape may differ in: edges
/// a rounding apart, most of them along a picture's own edges where a hardware
/// sampler blends two of its levels in coarser steps than a volume does.
const EDGES: f64 = 0.005;

#[test]
fn a_volume_draws_what_its_cube_mesh_does() {
    let body = corridor().body().with_pose(tilted());
    let views = views();
    let mut shown = Shown::new(body);
    let meshes = drawn_as_cubes(shown.body(), &views);
    for (index, (view, mesh)) in views.iter().zip(&meshes).enumerate() {
        let (_, volume) = shown.harness.render(view);
        keep(&format!("volume-{index}"), &volume);
        keep(&format!("cubes-{index}"), mesh);
        let differing = differing_fraction(mesh, &volume);
        assert!(differing < EDGES, "view {index} differs in {differing}");
    }
}

/// [`look`] with relief on two of the materials: a panel with a cross in it,
/// and studs.
fn carved_look() -> VoxelBodyLook {
    let picture = |cut: fn(usize, usize) -> bool, wear| {
        let cells = (0..64).map(|at| cut(at % 8, at / 8)).collect();
        Arc::new(CubeRelief::new(8, cells, 2, wear).expect("a picture"))
    };
    let cross = picture(|x, y| (3..5).contains(&x) || (3..5).contains(&y), 0.3);
    let studs = picture(|x, y| x % 3 == 1 || y % 3 == 1, 0.0);
    VoxelBodyLook {
        relief: Some(Arc::new(Reliefs::of([(MARKED, cross), (PLAIN, studs)]))),
        materials: [MARKED, PLAIN, GLOWING]
            .map(|slot| (slot, voxel_material_id(slot)))
            .into(),
        ..look()
    }
}

/// `body` with [`carved_look`] beside the viewer, drawn `way`, on `harness`.
fn carved(mut harness: Harness, body: VoxelBody, way: VoxelBodyDrawing) -> Shown {
    let mut bodies = VoxelBodies::default();
    let mut projector = VoxelBodyDrawings::new("body", 16, SurfaceMeshOptions::default());
    let id = bodies.insert(body);
    let eye = VoxelBodyEye {
        position: WorldPos::ORIGIN,
        half_height: 0.7,
        relief: 1000.0,
        orthographic: false,
    };
    projector.see_from(Some(eye), None);
    let shown = bodies.get(id).expect("inserted");
    let mut ops = projector.show(id, shown, carved_look(), way, None, |_| true);
    let snapshot = harness.world.snapshot();
    let defined = snapshot.frame.ops.into_iter().filter_map(|op| match op {
        RenderDiff::DefineMaterial { material } => Some((material.id.clone(), material)),
        _ => None,
    });
    let materials: BTreeMap<_, _> = defined.collect();
    let material = |id: &str| materials.get(id);
    for _ in 0..5_000 {
        let conditions = VoxelBodyConditions {
            scene: Some(eye),
            backdrop: None,
            by_volumes: &|_| true,
            asleep: &|_| true,
            more: &mut |_| true,
        };
        let mut meshed = VoxelBodyMeshReadout::default();
        projector
            .choose(&bodies, material, conditions, &mut ops, &mut meshed)
            .expect("relief");
        if projector.has_relief(id) {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(projector.has_relief(id));
    ops.extend(projector.draw(&bodies, material).expect("meshes").0);
    harness.apply(ops);
    Shown {
        harness,
        bodies,
        projector,
        id,
    }
}

/// Cells cut in halves by relief look the same walked as meshed, with their
/// pictures where they are on whole cells, and so they do after a shot.
#[test]
fn relief_looks_the_same_on_a_volume_as_on_its_meshes() {
    // Walls thick enough for it, which one cube would not be.
    let hall = Cells::new([18, 17, 35], |[x, y, z]| {
        let turned = ((x / 3 + y / 5 + z / 7) % 4) as u16;
        let shell = !(3..=14).contains(&x) || y < 2;
        let wall = (19..22).contains(&z) && !((6..12).contains(&x) && y < 11);
        match (shell, wall) {
            (true, _) => Some((MARKED, turned)),
            (_, true) if y == 12 => Some((GLOWING, 0)),
            (_, true) => Some((PLAIN, 0)),
            _ => None,
        }
    });
    let body = hall.body().with_pose(tilted());
    let stage = |maps: bool| {
        let mut harness = staged(false);
        if maps {
            mapped(&mut harness);
        }
        harness
    };
    for maps in [false, true] {
        let mut plain = Shown::on(stage(maps), body.clone());
        let mut meshes = carved(stage(maps), body.clone(), VoxelBodyDrawing::Meshes);
        let mut volume = carved(stage(maps), body.clone(), VoxelBodyDrawing::Volume);
        let hole = |shown: &Shown| {
            let solid = shown.body().solid();
            let cells = solid.iter().filter(|cell| {
                let [x, y, z] = cell.to_array();
                x > 14 && (4..12).contains(&y) && (6..15).contains(&z)
            });
            VoxelBodyPlan {
                destroyed: cells.collect(),
                ..VoxelBodyPlan::default()
            }
        };
        for shot in [false, true] {
            if shot {
                let plan = hole(&volume);
                volume.commit(plan);
                assert!(volume.projector.has_relief(volume.id));
                meshes = carved(stage(maps), volume.body().clone(), VoxelBodyDrawing::Meshes);
            }
            for (index, view) in views().iter().enumerate() {
                let [plain, mesh, volume] = [&mut plain, &mut meshes, &mut volume]
                    .map(|shown| shown.harness.render(view).1);
                let name = format!("{maps}-{shot}-{index}");
                keep(&format!("carved-plain-{name}"), &plain);
                keep(&format!("carved-meshes-{name}"), &mesh);
                keep(&format!("carved-volume-{name}"), &volume);
                let differing = differing_fraction(&mesh, &volume);
                let shows = differing_fraction(&plain, &volume);
                println!("{name}: {differing}, relief shows in {shows}");
                // Relief has several times the edges of a plain wall.
                assert!(differing < 2.0 * EDGES, "{name} differs in {differing}");
                assert!(shows > 0.03, "{name} shows relief in {shows}");
            }
        }
    }
}

/// Materials whose maps are of sizes that go into no power of two together,
/// each sampled another way.
fn mapped(harness: &mut Harness) {
    let maps = [
        (MARKED, [48, 80], TextureFilter::Linear, TextureWrap::Repeat),
        (
            PLAIN,
            [32, 32],
            TextureFilter::NearestMipmapped,
            TextureWrap::Clamp,
        ),
        (
            GLOWING,
            [100, 24],
            TextureFilter::Linear,
            TextureWrap::Clamp,
        ),
        (LARGE, [220, 130], TextureFilter::Linear, TextureWrap::Clamp),
    ];
    for (slot, [width, height], filter, wrap) in maps {
        let speckled: Vec<u8> = (0..width * height)
            .flat_map(|texel| {
                let (x, y) = (texel % width / 3, texel / width / 3);
                let shade = |by: u32| ((x * 71 + y * 151 + by) * 97 % 13 * 19) as u8;
                [shade(0), shade(5), shade(9), 255]
            })
            .collect();
        let texture = harness.resources.filtered_texture(
            &format!("texture/speckled-{slot}"),
            [width, height],
            &speckled,
            filter,
            wrap,
        );
        let mut speckles = material(
            &format!("voxel-material/{slot}"),
            [1.0; 4],
            Some(texture.id.as_str()),
        );
        speckles.voxel_surface = Some(VoxelSurfaceDescriptor {
            schema_version: 1,
            filter,
            wrap,
            alpha_mode: VoxelSurfaceAlphaModeDescriptor::Opaque,
            mapping: VoxelSurfaceMappingDescriptor::Repeat {
                texture: texture.id.clone(),
                texture_version: texture.version,
                texture_identity: texture.identity.clone().expect("admitted"),
                tile_scale_cells: [3.0, 5.0],
                tile_origin_cells: [0.0, 1.0],
            },
        });
        harness.apply(vec![
            RenderDiff::DefineTexture { texture },
            RenderDiff::DefineMaterial { material: speckles },
        ]);
    }
}

/// A material with a larger map than the others of [`mapped`].
const LARGE: u16 = 4;

#[test]
fn a_map_looks_as_it_does_on_a_mesh_whatever_else_volumes_are_made_of() {
    let body = corridor().body().with_pose(tilted());
    let views = views();
    let stage = || {
        let mut harness = staged(false);
        mapped(&mut harness);
        harness
    };
    let meshes = cubes_on(stage(), &body, &views);
    let mut shown = Shown::on(stage(), body);
    let mut alone = Vec::new();
    for (index, (view, mesh)) in views.iter().zip(&meshes).enumerate() {
        let (_, volume) = shown.harness.render(view);
        keep(&format!("mapped-volume-{index}"), &volume);
        keep(&format!("mapped-cubes-{index}"), mesh);
        let differing = differing_fraction(mesh, &volume);
        println!("{index}: {differing}");
        assert!(differing < EDGES, "view {index} differs in {differing}");
        alone.push(volume);
    }
    // One of a larger map, out of every view.
    let large = Cells::new([4, 4, 4], |_| Some((LARGE, 0)))
        .body()
        .with_pose(VoxelBodyPose {
            translation: WorldPos::new(0.0, -90.0, 0.0),
            rotation: [0.0, 0.0, 0.0, 1.0],
        });
    let id = shown.bodies.insert(large);
    let large = shown.bodies.get(id).expect("inserted");
    let ops = (shown.projector).show(
        id,
        large,
        VoxelBodyLook::default(),
        VoxelBodyDrawing::Volume,
        None,
        |_| true,
    );
    shown.harness.apply(ops);
    for (index, (view, alone)) in views.iter().zip(&alone).enumerate() {
        let (_, beside) = shown.harness.render(view);
        let apart = (alone.iter().zip(&beside))
            .map(|(a, b)| a.abs_diff(*b))
            .max();
        println!("{index}: {apart:?}");
        assert!(apart <= Some(1), "view {index} is {apart:?} apart");
    }
}

/// The marked material with a bumpy, partly polished surface, read by its
/// planes, through stochastic tiles, or both; or the first of layers.
fn read_as(harness: &mut Harness, how: &str) {
    const SIZE: u32 = 32;
    let mut data = |id: &str, texel: fn(u32, u32) -> [u8; 4]| {
        let texels: Vec<u8> = (0..SIZE * SIZE)
            .flat_map(|at| texel(at % SIZE, at / SIZE))
            .collect();
        let mut texture = harness.resources.filtered_texture(
            id,
            [SIZE, SIZE],
            &texels,
            TextureFilter::Linear,
            TextureWrap::Repeat,
        );
        texture.payload.as_mut().expect("a payload").color_space = TextureColorSpace::Linear;
        texture
    };
    let bumps = data("texture/bumps", |x, y| match (x / 8 % 2, y / 8 % 2) {
        (0, 0) => [190, 128, 230, 255],
        (1, 1) => [128, 70, 230, 255],
        _ => [128, 128, 255, 255],
    });
    let polish = data("texture/polish", |x, y| match (x < 16, y < 16) {
        (true, true) => [120, 90, 0, 255],
        (false, false) => [255, 160, 200, 255],
        _ => [255, 255, 0, 255],
    });
    let texture = marked_texture(harness);
    let mut read = marked(&texture);
    read.normal_map = Some(MaterialNormalMapDescriptor {
        texture: bumps.id.clone(),
        scale: 1.0,
    });
    read.occlusion_map = Some(MaterialOcclusionMapDescriptor {
        roughness_metalness: true,
        ..MaterialOcclusionMapDescriptor::occlusion(polish.id.clone())
    });
    if how.contains("planes") {
        read.triplanar = Some(MaterialTriplanarDescriptor { sharpness: 4.0 });
    }
    if how.contains("tiles") {
        read.voxel_surface = None;
        read.texture_transform = Some(MaterialTextureTransformDescriptor {
            scale: [0.21, 0.17],
            offset: [0.1, 0.3],
        });
        read.stochastic_tiling = Some(MaterialStochasticTilingDescriptor { contrast: 4.0 });
    }
    if how.contains("layers") {
        let mut other = marked(&texture).voxel_surface.expect("a voxel surface");
        let VoxelSurfaceMappingDescriptor::Repeat {
            tile_scale_cells, ..
        } = &mut other.mapping
        else {
            unreachable!("it repeats")
        };
        *tile_scale_cells = [1.0, 1.0];
        read.terrain_layers = Some(MaterialTerrainLayersDescriptor {
            layers: vec![MaterialTerrainLayerDescriptor {
                voxel_surface: other,
                normal_map: None,
                color: None,
                roughness: None,
            }],
            contrast: 2.0,
        });
    }
    harness.apply(vec![
        RenderDiff::DefineTexture { texture: bumps },
        RenderDiff::DefineTexture { texture: polish },
        RenderDiff::DefineMaterial { material: read },
    ]);
}

/// Maps read by planes or through stochastic tiles lie on cells that turn
/// every way as they do on the cells' mesh, and of a layered material both
/// show the first layer, there being no weights.
#[test]
fn maps_read_by_planes_tiles_or_layers_look_as_they_do_on_a_mesh() {
    // As in `emission_and_occlusion_maps_follow_the_base_textures_tile`, over
    // three blended patches and three maps.
    const BLENDS: f64 = 0.02;
    let body = corridor().body().with_pose(tilted());
    let views = views();
    let mut drawn: Vec<Vec<Vec<u8>>> = Vec::new();
    for how in ["cells", "layers", "planes", "tiles", "planes-tiles"] {
        let stage = || {
            let mut harness = staged(false);
            read_as(&mut harness, how);
            harness
        };
        let meshes = cubes_on(stage(), &body, &views);
        let mut shown = Shown::on(stage(), body.clone());
        let mut volumes = Vec::new();
        for (index, (view, mesh)) in views.iter().zip(&meshes).enumerate() {
            let (_, volume) = shown.harness.render(view);
            keep(&format!("read-{how}-volume-{index}"), &volume);
            keep(&format!("read-{how}-cubes-{index}"), mesh);
            let differing = differing_fraction(mesh, &volume);
            println!("{how} {index}: {differing}");
            assert!(
                differing < BLENDS,
                "{how}, view {index} differs in {differing}"
            );
            volumes.push(volume);
        }
        // Each way is its own, but for the layers without weights.
        for (other, before) in drawn.iter().enumerate() {
            let apart = (before.iter().zip(&volumes))
                .map(|(a, b)| differing_fraction(a, b))
                .fold(0.0, f64::max);
            assert_eq!(apart > 0.01, (how, other) != ("layers", 0), "{how} {other}");
        }
        drawn.push(volumes);
    }
}

/// Leaves with holes between them, which let `foliage` of the light through.
fn leafy(harness: &mut Harness, foliage: Option<[f32; 3]>) {
    const SIZE: u32 = 32;
    // A leaf in each quarter, over two thirds of it.
    let leaves: Vec<u8> = (0..SIZE * SIZE)
        .flat_map(|texel| {
            let [x, y] = [texel % SIZE, texel / SIZE].map(|at| (at % 16) as f32 - 7.5);
            let shade = 90 + (x + y) as i32 * 4;
            [60, shade as u8, 40, if x.hypot(y) < 7.3 { 255 } else { 0 }]
        })
        .collect();
    let texture = harness.resources.filtered_texture(
        "texture/leaves",
        [SIZE, SIZE],
        &leaves,
        TextureFilter::Linear,
        TextureWrap::Repeat,
    );
    let mut leaf = material(
        &format!("voxel-material/{MESHWORK}"),
        [1.0; 4],
        Some(texture.id.as_str()),
    );
    leaf.double_sided = true;
    leaf.alpha_mode = MaterialAlphaModeDescriptor::Mask { cutoff: 0.5 };
    leaf.foliage = foliage.map(|transmission| MaterialFoliageDescriptor { transmission });
    harness.apply(vec![
        RenderDiff::DefineTexture { texture },
        RenderDiff::DefineMaterial { material: leaf },
    ]);
}

/// A crown of leaf cells lets the sun through and keeps its leaves far off as
/// its mesh does: the same light and the same cover over any patch of the
/// picture, though which pixels a leaf takes is another dither's.
#[test]
fn leaf_cells_glow_and_keep_their_cover_as_they_do_on_a_mesh() {
    /// The side of a patch, in pixels, and how far apart two patches' means
    /// may be.
    const PATCH: usize = 80;
    const APART: f64 = 4.0;
    let crown = Cells::new([15, 15, 15], |at| {
        let far: f32 = at.iter().map(|&at| (at as f32 - 7.0).powi(2)).sum();
        (far < 52.0).then_some((MESHWORK, 0))
    });
    let body = crown.body();
    // Before it, and from where a leaf is a third of a pixel, against the sun
    // and with it.
    let views = [
        camera([1.0, 1.0, 5.0], 0.0, 0.0),
        camera([1.0, 1.0, 14.0], 0.0, 0.0),
        camera([1.0, 1.0, -3.0], 180.0, 0.0),
        camera([1.0, 1.0, -12.0], 180.0, 0.0),
    ];
    let patches = |picture: &[u8]| -> Vec<f64> {
        let (across, down) = (WIDTH as usize / PATCH, HEIGHT as usize / PATCH);
        let mut means = vec![0.0; across * down * 3];
        for (at, pixel) in picture.as_chunks::<4>().0.iter().enumerate() {
            let [x, y] = [at % WIDTH as usize / PATCH, at / WIDTH as usize / PATCH];
            if x < across && y < down {
                for channel in 0..3 {
                    means[(y * across + x) * 3 + channel] +=
                        f64::from(pixel[channel]) / (PATCH * PATCH) as f64;
                }
            }
        }
        means
    };
    let mut lit = Vec::new();
    let mut worst = 0.0f64;
    for (what, foliage, samples) in [
        ("plain", None, 1),
        ("dark", Some([0.0; 3]), 1),
        ("glowing", Some([0.3, 0.6, 0.1]), 1),
        ("glowing", Some([0.3, 0.6, 0.1]), 4),
    ] {
        let stage = || {
            let mut harness = staged(true);
            harness.target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, samples);
            glazed(&mut harness, true);
            leafy(&mut harness, foliage);
            harness
        };
        let meshes = cubes_on(stage(), &body, &views);
        let mut shown = Shown::on(stage(), body.clone());
        for (index, (view, mesh)) in views.iter().zip(&meshes).enumerate() {
            let (_, volume) = shown.harness.render(view);
            keep(&format!("leaves-{what}-{samples}-{index}"), &volume);
            keep(&format!("leaves-cubes-{what}-{samples}-{index}"), mesh);
            let (volume, mesh) = (patches(&volume), patches(mesh));
            let apart = (volume.iter().zip(&mesh))
                .map(|(a, b)| (a - b).abs())
                .fold(0.0, f64::max);
            println!("{what} {samples} {index}: {apart}");
            worst = apart.max(worst);
            lit.push([volume, mesh].map(|means| means.iter().sum::<f64>()));
        }
    }
    assert!(worst < APART, "{worst} apart");
    // From its shaded side the sun comes through it, as much as through the
    // mesh.
    let [dark, glowing] = [&lit[4 + 2], &lit[8 + 2]];
    let [volume, mesh] = [0, 1].map(|drawn| glowing[drawn] - dark[drawn]);
    println!("through: {volume} {mesh}");
    assert!(mesh > 5.0 && (volume - mesh).abs() < 0.2 * mesh);
}

/// The marked material glowing in one corner of its two-by-three-cell tile and
/// shaded in another, under ambient light alone.
fn cornered(harness: &mut Harness) {
    const SIZE: u32 = 32;
    let mut corner = |id: &str, space, inside: [u8; 4], outside: [u8; 4], right: bool| {
        let texels: Vec<u8> = (0..SIZE * SIZE)
            .flat_map(|texel| {
                let (x, y) = (texel % SIZE, texel / SIZE);
                if (x >= SIZE / 2) == right && y < SIZE / 3 {
                    inside
                } else {
                    outside
                }
            })
            .collect();
        let mut texture = harness.resources.filtered_texture(
            id,
            [SIZE, SIZE],
            &texels,
            TextureFilter::Linear,
            TextureWrap::Repeat,
        );
        texture.payload.as_mut().expect("a payload").color_space = space;
        texture
    };
    const LIT: [u8; 4] = [255; 4];
    const DARK: [u8; 4] = [0, 0, 0, 255];
    let glow = corner("texture/glow", TextureColorSpace::Srgb, LIT, DARK, false);
    let shade = corner("texture/shade", TextureColorSpace::Linear, DARK, LIT, true);
    let mut cornered = marked(&marked_texture(harness));
    cornered.emission_color = [0.2, 0.9, 0.4];
    cornered.emission_intensity = 1.5;
    cornered.emission_map = Some(MaterialEmissionMapDescriptor {
        texture: glow.id.clone(),
    });
    cornered.occlusion_map = Some(MaterialOcclusionMapDescriptor::occlusion(shade.id.clone()));
    harness.apply(vec![
        RenderDiff::DefineTexture { texture: glow },
        RenderDiff::DefineTexture { texture: shade },
        RenderDiff::DefineMaterial { material: cornered },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(4),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [1.0; 3],
                intensity: 1.0,
                enabled: true,
                range: None,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
            },
        },
    ]);
}

/// What glows and what is shaded follow the base texture's tile, on a mesh as
/// in a volume.
#[test]
fn emission_and_occlusion_maps_follow_the_base_textures_tile() {
    // A sampler may blend a texture's levels in coarser steps than a volume
    // does, which shows along edges as strong as these corners'.
    const BLENDS: f64 = 0.02;
    let body = corridor().body().with_pose(tilted());
    let views = views();
    let stage = || {
        let mut harness = staged(false);
        cornered(&mut harness);
        harness
    };
    let meshes = cubes_on(stage(), &body, &views);
    let mut shown = Shown::on(stage(), body);
    for (index, (view, mesh)) in views.iter().zip(&meshes).enumerate() {
        let (_, volume) = shown.harness.render(view);
        keep(&format!("cornered-volume-{index}"), &volume);
        keep(&format!("cornered-cubes-{index}"), mesh);
        let differing = differing_fraction(mesh, &volume);
        println!("{index}: {differing}");
        assert!(differing < BLENDS, "view {index} differs in {differing}");
    }
}

/// The glass, whose light is its own or the scene's, both grates and the
/// frosted stone.
fn glazed(harness: &mut Harness, unlit: bool) {
    const SIZE: u32 = 32;
    // Bars along two edges of a cell, holes between them.
    let bars: Vec<u8> = (0..SIZE * SIZE)
        .flat_map(|texel| {
            let (x, y) = (texel % SIZE, texel / SIZE);
            match x < 8 || y < 12 {
                true => [200, 150, 60, 255],
                false => [200, 150, 60, 0],
            }
        })
        .collect();
    let texture = harness.resources.filtered_texture(
        "texture/bars",
        [SIZE, SIZE],
        &bars,
        TextureFilter::Nearest,
        TextureWrap::Repeat,
    );
    let grate = |slot: u16, double_sided: bool| {
        let mut grate = material(
            &format!("voxel-material/{slot}"),
            [1.0; 4],
            Some(texture.id.as_str()),
        );
        grate.double_sided = double_sided;
        grate.voxel_surface = Some(VoxelSurfaceDescriptor {
            schema_version: 1,
            filter: TextureFilter::Nearest,
            wrap: TextureWrap::Repeat,
            alpha_mode: VoxelSurfaceAlphaModeDescriptor::Mask { cutoff: 0.5 },
            mapping: VoxelSurfaceMappingDescriptor::Repeat {
                texture: texture.id.clone(),
                texture_version: texture.version,
                texture_identity: texture.identity.clone().expect("admitted"),
                tile_scale_cells: [1.0, 1.0],
                tile_origin_cells: [0.0, 0.0],
            },
        });
        RenderDiff::DefineMaterial { material: grate }
    };
    let frosted = material("voxel-material/13", [0.9, 0.9, 1.0, 1.0], None);
    harness.apply(vec![
        RenderDiff::DefineTexture {
            texture: texture.clone(),
        },
        RenderDiff::DefineMaterial {
            material: glass(unlit),
        },
        grate(GRATE, false),
        grate(MESHWORK, true),
        RenderDiff::DefineMaterial { material: frosted },
    ]);
}

fn glass(unlit: bool) -> RenderMaterialDescriptor {
    let mut glass = material("voxel-material/10", [0.3, 0.8, 0.9, 0.4], None);
    glass.alpha_mode = MaterialAlphaModeDescriptor::Blend;
    glass.unlit = unlit;
    glass.roughness = 0.5;
    glass
}

/// The corridor with windows of glass, both grates and frosted stone in its
/// walls and door, against each other and the stone.
fn greenhouse() -> Cells {
    let mut cells = corridor();
    let [width, height, _] = cells.dims;
    for (at, cell) in cells.cells.iter_mut().enumerate() {
        let at = at as u32;
        let [x, y, z] = [at % width, at / width % height, at / (width * height)];
        let window = (x == 0 || x == 17) && (3..14).contains(&y);
        let door = z == 20 && (6..12).contains(&x) && (1..11).contains(&y);
        // A block of glass two cells thick, by the end wall.
        let block = (26..28).contains(&z) && (3..9).contains(&x) && (1..7).contains(&y);
        let slot = match z {
            _ if block => GLASS,
            _ if door && x < 9 => GLASS,
            _ if door => GRATE,
            2..9 if window => GLASS,
            9..14 if window => GRATE,
            14..19 if window => MESHWORK,
            22..26 if window => FROSTED,
            26..32 if window && x == 0 => GLASS,
            _ => continue,
        };
        *cell = Some((slot, 0));
    }
    cells
}

/// Glass, holes and what they show of the cells behind them look as they do on
/// the cells' mesh, whose blended faces have one light all over, so that their
/// order does not show.
#[test]
fn cells_seen_through_look_as_they_do_on_a_mesh() {
    for samples in [1, 4] {
        let body = greenhouse().body().with_pose(tilted());
        let views = views();
        let stage = || {
            let mut harness = staged(false);
            harness.target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, samples);
            glazed(&mut harness, true);
            harness
        };
        let meshes = cubes_on(stage(), &body, &views);
        let mut shown = Shown::on(stage(), body);
        for (index, (view, mesh)) in views.iter().zip(&meshes).enumerate() {
            let (_, volume) = shown.harness.render(view);
            keep(&format!("glass-{samples}-{index}"), &volume);
            keep(&format!("glass-cubes-{samples}-{index}"), mesh);
            let differing = differing_fraction(mesh, &volume);
            println!("glass {samples} {index}: {differing}");
            // A mesh's holes have stepped edges on any target.
            assert!(
                differing < if samples == 1 { 3.0 } else { 8.0 } * EDGES,
                "view {index} differs in {differing}"
            );
        }
    }
}

/// The share of pixels as far apart as an edge stepped in one picture and
/// smooth in the other leaves them.
fn stepped_fraction(a: &[u8], b: &[u8]) -> f64 {
    const STEPPED: u8 = 32;
    (a.as_chunks::<4>().0.iter())
        .zip(b.as_chunks::<4>().0)
        .filter(|(a, b)| (0..3).any(|channel| a[channel].abs_diff(b[channel]) > STEPPED))
        .count() as f64
        / f64::from(WIDTH * HEIGHT)
}

/// The greenhouse without its grates: a mesh's holes have stepped edges on any
/// target.
fn glasshouse() -> Cells {
    let mut cells = greenhouse();
    for (slot, _) in cells.cells.iter_mut().flatten() {
        if [GRATE, MESHWORK].contains(slot) {
            *slot = GLASS;
        }
    }
    cells
}

/// On a multisampled target the outlines of a volume's cells and of its glass
/// are as smooth as those of the cells' mesh.
#[test]
fn a_volumes_edges_are_as_smooth_as_its_meshs() {
    /// The share of such pixels allowed: with one ray a pixel most views have
    /// 0.01 to 0.02 of them.
    const SMOOTH: f64 = 0.0015;
    let cells = glasshouse();
    // A software adapter has no targets of two.
    let software = staged(false).gpu.is_software();
    for samples in if software { vec![4] } else { vec![2, 4] } {
        let body = cells.body().with_pose(tilted());
        let views = views();
        let stage = || {
            let mut harness = staged(false);
            harness.target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, samples);
            glazed(&mut harness, true);
            harness
        };
        let meshes = cubes_on(stage(), &body, &views);
        let mut shown = Shown::on(stage(), body);
        for (index, (view, mesh)) in views.iter().zip(&meshes).enumerate() {
            let (_, volume) = shown.harness.render(view);
            keep(&format!("edges-{samples}-{index}"), &volume);
            keep(&format!("edges-cubes-{samples}-{index}"), mesh);
            let stepped = stepped_fraction(&volume, mesh);
            println!("edges {samples} {index}: {stepped}");
            assert!(stepped < SMOOTH, "view {index} differs in {stepped}");
        }
    }
}

/// They are in each of several views over parts of an output that no two by two
/// pixels go into, the last of each a part of them.
#[test]
fn edges_are_smooth_in_views_beside_one_another() {
    const SMOOTH: f64 = 0.0015;
    const SIZE: [u32; 2] = [WIDTH - 1, HEIGHT - 1];
    let bodies = [glasshouse().body().with_pose(tilted())];
    let [near, _, _, through, ..] = <[_; 6]>::try_from(views()).expect("six views");
    let named = |id: &str, camera: RendererCompositionCamera| RendererCompositionCamera {
        id: id.to_owned(),
        ..camera
    };
    let views = composition(
        vec![named("near", near), named("through", through)],
        vec![
            primary_view("left", "near", viewport(0.0, 0.0, 0.43, 1.0), 0),
            primary_view("right", "through", viewport(0.43, 0.1, 0.57, 0.9), 1),
        ],
    );
    let software = staged(false).gpu.is_software();
    for samples in if software { vec![4] } else { vec![2, 4] } {
        let [volumes, meshes] = drawn_both_ways(&bodies, samples).map(|mut harness| {
            glazed(&mut harness, true);
            harness.target = OffscreenTarget::new(&harness.gpu, SIZE[0], SIZE[1], samples);
            harness.renderer.set_view_composition(&views, 0.0);
            harness.composition(0.0).1
        });
        keep_sized(&format!("beside-{samples}"), SIZE[0], SIZE[1], &volumes);
        keep_sized(
            &format!("beside-cubes-{samples}"),
            SIZE[0],
            SIZE[1],
            &meshes,
        );
        let stepped = stepped_fraction(&volumes, &meshes);
        println!("{samples}: {stepped}");
        assert!(stepped < SMOOTH, "{samples} samples differ in {stepped}");
    }
}

/// Palette entries that differ by a multiple of 128 do not alias in kept
/// faces under multisampling, so seams between them are smoothed as cleanly
/// as on a cube mesh.
#[test]
fn palette_entries_mod_128_stay_distinct_under_msaa() {
    const SMOOTH: f64 = 0.0015;
    let mut harness = staged(false);
    harness.target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, 4);
    let red = material("voxel-material/1", [0.9, 0.1, 0.1, 1.0], None);
    let green = material("voxel-material/129", [0.1, 0.9, 0.1, 1.0], None);
    let mut filler = Vec::new();
    for slot in 2u16..129 {
        filler.push(RenderDiff::DefineMaterial {
            material: material(
                &format!("voxel-material/{slot}"),
                [0.5, 0.5, 0.5, 1.0],
                None,
            ),
        });
    }
    harness.apply(vec![
        RenderDiff::DefineMaterial { material: red },
        RenderDiff::DefineMaterial { material: green },
    ]);
    harness.apply(filler);
    // Flat wall with a diagonal boundary between entry 1 and entry 129 (slots
    // 2..=128 appear in a hidden row so the body's palette reaches entry 129).
    let wall = Cells::new([16, 16, 10], |[x, y, z]| {
        if z == 0 {
            let slot = (x + y * 16) as u16;
            if (2..129).contains(&slot) {
                return Some((slot, 0));
            }
        }
        if z == 9 {
            return Some((if x > y { 1 } else { 129 }, 0));
        }
        None
    })
    .body();
    let view = camera([1.0, 1.0, 3.6], 0.0, 0.0);
    let mut mesh_harness = staged(false);
    mesh_harness.target = OffscreenTarget::new(&mesh_harness.gpu, WIDTH, HEIGHT, 4);
    mesh_harness.apply(vec![
        RenderDiff::DefineMaterial {
            material: material("voxel-material/1", [0.9, 0.1, 0.1, 1.0], None),
        },
        RenderDiff::DefineMaterial {
            material: material("voxel-material/129", [0.1, 0.9, 0.1, 1.0], None),
        },
    ]);
    let meshes = cubes_on(mesh_harness, &wall, std::slice::from_ref(&view));
    let mut shown = Shown::on(harness, wall);
    let (_, volume) = shown.harness.render(&view);
    let stepped = stepped_fraction(&volume, &meshes[0]);
    println!("entry 1 vs 129 stepped: {stepped}");
    assert!(stepped < SMOOTH, "entry 1 vs 129 differs in {stepped}");
}

/// They are where one of its materials has a product's shader, whose edges draw
/// apart from the volume's own, whichever it is.
#[test]
fn edges_are_smooth_beside_those_a_product_shades() {
    const SMOOTH: f64 = 0.0015;
    let body = corridor().body().with_pose(tilted());
    let views = &views()[1..3];
    let mut worst = 0.0f64;
    for slot in [MARKED, PLAIN, GLOWING] {
        let [volumes, meshes] =
            drawn_both_ways(std::slice::from_ref(&body), 4).map(|mut harness| {
                drawn_by_a_product(&mut harness, &[slot], false);
                let pictures = views.iter().map(|view| harness.render(view).1);
                pictures.collect::<Vec<_>>()
            });
        for (index, (volume, mesh)) in volumes.iter().zip(&meshes).enumerate() {
            keep(&format!("edges-product-{slot}-{index}"), volume);
            keep(&format!("edges-product-cubes-{slot}-{index}"), mesh);
            let stepped = stepped_fraction(volume, mesh);
            println!("edges of {slot} {index}: {stepped}");
            worst = stepped.max(worst);
        }
    }
    assert!(worst < SMOOTH, "{worst} differs");
}

/// A view that leaves fill, each pixel of which may be an edge, is whole to its
/// last row.
#[test]
fn a_view_full_of_leaves_is_whole() {
    let wall = Cells::new([48, 32, 1], |_| Some((MESHWORK, 0))).body();
    let [volume, mesh] = drawn_both_ways(&[wall], 4).map(|mut harness| {
        // Of leaves without holes, which the same samples see either way.
        let texture = harness.resources.filtered_texture(
            "texture/whole",
            [1, 1],
            &[60, 120, 40, 255],
            TextureFilter::Linear,
            TextureWrap::Repeat,
        );
        let name = format!("voxel-material/{MESHWORK}");
        let mut leaf = material(&name, [1.0; 4], Some(texture.id.as_str()));
        leaf.alpha_mode = MaterialAlphaModeDescriptor::Mask { cutoff: 0.5 };
        leaf.foliage = Some(MaterialFoliageDescriptor {
            transmission: [0.0; 3],
        });
        harness.apply(vec![
            RenderDiff::DefineTexture { texture },
            RenderDiff::DefineMaterial { material: leaf },
        ]);
        harness.render(&camera([3.0, 2.0, 1.6], 0.0, 0.0)).1
    });
    keep("full-of-leaves", &volume);
    keep("full-of-leaves-cubes", &mesh);
    let stepped = stepped_fraction(&volume, &mesh);
    println!("full of leaves: {stepped}");
    assert_eq!(stepped, 0.0);
}

/// Polish the marked cells, or the plain ones.
fn polish(harness: &mut Harness, slot: u16) {
    let mut polished = match slot {
        MARKED => {
            let texture = marked_texture(harness);
            marked(&texture)
        }
        GLASS => glass(false),
        _ => material("voxel-material/2", [0.8, 0.5, 0.3, 1.0], None),
    };
    polished.roughness = 0.05;
    polished.screen_reflection = 0.4;
    harness.apply(vec![RenderDiff::DefineMaterial { material: polished }]);
}

/// Cells that reflect the scene show the same of it as those of the cells'
/// mesh: beside the cells that do not and glass, at one sample a pixel and at
/// several, listed by the CPU and by the GPU. A volume starts to by its
/// material alone. A software adapter reflects nothing: it is shown one body.
#[test]
fn polished_cells_reflect_what_they_do_on_a_mesh() {
    let views = views();
    let software = gpu().is_software();
    let most_cases = if software { 1 } else { 3 };
    for (samples, gpu_culling) in [(1, false), (1, true), (4, false)]
        .into_iter()
        .take(most_cases)
    {
        let what = format!("{samples}-{gpu_culling}");
        let stage = |slot: Option<u16>| {
            let settings = RendererSettingsDescriptor {
                screen_reflections: ScreenReflectionsQuality::High,
                gpu_culling,
                ..RendererSettingsDescriptor::DEFAULT
            };
            let mut harness = Harness::new(options(settings));
            harness.target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, samples);
            self::stage(&mut harness);
            glazed(&mut harness, true);
            if let Some(slot) = slot {
                polish(&mut harness, slot);
            }
            harness
        };
        for (name, cells) in [("greenhouse", greenhouse()), ("corridor", corridor())]
            .into_iter()
            .take(most_cases)
        {
            let body = cells.body().with_pose(tilted());
            let mut shown = Shown::on(stage(None), body.clone());
            let render = |harness: &mut Harness| -> Vec<_> {
                views.iter().map(|view| harness.render(view).1).collect()
            };
            let dull = render(&mut shown.harness);
            for slot in [MARKED, PLAIN] {
                let mut shown = Shown::on(stage(None), body.clone());
                render(&mut shown.harness);
                polish(&mut shown.harness, slot);
                let volumes = render(&mut shown.harness);
                let meshes = cubes_on(stage(Some(slot)), &body, &views);
                let mut most = 0.0f64;
                for (index, (volume, mesh)) in volumes.iter().zip(&meshes).enumerate() {
                    keep(&format!("polished-{name}-{slot}-{what}-{index}"), volume);
                    keep(
                        &format!("polished-{name}-{slot}-cubes-{what}-{index}"),
                        mesh,
                    );
                    let fresh = shown.harness.render_fresh(&views[index]).1;
                    assert_eq!(
                        differing_pixels(&fresh, volume),
                        0,
                        "{name}, {slot}, {what}, {index}"
                    );
                    let differing = differing_fraction(mesh, volume);
                    let changed = differing_fraction(&dull[index], volume);
                    println!("{name}, {slot}, {what}, {index}: {differing}");
                    assert!(
                        differing < if samples == 1 { 3.0 } else { 8.0 } * EDGES,
                        "{name}, {slot}, {what}, {index}: {differing}"
                    );
                    most = most.max(changed);
                }
                assert!(most > 0.05 || software, "{name}, {slot}, {what}: {most}");
            }
        }
    }
}

/// Blended glass cells of a voxel volume reflect the opaque scene as a mesh's
/// glass does: at one sample and several, listed by CPU and GPU, and starting
/// by their material alone.
#[test]
fn polished_glass_cells_reflect_what_they_do_on_a_mesh() {
    let software = gpu().is_software();
    let most_cases = if software { 1 } else { 3 };
    // A single-layer smoked-glass sheet in front of a bright glowing wall,
    // viewed at a grazing angle so Fresnel screen reflections stand out clearly
    // with no overlapping glass faces for `CubeMesh` to mis-order.
    let cells = Cells::new([18, 14, 24], |[x, y, z]| {
        if z == 2 {
            Some((GLOWING, 0))
        } else if y == 0 && (1..17).contains(&x) && (4..23).contains(&z) {
            Some((GLASS, 0))
        } else if (x == 0 || x == 17) && y < 10 && (3..22).contains(&z) {
            Some((MARKED, ((x + y + z) % 4) as u16))
        } else {
            None
        }
    });
    let body = cells.body();
    let views = [
        camera([1.1, 0.35, 3.3], 0.0, -7.0),
        camera([1.8, 0.55, 3.6], -14.0, -10.0),
    ];
    let define_glass = |harness: &mut Harness, polished: bool| {
        let mut smoked = material("voxel-material/10", [0.04, 0.05, 0.07, 0.25], None);
        smoked.alpha_mode = MaterialAlphaModeDescriptor::Blend;
        smoked.roughness = if polished { 0.05 } else { 0.6 };
        smoked.screen_reflection = if polished { 0.4 } else { 0.0 };
        harness.apply(vec![RenderDiff::DefineMaterial { material: smoked }]);
    };
    for (samples, gpu_culling) in [(1, false), (1, true), (4, false)]
        .into_iter()
        .take(most_cases)
    {
        let what = format!("{samples}-{gpu_culling}");
        let stage = |polished: bool| {
            let settings = RendererSettingsDescriptor {
                screen_reflections: ScreenReflectionsQuality::High,
                gpu_culling,
                ..RendererSettingsDescriptor::DEFAULT
            };
            let mut harness = Harness::new(options(settings));
            harness.target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, samples);
            self::stage(&mut harness);
            let mut bright = material("voxel-material/3", [0.1, 0.1, 0.1, 1.0], None);
            bright.emission_color = [3.0, 0.6, 0.2];
            bright.emission_intensity = 1.0;
            harness.apply(vec![
                RenderDiff::DefineMaterial { material: bright },
                RenderDiff::DefineMaterial {
                    material: material("material/floor", [0.04, 0.04, 0.05, 1.0], None),
                },
                RenderDiff::Environment(EnvironmentOp::SetBackgroundColor {
                    color: [0.02, 0.03, 0.05, 1.0],
                }),
            ]);
            glazed(&mut harness, false);
            define_glass(&mut harness, polished);
            harness
        };
        let render = |harness: &mut Harness| -> Vec<_> {
            views.iter().map(|view| harness.render(view).1).collect()
        };
        let mut shown = Shown::on(stage(false), body.clone());
        let dull = render(&mut shown.harness);
        define_glass(&mut shown.harness, true);
        let volumes = render(&mut shown.harness);
        let meshes = cubes_on(stage(true), &body, &views);
        let mut most = 0.0f64;
        for (index, (volume, mesh)) in volumes.iter().zip(&meshes).enumerate() {
            keep(&format!("polished-glass-{what}-{index}"), volume);
            keep(&format!("polished-glass-cubes-{what}-{index}"), mesh);
            keep(&format!("polished-glass-dull-{what}-{index}"), &dull[index]);
            let fresh = shown.harness.render_fresh(&views[index]).1;
            assert_eq!(differing_pixels(&fresh, volume), 0, "{what}, {index}");
            let differing = differing_fraction(mesh, volume);
            let changed = differing_fraction(&dull[index], volume);
            println!("glass {what}, {index}: {differing}, changed {changed}");
            assert!(
                differing < if samples == 1 { 3.0 } else { 8.0 } * EDGES,
                "{what}, {index}: {differing}"
            );
            most = most.max(changed);
        }
        assert!(most > 0.05 || software, "{what}: {most}");
    }
}

/// A product's look: the standard light in three steps, a rim, thin lines
/// between the cells by how fast they pass over the pixel, and a map of its
/// own.
const DRAWN: &str = "#import rusty::types::Surface
#import rusty::material::{material, product_map_a, product_sampler_a}
#import rusty::view::frame
#import rusty::shade::standard_shade
#import rusty::finish::finish

fn shade(surface: Surface) -> vec4<f32> {
    let look = material.parameters[0];
    let own = textureSample(product_map_a, product_sampler_a, surface.uv * 0.5).rgb;
    let lit = standard_shade(surface).rgb;
    let steps = mix(lit, floor(lit * 3.0 + 0.5) / 3.0, look.x);
    let toward = normalize(frame.camera.xyz - surface.world_position);
    let rim = pow(1.0 - saturate(dot(surface.normal, toward)), 4.0) * look.y;
    let middle = abs(fract(surface.uv) - 0.5);
    let line = smoothstep(vec2<f32>(0.0), 1.5 * fwidth(surface.uv), 0.5 - middle);
    let ink = min(line.x, line.y);
    let colour = (steps * mix(vec3<f32>(1.0), own, 0.5) + rim) * mix(0.2, 1.0, ink);
    return vec4<f32>(colour, surface.base.a);
}
";

/// One colour, whatever the light: the order of a mesh's faces of it does not
/// show.
const TINTED: &str = "#import rusty::types::Surface
#import rusty::material::material
#import rusty::finish::finish

fn shade(surface: Surface) -> vec4<f32> {
    return finish(vec4<f32>(material.parameters[0].rgb, surface.base.a), surface.world_position);
}
";

/// Shade the materials of `slots` by a product's shaders: glass by `TINTED`
/// and the others by `DRAWN`. With `polished` they reflect the scene.
fn drawn_by_a_product(harness: &mut Harness, slots: &[u16], polished: bool) {
    let shader = |id: &str, source: &str| RenderDiff::DefineShader {
        shader: ShaderDescriptor {
            id: format!("shader/{id}"),
            path: format!("shaders/{id}.wgsl"),
            source: source.to_owned(),
            keywords: Vec::new(),
        },
    };
    let map = marked_texture(harness);
    let own = TextureDescriptor {
        id: "texture/own".to_owned(),
        ..map.clone()
    };
    let mut ops = vec![
        shader("drawn", DRAWN),
        shader("tinted", TINTED),
        RenderDiff::DefineTexture {
            texture: own.clone(),
        },
    ];
    for &slot in slots {
        let mut material = match slot {
            MARKED => marked(&map),
            GLASS => glass(false),
            _ => {
                let mut plain = material(&format!("voxel-material/{slot}"), [1.0; 4], None);
                plain.color = [0.8, 0.5, 0.3, 1.0];
                plain
            }
        };
        if polished {
            material.roughness = 0.05;
            material.screen_reflection = 0.4;
        }
        let (shader, first) = match slot {
            GLASS => ("shader/tinted", [0.2, 0.7, 0.8, 0.0]),
            MARKED => ("shader/drawn", [1.0, 0.6, 0.0, 0.0]),
            _ => ("shader/drawn", [0.0, 1.0, 0.0, 0.0]),
        };
        let mut parameters = [[0.0; 4]; 8];
        parameters[0] = first;
        material.shader = Some(MaterialShaderDescriptor {
            shader: shader.to_owned(),
            parameters,
            textures: [Some(own.id.clone()), None],
            displacement_bound: 0.0,
            skinned: false,
        });
        ops.push(RenderDiff::DefineMaterial { material });
    }
    harness.apply(ops);
}

/// Cells whose material has a product's shader look as they do on the cells'
/// mesh: beside others and through glass, lit and reflecting, at one sample a
/// pixel and at several, listed by the CPU and by the GPU.
#[test]
fn a_products_shader_shades_cells_as_it_does_a_mesh() {
    let views = views();
    for (samples, gpu_culling) in [(1, false), (1, true), (4, false)] {
        for (name, cells, slots, polished) in [
            ("walls", corridor(), &[MARKED][..], false),
            ("all", corridor(), &[MARKED, PLAIN, GLOWING], false),
            ("glass", greenhouse(), &[GLASS, PLAIN], false),
            ("polished", greenhouse(), &[MARKED], true),
        ] {
            let what = format!("{name}-{samples}-{gpu_culling}");
            let stage = |shaded: bool| {
                let settings = RendererSettingsDescriptor {
                    screen_reflections: ScreenReflectionsQuality::High,
                    gpu_culling,
                    ..RendererSettingsDescriptor::DEFAULT
                };
                let mut harness = Harness::new(options(settings));
                harness.target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, samples);
                self::stage(&mut harness);
                glazed(&mut harness, true);
                if shaded {
                    drawn_by_a_product(&mut harness, slots, polished);
                }
                harness
            };
            let body = cells.body().with_pose(tilted());
            let render = |harness: &mut Harness| -> Vec<_> {
                views.iter().map(|view| harness.render(view).1).collect()
            };
            let meshes = cubes_on(stage(true), &body, &views);
            // A volume shown before its materials have the shader takes it up.
            let mut shown = Shown::on(stage(false), body);
            let before = render(&mut shown.harness);
            drawn_by_a_product(&mut shown.harness, slots, polished);
            let volumes = render(&mut shown.harness);
            for (index, (volume, mesh)) in volumes.iter().zip(&meshes).enumerate() {
                keep(&format!("product-{what}-{index}"), volume);
                keep(&format!("product-cubes-{what}-{index}"), mesh);
                let differing = differing_fraction(mesh, volume);
                let changed = differing_fraction(&before[index], volume);
                println!("{what} {index}: {differing}, changed {changed}");
            }
            for (index, (volume, mesh)) in volumes.iter().zip(&meshes).enumerate() {
                let differing = differing_fraction(mesh, volume);
                assert!(
                    differing < if samples == 1 { 4.0 } else { 8.0 } * EDGES,
                    "{what}, {index}: {differing}"
                );
            }
        }
    }
}

/// They do too where rays bring the light, and once a temporal mode has
/// settled, which goes by the motion they write. A software adapter is shown
/// what takes few frames.
#[test]
fn a_products_shader_shades_cells_as_a_meshs_in_traced_light_and_over_frames() {
    const FRAMES: usize = 24;
    let (_turn, gpu) = ray_gpu();
    let maps = RendererSettingsDescriptor {
        shadows: true,
        ..RendererSettingsDescriptor::DEFAULT
    };
    let shadows = RendererSettingsDescriptor {
        ray_traced_shadows: true,
        ..maps
    };
    let direct = RendererSettingsDescriptor {
        ray_traced_direct_light: true,
        ..maps
    };
    let temporal = RendererSettingsDescriptor {
        antialiasing: Antialiasing::Temporal,
        ..maps
    };
    let modes = [
        ("shadows", shadows, 4),
        ("direct", direct, FRAMES),
        ("temporal", temporal, FRAMES),
    ];
    let body = greenhouse().body().with_pose(tilted());
    let views = views();
    for (what, settings, frames) in modes {
        if gpu.is_software() && frames == FRAMES {
            continue;
        }
        let stage = || {
            let mut harness = traced(&gpu, settings);
            harness.apply(vec![lamp()]);
            glazed(&mut harness, true);
            drawn_by_a_product(&mut harness, &[MARKED, GLASS], false);
            harness
        };
        for (index, view) in views.iter().enumerate() {
            let settled = vec![view.clone(); frames];
            let mesh = cubes_on(stage(), &body, &settled).pop().expect("frames");
            let mut shown = Shown::on(stage(), body.clone());
            let volume = (settled.iter())
                .map(|view| shown.harness.render(view).1)
                .last()
                .expect("frames");
            keep(&format!("product-{what}-{index}"), &volume);
            keep(&format!("product-cubes-{what}-{index}"), &mesh);
            let differing = differing_fraction(&mesh, &volume);
            println!("{what} {index}: {differing}");
            // The rays' light has no denoiser here, and a temporal mode keeps
            // where a hole's edge fell between frames.
            assert!(
                differing < if frames < FRAMES { 4.0 } else { 40.0 } * EDGES,
                "{what}, {index}: {differing}"
            );
        }
    }
}

/// Views of the floor the windows let light onto.
fn beside_the_windows() -> [RendererCompositionCamera; 2] {
    [
        camera([4.0, 3.0, 3.5], -48.0, -36.0),
        camera([-3.6, 2.6, 3.0], 48.0, -36.0),
    ]
}

/// The sun and a lamp shine out through windows as they do through those of a
/// mesh: by their holes and their glass, till the glass is made to cast.
#[test]
fn light_passes_through_a_volumes_windows_as_through_a_meshs() {
    let (_turn, gpu) = ray_gpu();
    let settings = |rays| RendererSettingsDescriptor {
        shadows: true,
        ray_traced_shadows: rays,
        ..RendererSettingsDescriptor::DEFAULT
    };
    let views = beside_the_windows();
    let mut casts = glass(true);
    casts.translucent_shadow = true;
    for (what, rays) in [("maps", false), ("rays", true)] {
        let stage = |cast: bool| {
            let mut harness = traced(&gpu, settings(rays));
            harness.apply(vec![lamp()]);
            glazed(&mut harness, true);
            if cast {
                let material = casts.clone();
                harness.apply(vec![RenderDiff::DefineMaterial { material }]);
            }
            harness
        };
        let body = greenhouse().body().with_pose(tilted());
        let stone = Cells {
            cells: (greenhouse().cells.iter())
                .map(|cell| cell.map(|_| (PLAIN, 0)))
                .collect(),
            ..greenhouse()
        };
        let stone = cubes_on(stage(false), &stone.body().with_pose(tilted()), &views);
        let mut shown = Shown::on(stage(false), body);
        for cast in [false, true] {
            if cast {
                let material = casts.clone();
                (shown.harness).apply(vec![RenderDiff::DefineMaterial { material }]);
            }
            let meshes = cubes_on(stage(cast), shown.body(), &views);
            for (index, (view, mesh)) in views.iter().zip(&meshes).enumerate() {
                for _ in 0..2 {
                    shown.harness.render(view);
                }
                let volume = shown.harness.render(view).1;
                keep(&format!("windows-{what}-{cast}-{index}"), &volume);
                keep(&format!("windows-{what}-{cast}-cubes-{index}"), mesh);
                let differing = differing_fraction(mesh, &volume);
                let through = differing_fraction(&stone[index], &volume);
                println!("{what}, {cast}, {index}: {differing}, stone {through}");
                assert_eq!(
                    differing_pixels(&shown.harness.render_fresh(view).1, &volume),
                    0,
                    "{what}, {cast}: a renderer given the scene now draws view {index} so"
                );
                assert!(differing < 0.03, "{what}, {cast}, {index}: {differing}");
                assert!(through > 0.05, "{what}, {cast}, {index}: {through}");
            }
        }
    }
}

/// Traced light, which has no denoiser here, comes out of the windows as it
/// does out of a mesh's: blocks of the pictures hold the same.
#[test]
fn traced_light_passes_through_a_volumes_windows_as_through_a_meshs() {
    const FRAMES: u32 = 120;
    const BLOCK: u32 = 20;
    let (_turn, gpu) = ray_gpu();
    if gpu.is_software() {
        return;
    }
    let stage = || {
        let settings = RendererSettingsDescriptor {
            shadows: true,
            ray_traced_shadows: true,
            antialiasing: Antialiasing::Temporal,
            global_illumination: GlobalIllumination::RayTraced,
            ..RendererSettingsDescriptor::DEFAULT
        };
        let mut harness = traced(&gpu, settings);
        harness.renderer.set_ray_gi_without_denoiser(true);
        harness.apply(vec![RenderDiff::CreateLight {
            handle: RenderHandle::new(4),
            parent: None,
            light: LightDescriptor::Ambient {
                color: [1.0; 3],
                intensity: 0.6,
                enabled: true,
                shadow_intent: LightShadowIntent::Disabled,
                shadow: Default::default(),
                range: None,
            },
        }]);
        glazed(&mut harness, true);
        harness
    };
    let body = greenhouse().body().with_pose(tilted());
    let views = [views().remove(3), beside_the_windows()[1].clone()];
    let mut most = 0.0f32;
    for (index, view) in views.iter().enumerate() {
        let settled = vec![view.clone(); FRAMES as usize];
        let mesh = cubes_on(stage(), &body, &settled).pop().expect("frames");
        let mut shown = Shown::on(stage(), body.clone());
        let volume = (settled.iter())
            .map(|view| shown.harness.render(view).1)
            .last()
            .expect("frames");
        keep(&format!("windows-paths-{index}"), &volume);
        keep(&format!("windows-paths-cubes-{index}"), &mesh);
        for (x, y) in (0..WIDTH / BLOCK).flat_map(|x| (0..HEIGHT / BLOCK).map(move |y| (x, y))) {
            let of = |picture: &[u8]| {
                let across = |at: u32| at * BLOCK..(at + 1) * BLOCK;
                mean(picture, across(x), across(y))
            };
            let (mesh, volume) = (of(&mesh), of(&volume));
            let apart = (0..3).map(|channel| (mesh[channel] - volume[channel]).abs());
            let apart = apart.fold(0.0, f32::max);
            most = most.max(apart);
            assert!(
                apart < 8.0,
                "view {index}, block {x} {y}: {mesh:?} and {volume:?}"
            );
        }
        println!("paths {index}: {most} levels");
    }
}

/// What the eye sees through glass and holes is what the offline reference
/// has of it, in the volume as in a mesh.
#[test]
fn a_volumes_windows_are_to_the_reference_what_they_are_to_the_eye() {
    let (_turn, gpu) = ray_gpu();
    let settings = RendererSettingsDescriptor {
        specular_antialiasing: false,
        shadows: true,
        ray_traced_shadows: true,
        ..RendererSettingsDescriptor::DEFAULT
    };
    let stage = || {
        let mut harness = traced(&gpu, settings);
        glazed(&mut harness, false);
        harness
    };
    let mut shown = Shown::on(stage(), greenhouse().body().with_pose(tilted()));
    for (index, view) in [views().remove(1), views().remove(4)].iter().enumerate() {
        let light = shown.harness.world_light(view);
        let Some(reference) = shown.harness.rows_reference(view) else {
            return;
        };
        let apart = light_apart(&light, &reference, 0..WIDTH, 0..HEIGHT);
        println!("windows {index}: {apart}");
        assert!(apart.abs() < 0.02, "view {index}: {apart} apart");
    }
}

/// A piece that breaks off a body with windows and polished stone draws in that
/// frame, whichever of them it is made of.
#[test]
fn a_piece_waits_for_nothing_its_body_did_not() {
    let mut harness = staged(true);
    glazed(&mut harness, true);
    polish(&mut harness, MARKED);
    let mut shown = Shown::on(harness, greenhouse().body());
    shown.harness.settle = false;
    let view = camera([1.2, 1.6, 4.6], 10.0, -14.0);
    shown.harness.render(&view);
    for (what, slots) in [
        ("plain", [PLAIN; 2]),
        ("polished", [MARKED; 2]),
        ("grate", [PLAIN, GRATE]),
        ("polished grate", [MARKED, GRATE]),
        ("glass", [GLASS; 2]),
    ] {
        let piece = Cells::new([2; 3], |[x, ..]| Some((slots[x as usize], 0))).body();
        let id = shown.bodies.insert(piece);
        let piece = shown.bodies.get(id).expect("inserted");
        let volume = VoxelBodyDrawing::Volume;
        let ops = shown
            .projector
            .show(id, piece, look(), volume, None, |_| true);
        shown.harness.apply(ops);
        let pending = shown.harness.renderer.preparation_readout().pending;
        assert_eq!(pending, 0, "{what}");
        assert_eq!(shown.harness.render(&view).0.pipelines_created, 0, "{what}");
    }
}

/// Cells of stone are hit away and replaced by the first glass a body has, and
/// the glass by stone again, and its stone turns to glass by its material
/// alone: each time it draws as its mesh does, and as in a renderer that is
/// given it so.
#[test]
fn a_volume_starts_and_ends_being_seen_through() {
    let views = views();
    let stage = || {
        let mut harness = staged(true);
        glazed(&mut harness, true);
        harness
    };
    let mut shown = Shown::on(stage(), corridor().body().with_pose(tilted()));
    for view in &views {
        shown.harness.render(view);
    }
    let window = |cell: &LocalVoxelCoord| {
        let [x, y, z] = cell.to_array();
        x == 17 && (4..13).contains(&y) && (3..11).contains(&z)
    };
    let agree = |shown: &mut Shown, stage: &dyn Fn() -> Harness, what: &str| {
        let meshes = cubes_on(stage(), shown.body(), &views);
        for (index, (view, mesh)) in views.iter().zip(&meshes).enumerate() {
            for _ in 0..2 {
                shown.harness.render(view);
            }
            let volume = shown.harness.render(view).1;
            keep(&format!("turns-{what}-{index}"), &volume);
            keep(&format!("turns-{what}-cubes-{index}"), mesh);
            let differing = differing_fraction(mesh, &volume);
            println!("{what}, {index}: {differing}");
            let fresh = shown.harness.render_fresh(view).1;
            assert_eq!(differing_pixels(&fresh, &volume), 0, "{what}, {index}");
            assert!(differing < 0.02, "{what}, {index}: {differing}");
        }
        shown.harness.render(&views[1]).1
    };
    let stone = agree(&mut shown, &stage, "stone");
    for (what, slot) in [("grate", GRATE), ("glass", GLASS), ("walled", PLAIN)] {
        let cells: Vec<_> = shown.body().solid().iter().filter(window).collect();
        shown.commit(VoxelBodyPlan {
            repainted: cells
                .into_iter()
                .map(|cell| (cell, VoxelValue::solid_raw(slot)))
                .collect(),
            ..VoxelBodyPlan::default()
        });
        let now = agree(&mut shown, &stage, what);
        assert!(differing_fraction(&stone, &now) > 0.01, "{what}");
    }
    let clear = |harness: &mut Harness| {
        let mut plain = material("voxel-material/2", [0.8, 0.5, 0.3, 0.5], None);
        plain.unlit = true;
        harness.apply(vec![RenderDiff::DefineMaterial { material: plain }]);
    };
    clear(&mut shown.harness);
    let stage = || {
        let mut harness = stage();
        clear(&mut harness);
        harness
    };
    agree(&mut shown, &stage, "clear");
}

/// `bodies` on the stage as volumes, and as cube meshes, on targets of so many
/// samples.
fn drawn_both_ways(bodies: &[VoxelBody], samples: u32) -> [Harness; 2] {
    let stage = || {
        let mut harness = staged(false);
        harness.target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, samples);
        harness
    };
    let mut meshes = stage();
    let scenes: Vec<_> = bodies.iter().map(cubes).collect();
    let instances: Vec<_> = (bodies.iter().zip(&scenes).enumerate())
        .map(|(index, (body, scene))| VoxelProjectionInstance {
            instance_id: format!("body-{index}"),
            asset_id: format!("body-{index}"),
            transform: transform_of(body.pose()),
            scene,
        })
        .collect();
    let projected = VoxelRenderProjector::default().project(&instances, &BTreeMap::new());
    meshes.apply(projected.frame.ops);
    [volumes_on(stage(), bodies), meshes]
}

/// `bodies` drawn as volumes on `harness`.
fn volumes_on(mut harness: Harness, bodies: &[VoxelBody]) -> Harness {
    let mut held = VoxelBodies::default();
    let mut projector = VoxelBodyDrawings::new("body", 16, SurfaceMeshOptions::default());
    for body in bodies {
        let id = held.insert(body.clone());
        let shown = held.get(id).expect("inserted");
        harness.apply(projector.show(id, shown, look(), VoxelBodyDrawing::Volume, None, |_| true));
    }
    harness
}

/// Several bodies through and behind one another, some with the camera in
/// their boxes: a volume behind what is drawn already is dropped before it
/// walks, and nothing else is.
#[test]
fn volumes_through_one_another_draw_what_their_cube_meshes_do() {
    /// Where a body meets the scene's floor, a mesh, one of them is stepped.
    const STEPPED: f64 = 0.003;
    let bodies: Vec<VoxelBody> = [
        ([-1.1, -0.9, -1.3], 12.5f64),
        ([-0.4, -0.8, -3.6], -30.0),
        ([-1.6, -1.2, 0.2], 75.0),
        ([0.9, -0.6, -2.4], 160.0),
    ]
    .into_iter()
    .map(|([x, y, z], half_turn)| {
        let (sin, cos) = half_turn.to_radians().sin_cos();
        corridor().body().with_pose(VoxelBodyPose {
            translation: WorldPos::new(x, y, z),
            rotation: [0.6 * sin, 0.8 * sin, 0.0, cos],
        })
    })
    .collect();
    for samples in [1, 4] {
        let [mut volumes, mut meshes] = drawn_both_ways(&bodies, samples);
        for (index, view) in views().iter().enumerate() {
            let (_, mesh) = meshes.render(view);
            let (_, volume) = volumes.render(view);
            keep(&format!("through-{samples}-{index}"), &volume);
            keep(&format!("through-cubes-{samples}-{index}"), &mesh);
            let differing = differing_fraction(&mesh, &volume);
            println!("through {samples} {index}: {differing}");
            assert!(
                differing < if samples == 1 { 2.0 } else { 8.0 } * EDGES,
                "{samples} samples: view {index} differs in {differing}"
            );
            let stepped = stepped_fraction(&volume, &mesh);
            assert!(
                stepped < STEPPED,
                "{samples} samples: view {index} differs in {stepped}"
            );
        }
    }
}

/// Crates standing on a floor, each a volume of its own: the floor goes on
/// behind their feet, and does not draw over them there on a multisampled
/// target.
#[test]
fn a_floor_does_not_draw_over_the_feet_on_it() {
    /// The share of stepped pixels allowed: with one depth a pixel for a floor
    /// and what stands on it each view has 0.002 of them.
    const SMOOTH: f64 = 0.0004;
    let stands = |dims: [u32; 3], slot, [x, y, z]: [f64; 3]| {
        let pose = VoxelBodyPose::at(WorldPos::new(x, y, z));
        Cells::new(dims, |_| Some((slot, 0))).body().with_pose(pose)
    };
    let mut bodies = vec![stands([80, 2, 80], PLAIN, [-4.0, -0.2, -8.0])];
    bodies.extend((0..12).map(|index| {
        let (column, row) = (f64::from(index % 4), f64::from(index / 4));
        stands(
            [6, 6, 6],
            GLOWING,
            [-2.6 + 1.3 * column, 0.0, -2.0 - 1.4 * row],
        )
    }));
    let [mut volumes, mut meshes] = drawn_both_ways(&bodies, 4);
    for (index, yaw) in [-14.0, 3.0, 21.0].into_iter().enumerate() {
        let view = camera([0.1 + index as f64 * 0.3, 1.5, 1.2], yaw, -16.0);
        let (_, mesh) = meshes.render(&view);
        let (_, volume) = volumes.render(&view);
        keep(&format!("feet-{index}"), &volume);
        keep(&format!("feet-cubes-{index}"), &mesh);
        let stepped = stepped_fraction(&volume, &mesh);
        assert!(stepped < SMOOTH, "view {index} differs in {stepped}");
    }
}

/// Two holes in the corridor and a band of its floor painted, its box the same
/// after as before.
fn carve(shown: &mut Shown) {
    let hole = |cell: &LocalVoxelCoord| {
        let [x, y, z] = cell.to_array();
        (x == 17 && (4..13).contains(&y) && (3..11).contains(&z)) || (z == 20 && x < 5 && y > 2)
    };
    let destroyed: Vec<_> = shown.body().solid().iter().filter(hole).collect();
    let repainted = shown
        .body()
        .solid()
        .iter()
        .filter(|cell| cell.to_array()[1] == 0 && cell.to_array()[2] == 22)
        .map(|cell| (cell, VoxelValue::solid_raw(GLOWING)))
        .collect();
    let bounds = shown.body().occupied();
    shown.commit(VoxelBodyPlan {
        destroyed,
        repainted,
        ..VoxelBodyPlan::default()
    });
    assert_eq!(shown.body().occupied(), bounds, "the box stays");
}

#[test]
fn a_carved_volume_draws_as_its_cells_now_are() {
    let mut shown = Shown::new(corridor().body().with_pose(tilted()));
    let views = views();
    // Drawn whole first, so what is kept from frame to frame is stale.
    for view in &views {
        shown.harness.render(view);
    }
    let before = shown.harness.render(&views[0]).1;
    carve(&mut shown);
    let meshes = drawn_as_cubes(shown.body(), &views);
    for (index, (view, mesh)) in views.iter().zip(&meshes).enumerate() {
        let (_, volume) = shown.harness.render(view);
        let (_, fresh) = shown.harness.render_fresh(view);
        keep(&format!("carved-{index}"), &volume);
        keep(&format!("carved-cubes-{index}"), mesh);
        let differing = differing_fraction(mesh, &volume);
        assert!(differing < EDGES, "view {index} differs in {differing}");
        assert_eq!(
            differing_pixels(&fresh, &volume),
            0,
            "a renderer given the scene now draws view {index} as the running one"
        );
    }
    let after = shown.harness.render(&views[0]).1;
    assert!(differing_fraction(&before, &after) > 0.01);
}

/// A volume defined again as another of its id, larger and with its textures
/// elsewhere, is drawn as that by the nodes that draw it, as a renderer given
/// the scene now does, cells of a product's shader too.
#[test]
fn a_volume_in_place_of_another_draws_as_itself() {
    replaced(false);
    replaced(true);
}

/// A row of blocks with a corner off, `across` cells long, of the material of
/// `slot`.
fn stands(
    id: &str,
    slot: u16,
    across: u32,
    cell_size: f32,
    texture_origin: [i32; 3],
) -> RenderDiff {
    let RenderDiff::DefineVoxelVolume { mut volume } =
        volume(id, [across, 4, 4], |[x, y, z]| x % 5 + y + z < 8)
    else {
        unreachable!("it is defined")
    };
    (volume.cell_size, volume.texture_origin) = (cell_size, texture_origin);
    volume.materials = vec![format!("voxel-material/{slot}")];
    RenderDiff::DefineVoxelVolume { volume }
}

/// A volume in place of another whose cells have the first of a product's
/// shader draws whole while the shader is made, by the standard one, though
/// another now has the rows of the one it replaced.
#[test]
fn a_volume_in_place_of_another_is_whole_while_its_shader_is_made() {
    const STANDS: u64 = 60;
    let view = camera([0.4, 1.2, 1.6], 0.0, -45.0);
    let stage = || {
        let mut harness = staged(true);
        harness.apply(vec![
            stands("volume/stands", PLAIN, 4, 0.15, [0; 3]),
            volume_instance(STANDS, "volume/stands", [-0.6, FLOOR, -0.8], None),
            stands("volume/beside", PLAIN, 4, 0.15, [0; 3]),
        ]);
        harness.render(&view);
        harness
    };
    let another = vec![
        stands("volume/stands", MARKED, 60, 0.04, [0; 3]),
        stands("volume/other", GLOWING, 4, 0.1, [0; 3]),
    ];
    let mut standard = stage();
    standard.apply(another.clone());
    let standard = standard.render(&view).1;

    let mut harness = stage();
    drawn_by_a_product(&mut harness, &[MARKED], false);
    harness.settle = false;
    harness.apply(another);
    assert!(harness.renderer.preparation_readout().pending > 0);
    let waiting = harness.render(&view).1;
    keep("in-place-waiting", &waiting);
    assert_eq!(differing_pixels(&standard, &waiting), 0);
    harness.renderer.settle_prepared();
    let shaded = harness.render(&view).1;
    assert!(differing_fraction(&standard, &shaded) > 0.01);
    let fresh = harness.render_fresh(&view).1;
    assert_eq!(differing_pixels(&fresh, &shaded), 0);
}

fn replaced(shaded: bool) {
    const STANDS: u64 = 60;
    let view = camera([0.4, 1.2, 1.6], 0.0, -45.0);
    let mut harness = staged(true);
    if shaded {
        drawn_by_a_product(&mut harness, &[MARKED], false);
    }
    let defined = |size, origin| stands("volume/stands", MARKED, 4, size, origin);
    harness.apply(vec![
        defined(0.15, [0; 3]),
        volume_instance(STANDS, "volume/stands", [0.0, FLOOR, -0.8], None),
    ]);
    let mut before = harness.render(&view).1;
    for (what, size, origin) in [
        ("larger", 0.3, [0; 3]),
        ("elsewhere", 0.3, [1, 0, 1]),
        ("as it was", 0.15, [0; 3]),
    ] {
        harness.apply(vec![defined(size, origin)]);
        let (_, now) = harness.render(&view);
        let (_, fresh) = harness.render_fresh(&view);
        keep(&format!("in-place-{shaded}-{what}"), &now);
        let differing = differing_pixels(&fresh, &now);
        assert_eq!(differing, 0, "{what}, a product's shader: {shaded}");
        let changed = differing_fraction(&before, &now);
        assert!(changed > 0.01, "{what}: {changed} of the picture changes");
        before = now;
    }
}

/// Whether a solid cell of `body` stands between two points, a hair from
/// either aside.
fn between(body: &VoxelBody, from: Vec3, to: Vec3) -> bool {
    const STEPS: u32 = 1500;
    let size = body.dims().to_array();
    (4..STEPS - 4).any(|step| {
        let at = from.lerp(to, step as f32 / STEPS as f32).as_dvec3();
        let local = body.pose().to_local(WorldPos::new(at.x, at.y, at.z));
        let cell = local.map(|at| (at / CELL).floor());
        let inside = (0..3).all(|axis| cell[axis] >= 0.0 && cell[axis] < f64::from(size[axis]));
        let [x, y, z] = cell.map(|at| at as u32);
        inside && body.solid().contains(LocalVoxelCoord::new(x, y, z))
    })
}

/// Where the floor is lit, seen from two sides: whether the sun and the lamp
/// reach each point of it the picture was looked at in, by the body's cells.
/// (The shadow maps of a mesh of the same cells leak at its inside corners.)
fn floor_light(shown: &mut Shown, what: &str) -> Vec<(bool, bool)> {
    const PITCH: f32 = -36.0;
    let mut lit = Vec::new();
    let (mut right, mut dark) = (0, 0);
    for (index, (eye, yaw)) in [([4.0f32, 3.0, 3.5], -48.0f32), ([-3.6, 2.6, 3.0], 48.0)]
        .into_iter()
        .enumerate()
    {
        let view = camera(eye.map(f64::from), f64::from(yaw), f64::from(PITCH));
        // The shadows of what stands still are kept from frame to frame.
        for _ in 0..3 {
            shown.harness.render(&view);
        }
        let picture = shown.harness.render(&view).1;
        keep(&format!("shadows-{what}-{index}"), &picture);
        assert_eq!(
            differing_pixels(&shown.harness.render_fresh(&view).1, &picture),
            0,
            "{what}: a renderer given the scene now draws the running one's shadows"
        );
        let turn =
            Quat::from_rotation_y(-yaw.to_radians()) * Quat::from_rotation_x(PITCH.to_radians());
        let (eye, focal) = (Vec3::from(eye), 90.0 / 30f32.to_radians().tan());
        for y in (2..HEIGHT).step_by(4) {
            for x in (2..WIDTH).step_by(4) {
                let across = (x as f32 + 0.5 - 160.0) / focal;
                let way = turn * Vec3::new(across, (89.5 - y as f32) / focal, -1.0);
                let at = eye + way * ((FLOOR - eye.y) / way.y);
                let on_floor = way.y < 0.0 && at.x.abs() < 7.9 && at.z.abs() < 7.9;
                if !on_floor || between(shown.body(), eye, at) {
                    continue;
                }
                let sun = !between(shown.body(), at, at - Vec3::from(SUN) * 6.0);
                let lamp = !between(shown.body(), at, LAMP.into());
                let shows = rgb(&picture, (x, y)).iter().sum::<i32>() > 60;
                right += usize::from(shows == (sun || lamp));
                dark += usize::from(!sun && !lamp);
                lit.push((sun, lamp));
            }
        }
    }
    let share = right as f64 / lit.len() as f64;
    assert!(dark > 100, "{what}: {dark} points of the floor are dark");
    assert!(share > 0.97, "{what}: {share} of the floor is lit as it is");
    lit
}

#[test]
fn a_carved_volumes_shadows_let_the_light_through() {
    let body = corridor().body().with_pose(tilted());
    let mut shown = Shown::on(shadowed(), body);
    let whole = floor_light(&mut shown, "whole");
    carve(&mut shown);
    let carved = floor_light(&mut shown, "carved");
    let count = |lit: &[(bool, bool)], of: fn(&(bool, bool)) -> bool| {
        lit.iter().filter(|light| of(light)).count()
    };
    for (light, of) in [
        ("sun", (|lit| lit.0) as fn(&(bool, bool)) -> bool),
        ("lamp", |lit| lit.1),
    ] {
        let (before, after) = (count(&whole, of), count(&carved, of));
        assert!(
            after > before + 10,
            "the {light} reaches {before}, then {after}"
        );
    }
}

/// What falls after a hit redraws its own shadow, not the body's it fell off.
#[test]
fn an_edited_volume_stays_in_its_lights_cached_shadows() {
    const CRATE: u64 = 9;
    let body = corridor().body().with_pose(tilted());
    let mut shown = Shown::on(shadowed(), body);
    let place = |y: f32| transform([0.4, y, 1.4], 0.0, [1.0; 3]);
    shown.harness.apply(vec![
        RenderDiff::Destroy {
            handle: RenderHandle::new(1),
        },
        static_mesh(
            "static-mesh/crate",
            box_mesh([-0.1; 3], [0.1; 3], |_| 0),
            "material/floor",
        ),
        instance(CRATE, None, "static-mesh/crate", place(0.5)),
    ]);
    let view = camera([4.0, 3.0, 3.5], -48.0, -36.0);
    shown.harness.render(&view);
    let fall = |shown: &mut Shown, y: f32| {
        shown.harness.apply(vec![RenderDiff::Update {
            handle: RenderHandle::new(CRATE),
            transform: Some(place(y)),
            material: None,
            visible: None,
            metadata: None,
        }]);
        let picture = shown.harness.render(&view).1;
        let (fresh, _) = shown.harness.fresh(&view);
        let anew = shown.harness.target.read_rgba(&shown.harness.gpu);
        assert_eq!(differing_pixels(&anew, &picture), 0, "at {y}");
        (shown.harness).assert_shadow_maps(&fresh, &format!("at {y}"));
        shown.harness.renderer.shadow_report()
    };
    fall(&mut shown, 0.4);
    carve(&mut shown);
    let edited = fall(&mut shown, 0.3);
    assert!(edited.rendered_casters > edited.rendered_layers);
    let after = fall(&mut shown, 0.2);
    assert!(after.rendered_layers > 0);
    assert_eq!(after.rendered_casters, after.rendered_layers, "{after:?}");
}

/// A wall of cells hides the crates behind it as a wall of cubes does, a
/// crate shows in the frame a hole is cut before it, and through a grate at
/// once: the picture is the one drawn without the test, sample for sample.
#[test]
fn a_volume_hides_what_is_behind_it_until_it_is_cut() {
    const CRATE: &str = "static-mesh/volume-crate";
    const CRATES: u64 = 12;
    let wall = || Cells::new([40, 24, 2], |_| Some((PLAIN, 0))).body();
    let barred = || {
        let barred = |[x, y, _]: [u32; 3]| (8..32).contains(&x) && (4..20).contains(&y);
        Cells::new([40, 24, 2], |at| {
            Some((if barred(at) { GRATE } else { PLAIN }, 0))
        })
        .body()
    };
    let view = camera([2.0, 1.2, 6.0], 0.0, 0.0);
    for samples in [1, 4] {
        let stage = |occlusion| {
            let mut harness = Harness::new(options(RendererSettingsDescriptor {
                occlusion_culling: occlusion,
                ..RendererSettingsDescriptor::DEFAULT
            }));
            harness.target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, samples);
            stage(&mut harness);
            glazed(&mut harness, true);
            let mut ops = vec![static_mesh(
                CRATE,
                box_mesh([-0.1; 3], [0.1; 3], |_| 0),
                "material/plain",
            )];
            ops.extend((0..CRATES).map(|index| {
                let at = [0.9 + index as f32 * 0.2, 1.2, -2.0];
                instance(900 + index, None, CRATE, transform(at, 20.0, [1.0; 3]))
            }));
            harness.apply(ops);
            harness
        };
        for (what, body) in [("wall", wall()), ("barred", barred())] {
            let mut shown =
                [false, true].map(|occlusion| Shown::on(stage(occlusion), body.clone()));
            let frames = |what: &str, shown: &mut [Shown; 2]| {
                let [plain, culled] = shown.each_mut().map(|it| it.harness.render(&view).1);
                assert_eq!(
                    differing_fraction(&plain, &culled),
                    0.0,
                    "{samples} samples: {what}"
                );
                shown[1].harness.renderer.gpu_readout().gpu_culling
            };
            for _ in 0..3 {
                frames(what, &mut shown);
            }
            let culling = frames(what, &mut shown);
            if culling.refused.is_some() {
                return;
            }
            let hidden = if what == "wall" { CRATES as u32 } else { 0 };
            assert_eq!(
                culling.occluded, hidden,
                "{samples} samples: {what}: {culling:?}"
            );
            for shown in &mut shown {
                let hole = |cell: &LocalVoxelCoord| {
                    let [x, y, _] = cell.to_array();
                    (10..20).contains(&x) && (6..18).contains(&y)
                };
                let destroyed = shown.body().solid().iter().filter(hole).collect();
                shown.commit(VoxelBodyPlan {
                    destroyed,
                    ..VoxelBodyPlan::default()
                });
            }
            frames("a hole is cut", &mut shown);
            assert!(frames("a hole is cut", &mut shown).occluded < CRATES as u32);
        }
    }
}

/// Volumes behind a wall hide nothing and keep no faces while it hides them,
/// and are whole in the very frame the camera comes round it: each picture is
/// the one drawn without the test, with ambient occlusion's depth before it
/// or not, and with a wall whose cells a product's shader shades.
#[test]
fn volumes_that_come_into_view_are_whole_in_that_frame() {
    let stands = |dims: [u32; 3], slot, [x, y, z]: [f64; 3]| {
        let pose = VoxelBodyPose::at(WorldPos::new(x, y, z));
        Cells::new(dims, |_| Some((slot, 0))).body().with_pose(pose)
    };
    let mut bodies = vec![stands([40, 24, 2], PLAIN, [0.0, -1.0, 0.0])];
    bodies.extend((0..5).map(|index| {
        let x = 0.8 + 0.5 * f64::from(index);
        stands([3, 6 + 2 * index, 3], GLOWING, [x, -1.0, -2.0])
    }));
    let before = camera([2.0, 0.2, 5.0], 0.0, 0.0);
    // Past the wall's end, so that the row behind it and its edge show.
    let beside = camera([6.5, 0.6, 0.6], -62.0, -8.0);
    for (samples, ambient_occlusion, shaded) in [
        (1, AmbientOcclusionMode::Disabled, false),
        (1, AmbientOcclusionMode::ScreenSpace, false),
        (1, AmbientOcclusionMode::ScreenSpace, true),
        (4, AmbientOcclusionMode::Disabled, false),
        (4, AmbientOcclusionMode::Disabled, true),
        (4, AmbientOcclusionMode::ScreenSpace, false),
    ] {
        let what = format!("{samples} samples, {ambient_occlusion:?}, shaded: {shaded}");
        let mut drawn = [false, true].map(|occlusion_culling| {
            let mut harness = Harness::new(options(RendererSettingsDescriptor {
                occlusion_culling,
                ambient_occlusion,
                ..RendererSettingsDescriptor::DEFAULT
            }));
            harness.target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, samples);
            stage(&mut harness);
            if shaded {
                drawn_by_a_product(&mut harness, &[PLAIN], false);
            }
            volumes_on(harness, &bodies)
        });
        let mut frame = |view: &RendererCompositionCamera, at: &str| {
            let [plain, culled] = drawn.each_mut().map(|harness| harness.render(view).1);
            keep(&format!("come-round-{samples}-{shaded}-{at}"), &culled);
            assert_eq!(differing_fraction(&plain, &culled), 0.0, "{what}: {at}");
            (culled, drawn[1].renderer.gpu_readout().gpu_culling)
        };
        for _ in 0..3 {
            frame(&before, "before the wall");
        }
        let (hidden, culling) = frame(&before, "before the wall");
        if culling.refused.is_some() {
            return;
        }
        assert!(culling.occluded >= 5, "{what}: {culling:?}");
        let (shown, _) = frame(&beside, "round it");
        let glowing = |frame: &[u8]| {
            (frame.as_chunks::<4>().0.iter())
                .filter(|pixel| pixel[1] > pixel[0].saturating_add(60))
                .count()
        };
        assert_eq!(glowing(&hidden), 0, "{what}");
        assert!(glowing(&shown) > 200, "{what}: {}", glowing(&shown));
        frame(&beside, "round it, a frame later");
        frame(&before, "back before the wall");
    }
}

/// A lamp in an open box of a room lights what its cells let it, though some
/// stand within half a metre: 18 cm from a wall, and in a cell of its own.
#[test]
fn a_volume_casts_right_by_a_lamp_as_the_faces_of_its_cells_do() {
    const UP: f32 = 3.5;
    let room = |cell: u16| {
        let cells = Cells::new([16, 12, 16], |[x, y, z]| {
            let shell = y == 0 || [x, z].iter().any(|at| [0, 15].contains(at));
            match [x, y, z] == [8, 6, 8] {
                true => Some((cell, 0)),
                false => shell.then_some((PLAIN, 0)),
            }
        });
        cells.body().with_pose(VoxelBodyPose {
            translation: WorldPos::new(-1.0, f64::from(FLOOR), -1.0),
            rotation: [0.0, 0.0, 0.0, 1.0],
        })
    };
    let view = camera([0.0, f64::from(UP), 0.0], 0.0, -89.99);
    let green = |picture: &[u8], x: f32, y: f32| {
        let across = (UP - y) * 2.0 * 30f32.to_radians().tan() / HEIGHT as f32;
        rgb(picture, ((160.0 + x / across) as u32, 90))[1]
    };
    let lamp_at = |what: &str, cell: u16, position: [f32; 3]| {
        let body = room(cell);
        let lit = || {
            let mut harness = shadowed();
            let lamp = LightDescriptor::Point {
                color: [1.0; 3],
                intensity: 6.0,
                enabled: true,
                position,
                range: Some(9.0),
                decay: 2.0,
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            };
            glazed(&mut harness, true);
            harness.apply(vec![
                RenderDiff::Destroy {
                    handle: RenderHandle::new(1),
                },
                RenderDiff::Destroy {
                    handle: RenderHandle::new(3),
                },
                RenderDiff::CreateLight {
                    handle: RenderHandle::new(3),
                    parent: None,
                    light: lamp,
                },
            ]);
            harness
        };
        let mesh = cubes_on(lit(), &body, std::slice::from_ref(&view)).remove(0);
        let volume = Shown::on(lit(), body.clone()).harness.render(&view).1;
        keep(&format!("near-{what}-volume"), &volume);
        keep(&format!("near-{what}-cubes"), &mesh);
        let differing = differing_fraction(&mesh, &volume);
        assert!(differing < 2.0 * EDGES, "{what}: {differing} differs");
        [volume, mesh]
    };
    let [by_wall, _] = lamp_at("wall", PLAIN, [-0.7, FLOOR + 0.9, 0.06]);
    let floor = FLOOR + CELL as f32;
    assert!(green(&by_wall, -0.4, floor) > 60, "the room");
    assert_eq!(green(&by_wall, -2.0, FLOOR), 0, "behind the wall");
    let [in_cell, _] = lamp_at("cell", PLAIN, [0.06, FLOOR + 0.81, 0.06]);
    assert!(green(&in_cell, -0.6, floor) > 60, "around the cell");
    // Its light falls through the holes of a grate under it, whose far bars,
    // turned from the lamp, throw no shadow of their own.
    let over = [0.06, FLOOR + 1.1, 0.06];
    let [cell, grate] = [PLAIN, GRATE].map(|cell| {
        lamp_at(&format!("over-{cell}"), cell, over).map(|picture| {
            let dark = |at: &(u32, u32)| rgb(&picture, *at)[1] == 0;
            (150..180)
                .flat_map(|x| (75..115).map(move |y| (x, y)))
                .filter(dark)
                .count()
        })
    });
    assert_eq!(cell[0], cell[1], "under a cell");
    assert_eq!(grate[0], grate[1], "under a grate");
    assert!(
        cell[0] * 2 > grate[0] * 3,
        "{cell:?} under a cell, {grate:?} under a grate"
    );
}

/// A lamp in a room is in the box of the room's volume, but draws what is
/// within half a metre of it only where the volume has a cell so near.
#[test]
fn a_lamp_draws_a_volume_close_by_only_where_its_cells_are() {
    // The lamp is in the middle, over a post that ends three cells under it.
    let post = |cell: [u32; 3]| cell[0] == 8 && cell[2] == 8 && (1..5).contains(&cell[1]);
    let room = Cells::new([17, 16, 17], |cell| {
        let [x, y, z] = cell;
        let shell = y == 0 || [x, z].iter().any(|at| [0, 16].contains(at));
        (shell || post(cell)).then_some((PLAIN, 0))
    });
    let body = room.body().with_pose(VoxelBodyPose {
        translation: WorldPos::new(-1.0625, f64::from(FLOOR), -1.0625),
        rotation: [0.0, 0.0, 0.0, 1.0],
    });
    let mut harness = staged(true);
    harness.apply(vec![
        RenderDiff::Destroy {
            handle: RenderHandle::new(1),
        },
        RenderDiff::CreateLight {
            handle: RenderHandle::new(3),
            parent: None,
            light: LightDescriptor::Point {
                color: [1.0; 3],
                intensity: 6.0,
                enabled: true,
                position: [0.0, FLOOR + 1.0, 0.0],
                range: Some(9.0),
                decay: 2.0,
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
            },
        },
    ]);
    let view = camera([0.0, 2.5, 0.0], 0.0, -89.99);
    let without = harness.render(&view).0;
    let mut shown = Shown::on(harness, body);
    let (by_post, _) = shown.harness.render(&view);
    assert_eq!(by_post.shadow_layers, 6);
    assert!(by_post.shadow_casters > without.shadow_casters + 6);

    let destroyed = shown.body().solid().iter();
    let destroyed = destroyed.filter(|cell| post(cell.to_array())).collect();
    shown.commit(VoxelBodyPlan {
        destroyed,
        ..VoxelBodyPlan::default()
    });
    let (clear, picture) = shown.harness.render(&view);
    assert_eq!(clear.shadow_layers, 6);
    assert_eq!(clear.shadow_casters, without.shadow_casters + 6);
    let fresh = shown.harness.render_fresh(&view).1;
    assert_eq!(differing_pixels(&fresh, &picture), 0);
}

/// A slit narrower than a pixel, which a sample of it sees through and its
/// middle does not, shows what is behind it: the volume hides nothing there.
#[test]
fn a_volume_does_not_hide_what_a_sample_sees_past_it() {
    const PANEL: &str = "static-mesh/volume-panel";
    const PANELS: u32 = 9;
    /// Cells from one slit to the next.
    const APART: u32 = 11;
    let slitted = Cells::new([PANELS * APART + 1, 40, 1], |[x, _, _]| {
        (x % APART != APART / 2).then_some((PLAIN, 0))
    });
    // From here a cell is a third of a pixel wide.
    let view = camera([6.2, 2.5, 60.0], 0.0, 0.0);
    let frames = [false, true].map(|occlusion| {
        let mut harness = Harness::new(options(RendererSettingsDescriptor {
            occlusion_culling: occlusion,
            ..RendererSettingsDescriptor::DEFAULT
        }));
        harness.target = OffscreenTarget::new(&harness.gpu, WIDTH, HEIGHT, 4);
        stage(&mut harness);
        let mut glowing = material("material/panel", [1.0, 0.1, 0.1, 1.0], None);
        glowing.unlit = true;
        let mut ops = vec![
            RenderDiff::DefineMaterial { material: glowing },
            static_mesh(
                PANEL,
                box_mesh([-0.3, -1.5, -0.1], [0.3, 1.5, 0.1], |_| 0),
                "material/panel",
            ),
        ];
        ops.extend((0..PANELS).map(|index| {
            let slit = f64::from(index * APART + APART / 2) + 0.5;
            let at = [(slit * CELL) as f32, 2.5, -1.0];
            instance(
                900 + u64::from(index),
                None,
                PANEL,
                transform(at, 0.0, [1.0; 3]),
            )
        }));
        harness.apply(ops);
        let mut shown = Shown::on(harness, slitted.body());
        for _ in 0..3 {
            shown.harness.render(&view);
        }
        let frame = shown.harness.render(&view).1;
        keep(&format!("slits-{occlusion}"), &frame);
        frame
    });
    let red = |frame: &[u8]| {
        (frame.as_chunks::<4>().0.iter())
            .filter(|pixel| pixel[0] > pixel[1] + 20)
            .count()
    };
    assert!(red(&frames[0]) > 0, "no sample sees through a slit");
    assert_eq!(differing_fraction(&frames[0], &frames[1]), 0.0);
}

/// Pixels a frame shows something but the background in.
fn covered(frame: &[u8], background: &[u8]) -> Vec<bool> {
    frame
        .as_chunks::<4>()
        .0
        .iter()
        .zip(background.as_chunks::<4>().0)
        .map(|(pixel, background)| {
            (0..3).any(|channel| pixel[channel].abs_diff(background[channel]) > 24)
        })
        .collect()
}

#[test]
fn a_wall_one_cell_thick_never_opens_as_it_turns() {
    let slab = Cells::new([40, 24, 1], |_| Some((GLOWING, 0)));
    let mut shown = Shown::new(slab.body());
    let node = shown.projector.handle(shown.id).expect("shown");
    let mut mesh = staged(false);
    let scene = cubes(shown.body());
    let result = VoxelRenderProjector::default().project(
        &[VoxelProjectionInstance {
            instance_id: "slab".to_owned(),
            asset_id: "slab".to_owned(),
            transform: Transform::IDENTITY,
            scene: &scene,
        }],
        &BTreeMap::new(),
    );
    let root = result
        .frame
        .ops
        .iter()
        .find_map(|op| match op {
            RenderDiff::Create {
                handle,
                parent: None,
                ..
            } => Some(*handle),
            _ => None,
        })
        .expect("the slab's node");
    mesh.apply(result.frame.ops);
    let place = |handle, transform| RenderDiff::Update {
        handle,
        transform: Some(transform),
        material: None,
        visible: None,
        metadata: None,
    };
    let mut seen = 0;
    for step in 0..48 {
        // Through edge-on both ways, the eye moving past it.
        let yaw = step as f32 * 7.5 + 0.13;
        let at = transform([-2.0, 0.2, -1.0], yaw, [1.0; 3]);
        shown.harness.apply(vec![place(node, at)]);
        mesh.apply(vec![place(root, at)]);
        let view = camera([step as f64 * 0.05 - 1.2, 1.4, 4.0], 0.0, 2.0);
        let (_, volume) = shown.harness.render(&view);
        let (_, cubes) = mesh.render(&view);
        shown.harness.apply(vec![RenderDiff::Update {
            handle: node,
            transform: None,
            material: None,
            visible: Some(false),
            metadata: None,
        }]);
        let (_, background) = shown.harness.render(&view);
        shown.harness.apply(vec![RenderDiff::Update {
            handle: node,
            transform: None,
            material: None,
            visible: Some(true),
            metadata: None,
        }]);
        let (volume, cubes) = (covered(&volume, &background), covered(&cubes, &background));
        let width = WIDTH as usize;
        let inner = width + 1..volume.len() - width - 1;
        for (at, &drawn) in volume
            .iter()
            .enumerate()
            .filter(|(at, _)| inner.contains(at))
        {
            // Off the slab's outline by a pixel, both cover it.
            let around = [
                at - width - 1,
                at - width,
                at - width + 1,
                at - 1,
                at,
                at + 1,
            ]
            .into_iter()
            .chain([at + width - 1, at + width, at + width + 1]);
            if around.clone().all(|at| cubes[at]) {
                assert!(
                    drawn,
                    "step {step} shows through at {}, {}",
                    at % width,
                    at / width
                );
                seen += 1;
            }
            if around.clone().all(|at| !cubes[at]) {
                assert!(
                    !drawn,
                    "step {step} draws past it at {}, {}",
                    at % width,
                    at / width
                );
            }
        }
    }
    assert!(seen > 100_000, "{seen} pixels of the slab seen");
}

#[test]
fn a_volume_gives_back_what_it_held() {
    let mut shown = Shown::new(corridor().body());
    let view = camera([1.2, 1.6, 4.6], 10.0, -14.0);
    shown.harness.render(&view);
    let held = shown.harness.renderer.gpu_readout().volumes;
    // Two tiles along x and y and three along z, the last thin, and the
    // passage's middle tiles hold a floor at least.
    assert_eq!(held.volumes, 1);
    assert!((6..=12).contains(&held.slots_used), "{held:?}");
    assert_eq!(held.edits, 0);

    // One cell changes one brick of one tile.
    shown.commit(VoxelBodyPlan {
        destroyed: vec![LocalVoxelCoord::new(0, 3, 3)],
        ..VoxelBodyPlan::default()
    });
    let edited = shown.harness.renderer.gpu_readout().volumes;
    assert_eq!(edited.edits, 1);
    // Its cells, its bits and its tile's row.
    assert_eq!(edited.edited_bytes, 64 + 8 + 16);
    assert_eq!(edited.slots_used, held.slots_used);

    // A move is the node's alone.
    let id = shown.id;
    let moved = shown.projector.place(id, tilted()).collect();
    shown.harness.apply(moved);
    shown.harness.render(&view);
    let after = shown.harness.renderer.gpu_readout().volumes;
    assert_eq!(after, edited);

    // The top half goes: its tiles give their slots back.
    let destroyed = shown
        .body()
        .solid()
        .iter()
        .filter(|cell| cell.to_array()[1] == 16)
        .collect();
    shown.commit(VoxelBodyPlan {
        destroyed,
        ..VoxelBodyPlan::default()
    });
    let lowered = shown.harness.renderer.gpu_readout().volumes;
    assert!(lowered.slots_used < held.slots_used, "{lowered:?}");

    let ops = shown.projector.release(id);
    shown.harness.apply(ops);
    let empty = shown.harness.renderer.gpu_readout().volumes;
    assert_eq!((empty.volumes, empty.slots_used), (0, 0));
}

/// Nothing bounces, so the offline reference of the volume's light, its own
/// shade on itself included, is what the world pass draws of it.
#[test]
fn a_volume_gives_the_reference_the_surface_it_draws() {
    let body = corridor().body().with_pose(tilted());
    let mut bodies = VoxelBodies::default();
    let mut projector = VoxelBodyDrawings::new("body", 16, SurfaceMeshOptions::default());
    let id = bodies.insert(body);
    let (_turn, gpu) = ray_gpu();
    let mut harness = Harness::on(
        gpu,
        RendererOptions {
            default_world_lights: false,
            settings: RendererSettingsDescriptor {
                specular_antialiasing: false,
                shadows: true,
                ray_traced_shadows: true,
                ..RendererSettingsDescriptor::DEFAULT
            },
            ..RendererOptions::default()
        },
    );
    stage(&mut harness);
    let shown = bodies.get(id).expect("inserted");
    harness.apply(projector.show(
        id,
        shown,
        VoxelBodyLook::default(),
        VoxelBodyDrawing::Volume,
        None,
        |_| true,
    ));
    for view in [camera([1.2, 1.6, 4.6], 10.0, -14.0), views().remove(2)] {
        let light = harness.world_light(&view);
        let Some(reference) = harness.rows_reference(&view) else {
            return;
        };
        let (width, height) = (WIDTH / 2, HEIGHT / 2);
        let apart = light_apart(
            &light,
            &reference,
            width - 40..width + 40,
            height - 30..height + 30,
        );
        println!("volume: {apart}");
        // The live rays start further off a surface than the reference's, which
        // moves the edges of the shade by a part of a pixel.
        assert!(apart.abs() < 0.02, "{apart} apart");
    }
}

/// A constant-colour non-power-of-two mipmapped map (e.g. 63x64 packed into a
/// padded sub-rect) must stay constant across its wrap seam at coarse integer
/// and fractional LODs instead of sampling past the 1-texel gutter.
#[test]
fn non_power_of_two_mipmapped_constant_map_stays_constant_across_seam() {
    let mut harness = staged(false);
    let white_63x64 = vec![255u8; 63 * 64 * 4];
    let white_63 = harness.resources.filtered_texture(
        "texture/white-63x64",
        [63, 64],
        &white_63x64,
        TextureFilter::Linear,
        TextureWrap::Repeat,
    );
    // A second texture forces both maps into padded sub-rects (pad > 0) so
    // sampling past the 1-texel gutter would read zeroed atlas padding.
    let other_data = vec![0u8; 32 * 32 * 4];
    let other_tex = harness.resources.filtered_texture(
        "texture/other-32",
        [32, 32],
        &other_data,
        TextureFilter::Linear,
        TextureWrap::Repeat,
    );
    let mut mat = RenderMaterialDescriptor::plain(voxel_material_id(1));
    mat.unlit = true;
    mat.color = [1.0, 1.0, 1.0, 1.0];
    mat.texture = Some(white_63.id.clone());
    mat.voxel_surface = Some(VoxelSurfaceDescriptor {
        schema_version: 1,
        filter: TextureFilter::Linear,
        wrap: TextureWrap::Repeat,
        alpha_mode: VoxelSurfaceAlphaModeDescriptor::Opaque,
        mapping: VoxelSurfaceMappingDescriptor::Repeat {
            texture: white_63.id.clone(),
            texture_version: white_63.version,
            texture_identity: white_63.identity.clone().unwrap(),
            tile_scale_cells: [2.0, 2.0],
            tile_origin_cells: [0.0, 0.0],
        },
    });
    let mut other_mat = RenderMaterialDescriptor::plain(voxel_material_id(2));
    other_mat.unlit = true;
    other_mat.texture = Some(other_tex.id.clone());
    harness.apply(vec![
        RenderDiff::DefineTexture { texture: white_63 },
        RenderDiff::DefineTexture { texture: other_tex },
        RenderDiff::DefineMaterial { material: mat },
        RenderDiff::DefineMaterial {
            material: other_mat,
        },
    ]);

    // A wide flat wall of repeating 2-cell tiles (4.0m x 2.0m at CELL=0.125)
    // facing +Z so the camera covers many wrap seams across the center; one
    // back-row cell holds material 2 so both textures pack into padded sub-rects.
    let wall = Cells::new([32, 16, 2], |[x, y, z]| {
        if z == 1 {
            Some((1, 0))
        } else if x == 0 && y == 0 {
            Some((2, 0))
        } else {
            None
        }
    })
    .body()
    .with_pose(VoxelBodyPose::at(WorldPos::new(-2.0, -1.0, 0.0)));
    let mut shown = Shown::on(harness, wall);

    // Distances chosen to hit coarse integer and fractional LODs (~2.5, ~3.0, ~3.5)
    // while keeping the wall comfortably wider than the checked center band.
    for dist in [4.0_f64, 5.4_f64, 7.6_f64] {
        let view = camera([0.0, 0.0, dist], 0.0, 0.0);
        let (_, picture) = shown.harness.render(&view);
        // Sample the central band strictly inside the wall silhouette across
        // multiple wrap seams: every pixel must stay bright and uniform (no
        // seam darkening past the 1-texel gutter).
        let (cx, cy) = (WIDTH / 2, HEIGHT / 2);
        let first_off = (((cy - 4) * WIDTH + (cx - 12)) * 4) as usize;
        let expected = [
            picture[first_off],
            picture[first_off + 1],
            picture[first_off + 2],
        ];
        assert!(
            expected.iter().all(|&c| c >= 180),
            "distance {dist}: expected bright white wall, got {expected:?}"
        );
        let mut checked = 0usize;
        for py in (cy - 4)..=(cy + 4) {
            for px in (cx - 12)..=(cx + 12) {
                let off = ((py * WIDTH + px) * 4) as usize;
                let rgb = [picture[off], picture[off + 1], picture[off + 2]];
                for ch in 0..3 {
                    assert!(
                        rgb[ch].abs_diff(expected[ch]) <= 1,
                        "distance {dist}: seam darkened at ({px},{py}) -> {rgb:?} vs {expected:?}"
                    );
                }
                checked += 1;
            }
        }
        assert!(checked > 0);
    }
}
