#define_import_path rusty::material

// Group 1 of the world and shadow caster passes (`Layouts::material`). Maps a
// material lacks bind white and are only read under their feature. The
// product maps are a product shader's own textures (white when unset). The
// layer arrays hold a layered material's terrain layers, layer 0 its own base
// texture and normal map, one slice each at the largest layer's size
// (TERRAIN_LAYERS; a single white and flat slice otherwise), sampled with the
// albedo and normal samplers through `layer_params`.

#import rusty::types::{MaterialUniform, TerrainLayerUniform}

@group(1) @binding(0) var<uniform> material: MaterialUniform;
@group(1) @binding(1) var albedo: texture_2d<f32>;
@group(1) @binding(2) var albedo_sampler: sampler;
@group(1) @binding(3) var emissive_map: texture_2d<f32>;
@group(1) @binding(4) var emissive_sampler: sampler;
@group(1) @binding(5) var normal_map: texture_2d<f32>;
@group(1) @binding(6) var normal_sampler: sampler;
@group(1) @binding(7) var occlusion_map: texture_2d<f32>;
@group(1) @binding(8) var occlusion_sampler: sampler;
@group(1) @binding(9) var product_map_a: texture_2d<f32>;
@group(1) @binding(10) var product_sampler_a: sampler;
@group(1) @binding(11) var product_map_b: texture_2d<f32>;
@group(1) @binding(12) var product_sampler_b: sampler;
@group(1) @binding(13) var layer_albedo: texture_2d_array<f32>;
@group(1) @binding(14) var layer_normal: texture_2d_array<f32>;
@group(1) @binding(15) var<uniform> layer_params: TerrainLayerUniform;
