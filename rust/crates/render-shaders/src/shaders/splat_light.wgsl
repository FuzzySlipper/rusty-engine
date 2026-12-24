// A lit splat run's composite (render-wgpu `splats.rs`, #10815): the run's
// layer lit per pixel by the world's lights (`rusty::lighting`
// `standard_radiance`: the sun through its cascades, clustered lights, the
// ambient light, the sky and probes) at the position its blended depth
// gives and the normal its Gaussians' normals blend to, the baked colour
// taken as the albedo, diffuse only. Every Gaussian along a ray is lit
// alike. A light floor keeps a share of the baked colour however dark the
// light. A pixel grid's block is averaged, lit once at its average, then
// snapped to its palette. Its vertex stage is `splats.wgsl` `vs_composite`.

#import rusty::view::frame
#import rusty::lighting::{standard_radiance, diffuse_wrap}
#ifdef RAY_SHADOWS
#import rusty::ray::ray_pixel
#endif
#import rusty::types::REACTIVE_OVERLAY
#import rusty::srgb::{srgb_to_linear, linear_to_srgb}
#import rusty::submerged::{submerged_surface, submerged_light_at}
#import rusty::fog_reach::fogged_premultiplied
#ifdef FOG_APART
#import rusty::distance_fog::{apart, hidden_at}
#endif
#import rusty::splat_layer::{layer, surface_layer, grid, normal_at, material_at, facing_normal, block_sums, snapped, layer_opacity, layer_ndc}

struct CompositeVarying {
    @builtin(position) position: vec4<f32>,
};

// The world position at target pixel `pixel` (its centre) and NDC depth.
fn world_at(pixel: vec2<f32>, depth: f32) -> vec3<f32> {
    let world = frame.inv_view_proj * vec4<f32>(layer_ndc(pixel), depth, 1.0);
    return world.xyz / world.w;
}

// A view-space normal turned to the world.
fn world_normal(view: vec3<f32>) -> vec3<f32> {
    return normalize(vec3<f32>(
        dot(grid.view_to_world[0].xyz, view),
        dot(grid.view_to_world[1].xyz, view),
        dot(grid.view_to_world[2].xyz, view),
    ));
}

// `color` (linear, the baked colour as albedo) lit at `position`, seen at
// `pixel`, facing `normal`, kept at least the floor's share of itself.
fn lit(pixel: vec2<i32>, color: vec3<f32>, normal: vec3<f32>, position: vec3<f32>, material: vec3<f32>) -> vec3<f32> {
    diffuse_wrap = grid.cutoff.w;
#ifdef RAY_SHADOWS
    ray_pixel = vec2<u32>(pixel);
#endif
    let radiance = standard_radiance(color, normal, position, material.y, material.z, material.x);
    return max(radiance, color * grid.cutoff.y);
}

// The layer at the fragment lit, premultiplied by its coverage, at the run's
// opacity.
fn lit_composite(position: vec4<f32>) -> vec4<f32> {
    let pixel = vec2<i32>(position.xy);
    let layered = textureLoad(layer, pixel, 0);
    if layered.a <= 0.0 {
        discard;
    }
    let display = clamp(layered.rgb / layered.a, vec3<f32>(0.0), vec3<f32>(1.0));
    let depth = textureLoad(surface_layer, pixel, 0).x / layered.a;
    let normal = world_normal(facing_normal(normal_at(pixel) / layered.a));
    let material = clamp(material_at(pixel) / layered.a, vec3<f32>(0.0), vec3<f32>(1.0));
    let color = lit(pixel, srgb_to_linear(display), normal, world_at(position.xy, depth), material);
    return vec4<f32>(color * layered.a, layered.a) * layer_opacity();
}

// The same behind the volumetric fog in front of the figure.
fn fogged_composite(position: vec4<f32>) -> vec4<f32> {
    let color = lit_composite(position);
    return fogged_premultiplied(color, vec3<f32>(position.xy, mean_depth(position)));
}

@fragment
fn fs_composite_lit(in: CompositeVarying) -> @location(0) vec4<f32> {
    return fogged_composite(in.position);
}

struct ReactiveComposite {
    @location(0) color: vec4<f32>,
    @location(1) motion: vec4<f32>,
};

@fragment
fn fs_composite_lit_reactive(in: CompositeVarying) -> ReactiveComposite {
    let color = fogged_composite(in.position);
    return ReactiveComposite(color, vec4<f32>(0.0, 0.0, REACTIVE_OVERLAY, color.a));
}

// The layer's depth at the fragment, where it covers any of it.
fn mean_depth(position: vec4<f32>) -> f32 {
    let pixel = vec2<i32>(position.xy);
    return textureLoad(surface_layer, pixel, 0).x / textureLoad(layer, pixel, 0).a;
}

struct SubmergedComposite {
    @location(0) color: vec4<f32>,
    @location(1) surface: vec4<f32>,
};

