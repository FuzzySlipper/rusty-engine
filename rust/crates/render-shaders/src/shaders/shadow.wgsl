// Shadow caster pass: parts drawn into one shadow layer's depth, their
// vertices placed as the world pass places them (the wind, a product's
// `displace`). Only MASK materials and product shaders with a caster stage
// have a fragment stage: MASK discards below the cutoff (voxel surfaces
// remapped and triplanar planes blended as in the world pass), then a
// product's `cast_shadow` may discard.

#import rusty::depth::depth_written
#import rusty::types::{texture_space_position, Caster, Vertex}
#import rusty::view::{parts, instances, whole_copy, copy_row, selected_copy, billboard, shadow_views, caster_clip, fade_toward_origin, fade_keep, dither, morph_share_at, morph_normal}
#ifdef MORPH
#import rusty::terrain::{morph_share, morphed}
#endif
#ifdef TERRAIN_PAGE
#import rusty::terrain::{terrain_vertex, terrain_color}
#ifdef SOFT_GROUND
#ifndef GROUND_PATCH
#import rusty::ground_marks::{soft_layers, soft_whole, soft_snow, ground_lift}
#import rusty::terrain::{terrain_weights, TERRAIN_WEIGHTS}
#import rusty::ground_patch::{ground_patched, PATCH_UNDER}
#endif
#endif
#endif
#ifdef GROUND_PATCH
#import rusty::ground_patch::patch_vertex
#endif
#ifdef CUBE_FACES
#import rusty::cubes::{cube_vertex, cube_position}
#endif
#import rusty::material::{material, albedo, albedo_sampler}
#import rusty::surface::{transform_uv, voxel_uv, triplanar_uvs, triplanar_weights, hex_tiles, hex_texture}
#ifdef IMPOSTOR
#import rusty::eye::projection_eye
#import rusty::card::{card_vertex, card_met}
#import rusty::wind::{CardLean, wind_card}
#endif
#ifdef WIND
#import rusty::wind::{wind_sway, billboard_lean, billboard_row_uv, billboard_off_frame, billboard_whole_texels}
#endif
#ifdef SCATTER
#import rusty::lighting::snow_sunk
#import rusty::ground_marks::trodden
#endif
#ifdef PRODUCT_CASTS
#import rusty::product::cast_shadow
#endif
#ifdef PRODUCT_DISPLACES
#import rusty::product::displace
#endif

struct Layer {
    index: u32,
};

@group(2) @binding(0) var<uniform> layer: Layer;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
#ifdef IMPOSTOR
    @location(5) world_position: vec3<f32>,
    // The card's ray and its views (`rusty::card::CardVertex`), and its
    // mesh's space to the world.
    @location(6) card_point: vec4<f32>,
    @location(7) @interpolate(flat) card_eye: vec4<f32>,
    @location(8) @interpolate(flat) card_cell: vec4<f32>,
    @location(9) @interpolate(flat) card_shares: vec4<f32>,
    @location(10) @interpolate(flat) turn_x: vec3<f32>,
    @location(11) @interpolate(flat) turn_y: vec3<f32>,
    @location(12) @interpolate(flat) turn_z: vec3<f32>,
#else ifdef CASTER_FRAGMENT
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) part: u32,
    @location(2) alpha: f32,
    @location(5) world_position: vec3<f32>,
#ifdef BILLBOARD
    // A lean in whole texels (`rusty::wind::billboard_lean`).
    @location(6) @interpolate(flat) lean_share: f32,
#endif
#ifdef TRIPLANAR
    @location(3) texture_position: vec3<f32>,
    @location(4) texture_normal: vec3<f32>,
#endif
#endif
};

