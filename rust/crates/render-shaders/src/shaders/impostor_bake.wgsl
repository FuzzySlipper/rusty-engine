// A card's views baked (render-wgpu `impostor.rs`): the mesh drawn as a
// parallel projection from one of a grid of directions, at several samples a
// texel, each mesh group with its own material, into what `rusty::card`
// reads of it; then those samples averaged into the view's cell of the
// atlases (`fs_reduce`), and each level of the atlases into the next.
// Everything written is multiplied by its coverage, so averages stay right.

#import rusty::material::{material, albedo, albedo_sampler, normal_map, normal_sampler, occlusion_map, occlusion_sampler}
#import rusty::surface::{transform_uv, perturb_normal, voxel_uv, voxel_lod}

struct Bake {
    // The mesh's space to the view: x and y from -1 to 1, z toward it from
    // 1 at the back of the mesh to 0 at its front.
    view_proj: mat4x4<f32>,
    // The group's material colour (linear rgb).
    color: vec4<f32>,
    // x: the alpha cutoff (0: opaque), y: the light it lets through, as a
    // share of the most any of the mesh's groups does.
    params: vec4<f32>,
    // x: it has a normal map, y: an occlusion map (1) or one of occlusion,
    // roughness and metalness (2), z: the vertex colours' alpha is
    // occlusion, w: its uvs are cells of a voxel surface's tiles.
    maps: vec4<f32>,
};

@group(0) @binding(0) var<uniform> bake: Bake;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(perspective, centroid) normal: vec3<f32>,
    @location(2) @interpolate(perspective, centroid) color: vec4<f32>,
    @location(3) position: vec3<f32>,
    // `uv` where the triangle covers the pixel. Its middle, where `uv` is
    // taken, lies outside a needle thinner than the pixel, on whatever is
    // beside the needle in its map.
    @location(4) @interpolate(perspective, centroid) inside: vec2<f32>,
};

@vertex
fn vs_bake(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
) -> VsOut {
    var out: VsOut;
    out.clip = bake.view_proj * vec4<f32>(position, 1.0);
    out.uv = uv;
    out.inside = uv;
    out.normal = normal;
    out.color = color;
    out.position = position;
    return out;
}

struct BakeOut {
    @location(0) color: vec4<f32>,
    @location(1) normal: vec4<f32>,
    @location(2) surface: vec4<f32>,
    @builtin(sample_mask) mask: u32,
};

// The samples of the pass (render-wgpu `impostor::SAMPLES`).
const SAMPLES: u32 = 4u;

// How much finer than its pixels a view reads a map: by the pixels averaged
// into a texel's side (render-wgpu `impostor::SUPERSAMPLED`). A level whose
// texel is as wide as a pixel mixes a needle with what is beside it.
const FINER: f32 = 0.25;

// The samples a leaf covering `share` of a pixel takes: which, and how the
// remainder rounds, drawn from the pixel and the triangle's depth.
fn samples_of(share: f32, at: vec3<f32>) -> u32 {
    let word = bitcast<vec3<u32>>(vec3<f32>(at.xy, at.z * 977.0));
    var hash = word.x * 1664525u + word.y * 22695477u + word.z * 1013904223u;
    hash = (hash ^ (hash >> 15u)) * 2246822519u;
    hash = hash ^ (hash >> 13u);
    let covered = min(u32(share * f32(SAMPLES) + f32(hash & 1023u) / 1024.0), SAMPLES);
    let low = (1u << covered) - 1u;
    let turn = (hash >> 10u) & (SAMPLES - 1u);
    return ((low << turn) | (low >> (SAMPLES - turn))) & ((1u << SAMPLES) - 1u);
}

// Where a map's texels are, as the world pass reads them.
fn map_uv(to_u: vec4<f32>, to_v: vec4<f32>, uv: vec2<f32>) -> vec2<f32> {
    if bake.maps.w > 0.5 {
        return transform_uv(to_u, to_v, voxel_uv(uv, material.tile, material.sample_rect));
    }
    return transform_uv(to_u, to_v, uv);
}

// The texel of a map where the triangle covers the pixel. `at`: where it is
// in the pixel's middle, from which its level is taken.
fn map_texel(map: texture_2d<f32>, map_sampler: sampler, to_u: vec4<f32>, to_v: vec4<f32>, at: vec2<f32>, in: VsOut) -> vec4<f32> {
    let inside = map_uv(to_u, to_v, in.inside);
    if bake.maps.w > 0.5 {
        let size = vec2<f32>(textureDimensions(map));
        return textureSampleLevel(map, map_sampler, inside, voxel_lod(in.uv, material.tile, material.sample_rect, size));
    }
    return textureSampleGrad(map, map_sampler, inside, FINER * dpdx(at), FINER * dpdy(at));
}