// As `splats.wgsl` `fs_composite_submerged`, lit.
@fragment
fn fs_composite_lit_submerged(in: CompositeVarying) -> SubmergedComposite {
    let color = lit_composite(in.position);
    let depth = mean_depth(in.position);
    let light = submerged_light_at(layer_ndc(in.position.xy), depth);
    return SubmergedComposite(vec4<f32>(color.rgb * light, color.a), submerged_surface(depth, color.a));
}

// As `splats.wgsl` `fs_composite_tested`, lit.
@fragment
fn fs_composite_lit_tested(in: CompositeVarying) -> DepthComposite {
    let color = fogged_composite(in.position);
    return DepthComposite(mean_depth(in.position), color);
}

@fragment
fn fs_composite_lit_tested_reactive(in: CompositeVarying) -> MotionComposite {
    let color = fogged_composite(in.position);
    return MotionComposite(mean_depth(in.position), color, vec4<f32>(0.0, 0.0, REACTIVE_OVERLAY, color.a));
}

struct Block {
    // Linear, opaque.
    color: vec3<f32>,
    depth: f32,
};

// The block under the fragment: the layer's coverage-weighted average
// colour, depth, normal and material, lit once at the block's centre, then
// snapped to the palette by its sRGB value. None (discarded) under the
// cutoff.
fn lit_block(position: vec4<f32>) -> Block {
    let sums = block_sums(position, true);
    if sums.color.a <= 0.0 || sums.color.a < grid.cutoff.x * sums.count {
        discard;
    }
    let display = clamp(sums.color.rgb / sums.color.a, vec3<f32>(0.0), vec3<f32>(1.0));
    let depth = sums.depth / sums.color.a;
    let centre = vec2<f32>(sums.corner) + 0.5 * f32(grid.block.z);
    let normal = world_normal(facing_normal(sums.normal / sums.color.a));
    let material = clamp(sums.material / sums.color.a, vec3<f32>(0.0), vec3<f32>(1.0));
    let color = lit(sums.corner, srgb_to_linear(display), normal, world_at(centre, depth), material);
    return Block(snapped(linear_to_srgb(color), color), depth);
}

struct DepthComposite {
    @builtin(frag_depth) depth: f32,
    @location(0) color: vec4<f32>,
};

// As `splats.wgsl` `shown_block`.
fn shown_block(block: Block, position: vec4<f32>) -> vec4<f32> {
    return fogged_premultiplied(vec4<f32>(block.color, 1.0) * layer_opacity(), vec3<f32>(position.xy, block.depth));
}

@fragment
fn fs_composite_grid_lit(in: CompositeVarying) -> DepthComposite {
    let block = lit_block(in.position);
    return DepthComposite(block.depth, shown_block(block, in.position));
}

struct SubmergedBlock {
    @builtin(frag_depth) depth: f32,
    @location(0) color: vec4<f32>,
    @location(1) surface: vec4<f32>,
};

@fragment
fn fs_composite_grid_lit_submerged(in: CompositeVarying) -> SubmergedBlock {
    let block = lit_block(in.position);
    let opacity = layer_opacity();
    let light = submerged_light_at(layer_ndc(in.position.xy), block.depth);
    return SubmergedBlock(block.depth, vec4<f32>(block.color * light, 1.0) * opacity,
        submerged_surface(block.depth, opacity));
}

struct MotionComposite {
    @builtin(frag_depth) depth: f32,
    @location(0) color: vec4<f32>,
    @location(1) motion: vec4<f32>,
};

@fragment
fn fs_composite_grid_lit_motion(in: CompositeVarying) -> MotionComposite {
    let block = lit_block(in.position);
    return MotionComposite(
        block.depth,
        shown_block(block, in.position),
        vec4<f32>(0.0, 0.0, REACTIVE_OVERLAY, 1.0),
    );
}

#ifdef FOG_APART
// As `splats.wgsl`'s.
struct ApartComposite {
    @builtin(frag_depth) depth: f32,
    @location(0) color: vec4<f32>,
    @location(1) motion: vec4<f32>,
    @location(2) fog_light: vec4<f32>,
    @location(3) fog_hidden_rg: vec4<f32>,
    @location(4) fog_hidden_ba: vec4<f32>,
};

fn apart_composite(color: vec4<f32>, position: vec4<f32>, depth: f32, mark: f32) -> ApartComposite {
    let left = apart(color, hidden_at(vec3<f32>(position.xy, depth)));
    return ApartComposite(depth, color, vec4<f32>(0.0, 0.0, REACTIVE_OVERLAY, mark), left.light, left.hidden_rg, left.hidden_ba);
}

@fragment
fn fs_composite_lit_apart(in: CompositeVarying) -> ApartComposite {
    let color = fogged_composite(in.position);
    return apart_composite(color, in.position, mean_depth(in.position), color.a);
}

@fragment
fn fs_composite_grid_lit_apart(in: CompositeVarying) -> ApartComposite {
    let block = lit_block(in.position);
    return apart_composite(shown_block(block, in.position), in.position, block.depth, 1.0);
}
#endif
