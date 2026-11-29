// Shadow caster pass: parts drawn into one shadow layer's depth, their
// vertices placed as the world pass places them (the wind, a product's
// `displace`). Only MASK materials and product shaders with a caster stage
// have a fragment stage: MASK discards below the cutoff (voxel surfaces
// remapped and triplanar planes blended as in the world pass), then a
// product's `cast_shadow` may discard.

#import rusty::types::{texture_space_position, Caster, Vertex}
#import rusty::view::{parts, instances, copies, copy_row, selected_copy, impostor_card, billboard, shadow_views, fade_toward_origin, morph_share, morph_normal}
#import rusty::material::{material, albedo, albedo_sampler}
#import rusty::surface::{transform_uv, voxel_uv, triplanar_uvs, triplanar_weights, hex_tiles, hex_texture}
#ifdef WIND
#import rusty::wind::{wind_displace, billboard_lean, billboard_row_uv, billboard_off_frame, billboard_whole_texels}
#endif
#ifdef SCATTER
#import rusty::lighting::snow_sunk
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
};

@vertex
fn vs_shadow(
    @location(0) mesh_position: vec3<f32>,
    @location(1) mesh_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
#ifdef MORPH
    @location(6) morph: vec3<f32>,
#endif
    @builtin(instance_index) instance: u32,
) -> VsOut {
#ifdef SCATTER_SELECTED
    let selected = selected_copy(instance);
    let part = selected.part;
    let row = selected.row;
#else
#ifdef SCATTER
    let scattered = copies[instance];
    let part = bitcast<u32>(scattered.tint.w);
    let row = copy_row(scattered);
#else
    let part = instances[instance];
    let row = parts[part];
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
    // A card facing the camera, showing the baked view nearest its direction.
    let card = impostor_card(row, mesh_position, material.parameters[0], material.parameters[1].x);
    let position = mesh_position;
    let normal = mesh_normal;
    var world = fade_toward_origin(row, card.world);
#else
#ifdef MORPH
    let share = morph_share(row, mesh_position);
    let position = mesh_position + vec3<f32>(0.0, morph.x * share, 0.0);
    let normal = normalize(mix(mesh_normal, morph_normal(morph), share));
    var world = (row.model * vec4<f32>(position, 1.0)).xyz;
#else
    let position = mesh_position;
    let normal = mesh_normal;
    var world = fade_toward_origin(row, (row.model * vec4<f32>(position, 1.0)).xyz);
#endif
#endif
#endif
#ifdef LAYER_WEIGHTS
    // The vertex colour holds layer weights.
    let alpha = 1.0;
#else
#ifdef VERTEX_OCCLUSION
    // The vertex colour's alpha holds occlusion.
    let alpha = 1.0;
#else
    let alpha = color.a;
#endif
#endif
#ifdef WIND
#ifdef BILLBOARD
    if !billboard_whole_texels() {
        world = wind_displace(world, row.model[3].xyz, alpha);
    }
#else
    world = wind_displace(world, row.model[3].xyz, alpha);
#endif
#endif
#ifdef SCATTER
    // A sinking copy's shadow sinks with the snow's amount: the shadow
    // layers cannot read the sky's layer they are drawn into.
    if material.weather.y > 0.5 {
        world = snow_sunk(world, row.model[3].xyz, 1.0);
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
    out.clip = shadow_views[layer.index].view_proj * vec4<f32>(world, 1.0);
    out.world_position = world;
#ifdef IMPOSTOR
    out.uv = card.uv;
#else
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
#endif
    out.part = part;
    out.alpha = alpha;
#ifdef TRIPLANAR
    out.texture_position = texture_space_position(parts[part], position);
    out.texture_normal = normal;
#endif
    return out;
}

fn base_alpha(surface_uv: vec2<f32>) -> f32 {
#ifdef VOXEL_SURFACE
    let uv = voxel_uv(surface_uv, material.tile, material.sample_rect);
#else
    let uv = surface_uv;
#endif
#ifdef STOCHASTIC_TILING
    return hex_texture(albedo, albedo_sampler, hex_tiles(transform_uv(material.base_uv_u, material.base_uv_v, uv)),
        material.factors.z).color.a;
#else
    return textureSampleLevel(albedo, albedo_sampler, transform_uv(material.base_uv_u, material.base_uv_v, uv), 0.0).a;
#endif
}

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
#endif
