//! A voxel chunk's texture space far from the world origin (#11250): its
//! origin is the chunk's absolute place in cells, and at 110 km an f32 steps
//! 0.0078 cells, a large share of a texel, so triplanar texture edges combed.
//! The renderer keeps each part's texture origin below its material's period,
//! so chunks over 100 km out draw as the same chunks near zero with the same
//! tile phase, and the pattern runs on across the border between them.

mod support;

use render_model::*;
use render_wgpu::{encode_png, RendererOptions};
use support::*;

const CHUNK: f32 = 12.0;

/// Where the chunks' texture space starts: the #11246 canyon benches, and
/// the same place moved back by whole 24-cell periods (24 is a multiple of
/// both materials' repeats below).
const FAR: [f32; 3] = [110_250.0, 0.0, -36_920.0];
const NEAR: [f32; 3] = [18.0, 0.0, 16.0];

/// The two chunks' places in the scene, side by side under the camera.
const PLACES: [[f32; 3]; 2] = [[-CHUNK, -1.0, -CHUNK], [0.0, -1.0, -CHUNK]];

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

/// The two chunks under `ground`, their texture space from `base`, seen from
/// a metre above them looking down across their border.
fn draw(
    base: [f32; 3],
    ground: impl Fn(&TextureDescriptor) -> RenderMaterialDescriptor,
) -> Vec<u8> {
    let mut harness = Harness::new(RendererOptions::default());
    let texture =
        harness
            .resources
            .texture("texture/stripes", 128, 128, &stripes(), TextureWrap::Repeat);
    let material = ground(&texture);
    let mut ops = vec![
        RenderDiff::DefineTexture { texture },
        RenderDiff::DefineMaterial { material },
    ];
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
    harness.render(&camera([0.0, 0.0, -1.0], 0.0, -55.0)).1
}

/// A voxel surface repeating every 6 cells across and 8 down, as walked
/// ground does.
fn voxel_ground(texture: &TextureDescriptor) -> RenderMaterialDescriptor {
    RenderMaterialDescriptor {
        voxel_surface: Some(VoxelSurfaceDescriptor {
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
        }),
        triplanar: Some(MaterialTriplanarDescriptor { sharpness: 4.0 }),
        ..material("material/ground", [1.0; 4], Some(&texture.id))
    }
}

/// A standard triplanar material repeating its texture every 4 cells.
fn standard_ground(texture: &TextureDescriptor) -> RenderMaterialDescriptor {
    RenderMaterialDescriptor {
        triplanar: Some(MaterialTriplanarDescriptor { sharpness: 4.0 }),
        texture_transform: Some(MaterialTextureTransformDescriptor {
            scale: [0.25, 0.25],
            offset: [0.0, 0.0],
        }),
        ..material("material/ground", [1.0; 4], Some(&texture.id))
    }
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

fn assert_far_draws_as_near(
    name: &str,
    ground: impl Fn(&TextureDescriptor) -> RenderMaterialDescriptor,
) {
    let far = draw(FAR, &ground);
    let near = draw(NEAR, &ground);
    let (differing, largest) = difference(&far, &near, CHANNEL_TOLERANCE);
    let fraction = differing as f64 / f64::from(WIDTH * HEIGHT);
    eprintln!(
        "{name}: {differing} pixels differ by more than {CHANNEL_TOLERANCE} (largest {largest})"
    );
    if fraction > DIFFERING_FRACTION {
        let out = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../target/render-wgpu-screenshots");
        std::fs::create_dir_all(&out).unwrap();
        for (frame, rgba) in [("far", &far), ("near", &near)] {
            let png = encode_png(WIDTH, HEIGHT, rgba).unwrap();
            std::fs::write(out.join(format!("{name}-{frame}.png")), png).unwrap();
        }
        panic!(
            "{name}: chunks 110 km out draw unlike the same chunks near zero: {:.2}% of pixels differ \
             (limit {:.2}%), largest channel difference {largest}; frames in {}",
            fraction * 100.0,
            DIFFERING_FRACTION * 100.0,
            out.display()
        );
    }
    // The stripes cover the view, so the comparison sees their edges.
    let (striped, _) = difference(
        &near,
        &draw(NEAR, |texture| {
            material("material/ground", [1.0; 4], Some(&texture.id))
        }),
        40,
    );
    assert!(
        striped > 5_000,
        "{name}: the view shows too little of the pattern: {striped} pixels"
    );
}

#[test]
fn a_voxel_surface_110_km_out_draws_as_near_the_origin() {
    assert_far_draws_as_near("far-texture-space-voxel", voxel_ground);
}

#[test]
fn a_standard_triplanar_material_110_km_out_draws_as_near_the_origin() {
    assert_far_draws_as_near("far-texture-space-standard", standard_ground);
}