@vertex
fn vs_shadow(
#ifdef TERRAIN_PAGE
    @builtin(vertex_index) vertex_index: u32,
#else ifdef GROUND_PATCH
    @builtin(vertex_index) vertex_index: u32,
#else ifdef CUBE_FACES
    @builtin(vertex_index) vertex_index: u32,
#else
    @location(0) mesh_position: vec3<f32>,
    @location(1) mesh_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
#ifdef MORPH
    @location(6) morph: vec3<f32>,
#endif
#endif
    @builtin(instance_index) instance: u32,
) -> VsOut {
#ifdef SCATTER_SELECTED
    let selected = selected_copy(instance);
    let part = selected.part;
    let row = selected.row;
#else
#ifdef SCATTER
    let scattered = whole_copy(instance);
    let part = bitcast<u32>(scattered.tint.w);
    let row = copy_row(scattered);
#else
#ifdef GROUND_PATCH
    let fine = patch_vertex(instance, vertex_index);
    let part = fine.part;
#else
    let part = instances[instance];
#endif
    let row = parts[part];
#endif
#endif
#ifdef GROUND_PATCH
    let mesh_position = fine.position;
    let mesh_normal = fine.normal;
    let uv = fine.uv;
    let color = fine.color;
#else ifdef TERRAIN_PAGE
    let tile = terrain_vertex(row, vertex_index);
    let mesh_position = tile.position;
    let mesh_normal = tile.normal;
    let uv = vec2<f32>(0.0);
    let color = terrain_color(tile);
#else ifdef CUBE_FACES
#ifdef SCATTER
    let there = 0.0;
#else
    // A light's map has all of what comes and of what goes.
    let there = row.instance.x * shadow_views[layer.index].origin.w;
#endif
#ifdef CASTER_FRAGMENT
    let cube = cube_vertex(row, vertex_index, there);
    let mesh_position = cube.position;
    let mesh_normal = cube.normal;
    let uv = cube.tile;
    let color = cube.color;
#else ifdef PRODUCT_DISPLACES
    let cube = cube_vertex(row, vertex_index, there);
    let mesh_position = cube.position;
    let mesh_normal = cube.normal;
    let uv = cube.tile;
    let color = cube.color;
#else ifdef WIND
    let cube = cube_vertex(row, vertex_index, there);
    let mesh_position = cube.position;
    let mesh_normal = cube.normal;
    let uv = cube.tile;
    let color = cube.color;
#else
    let mesh_position = cube_position(row, vertex_index, there);
    let mesh_normal = vec3<f32>(0.0);
    let uv = vec2<f32>(0.0);
    let color = vec4<f32>(1.0);
#endif
#endif
#ifdef BILLBOARD
    // As the world pass places it, so the depth is the picture's.
    var quad_position = mesh_position;
    var quad_uv = uv;
    var lean_share = 0.0;
#ifdef WIND
    let lean = billboard_lean(row, mesh_position, uv, billboard(row, mesh_position, material.parameters[2].zw).right);
    quad_position = lean.position;
    quad_uv = lean.uv;
    lean_share = lean.share;
#endif
    let position = mesh_position;
    let normal = mesh_normal;
    var world = fade_toward_origin(row, billboard(row, quad_position, material.parameters[2].zw).world);
#else
#ifdef IMPOSTOR
    // A card facing the light.
    var eye = projection_eye(shadow_views[layer.index].view_proj);
    eye = vec4<f32>(eye.xyz + (shadow_views[layer.index].origin.xyz - row.model[3].xyz) * eye.w, eye.w);
#ifdef WIND
    let lean = wind_card(row);
#else
    let lean = CardLean(vec3<f32>(0.0), 0.0);
#endif
    let card = card_vertex(row, mesh_position.xy, eye, lean, fade_keep(row));
    let position = mesh_position;
    let normal = mesh_normal;
    var world = card.world;
#else
#ifdef MORPH
#ifdef GROUND_PATCH
    let share = 0.0;
    let change = 0.0;
    let goal = mesh_normal;
#else ifdef TERRAIN_PAGE
    let share = morph_share(row.fade.xy, row.fade.zw, row.instance.xy, mesh_position.xz, tile.across);
    let change = tile.change;
    let goal = tile.goal;
#else
    let share = morph_share_at(row, mesh_position);
    let change = morph.x;
    let goal = morph_normal(morph);
#endif
    let position = morphed(mesh_position, change, share);
    let normal = normalize(mix(mesh_normal, goal, share));
    var world = (row.model * vec4<f32>(position, 1.0)).xyz;
#else
    let position = mesh_position;
    let normal = mesh_normal;
    var world = fade_toward_origin(row, (row.model * vec4<f32>(position, 1.0)).xyz);
#endif
#endif
#endif
#ifdef SOFT_GROUND
    // A view's depth has the soft ground as the world pass draws it; a
    // light's map, whose pipelines leave this out, has the ground under it,
    // so no mark lies in the shadow of ground it was pressed out of.
#ifdef GROUND_PATCH
    world = fine.world;
#else ifdef TERRAIN_PAGE
    if ground_patched(row, vertex_index) {
        world.y -= PATCH_UNDER;
    } else {
        // As `vs_world` has it.
        let up = normalize(mat3x3<f32>(row.normal_x.xyz, row.normal_y.xyz, row.normal_z.xyz) * normal).y;
        if (tile.flags & TERRAIN_WEIGHTS) != 0u {
            world.y += ground_lift(soft_snow(soft_layers(terrain_weights(tile), row.palette), world, up).depth.x, world);
        } else {
            world.y += ground_lift(soft_snow(soft_whole(), world, up).depth.x, world);
        }
    }
#endif
#endif
#ifdef VERTEX_OCCLUSION
    // The vertex colour's alpha holds occlusion.
    let alpha = 1.0;
#else
    let alpha = color.a;
#endif
#ifdef WIND
#ifdef BILLBOARD
    if !billboard_whole_texels() {
        world = wind_sway(world, row.model, alpha);
    }
#else
#ifdef IMPOSTOR
    world += card.leaned;
#else
    world = wind_sway(world, row.model, alpha);
#endif
#endif
#endif
#ifdef SCATTER
    // A sinking copy's shadow sinks with the snow's amount: the shadow
    // layers cannot read the sky's layer they are drawn into.
    if material.weather.y > 0.5 {
        world = snow_sunk(world, row.model[3].xyz, 1.0);
        // Its shadow stands as it stood, so no press redraws a light's map.
        if shadow_views[layer.index].origin.w > 0.0 {
            world = trodden(world, row.model[3].xyz);
        }
    }
#endif
#ifdef PRODUCT_DISPLACES
    var vertex: Vertex;
    vertex.world_position = world;
    vertex.world_normal = mat3x3<f32>(row.normal_x.xyz, row.normal_y.xyz, row.normal_z.xyz) * normal;
    vertex.position = position;
    vertex.normal = normal;
    vertex.uv = uv;
    vertex.color = color;
    vertex.origin = row.model[3].xyz;
    vertex.part = part;
    world = displace(vertex);
#endif
    var out: VsOut;
    out.clip = caster_clip(layer.index, world);
#ifdef IMPOSTOR
    out.world_position = world;
    out.card_point = card.point;
    out.card_eye = card.eye;
    out.card_cell = card.cell;
    out.card_shares = card.shares;
    out.turn_x = card.turn[0];
    out.turn_y = card.turn[1];
    out.turn_z = card.turn[2];
#else ifdef CASTER_FRAGMENT
    out.world_position = world;
#ifdef BILLBOARD
    out.uv = quad_uv;
    out.lean_share = lean_share;
#else
#ifdef PLANE_UVS
    out.uv = texture_space_position(parts[part], mesh_position).xz;
#else
    out.uv = uv;
#endif
#endif
    out.part = part;
    out.alpha = alpha;
#ifdef WIND
#ifdef MASK
    // Its flutter alone, as the world pass has it.
    out.alpha = 1.0;
#endif
#endif
#ifdef TRIPLANAR
    out.texture_position = texture_space_position(parts[part], position);
    out.texture_normal = normal;
#endif
#endif
    return out;
}

