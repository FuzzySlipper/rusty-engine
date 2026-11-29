//! Texture space far from the world origin (#11250, #11257). A voxel
//! chunk's texture space is its absolute place in cells, and a heightfield
//! tile's uvs are its absolute x and z: at 110 km an f32 steps 0.0078 cells,
//! a large share of a texel, so texture edges combed. Triplanar materials
//! keep each part's texture origin below their period (render-wgpu
//! `texture_period`); a chunk's mesh tile coordinates start at its origin
//! moved back by whole repeats (render-projection `chunk_tile_coordinates`);
//! a heightfield tile draws its uvs from its texture-space origin
//! (`PLANE_UVS`). So parts over 100 km out draw as the same parts near zero
//! with the same tile phase, and the pattern runs on across their borders.

mod support;
mod terrain;

use std::collections::BTreeMap;

use engine_spatial::{MaterialVoxel, SurfaceMeshOptions, SurfaceMode, VoxelCollisionScene};
use render_model::*;
use render_projection::{voxel_material_id, VoxelProjectionInstance, VoxelRenderProjector};
use render_wgpu::{encode_png, RendererOptions};
use support::*;
use terrain::Terrain;

const CHUNK: f32 = 12.0;

/// Where the chunks' texture space starts: the #11246 canyon benches, and
/// the same place moved back by whole 24-cell periods (24 is a multiple of
/// both materials' repeats below).
const FAR: [f32; 3] = [110_250.0, 0.0, -36_920.0];
const NEAR: [f32; 3] = [18.0, 0.0, 16.0];

/// The two chunks' places in the scene, side by side under the camera.
const PLACES: [[f32; 3]; 2] = [[-CHUNK, -1.0, -CHUNK], [0.0, -1.0, -CHUNK]];

/// Seen from a metre above the ground, looking down across it.
fn view() -> render_host_contracts::RendererCompositionCamera {
    camera([0.0, 0.0, -1.0], 0.0, -55.0)
}

/// A chunk's flat top, `CHUNK` square from its own origin, its texture space
/// starting at `base` plus its place.
fn chunk(base: [f32; 3], at: [f32; 3]) -> MeshPayloadDescriptor {
    let mut payload = payload(
        vec![
            0.0, 0.0, 0.0, 0.0, 0.0, CHUNK, CHUNK, 0.0, CHUNK, CHUNK, 0.0, 0.0,
        ],
        [0.0, 1.0, 0.0].repeat(4),
        vec![0.0; 8],
        vec![0, 1, 2, 0, 2, 3],
        &[(0, 6)],
    );
    payload.texture_space = Some(MeshTextureSpace {
        cell_size: 1.0,
        origin: std::array::from_fn(|axis| base[axis] + at[axis]),
        plane_uvs: false,
    });
    payload
}

/// Thin diagonal stripes: an edge every few texels, nearest filtered, where
/// any step of the sampled position shows.
fn stripes() -> Vec<u8> {
    const SIZE: u32 = 128;
    (0..SIZE * SIZE)
        .flat_map(|index| {
            let (x, y) = (index % SIZE, index / SIZE);
            if ((x + y) / 3).is_multiple_of(2) {
                [230, 220, 200, 255]
            } else {
                [40, 50, 70, 255]
            }
        })
        .collect()
}

/// A renderer holding the stripes texture.
fn striped() -> (Harness, TextureDescriptor) {
    let mut harness = Harness::new(RendererOptions::default());
    let texture =
        harness
            .resources
            .texture("texture/stripes", 128, 128, &stripes(), TextureWrap::Repeat);
    harness.apply(vec![RenderDiff::DefineTexture {
        texture: texture.clone(),
    }]);
    (harness, texture)
}

/// The two chunks under `ground`, their texture space from `base`.
fn draw(
    base: [f32; 3],
    ground: impl Fn(&TextureDescriptor) -> RenderMaterialDescriptor,
) -> Vec<u8> {
    let (mut harness, texture) = striped();
    let mut ops = vec![RenderDiff::DefineMaterial {
        material: ground(&texture),
    }];
    for (index, at) in PLACES.into_iter().enumerate() {
        let asset = format!("mesh/chunk-{index}");
        ops.push(static_mesh(&asset, chunk(base, at), "material/ground"));
        ops.push(instance(
            10 + index as u64,
            None,
            &asset,
            transform(at, 0.0, [1.0; 3]),
        ));
    }
    harness.apply(ops);
    harness.render(&view()).1
}

/// A voxel surface repeating every 6 cells across and 8 down, as walked
/// ground does.
fn voxel_surface(texture: &TextureDescriptor) -> VoxelSurfaceDescriptor {
    VoxelSurfaceDescriptor {
        schema_version: 1,
        filter: TextureFilter::Nearest,
        wrap: TextureWrap::Repeat,
        alpha_mode: VoxelSurfaceAlphaModeDescriptor::Opaque,
        mapping: VoxelSurfaceMappingDescriptor::Repeat {
            texture: texture.id.clone(),
            texture_version: texture.version,
            texture_content_hash: texture.content_hash.clone().expect("admitted"),
            tile_scale_cells: [6.0, 8.0],
            tile_origin_cells: [0.0, 0.0],
        },
    }
}

