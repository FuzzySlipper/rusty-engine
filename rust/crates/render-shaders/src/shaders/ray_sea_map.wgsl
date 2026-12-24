#define_import_path rusty::ray_sea_map

// The shape of the sea's map for rays, which `ocean_rays.wgsl` fills and
// `rusty::ray_sea` reads: squares around the camera, each twice as wide as
// the last (render-wgpu `ocean/rays.rs` `LEVELS`).

const SEA_LEVELS: u32 = 8u;
// How wide the finest is, in metres.
const SEA_NEAREST: f32 = 64.0;

// The metres between the texels of `level`, of `side` texels.
fn sea_cell(level: u32, side: u32) -> f32 {
    return SEA_NEAREST * f32(1u << level) / f32(side);
}