fn base_texel(surface_uv: vec2<f32>) -> vec4<f32> {
#ifdef VOXEL_SURFACE
    let uv = voxel_uv(surface_uv, material.tile, material.sample_rect);
#else
    let uv = surface_uv;
#endif
#ifdef STOCHASTIC_TILING
    return hex_texture(albedo, albedo_sampler, hex_tiles(transform_uv(material.base_uv_u, material.base_uv_v, uv)),
        material.factors.z).color;
#else
    return textureSampleLevel(albedo, albedo_sampler, transform_uv(material.base_uv_u, material.base_uv_v, uv), 0.0);
#endif
}

fn base_alpha(surface_uv: vec2<f32>) -> f32 {
    return base_texel(surface_uv).a;
}

#ifdef IMPOSTOR
// How far past the surface a card's depth is written, as a share of its
// pixel's width there: what a caster pipeline's bias is to a mesh, which a
// written depth does not get.
const CARD_BIAS: f32 = 1.5;

// A card casts what its mesh shows the light, at the mesh's depth.
@fragment
fn fs_shadow(in: VsOut) -> @builtin(frag_depth) f32 {
    let pixel = max(length(dpdx(in.card_point.xyz)), length(dpdy(in.card_point.xyz)));
    let card = card_met(in.card_point, in.card_eye, in.card_cell, in.card_shares, pixel);
    if card.coverage <= dither(in.clip.xy) {
        discard;
    }
    let ray = in.card_point.xyz * in.card_eye.w - in.card_eye.xyz;
    let offset = mat3x3<f32>(in.turn_x, in.turn_y, in.turn_z) * (card.offset + normalize(ray) * pixel * CARD_BIAS);
    return depth_written(caster_clip(layer.index, in.world_position + offset));
}
#else
#ifdef CASTER_FRAGMENT
@fragment
fn fs_shadow(in: VsOut) {
#ifdef TRIPLANAR
    let planes = triplanar_uvs(in.texture_position, in.texture_normal);
    let weights = triplanar_weights(in.texture_normal, material.factors.y);
    let texture_alpha = dot(vec3<f32>(base_alpha(planes[0]), base_alpha(planes[1]), base_alpha(planes[2])), weights);
#else
#ifdef BILLBOARD
#ifdef WIND
    let row_uv = billboard_row_uv(in.uv, in.lean_share);
    if billboard_off_frame(row_uv, in.lean_share) {
        discard;
    }
#else
    let row_uv = in.uv;
#endif
    let texture_alpha = base_alpha(row_uv);
#else
    let texture_alpha = base_alpha(in.uv);
#endif
#endif
    let alpha = parts[in.part].color.a * in.alpha * texture_alpha;
#ifdef MASK
    if alpha < material.alpha_cutoff {
        discard;
    }
#endif
#ifdef PRODUCT_CASTS
    var caster: Caster;
    caster.uv = in.uv;
    caster.world_position = in.world_position;
    caster.alpha = alpha;
    cast_shadow(caster);
#endif
}
#ifdef SHADOW_TINT
// Tinted sun-shadow transmittance for blended stained glass, multiplied into
// the cascade's sun-tint atlas (`shadows.rs`). Non-water blended materials
// store `shadow_transmission` in `material.water_absorption.rgb`.
@fragment
fn fs_shadow_tint(in: VsOut) -> @location(0) vec4<f32> {
#ifdef TRIPLANAR
    let planes = triplanar_uvs(in.texture_position, in.texture_normal);
    let weights = triplanar_weights(in.texture_normal, material.factors.y);
    let texel = base_texel(planes[0]) * weights.x + base_texel(planes[1]) * weights.y + base_texel(planes[2]) * weights.z;
#else
    let texel = base_texel(in.uv);
#endif
    let tint = mix(vec3<f32>(1.0), material.water_absorption.rgb * texel.rgb, texel.a);
    return vec4<f32>(tint, 1.0);
}
#endif
#endif
#endif