@fragment
fn fs_bake(in: VsOut, @builtin(front_facing) front: bool) -> BakeOut {
    let uv = map_uv(material.base_uv_u, material.base_uv_v, in.uv);
    let texel = map_texel(albedo, albedo_sampler, material.base_uv_u, material.base_uv_v, uv, in);
    let normal_uv = map_uv(material.normal_uv_u, material.normal_uv_v, in.uv);
    let normal_texel = map_texel(normal_map, normal_sampler, material.normal_uv_u, material.normal_uv_v, normal_uv, in).rgb;
    let occlusion_uv = map_uv(material.occlusion_uv_u, material.occlusion_uv_v, in.uv);
    let occlusion_texel = map_texel(occlusion_map, occlusion_sampler, material.occlusion_uv_u, material.occlusion_uv_v, occlusion_uv, in).rgb;
    let across = fwidth(select(uv, in.uv / material.tile.xy, bake.maps.w > 0.5))
        * vec2<f32>(textureDimensions(albedo));
    let sharpened = clamp((texel.a - bake.params.x) / max(fwidth(texel.a), 1e-5) + 0.5, 0.0, 1.0);
    let geometric = normalize(in.normal);
    var normal = geometric;
    let mapped = perturb_normal(geometric, in.position, normal_uv, normal_texel, material.normal_scale);
    if bake.maps.x > 0.5 {
        normal = mapped;
    }
    if !front {
        normal = -normal;
    }
    var roughness = material.roughness;
    var occlusion = 1.0;
    if bake.maps.y > 0.5 {
        occlusion = 1.0 + material.factors.x * (occlusion_texel.r - 1.0);
    }
    if bake.maps.y > 1.5 {
        roughness *= occlusion_texel.g;
    }
    if bake.maps.z > 0.5 {
        occlusion *= in.color.a;
    }
    var out: BakeOut;
    out.mask = (1u << SAMPLES) - 1u;
    if bake.params.x > 0.0 {
        // Its sharpened edge while its texels are larger than a sample, the
        // share of it they cover where they are smaller.
        let share = mix(sharpened, texel.a, clamp(log2(max(max(across.x, across.y), 1.0)), 0.0, 1.0));
        out.mask = samples_of(share, in.clip.xyz);
    }
    out.color = vec4<f32>(texel.rgb * bake.color.rgb * in.color.rgb, 1.0);
    out.normal = vec4<f32>(normal * 0.5 + 0.5, bake.params.y);
    out.surface = vec4<f32>(in.clip.z, clamp(roughness, 0.0, 1.0), clamp(occlusion, 0.0, 1.0), 1.0);
    return out;
}

// Each texel the mean of `reduce.z` by `reduce.z` texels of the three
// textures, from `reduce.xy` plus the texel's place times that.
struct Reduce {
    // xy: where the first texel reads from, less where it is written times
    // the texels a side it takes; z: those texels.
    first: vec4<i32>,
};

@group(2) @binding(0) var<uniform> reduce: Reduce;
@group(2) @binding(1) var drawn_color: texture_2d<f32>;
@group(2) @binding(2) var drawn_normal: texture_2d<f32>;
@group(2) @binding(3) var drawn_surface: texture_2d<f32>;

@vertex
fn vs_reduce(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(corner * 2.0 - 1.0, 0.0, 1.0);
}

struct ReduceOut {
    @location(0) color: vec4<f32>,
    @location(1) normal: vec4<f32>,
    @location(2) surface: vec4<f32>,
};

@fragment
fn fs_reduce(@builtin(position) at: vec4<f32>) -> ReduceOut {
    let across = reduce.first.z;
    let corner = reduce.first.xy + vec2<i32>(at.xy) * across;
    var out: ReduceOut;
    for (var y = 0; y < across; y++) {
        for (var x = 0; x < across; x++) {
            let texel = corner + vec2<i32>(x, y);
            out.color += textureLoad(drawn_color, texel, 0);
            out.normal += textureLoad(drawn_normal, texel, 0);
            out.surface += textureLoad(drawn_surface, texel, 0);
        }
    }
    let share = 1.0 / f32(across * across);
    out.color *= share;
    out.normal *= share;
    out.surface *= share;
    return out;
}