/// The voxel surface drawn from mesh tile coordinates.
fn voxel_ground(texture: &TextureDescriptor) -> RenderMaterialDescriptor {
    RenderMaterialDescriptor {
        voxel_surface: Some(voxel_surface(texture)),
        ..material("material/ground", [1.0; 4], Some(&texture.id))
    }
}

/// The voxel surface drawn from triplanar planes.
fn triplanar_voxel_ground(texture: &TextureDescriptor) -> RenderMaterialDescriptor {
    RenderMaterialDescriptor {
        triplanar: Some(MaterialTriplanarDescriptor { sharpness: 4.0 }),
        ..voxel_ground(texture)
    }
}

/// A standard material repeating its texture every 4 cells.
fn standard_ground(texture: &TextureDescriptor) -> RenderMaterialDescriptor {
    RenderMaterialDescriptor {
        texture_transform: Some(MaterialTextureTransformDescriptor {
            scale: [0.25, 0.25],
            offset: [0.0, 0.0],
        }),
        ..material("material/ground", [1.0; 4], Some(&texture.id))
    }
}

/// The standard material drawn from triplanar planes.
fn triplanar_standard_ground(texture: &TextureDescriptor) -> RenderMaterialDescriptor {
    RenderMaterialDescriptor {
        triplanar: Some(MaterialTriplanarDescriptor { sharpness: 4.0 }),
        ..standard_ground(texture)
    }
}

/// The same ground untextured: what the stripes are told apart from.
fn untextured(_: &TextureDescriptor) -> RenderMaterialDescriptor {
    material("material/ground", [1.0; 4], None)
}

/// A slab of ground voxels a layer thick, 24 cells square from `corner` (a
/// chunk corner), meshed as `mode` under `ground`, seen from a metre above
/// it through the instance's transform, so the camera stands near zero
/// however far out the voxels are.
fn draw_voxels(
    corner: [i64; 3],
    mode: SurfaceMode,
    ground: impl Fn(&TextureDescriptor) -> RenderMaterialDescriptor,
) -> Vec<u8> {
    const SIDE: i64 = 24;
    let voxels = (0..SIDE).flat_map(|x| {
        (0..SIDE).map(move |z| MaterialVoxel {
            state: 0,
            address: [corner[0] + x, corner[1], corner[2] + z],
            material_slot: 1,
        })
    });
    let scene = VoxelCollisionScene::from_material_voxels_with_mesh_options(
        1.0,
        8,
        voxels,
        SurfaceMeshOptions::with_mode(mode),
    )
    .expect("voxel scene");
    let (mut harness, texture) = striped();
    let mut material = ground(&texture);
    material.id = voxel_material_id(1);
    let materials = BTreeMap::from([(1, material)]);
    // The slab's top at y -1, its middle across x 0 and its near edge at z 0.
    let to_view = [
        -(corner[0] + SIDE / 2) as f32,
        -(corner[1] + 2) as f32,
        -(corner[2] + SIDE) as f32,
    ];
    let projected = VoxelRenderProjector::new()
        .project(
            &[VoxelProjectionInstance {
                instance_id: "ground".to_owned(),
                asset_id: "ground".to_owned(),
                transform: Transform {
                    translation: to_view,
                    ..Transform::IDENTITY
                },
                scene: &scene,
            }],
            &materials,
        )
        .expect("project voxel ground");
    harness.apply(projected.frame.ops);
    harness.render(&view()).1
}

/// Flat heightfield ground under `ground`, its tiles around `focus`, the
/// focus seen from a metre above.
fn draw_heightfield(
    focus: [f64; 2],
    ground: impl Fn(&TextureDescriptor) -> RenderMaterialDescriptor,
) -> Vec<u8> {
    let (mut harness, texture) = striped();
    let mut terrain = Terrain::new(|_, _| 0.0).placed([-focus[0] as f32, -1.0, -focus[1] as f32]);
    let mut ops = vec![RenderDiff::DefineMaterial {
        material: ground(&texture),
    }];
    ops.extend(terrain.settle(focus));
    harness.apply(ops);
    harness.render(&view()).1
}

/// Pixels whose channels differ by more than `tolerance`, and the largest
/// channel difference.
fn difference(a: &[u8], b: &[u8], tolerance: u8) -> (usize, u8) {
    let pixels = a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0);
    pixels.fold((0, 0), |(count, largest), (a, b)| {
        let worst = a
            .iter()
            .zip(b)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0);
        (count + usize::from(worst > tolerance), largest.max(worst))
    })
}

/// At most this channel difference counts as the same pixel, and at most
/// this share of pixels may differ: rasterization alone, none of the
/// texture's edges.
const CHANNEL_TOLERANCE: u8 = 2;
const DIFFERING_FRACTION: f64 = 0.001;

/// `far` draws as `near`, and `near` shows the stripes over much of the view
/// (it differs from `plain`, the same ground untextured), so the comparison
/// sees their edges.
fn assert_far_draws_as_near(name: &str, far: &[u8], near: &[u8], plain: &[u8]) {
    let (differing, largest) = difference(far, near, CHANNEL_TOLERANCE);
    let fraction = differing as f64 / f64::from(WIDTH * HEIGHT);
    let (striped, _) = difference(near, plain, 40);
    eprintln!(
        "{name}: {differing} pixels differ by more than {CHANNEL_TOLERANCE} (largest {largest}); \
         {striped} show the stripes"
    );
    let far_like_near = fraction <= DIFFERING_FRACTION;
    let shows_pattern = striped > 5_000;
    if far_like_near && shows_pattern {
        return;
    }
    let out = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../target/render-wgpu-screenshots");
    std::fs::create_dir_all(&out).unwrap();
    for (frame, rgba) in [("far", far), ("near", near), ("plain", plain)] {
        let png = encode_png(WIDTH, HEIGHT, rgba).unwrap();
        std::fs::write(out.join(format!("{name}-{frame}.png")), png).unwrap();
    }
    assert!(
        far_like_near,
        "{name}: ground 110 km out draws unlike the same ground near zero: {:.2}% of pixels differ \
         (limit {:.2}%), largest channel difference {largest}; frames in {}",
        fraction * 100.0,
        DIFFERING_FRACTION * 100.0,
        out.display()
    );
    panic!(
        "{name}: the view shows too little of the pattern ({striped} pixels); frames in {}",
        out.display()
    );
}

fn assert_far_chunks_draw_as_near(
    name: &str,
    ground: impl Fn(&TextureDescriptor) -> RenderMaterialDescriptor,
) {
    assert_far_draws_as_near(
        name,
        &draw(FAR, &ground),
        &draw(NEAR, &ground),
        &draw(NEAR, untextured),
    );
}

#[test]
fn a_triplanar_voxel_surface_110_km_out_draws_as_near_the_origin() {
    assert_far_chunks_draw_as_near("far-texture-space-voxel", triplanar_voxel_ground);
}

#[test]
fn a_standard_triplanar_material_110_km_out_draws_as_near_the_origin() {
    assert_far_chunks_draw_as_near("far-texture-space-standard", triplanar_standard_ground);
}

/// The canyon's chunk corner, 110 km out, and one near zero with the same
/// phase of the slab's 24-cell repeat and 8-cell chunks.
const FAR_CORNER: [i64; 3] = [110_240, 40, -36_928];
const NEAR_CORNER: [i64; 3] = [8, 16, 8];

fn assert_far_voxels_draw_as_near(name: &str, mode: SurfaceMode) {
    assert_far_draws_as_near(
        name,
        &draw_voxels(FAR_CORNER, mode, voxel_ground),
        &draw_voxels(NEAR_CORNER, mode, voxel_ground),
        &draw_voxels(NEAR_CORNER, mode, untextured),
    );
}

#[test]
fn cube_faces_110_km_out_draw_as_near_the_origin() {
    assert_far_voxels_draw_as_near("far-texture-space-cubes", SurfaceMode::GreedyCubes);
}

#[test]
fn a_smooth_surface_110_km_out_draws_as_near_the_origin() {
    assert_far_voxels_draw_as_near("far-texture-space-smooth", SurfaceMode::DualContouring);
}

/// The canyon's focus, and one near zero with the same phase of the tiles
/// (16 m in the outer ring) and of the materials' 4 m and 24 m repeats.
const FAR_FOCUS: [f64; 2] = [110_250.0, -36_920.0];
const NEAR_FOCUS: [f64; 2] = [18.0, 16.0];

fn assert_far_heightfield_draws_as_near(
    name: &str,
    ground: impl Fn(&TextureDescriptor) -> RenderMaterialDescriptor,
) {
    assert_far_draws_as_near(
        name,
        &draw_heightfield(FAR_FOCUS, &ground),
        &draw_heightfield(NEAR_FOCUS, &ground),
        &draw_heightfield(NEAR_FOCUS, untextured),
    );
}

#[test]
fn a_heightfield_tile_110_km_out_draws_its_uvs_as_near_the_origin() {
    assert_far_heightfield_draws_as_near("far-texture-space-heightfield", standard_ground);
}

#[test]
fn a_voxel_surface_heightfield_110_km_out_draws_as_near_the_origin() {
    assert_far_heightfield_draws_as_near("far-texture-space-heightfield-voxel", voxel_ground);
}
