// The standard shader's world pass: parts drawn with their material and the
// pass's light rows into the view's linear HDR target, which the finish pass
// finishes (`rusty::finish`). Each material compiles the features it uses
// (`lib.rs` `Features`): UNLIT, MASK, VOXEL_SURFACE, NORMAL_MAP,
// EMISSIVE_MAP, OCCLUSION_MAP, TRIPLANAR, TERRAIN_LAYERS, STOCHASTIC_TILING,
// FLAT_SHADING, WIND, WATER, WATER_SCENE; and the mesh's
// streams: VERTEX_TANGENTS, LAYER_WEIGHTS (with TERRAIN_LAYERS), VERTEX_OCCLUSION, SKINNED,
// PRODUCT_DATA, WATER_BED (with WATER). A
// product shader (PRODUCT_SHADER) shades the surface in place of
// `rusty::shade`, and may place its vertices (PRODUCT_DISPLACES) and give
// their normals (PRODUCT_DISPLACES_NORMAL). Of a voxel volume's cells with such
// a shader (VOLUME) `volume_product.wgsl` has the stages, over what is here.
// With MOTION (a temporal stage's inputs, render-wgpu `motion.rs`) it also
// writes each fragment's motion to location 1 (`rusty::motion`). With GUIDES
// as well, the opaque passes write the surface's guides to locations 2 to 4
// (`OpaqueOut`).

#import rusty::depth::{depth_behind, depth_empty, depth_farther, depth_written}
#import rusty::types::{texture_space_position, Vertex}
#import rusty::view::{frame, parts, instances, whole_copy, copy_row, selected_copy, billboard, wind_lean, fade_mask, fade_samples, mask_coverage, foliage_coverage, foliage_share, fade_toward_origin, fade_keep, coverage_samples, morph_share_at, morph_normal, projected}
#ifdef IMPOSTOR
#import rusty::eye::projection_eye
#import rusty::card::{card_vertex, card_front, card_met, card_surface, CardMet, CardSurface}
#import rusty::lighting::{normal_accord, spread_roughness}
#import rusty::wind::{CardLean, wind_card}
#endif
#ifdef MORPH
#import rusty::terrain::{morph_share, morphed}
#endif
#ifdef TERRAIN_PAGE
#import rusty::terrain::{terrain_vertex, terrain_color, terrain_weights, terrain_bed, terrain_data}
#endif
#ifdef CUBE_FACES
#import rusty::cubes::{cube_vertex, cube_width}
#endif
#ifdef SCATTER
#import rusty::ground_marks::trodden
#endif
#ifdef SOFT_GROUND
#import rusty::ground_marks::{Soft, marked, step_marks, stepped, soft_layers, soft_whole, soft_snow, soft_facing, ground_lift}
#ifdef GROUND_PATCH
#import rusty::ground_patch::patch_vertex
#else ifdef TERRAIN_PAGE
#import rusty::ground_patch::{ground_patched, PATCH_UNDER}
#endif
#endif
#ifdef WIND
#import rusty::wind::{wind_sway, billboard_lean, billboard_row_uv, billboard_off_frame, billboard_whole_texels}
#endif
#ifdef MOTION
#ifdef MORPH
#import rusty::motion::previous_morph
#endif
#import rusty::motion::{previous_pixel, previous_model, previous_copy_model, motion_output, surface_motion_output, reactive_motion_output}
#import rusty::types::REACTIVE_WATER
#ifdef WIND
#import rusty::wind::wind_sway_at
#import rusty::motion::previous_time
#endif
#endif
#import rusty::material::{
    material,
    albedo,
    albedo_sampler,
    emissive_map,
    emissive_sampler,
    normal_map,
    normal_sampler,
    occlusion_map,
    occlusion_sampler,
    product_map_a,
    product_sampler_a,
    product_map_b,
    product_sampler_b,
    layer_albedo,
    layer_normal,
    layer_params,
}
#import rusty::surface::{
    transform_uv,
    voxel_uv,
    voxel_lod,
    layer_shares,
    perturb_normal,
    uv_frame,
    framed_normal,
    UvFrame,
    tangent_normal,
    triplanar_uvs,
    triplanar_weights,
    triplanar_normal,
    HexSample,
    HexTiles,
    hex_tiles,
    hex_texture,
    hex_normal, hex_data,
}
#import rusty::types::Surface
#import rusty::shade::standard_shade
#import rusty::lighting::{weathered, snow_sunk, copy_open_sky}
#ifdef GUIDES
#import rusty::lighting::environment_brdf
#endif
#ifdef SURFACE_KEPT
#import rusty::shade::guided
#endif
#ifdef REFERENCE
#import rusty::random::random_unit
#import rusty::types::{REFERENCE_SURFACE, REFERENCE_THROUGH, REFERENCE_UNLIT}
#endif
#ifdef WATER
#import rusty::scene_reflection::scene_depth
#import rusty::eye_water::{in_eye_water, through_eye_water}
#endif
#ifdef SCENE_COLOR
#import rusty::scene_reflection::{scene_reflection, viewport_of, target_pixel, scene_point, scene_color, scene_sampler}
#ifdef WATER
#import rusty::lighting::scene_along
#import rusty::scene_reflection::{scene_reflection_of, reflection_way}
#endif
#endif
#ifdef SCREEN_REFLECTION
#import rusty::scene_reflection::{reflection_viewport, reflection_pixel, reflection_face}
#import rusty::lighting::mirrored
#endif
#ifdef GLASS_REFRACTION
#import rusty::scene_reflection::{glass_behind, glass_over_scene}
#ifdef BLENDED_CELLS
var<private> face_glass_behind: vec4<f32>;
#endif
#endif
#ifdef RAY_SHADOWS
#import rusty::ray::ray_pixel
#else ifdef RAY_DIRECT
#import rusty::ray::ray_pixel
#endif
#import rusty::decals::decaled
#import rusty::fog_reach::fogged
#ifdef FOG_APART
#import rusty::distance_fog::{apart_straight, apart_of, hidden_at}
#endif
#ifdef SUBMERGED
#import rusty::submerged::{submerged_surface, submerged_light}
#endif
#ifdef PRODUCT_SHADER
#import rusty::product::shade
#endif
#ifdef PRODUCT_DISPLACES
#import rusty::product::displace
#endif
#ifdef PRODUCT_DISPLACES_NORMAL
#import rusty::product::displace_normal
#endif

// The view's screen-space ambient occlusion (`ambient_occlusion.wgsl`),
// sampled by target pixel; a 1×1 white map with strength 0 when it is off.
struct AmbientOcclusion {
    // x: strength (0 off); yz: 1 / target size (pixels).
    params: vec4<f32>,
};

// A water material draws blended, without the view's occlusion: its group 2
// is the opaque pass's copy (`rusty::scene_reflection`, render-wgpu
// `water.rs`). Refracting glass without screen reflections binds that same
// group 2 layout (`GLASS_SCENE`). A reflecting material (SCREEN_REFLECTION)
// binds the copy after the occlusion.
#ifndef WATER
#ifndef BLENDED_CELLS
#ifndef GLASS_SCENE
@group(2) @binding(0) var ambient_occlusion_map: texture_2d<f32>;
@group(2) @binding(1) var ambient_occlusion_sampler: sampler;
@group(2) @binding(2) var<uniform> ambient_occlusion: AmbientOcclusion;
#endif
#endif
#endif

struct VsOut {
#ifdef CUT_OUT
    // Its light draws where its depth, drawn before by another pipeline, is
    // equal.
    @invariant @builtin(position) clip: vec4<f32>,
#else
    @builtin(position) clip: vec4<f32>,
#endif
    @location(0) world_position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) @interpolate(flat) part: u32,
    // Within the triangle: past the edge of one seen from its side a colour
    // that changes along it runs far out of its range.
    @location(4) @interpolate(perspective, centroid) color: vec4<f32>,
#ifdef VERTEX_TANGENTS
    // World tangent; w: handedness, flipped under a mirroring model matrix.
    @location(5) tangent: vec4<f32>,
    @location(6) uv1: vec2<f32>,
#endif
#ifdef PRODUCT_DATA
    // The mesh's product data (`Surface.product_data`), at the tangent's
    // location: a mesh with it has no tangents.
    @location(5) product_data: vec4<f32>,
#endif
#ifdef WATER_BED
    // A water channel's depth over the drawn ground here, at the second uv
    // set's location: a channel has no tangents.
    @location(6) water_bed: f32,
#endif
#ifdef IMPOSTOR
    // The card's ray and its views (`rusty::card::CardVertex`).
    @location(5) card_point: vec4<f32>,
    @location(6) @interpolate(flat) card_eye: vec4<f32>,
    @location(7) @interpolate(flat) card_cell: vec4<f32>,
    @location(8) @interpolate(flat) card_shares: vec4<f32>,
#endif
#ifdef TRIPLANAR
    // Texture-space position and normal, which the planes project.
    @location(7) texture_position: vec3<f32>,
    @location(8) texture_normal: vec3<f32>,
#endif
#ifdef WATER
    // The clip position, for the pixel's place in the scene depth.
    @location(9) clip_position: vec4<f32>,
#endif
#ifdef LAYER_WEIGHTS
    // The mesh's sixteen terrain layer weights, in its palette's order
    // (`Part.palette`). Never with WATER or SCATTER, whose locations these
    // share (render-wgpu `apply.rs` drops it there).
    @location(9) layer_weights_0: vec4<f32>,
    @location(10) layer_weights_1: vec4<f32>,
    @location(11) layer_weights_2: vec4<f32>,
    @location(12) layer_weights_3: vec4<f32>,
#endif
#ifdef SOFT_GROUND
    // The soft ground here (`rusty::ground_marks::Soft`), at the locations
    // of a scatter copy, which has none.
    @location(13) soft_look: vec4<f32>,
    @location(14) soft_depth: vec4<f32>,
#endif
#ifdef SCATTER_SELECTED
    // The copy's share of the samples (`rusty::view::fade_mask`).
    @location(10) @interpolate(flat) fade: f32,
#endif
#ifdef SCATTER
    // The copy's own normal matrix (an impostor's, its turn): the fragment
    // stage's part row is its patch's, without the copy's turn.
    @location(11) @interpolate(flat) turn_x: vec3<f32>,
    @location(12) @interpolate(flat) turn_y: vec3<f32>,
    @location(13) @interpolate(flat) turn_z: vec3<f32>,
    // How open the sky is over the copy, for one that sinks under snow
    // (`rusty::lighting::copy_open_sky`).
    @location(14) @interpolate(flat) snow_open: f32,
#endif
#ifdef MOTION
    // Where the point stood in the previous frame (`rusty::motion`).
    @location(15) previous: vec4<f32>,
#endif
};

// The uv set (0 or 1) a slot reads; without the second stream, set 0.
fn slot_uv(in: VsOut, uv_set: u32) -> vec2<f32> {
#ifdef VERTEX_TANGENTS
    return select(in.uv, in.uv1, uv_set == 1u);
#else
    return in.uv;
#endif
}

#ifndef VOLUME
@vertex
fn vs_world(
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
#ifdef VERTEX_TANGENTS
    @location(4) tangent: vec4<f32>,
    @location(5) uv1: vec2<f32>,
#endif
#ifdef MORPH
    // Height change, target normal x and z.
    @location(6) morph: vec3<f32>,
#endif
#ifdef PRODUCT_DATA
    @location(8) product_data: vec4<f32>,
#endif
#ifdef WATER_BED
    // The bed depth (the water over the drawn ground) and its change by the
    // morph's end, as the water and the ground both morph.
    @location(13) water_bed: vec2<f32>,
#endif
#ifdef LAYER_WEIGHTS
    @location(9) layer_weights_0: vec4<f32>,
    @location(10) layer_weights_1: vec4<f32>,
    @location(11) layer_weights_2: vec4<f32>,
    @location(12) layer_weights_3: vec4<f32>,
#endif
#ifdef MOTION
#ifdef SKINNED
    // The skinned vertex in the previous frame's pose (render-wgpu
    // `animated.rs`): its position while the pose has not changed since.
    @location(7) previous_position: vec3<f32>,
#endif
#endif
#endif
    @builtin(instance_index) instance: u32,
) -> VsOut {
#ifdef SCATTER_SELECTED
    let selected = selected_copy(instance);
    let part = selected.part;
    let row = selected.row;
    let top = selected.top;
#else
#ifdef SCATTER
    let scattered = whole_copy(instance);
    let part = bitcast<u32>(scattered.tint.w);
    let row = copy_row(scattered);
    let top = scattered.detail.y;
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
#ifdef LAYER_WEIGHTS
    let layer_weights_0 = fine.weights_a;
    let layer_weights_1 = fine.weights_b;
    let layer_weights_2 = fine.weights_c;
    let layer_weights_3 = fine.weights_d;
#endif
#else ifdef TERRAIN_PAGE
    let tile = terrain_vertex(row, vertex_index);
    let mesh_position = tile.position;
    let mesh_normal = tile.normal;
    let uv = vec2<f32>(0.0);
#ifdef WATER_BED
    let color = vec4<f32>(1.0);
    let water_bed = terrain_bed(tile);
#else
    let color = terrain_color(tile);
#endif
#ifdef PRODUCT_DATA
    let product_data = terrain_data(tile);
#endif
#ifdef LAYER_WEIGHTS
    let weights = terrain_weights(tile);
    let layer_weights_0 = unpack4x8unorm(weights.x);
    let layer_weights_1 = unpack4x8unorm(weights.y);
    let layer_weights_2 = unpack4x8unorm(weights.z);
    let layer_weights_3 = unpack4x8unorm(weights.w);
#endif
#else ifdef CUBE_FACES
#ifdef SCATTER
    let there = 0.0;
#else
    let there = row.instance.x;
#endif
    let cube = cube_vertex(row, vertex_index, there);
    let mesh_position = cube.position;
    let mesh_normal = cube.normal;
    let uv = cube.tile;
    let color = cube.color;
#endif
#ifdef BILLBOARD
    var quad_position = mesh_position;
    var quad_uv = uv;
    var lean_share = 0.0;
#ifdef WIND
    let lean = billboard_lean(row, mesh_position, uv, billboard(row, mesh_position, material.parameters[2].zw).right);
    quad_position = lean.position;
    quad_uv = lean.uv;
    lean_share = lean.share;
#endif
    let quad = billboard(row, quad_position, material.parameters[2].zw);
    let position = mesh_position;
    let normal = mesh_normal;
    var world = fade_toward_origin(row, quad.world);
#else
#ifdef IMPOSTOR
    // A card facing the eye, whose fragments look through it into the views
    // baked of the mesh.
    var eye = projection_eye(frame.relative_view_proj);
    eye = vec4<f32>(eye.xyz + (frame.camera.xyz - row.model[3].xyz) * eye.w, eye.w);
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
    // Morphed already, as its cell's corners are.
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
    var world_normal = mat3x3<f32>(row.normal_x.xyz, row.normal_y.xyz, row.normal_z.xyz) * normal;
#ifdef BILLBOARD
    world_normal = quad.toward;
#endif
#ifdef SOFT_GROUND
#ifdef GROUND_PATCH
    let soft = fine.soft;
    world = fine.world;
#else
#ifdef LAYER_WEIGHTS
#ifdef TERRAIN_PAGE
    let own_soft = soft_layers(weights, row.palette);
#else
    let own_soft = soft_layers(vec4<u32>(pack4x8unorm(layer_weights_0), pack4x8unorm(layer_weights_1),
        pack4x8unorm(layer_weights_2), pack4x8unorm(layer_weights_3)), row.palette);
#endif
#else
    let own_soft = soft_whole();
#endif
    let rises = normalize(world_normal).y;
#ifdef TERRAIN_PAGE
    let soft = soft_snow(own_soft, world, rises);
    // The soft ground lies over the ground; where patches draw it, this quad
    // lies under both.
    if ground_patched(row, vertex_index) {
        world.y -= PATCH_UNDER;
    } else {
        world.y += ground_lift(soft.depth.x, world);
    }
#else
    let soft = soft_snow(soft_facing(own_soft, rises), world, rises);
#endif
#endif
#endif
#ifdef WIND
#ifdef VERTEX_OCCLUSION
    let wind_weight = 1.0;
#else
    let wind_weight = color.a;
#endif
    let unswayed = world;
#ifdef BILLBOARD
    if !billboard_whole_texels() {
        world = wind_sway(world, row.model, wind_weight);
    }
#else
#ifdef IMPOSTOR
    world += card.leaned;
#else
    world = wind_sway(world, row.model, wind_weight);
#endif
#endif
#endif
#ifdef SCATTER
    // Grass and flowers sink into the snow where the sky is open over them.
    var snow_open = 0.0;
    if material.weather.y > 0.5 {
        snow_open = copy_open_sky((row.model * vec4<f32>(0.0, top, 0.0, 1.0)).xyz);
        world = snow_sunk(world, row.model[3].xyz, snow_open);
        world = trodden(world, row.model[3].xyz);
    }
#endif
#ifdef PRODUCT_SHADER
    // The vertex as placed so far, which a product's vertex stages move and
    // turn.
    let vertex = Vertex(world, world_normal, position, normal, uv, color, row.model[3].xyz, part);
#endif
#ifdef PRODUCT_DISPLACES
    world = displace(vertex);
#endif
#ifdef PRODUCT_DISPLACES_NORMAL
    world_normal = normalize(displace_normal(vertex));
#endif
    var out: VsOut;
    out.clip = projected(world);
#ifdef IMPOSTOR_DEPTH
    out.clip.z = card_front(row, card, frame.relative_view_proj, frame.camera.xyz) * out.clip.w;
#endif
#ifdef MOTION
    // Where the vertex stood: moved as its model moved since (a card by its
    // origin) and a skinned one as its pose did, and swayed as the wind
    // swayed it then, there. A distance fade, the snow and a product's
    // displacement keep their offsets.
#ifdef SCATTER_SELECTED
    let earlier = previous_copy_model(part, selected.copy);
#else
#ifdef SCATTER
    let earlier = previous_copy_model(part, scattered);
#else
    let earlier = previous_model(part);
#endif
#endif
#ifdef IMPOSTOR
    let anchor = vec4<f32>(0.0, 0.0, 0.0, 1.0);
#else
    let anchor = vec4<f32>(position, 1.0);
#endif
#ifdef SKINNED
    // A skinned vertex also moves by its pose.
    let earlier_anchor = vec4<f32>(previous_position, 1.0);
#else
#ifdef MORPH
    // A morphing one by its morph, whose focus moves with the camera.
    let morph_then = previous_morph(part);
#ifdef GROUND_PATCH
    let across = vec2<f32>(0.0);
#else ifdef TERRAIN_PAGE
    let across = tile.across;
#else
    let across = mesh_position.xz / row.instance.z;
#endif
    let share_then = morph_share(row.fade.xy, morph_then.xy, morph_then.zw, mesh_position.xz, across);
    let earlier_anchor = vec4<f32>(morphed(mesh_position, change, share_then), 1.0);
#else
    let earlier_anchor = anchor;
#endif
#endif
    let moved = (earlier * earlier_anchor).xyz - (row.model * anchor).xyz;
    var previous = world + moved;
#ifdef WIND
    // The wind swayed the point where it stood then, about its part's
    // origin then, at the previous time: the sway is position-dependent.
    let unswayed_then = unswayed + moved;
    previous += (wind_sway_at(unswayed_then, earlier, wind_weight, previous_time()) - unswayed_then)
        - (wind_sway(unswayed, row.model, wind_weight) - unswayed);
#endif
    out.previous = previous_pixel(previous);
#endif
#ifdef GROUND_PATCH
    out.world_position = fine.lit;
#else
    out.world_position = world;
#endif
    out.normal = world_normal;
#ifdef IMPOSTOR
    out.uv = uv;
    out.card_point = card.point;
    out.card_eye = card.eye;
    out.card_cell = card.cell;
    out.card_shares = card.shares;
    out.turn_x = card.turn[0];
    out.turn_y = card.turn[1];
    out.turn_z = card.turn[2];
#else
#ifdef BILLBOARD
    out.uv = quad_uv;
    out.turn_x = quad.right;
    out.turn_y = vec3<f32>(lean_share, 0.0, 0.0);
    out.turn_z = quad.toward;
#else
#ifdef PLANE_UVS
    // A heightfield tile's uvs, its texture space's x and z, from its
    // texture-space origin: kept small far from the world origin, where the
    // uv stream's absolute values step whole fractions of a texel.
    out.uv = texture_space_position(row, mesh_position).xz;
#else
    out.uv = uv;
#endif
#ifdef SCATTER
    out.turn_x = row.normal_x.xyz;
    out.turn_y = row.normal_y.xyz;
    out.turn_z = row.normal_z.xyz;
#endif
#endif
#endif
#ifdef SCATTER
    out.snow_open = snow_open;
#endif
#ifdef WATER
    out.clip_position = out.clip;
#endif
    out.part = part;
#ifdef LAYER_WEIGHTS
    out.layer_weights_0 = layer_weights_0;
    out.layer_weights_1 = layer_weights_1;
    out.layer_weights_2 = layer_weights_2;
    out.layer_weights_3 = layer_weights_3;
#endif
#ifdef SOFT_GROUND
    out.soft_look = soft.look;
    out.soft_depth = soft.depth;
#endif
#ifdef SCATTER_SELECTED
    out.color = vec4<f32>(color.rgb * selected.tint, color.a);
    out.fade = selected.fade;
#else
#ifdef SCATTER
    out.color = vec4<f32>(color.rgb * scattered.tint.rgb, color.a);
#else
    out.color = color;
#endif
#endif
#ifdef VERTEX_TANGENTS
    let model = mat3x3<f32>(row.model[0].xyz, row.model[1].xyz, row.model[2].xyz);
    out.tangent = vec4<f32>(model * tangent.xyz, tangent.w * sign(determinant(model)));
    out.uv1 = uv1;
#endif
#ifdef PRODUCT_DATA
    out.product_data = product_data;
#endif
#ifdef WATER_BED
    // The bed is a height in the mesh's own units: drawn in the world's, as
    // the depth copy measures water, times the part's vertical scale (a
    // heightfield is never turned).
#ifdef MORPH
    let bed = water_bed.x + water_bed.y * share;
#else
    let bed = water_bed.x;
#endif
    out.water_bed = bed * length(row.model[1].xyz);
#endif
#ifdef TRIPLANAR
    out.texture_position = texture_space_position(row, position);
#ifdef PRODUCT_DISPLACES_NORMAL
    // The product's normal back in texture space (the mesh's, scaled), which
    // the fragment's normal matrix returns to the world.
    out.texture_normal = transpose(mat3x3<f32>(row.model[0].xyz, row.model[1].xyz, row.model[2].xyz)) * world_normal;
#else
    out.texture_normal = normal;
#endif
#endif
    return out;
}
#endif

// A material's map at a surface uv, through the map's own transform: tile
// coordinates through the voxel surface tiling, or a mesh uv.
fn surface_map(map: texture_2d<f32>, map_sampler: sampler, to_u: vec4<f32>, to_v: vec4<f32>, uv: vec2<f32>) -> vec4<f32> {
#ifdef VOXEL_SURFACE
    return textureSampleLevel(map, map_sampler,
        transform_uv(to_u, to_v, voxel_uv(uv, material.tile, material.sample_rect)),
        voxel_lod(uv, material.tile, material.sample_rect, vec2<f32>(textureDimensions(map, 0))));
#else
    return textureSample(map, map_sampler, transform_uv(to_u, to_v, uv));
#endif
}

fn base_texture(uv: vec2<f32>) -> vec4<f32> {
    return surface_map(albedo, albedo_sampler, material.base_uv_u, material.base_uv_v, uv);
}

fn normal_texture(uv: vec2<f32>) -> vec3<f32> {
    return surface_map(normal_map, normal_sampler, material.normal_uv_u, material.normal_uv_v, uv).rgb;
}

// Occlusion, and with ORM_MAP roughness and metalness.
fn occlusion_texture(uv: vec2<f32>) -> vec3<f32> {
    return surface_map(occlusion_map, occlusion_sampler, material.occlusion_uv_u, material.occlusion_uv_v, uv).rgb;
}

// The base texture at a mesh uv as hex tiles, and the normal map read through
// the same tiles and shares (STOCHASTIC_TILING; never on a voxel surface).
struct Tiled {
    base: HexSample,
    tiles: HexTiles,
}

fn base_tiled(uv: vec2<f32>) -> Tiled {
    var tiled: Tiled;
    tiled.tiles = hex_tiles(transform_uv(material.base_uv_u, material.base_uv_v, uv));
    tiled.base = hex_texture(albedo, albedo_sampler, tiled.tiles, material.factors.z);
    return tiled;
}

fn tiled_normal(tiled: Tiled) -> vec3<f32> {
    return hex_normal(normal_map, normal_sampler, tiled.tiles, tiled.base.shares);
}

// The four terrain layers drawn at a fragment of a layered mesh
// (LAYER_WEIGHTS): the heaviest four of its sixteen interpolated weights,
// each palette slot's layer read from the part's palette, their shares
// through the material's contrast, and how much rougher than the material
// they are together.
struct TerrainPick {
    layers: vec4<u32>,
    shares: vec4<f32>,
    rougher: f32,
}

#ifdef LAYER_WEIGHTS
// The four heaviest so far (weights `v`, palette slots `k`, heaviest
// first) with weight `x` of slot `i` inserted, without branches. Written out
// on vectors, never as loops over arrays: drivers keep those in memory.
struct TerrainTop {
    v: vec4<f32>,
    k: vec4<u32>,
}

fn terrain_insert(top: TerrainTop, x: f32, i: u32) -> TerrainTop {
    let v = top.v;
    let k = top.k;
    let c = vec4<bool>(x > v.x, x > v.y, x > v.z, x > v.w);
    var out: TerrainTop;
    out.v = vec4<f32>(select(v.x, x, c.x), select(v.y, select(x, v.x, c.x), c.y),
        select(v.z, select(x, v.y, c.y), c.z), select(v.w, select(x, v.z, c.z), c.w));
    out.k = vec4<u32>(select(k.x, i, c.x), select(k.y, select(i, k.x, c.x), c.y),
        select(k.z, select(i, k.y, c.y), c.z), select(k.w, select(i, k.z, c.z), c.w));
    return out;
}

fn terrain_insert4(top: TerrainTop, w: vec4<f32>, base: u32) -> TerrainTop {
    var t = terrain_insert(top, w.x, base);
    t = terrain_insert(t, w.y, base + 1u);
    t = terrain_insert(t, w.z, base + 2u);
    return terrain_insert(t, w.w, base + 3u);
}

// Palette slot `k`'s layer; a layer the material lacks draws as its layer 0.
fn palette_layer(palette: vec4<u32>, k: u32, count: u32) -> u32 {
    let word = select(select(palette.x, palette.y, k >= 4u), select(palette.z, palette.w, k >= 12u),
        k >= 8u);
    let layer = (word >> ((k % 4u) * 8u)) & 255u;
    return select(0u, layer, layer < count);
}

fn terrain_pick(in: VsOut, palette: vec4<u32>) -> TerrainPick {
    var top = TerrainTop(vec4<f32>(-1.0), vec4<u32>(0u));
    top = terrain_insert4(top, in.layer_weights_0, 0u);
    top = terrain_insert4(top, in.layer_weights_1, 4u);
    top = terrain_insert4(top, in.layer_weights_2, 8u);
    top = terrain_insert4(top, in.layer_weights_3, 12u);
    let count = u32(layer_params.settings.y);
    var pick: TerrainPick;
    pick.layers = vec4<u32>(palette_layer(palette, top.k.x, count), palette_layer(palette, top.k.y, count),
        palette_layer(palette, top.k.z, count), palette_layer(palette, top.k.w, count));
    pick.shares = layer_shares(top.v, layer_params.settings.x);
    pick.rougher = dot(pick.shares, vec4<f32>(layer_params.look[pick.layers.x].w,
        layer_params.look[pick.layers.y].w, layer_params.look[pick.layers.z].w,
        layer_params.look[pick.layers.w].w));
    return pick;
}
#endif

// Where a terrain layer samples at a surface uv: its slice's uv and mip
// level, the level from the uv's screen derivatives (`uv_dx`, `uv_dy`, taken
// once in uniform control flow) through the layer's own tiling, as
// `voxel_lod` takes it.
struct LayerAt {
    uv: vec2<f32>,
    lod: f32,
}

fn layer_at(layer: u32, uv: vec2<f32>, uv_dx: vec2<f32>, uv_dy: vec2<f32>) -> LayerAt {
    let tile = layer_params.tile[layer];
    let rect = layer_params.rect[layer];
    let texels = (rect.zw - rect.xy) * vec2<f32>(textureDimensions(layer_albedo, 0));
    let dx = uv_dx / tile.xy * texels;
    let dy = uv_dy / tile.xy * texels;
    let lod = 0.5 * log2(max(dot(dx, dx), dot(dy, dy)));
    var at: LayerAt;
    at.uv = voxel_uv(uv, tile, rect);
    at.lod = clamp(lod, 0.0, max(log2(min(texels.x, texels.y)) - 2.0, 0.0));
    return at;
}

fn layer_texture(layer: u32, at: LayerAt) -> vec4<f32> {
    return textureSampleLevel(layer_albedo, albedo_sampler, at.uv, layer, at.lod);
}

fn layer_normal_sample(layer: u32, at: LayerAt) -> vec3<f32> {
    return textureSampleLevel(layer_normal, normal_sampler, at.uv, layer, at.lod).rgb;
}

fn layer_normal_scale(layer: u32) -> f32 {
    return layer_params.normal_scale[layer / 4u][layer % 4u];
}

// A layer's sampling places on the three triplanar planes.
struct LayerPlanes {
    x: LayerAt,
    y: LayerAt,
    z: LayerAt,
}

fn layer_planes(layer: u32, planes: array<vec2<f32>, 3>, dx: array<vec2<f32>, 3>, dy: array<vec2<f32>, 3>)
    -> LayerPlanes {
    return LayerPlanes(layer_at(layer, planes[0], dx[0], dy[0]), layer_at(layer, planes[1], dx[1], dy[1]),
        layer_at(layer, planes[2], dx[2], dy[2]));
}

// A layer's colour beside the material's own, which the part's row carries.
fn layer_tint(layer: u32) -> vec4<f32> {
    return vec4<f32>(layer_params.look[layer].rgb, 1.0);
}

// A layer's share of the colour: nothing sampled without a share.
fn layer_color(layer: u32, at: LayerAt, share: f32) -> vec4<f32> {
    if share <= 0.0 {
        return vec4<f32>(0.0);
    }
    return layer_texture(layer, at) * layer_tint(layer) * share;
}

fn layer_planes_color(layer: u32, at: LayerPlanes, weights: vec3<f32>, share: f32) -> vec4<f32> {
    if share <= 0.0 {
        return vec4<f32>(0.0);
    }
    return (layer_texture(layer, at.x) * weights.x + layer_texture(layer, at.y) * weights.y
        + layer_texture(layer, at.z) * weights.z) * layer_tint(layer) * share;
}

fn layer_planes_normal(n: vec3<f32>, layer: u32, at: LayerPlanes, weights: vec3<f32>, share: f32)
    -> vec3<f32> {
    if share <= 0.0 {
        return vec3<f32>(0.0);
    }
    let samples = array<vec3<f32>, 3>(layer_normal_sample(layer, at.x), layer_normal_sample(layer, at.y),
        layer_normal_sample(layer, at.z));
    return triplanar_normal(n, samples, weights, layer_normal_scale(layer)) * share;
}

fn layer_framed_normal(geometric: vec3<f32>, frame: UvFrame, layer: u32, at: LayerAt, share: f32)
    -> vec3<f32> {
    if share <= 0.0 {
        return vec3<f32>(0.0);
    }
    return framed_normal(geometric, frame, layer_normal_sample(layer, at), layer_normal_scale(layer)) * share;
}

// The standard surface stages: what the material's maps, the part and the
// vertex make of this fragment. Every map is sampled, and every derivative
// taken, here, before the shade stage may discard.
#ifdef IMPOSTOR
// The samples a card's fragment covers and where the mesh stands there
// (`card_place`): all its depth needs.
var<private> card_samples: u32;
var<private> card_place: vec3<f32>;

fn card_meets(in: VsOut) -> CardMet {
    let pixel = max(length(dpdx(in.card_point.xyz)), length(dpdy(in.card_point.xyz)));
    let met = card_met(in.card_point, in.card_eye, in.card_cell, in.card_shares, pixel);
    card_place = in.world_position + mat3x3<f32>(in.turn_x, in.turn_y, in.turn_z) * met.offset;
#ifdef CUT_OUT
    card_samples = cut_out_samples(in, parts[in.part].color.a * in.color.a * met.coverage);
#else
    card_samples = 0xffffffffu;
#endif
    return met;
}

// A card's surface: the mesh its fragment's ray meets, as it was baked. Where
// it covers no sample its colour and normals are not looked up.
fn standard_surface(in: VsOut, front: bool) -> Surface {
    let met = card_meets(in);
    var card: CardSurface;
    if card_samples != 0u {
        card = card_surface(met);
    }
    let turn = mat3x3<f32>(in.turn_x, in.turn_y, in.turn_z);
    var surface: Surface;
    surface.tint = parts[in.part].color * in.color;
    surface.base = surface.tint * vec4<f32>(card.color, met.coverage);
    surface.world_position = card_place;
    surface.uv = in.uv;
#ifdef CUBE_FACES
    surface.cube_width = cube_width(row.palette);
#else
    surface.cube_width = 1.0;
#endif
    normal_accord = clamp(length(card.normal), 0.0, 1.0);
    surface.normal = normalize(turn * (card.normal + vec3<f32>(0.0, 1e-4, 0.0)));
    surface.roughness = spread_roughness(clamp(card.roughness, 0.0525, 1.0));
    surface.occlusion = card.occlusion;
#ifdef FOLIAGE
    surface.transmission = material.foliage.rgb * card.transmission;
#endif
    return surface;
}
#else
fn standard_surface(in: VsOut, front: bool) -> Surface {
    let row = parts[in.part];
#ifdef LAYER_WEIGHTS
    // A layered surface draws its four heaviest layers from the layer
    // arrays, layer 0 the material's own maps, and reads no base texture;
    // a layer without a share is not sampled. Each layer's sampling place
    // is found once, for its normal map too.
    let pick = terrain_pick(in, row.palette);
#endif
#ifdef TRIPLANAR
    let planes = triplanar_uvs(in.texture_position, in.texture_normal);
    let weights = triplanar_weights(in.texture_normal, material.factors.y);
#ifdef LAYER_WEIGHTS
    let plane_dx = array<vec2<f32>, 3>(dpdx(planes[0]), dpdx(planes[1]), dpdx(planes[2]));
    let plane_dy = array<vec2<f32>, 3>(dpdy(planes[0]), dpdy(planes[1]), dpdy(planes[2]));
    let at0 = layer_planes(pick.layers.x, planes, plane_dx, plane_dy);
    let at1 = layer_planes(pick.layers.y, planes, plane_dx, plane_dy);
    let at2 = layer_planes(pick.layers.z, planes, plane_dx, plane_dy);
    let at3 = layer_planes(pick.layers.w, planes, plane_dx, plane_dy);
    var texture_color = layer_planes_color(pick.layers.x, at0, weights, pick.shares.x)
        + layer_planes_color(pick.layers.y, at1, weights, pick.shares.y)
        + layer_planes_color(pick.layers.z, at2, weights, pick.shares.z)
        + layer_planes_color(pick.layers.w, at3, weights, pick.shares.w);
#else
#ifdef STOCHASTIC_TILING
    let tiled = array<Tiled, 3>(base_tiled(planes[0]), base_tiled(planes[1]), base_tiled(planes[2]));
    var texture_color = tiled[0].base.color * weights.x + tiled[1].base.color * weights.y
        + tiled[2].base.color * weights.z;
#else
    var texture_color = base_texture(planes[0]) * weights.x + base_texture(planes[1]) * weights.y
        + base_texture(planes[2]) * weights.z;
#endif
#endif
#else
#ifdef VOXEL_SURFACE
#ifdef LAYER_WEIGHTS
    let uv_dx = dpdx(in.uv);
    let uv_dy = dpdy(in.uv);
    let at0 = layer_at(pick.layers.x, in.uv, uv_dx, uv_dy);
    let at1 = layer_at(pick.layers.y, in.uv, uv_dx, uv_dy);
    let at2 = layer_at(pick.layers.z, in.uv, uv_dx, uv_dy);
    let at3 = layer_at(pick.layers.w, in.uv, uv_dx, uv_dy);
    var texture_color = layer_color(pick.layers.x, at0, pick.shares.x)
        + layer_color(pick.layers.y, at1, pick.shares.y) + layer_color(pick.layers.z, at2, pick.shares.z)
        + layer_color(pick.layers.w, at3, pick.shares.w);
#else
    var texture_color = base_texture(in.uv);
#endif
#else
#ifdef STOCHASTIC_TILING
    let tiled = base_tiled(slot_uv(in, material.tex_coords.x));
    let texture_color = tiled.base.color;
#else
    let texture_color = base_texture(slot_uv(in, material.tex_coords.x));
#endif
#endif
#endif
    var surface: Surface;
#ifdef VERTEX_OCCLUSION
    // The vertex colour's alpha holds occlusion.
    surface.tint = row.color * vec4<f32>(in.color.rgb, 1.0);
#else
    surface.tint = row.color * in.color;
#ifdef WIND
#ifdef MASK
    // The vertex colour's alpha holds how far it flutters, not a share of
    // what the mask covers.
    surface.tint.a = row.color.a;
#endif
#endif
#endif
    surface.base = surface.tint * texture_color;
#ifdef PRODUCT_DATA
    surface.product_data = in.product_data;
#endif
#ifndef MORPH
#ifndef VOLUME
#ifndef CUBE_FACES
    surface.instance_parameter = row.instance;
#endif
#endif
#endif
    surface.world_position = in.world_position;
    surface.uv = in.uv;
#ifdef CUBE_FACES
    surface.cube_width = cube_width(row.palette);
#else
    surface.cube_width = 1.0;
#endif
    surface.roughness = 1.0;
    surface.metalness = 0.0;
#ifdef VERTEX_OCCLUSION
    surface.occlusion = in.color.a;
#else
    surface.occlusion = 1.0;
#endif
    surface.emission = vec3<f32>(0.0);
#ifdef FOLIAGE
    surface.transmission = material.foliage.rgb;
#endif
#ifdef FLAT_SHADING
    // The triangle's own plane, turned to face the way the mesh's normal
    // does, so a mirrored part keeps its outside.
    let flat = cross(dpdx(in.world_position), dpdy(in.world_position));
    let geometric = normalize(flat * sign(dot(flat, in.normal) + 1e-20));
#else
    let geometric = normalize(in.normal);
#endif
#ifdef UNLIT
    surface.normal = select(-geometric, geometric, front);
#else
#ifdef EMISSIVE_MAP
    let emissive = surface_map(emissive_map, emissive_sampler,
        material.emissive_uv_u, material.emissive_uv_v, slot_uv(in, material.tex_coords.y)).rgb;
#else
    let emissive = vec3<f32>(1.0);
#endif
    surface.emission = row.emission.rgb * emissive;
#ifdef OCCLUSION_MAP
    let occlusion_sample = occlusion_texture(slot_uv(in, material.tex_coords.w)).r;
    // Multiplied into the baked vertex occlusion (VERTEX_OCCLUSION), so a
    // neutral map keeps it.
    surface.occlusion *= 1.0 + material.factors.x * (occlusion_sample - 1.0);
#endif
#ifdef ORM_MAP
    // Packed occlusion, roughness, metalness, read as the base texture is.
#ifdef TRIPLANAR
#ifdef STOCHASTIC_TILING
    let orm = hex_data(occlusion_map, occlusion_sampler, tiled[0].tiles, tiled[0].base.shares) * weights.x
        + hex_data(occlusion_map, occlusion_sampler, tiled[1].tiles, tiled[1].base.shares) * weights.y
        + hex_data(occlusion_map, occlusion_sampler, tiled[2].tiles, tiled[2].base.shares) * weights.z;
#else
    let orm = occlusion_texture(planes[0]) * weights.x + occlusion_texture(planes[1]) * weights.y
        + occlusion_texture(planes[2]) * weights.z;
#endif
#else
#ifdef VOXEL_SURFACE
    let orm = occlusion_texture(in.uv);
#else
#ifdef STOCHASTIC_TILING
    let orm = hex_data(occlusion_map, occlusion_sampler, tiled.tiles, tiled.base.shares);
#else
    let orm = occlusion_texture(slot_uv(in, material.tex_coords.w));
#endif
#endif
#endif
    surface.occlusion *= 1.0 + material.factors.x * (orm.r - 1.0);
    let map_roughness = orm.g;
    let map_metalness = orm.b;
#else
    let map_roughness = 1.0;
    let map_metalness = 1.0;
#endif
#ifdef NORMAL_MAP
#ifdef TRIPLANAR
    // Blended in texture space, then into the world by the normal matrix.
#ifdef LAYER_WEIGHTS
    let texture_normal = normalize(in.texture_normal);
    let mapped = normalize(layer_planes_normal(texture_normal, pick.layers.x, at0, weights, pick.shares.x)
        + layer_planes_normal(texture_normal, pick.layers.y, at1, weights, pick.shares.y)
        + layer_planes_normal(texture_normal, pick.layers.z, at2, weights, pick.shares.z)
        + layer_planes_normal(texture_normal, pick.layers.w, at3, weights, pick.shares.w));
#else
#ifdef STOCHASTIC_TILING
    let samples = array<vec3<f32>, 3>(tiled_normal(tiled[0]), tiled_normal(tiled[1]),
        tiled_normal(tiled[2]));
#else
    let samples = array<vec3<f32>, 3>(normal_texture(planes[0]), normal_texture(planes[1]),
        normal_texture(planes[2]));
#endif
    let mapped = triplanar_normal(normalize(in.texture_normal), samples, weights, material.normal_scale);
#endif
#ifdef SCATTER
    var normal = normalize(mat3x3<f32>(in.turn_x, in.turn_y, in.turn_z) * mapped);
#else
    var normal = normalize(mat3x3<f32>(row.normal_x.xyz, row.normal_y.xyz, row.normal_z.xyz) * mapped);
#endif
#else
#ifdef VOXEL_SURFACE
    // Through the same tiling as the base texture; the frame comes from the
    // continuous tile coordinate, which does not jump at tile seams.
#ifdef LAYER_WEIGHTS
    // A layer's tiling only scales and moves the tile coordinate, which
    // leaves the frame as it is: one frame serves every layer.
    let frame = uv_frame(geometric, in.world_position, in.uv);
    var normal = normalize(layer_framed_normal(geometric, frame, pick.layers.x, at0, pick.shares.x)
        + layer_framed_normal(geometric, frame, pick.layers.y, at1, pick.shares.y)
        + layer_framed_normal(geometric, frame, pick.layers.z, at2, pick.shares.z)
        + layer_framed_normal(geometric, frame, pick.layers.w, at3, pick.shares.w));
#else
    var normal = perturb_normal(geometric, in.world_position, (in.uv - material.tile.zw) / material.tile.xy,
        normal_texture(in.uv), material.normal_scale);
#endif
#else
    let normal_uv = transform_uv(material.normal_uv_u, material.normal_uv_v, slot_uv(in, material.tex_coords.z));
#ifdef STOCHASTIC_TILING
    let normal_sample = tiled_normal(tiled);
#else
    let normal_sample = textureSample(normal_map, normal_sampler, normal_uv).rgb;
#endif
#ifdef VERTEX_TANGENTS
    var normal = tangent_normal(geometric, in.tangent, normal_sample, material.normal_scale);
#else
    var normal = perturb_normal(geometric, in.world_position, normal_uv, normal_sample, material.normal_scale);
#endif
#endif
#endif
#else
    var normal = geometric;
#endif
#ifdef BILLBOARD
    normal = billboard_normal(in, geometric);
#endif
    var facing = geometric;
    if !front {
        normal = -normal;
        facing = -facing;
    }
    surface.normal = normal;
#ifdef REFERENCE
    // Its samples cover the pixel, so nothing widens the lobe for it.
    let geometry_roughness = 0.0;
#else
    let normal_change = max(abs(dpdx(facing)), abs(dpdy(facing)));
    let geometry_roughness = max(max(normal_change.x, normal_change.y), normal_change.z);
#endif
#ifdef LAYER_WEIGHTS
    let own_roughness = material.roughness + pick.rougher;
#else
    let own_roughness = material.roughness;
#endif
    surface.roughness = min(max(own_roughness * map_roughness, 0.0525) + geometry_roughness, 1.0);
    surface.metalness = material.metalness * map_metalness;
#endif
    return surface;
}
#endif

#ifdef WATER
// A side whose normal leans up or down less than this is steep: its ripples
// run along its face.
const WATER_STEEP: f32 = 0.5;
#ifdef SCENE_COLOR
// How far above the surface plane (the cosine to its normal) a reflected
// ray turns fully into the reflection.
const WATER_REFLECTION_ABOVE: f32 = 0.05;
#endif

#ifdef WATER_BED
// The least share of the view ray's direction a channel's depth is spread
// over along it: the ray through a metre of water at a grazing angle.
const WATER_BED_GRAZING: f32 = 0.05;
#endif
// Of water to air.
const WATER_INDEX: f32 = 1.333;
// The procedural ripples: how each wave's phase runs along the wave scale's
// two ways, and the mean square of the slope it adds at the ripple scale 1.
const RIPPLE_A: vec2<f32> = vec2<f32>(1.0, 0.0);
const RIPPLE_B: vec2<f32> = vec2<f32>(0.7, 0.4);
const RIPPLE_C: vec2<f32> = vec2<f32>(0.0, 1.1);
const RIPPLE_D: vec2<f32> = vec2<f32>(0.3, -0.8);
const RIPPLE_SLOPES: vec4<f32> = vec4<f32>(0.0078125, 0.0028125, 0.0078125, 0.0028125);
// Bands of foam roll in over the shoreline width: radians across it.
const FOAM_BANDS: f32 = 9.4248;
// The steepest bed a pixel's change in depth is taken for, metres a metre:
// past that it is the edge of something in the water.
const WATER_BED_STEEPEST: f32 = 2.0;
// How far on the scene past a surface is looked for along the bent ray, and
// how much water stands for all of it, metres.
const WATER_BENDS_WITHIN: f32 = 6.0;
const WATER_WITHIN_FAR: f32 = 1e3;
// The colour of a fragment that is seen from within (`water_from_within`).
var<private> water_within: vec4<f32>;
var<private> seen_from_within: bool;

#ifdef WATER_SCENE
// The most the refraction shifts the scene, as a share of the viewport's
// smaller side, and the deepest water whose depth adds to it, metres.
const WATER_REFRACTION_LIMIT: f32 = 0.05;
const WATER_REFRACTION_DEPTH: f32 = 2.0;

// What shows through the water (WATER_SCENE): the opaque scene's colour,
// refracted and absorbed, its alpha the copy's coverage there; the shade
// stage's colour goes over it (`world_color`).
var<private> water_behind: vec4<f32>;
#ifdef REFERENCE
// The same for the offline reference: the pixel seen, and the share of its
// light the water keeps.
var<private> water_seen: vec2<f32>;
var<private> water_kept: vec3<f32>;
#endif
#endif

// How much of a wave is left in a pixel that spans `across` radians of it one
// way and `down` the other: all of a long one, nothing of one it holds whole.
fn wave_left(across: f32, down: f32) -> f32 {
    return exp(-(across * across + down * down) / 8.0);
}

// The foam between a shore and `depth` shoreline widths, which thins as
// `1 - smoothstep(0, 1, depth)`: its mean over a pixel is the difference of
// two of these.
fn foam_to(depth: f32) -> f32 {
    let u = min(depth, 1.0);
    return u - u * u * u * (1.0 - 0.5 * u);
}

// The water surface (WATER): the standard surface tinted by the depth of
// the scene behind it along the view ray, foam where that scene lies within
// the shoreline width below the surface (a water channel's, WATER_BED: by
// its own depth over the ground, exact at any distance where the depth
// buffer is not), the normal rippled by two scrolling normal maps (or
// procedural ripples when the material has none, smoothed to what a pixel
// shows of them, as is the foam), and the alpha raised toward the Fresnel
// reflectance at grazing angles.
// With the scene's colour (SCENE_COLOR) the view may reflect the opaque
// scene in it; reading it (WATER_SCENE) the water absorbs and refracts what
// shows through.
fn water_surface(in: VsOut, standard: Surface, front: bool) -> Surface {
    var surface = standard;
    let flags = u32(material.factors.w + 0.5);
    let time = frame.time.x;
    // The surface lies along the ground, but for a steep side, as of a fall:
    // there the maps run along the face and up it.
    let turned = abs(standard.normal);
    let steep = turned.y < WATER_STEEP;
    var along = vec3<f32>(1.0, 0.0, 0.0);
    var up = vec3<f32>(0.0, 0.0, 1.0);
    if steep {
        along = select(along, up, turned.x > turned.z);
        up = vec3<f32>(0.0, 1.0, 0.0);
    }
    let wave_scale = max(material.water_params.w, 1e-3);
    let wave_uv = vec2<f32>(dot(in.world_position, along), dot(in.world_position, up)) / wave_scale;
    let across = dpdx(in.world_position);
    let down = dpdy(in.world_position);
    // The normal: the maps' slopes added in the water's own frame, scaled by
    // the ripple scale.
    var slope = vec2<f32>(0.0);
    if (flags & 4u) != 0u {
        slope += (textureSample(normal_map, normal_sampler, wave_uv + material.water_scroll.zw * time).xy * 2.0 - 1.0);
    }
    if (flags & 2u) != 0u {
        slope += (textureSample(product_map_b, product_sampler_b, wave_uv * 1.37 + material.water_params.xy * time).xy * 2.0 - 1.0);
    }
    if (flags & 6u) == 0u {
        let phase = wave_uv * 6.2832;
        let turned_across = vec2<f32>(dot(across, along), dot(across, up)) * (6.2832 / wave_scale);
        let turned_down = vec2<f32>(dot(down, along), dot(down, up)) * (6.2832 / wave_scale);
        let left = vec4<f32>(
            wave_left(dot(turned_across, RIPPLE_A), dot(turned_down, RIPPLE_A)),
            wave_left(dot(turned_across, RIPPLE_B), dot(turned_down, RIPPLE_B)),
            wave_left(dot(turned_across, RIPPLE_C), dot(turned_down, RIPPLE_C)),
            wave_left(dot(turned_across, RIPPLE_D), dot(turned_down, RIPPLE_D)),
        );
        slope = vec2<f32>(
            sin(dot(phase, RIPPLE_A) + time * 1.3) * 0.5 * left.x + sin(dot(phase, RIPPLE_B) + time * 0.9) * 0.3 * left.y,
            cos(dot(phase, RIPPLE_C) + time * 1.7) * 0.5 * left.z + cos(dot(phase, RIPPLE_D) + time * 0.7) * 0.3 * left.w,
        ) * 0.25;
        // The slopes too small to see are still there: they spread what the
        // surface reflects.
        let hidden = dot(RIPPLE_SLOPES, 1.0 - left * left) * material.normal_scale * material.normal_scale;
        let alpha = surface.roughness * surface.roughness;
        surface.roughness = sqrt(sqrt(min(alpha * alpha + hidden, 1.0)));
    }
    let tilt = (along * slope.x + up * slope.y) * material.normal_scale;
    let flat = surface.normal;
    surface.normal = normalize(surface.normal + tilt);
    // What lies behind the surface along this pixel's ray.
    let ndc = in.clip_position.xy / in.clip_position.w;
#ifdef SCENE_COLOR
    let viewport = viewport_of(ndc, in.clip.xy);
#else
    let viewport = frame.viewport;
#endif
#ifndef REFERENCE
    seen_from_within = in_eye_water((in.clip.xy - frame.viewport.xy) / frame.viewport.zw);
#ifdef WATER_SCENE
    if seen_from_within && front && !steep {
        // The next wave, past the surface the ray left the water by. That
        // covers it, but the two are in no order.
        water_within = vec4<f32>(0.0);
        return surface;
    }
#endif
    seen_from_within = seen_from_within && !front;
    if seen_from_within {
        water_within = water_from_within(in, surface.normal, flat, viewport);
        return surface;
    }
#endif
    let scene_z = textureLoad(scene_depth, vec2<i32>(in.clip.xy), 0);
    let behind = frame.inv_view_proj * vec4<f32>(ndc, scene_z, 1.0);
    let scene_world = behind.xyz / behind.w;
#ifdef WATER_BED
    // Past the waterline, in the pixel it goes through, below 0.
    let bed = in.water_bed;
    let vertical = max(bed, 0.0);
    let through = vertical / max(normalize(frame.camera.xyz - in.world_position).y, WATER_BED_GRAZING);
#else
    let through = distance(scene_world, in.world_position);
    let bed = in.world_position.y - scene_world.y;
    let vertical = max(bed, 0.0);
#endif
    let absorbed = 1.0 - exp(-through / max(material.water_shallow.w, 1e-3));
    let colour = mix(material.water_shallow.rgb, material.water_deep.rgb, absorbed);
    // Over the material's colour and texture (the standard base).
    var base = vec4<f32>(standard.base.rgb * colour, mix(standard.base.a, 1.0, absorbed));
    // Foam along the shore: the foam texture scrolled over the water, or
    // bands rolling in, above the threshold. Only a surface seen from above
    // has a shore: what lies behind a side or an underside is not its bed.
    let shoreline = max(material.water_deep.w, 1e-3);
    // From afar a pixel holds the whole strip, and has its share of it.
    let deep = bed / shoreline;
    let bed_falls = fwidth(bed);
    let steepest = WATER_BED_STEEPEST * (length(across) + length(down));
    let deepens = min(bed_falls, steepest) / shoreline;
    let half_wide = max(0.5 * deepens, 0.005);
    let nearest = max(deep - half_wide, 0.0);
    let farthest = max(deep + half_wide, 0.005);
    let under = clamp(deep + half_wide, 0.005, 2.0 * half_wide);
    // What stands before the water in a part of the pixel, as a post or a
    // wave of the sea, is no shore. A bank there is no higher over the water
    // than the ground rises across the pixel.
    let banks = bed >= 0.0 || (bed_falls <= steepest && -bed <= bed_falls);
    let shore = select(0.0, (foam_to(farthest) - foam_to(nearest)) / under, banks && flat.y >= WATER_STEEP);
    let threshold = material.water_params.z;
    var foam_mask = 0.5 + 0.5 * sin((deep - time * 0.8) * FOAM_BANDS);
    if (flags & 1u) != 0u {
        foam_mask = textureSample(product_map_a, product_sampler_a, wave_uv * 2.0 + material.water_scroll.xy * time).r;
    }
    var foams = smoothstep(threshold - 0.15, threshold + 0.05, foam_mask);
    if (flags & 1u) == 0u {
        // Bands a pixel spans are the share of them above the threshold.
        let share = acos(clamp(2.0 * (threshold - 0.05) - 1.0, -1.0, 1.0)) / 3.14159265;
        foams = mix(share, foams, wave_left(deepens * FOAM_BANDS, 0.0));
    }
    let foam = shore * foams;
    base = vec4<f32>(mix(base.rgb, vec3<f32>(1.0), foam), max(base.a, foam));
    // Grazing views reflect more than they let through.
    let view = normalize(frame.camera.xyz - in.world_position);
    let fresnel = 0.02 + 0.98 * pow(1.0 - max(dot(surface.normal, view), 0.0), 5.0);
    surface.base = vec4<f32>(base.rgb, max(base.a, fresnel));
#ifdef SCENE_COLOR
    // A ripple tilted far enough reflects the ray under the surface,
    // where it would find the bed: only rays above it reflect.
    let reflected = reflect(-view, surface.normal);
    let above = smoothstep(0.0, WATER_REFLECTION_ABOVE, dot(reflected, flat));
    if above > 0.0 {
        scene_reflection = scene_along(in.world_position, flat, reflected, viewport, in.clip.xy)
            * vec4<f32>(1.0, 1.0, 1.0, above);
    }
#endif
#ifdef WATER_SCENE
    // The scene shifted along the ripples' tilt by the water's depth there,
    // within the limit; the unshifted pixel where the shift lands on
    // something in front of the water.
    var seen = in.clip.xy;
    if material.water_refraction.x > 0.0 {
        let shift = tilt * material.water_refraction.x * min(through, WATER_REFRACTION_DEPTH);
        let at = target_pixel(scene_world + shift, viewport);
        var offset = at.xy - in.clip.xy;
        let limit = WATER_REFRACTION_LIMIT * min(viewport.z, viewport.w);
        offset = offset * min(1.0, limit / max(length(offset), 1e-4));
        let shifted = clamp(in.clip.xy + offset, viewport.xy, viewport.xy + viewport.zw - 1.0);
        // Kept where it lands behind the water, on the scene unless the
        // pixel itself shows none.
        let shifted_z = textureLoad(scene_depth, vec2<i32>(shifted), 0);
        if at.w > 0.0 && depth_behind(shifted_z, in.clip.z) && (!depth_empty(shifted_z) || depth_empty(scene_z)) {
            seen = shifted;
        }
    }
    let seen_world = scene_point(seen, viewport);
    var shown = textureSampleLevel(scene_color, scene_sampler, seen / vec2<f32>(textureDimensions(scene_color)), 0.0);
#ifdef REFERENCE
    // No colour copy is taken: the depth's says what the scene covers.
    shown.a = select(1.0, 0.0, depth_empty(textureLoad(scene_depth, vec2<i32>(seen), 0)));
    water_seen = seen;
    water_kept = vec3<f32>(1.0);
#endif
    // Each metre of water along the ray keeps its share of the light.
    if material.water_absorption.w > 0.0 {
#ifdef WATER_BED
        let depth = through;
#else
        let depth = distance(seen_world, in.world_position);
#endif
        let kept = pow(max(material.water_absorption.rgb, vec3<f32>(1e-4)),
            vec3<f32>(depth / material.water_absorption.w));
        shown = vec4<f32>(shown.rgb * kept, shown.a);
#ifdef REFERENCE
        water_kept = kept;
#endif
    }
    water_behind = shown;
#endif
    return surface;
}

// The surface of the water the eye is in (`rusty::eye_water`) from beneath,
// or its side from within: `rgb` straight, `a` how much it covers. Light bends
// where it comes in, so all that is past the surface is seen in a cone, and
// around that it mirrors the water. `normal` is its rippled normal toward the
// eye and `flat` the face's.
fn water_from_within(in: VsOut, normal: vec3<f32>, flat: vec3<f32>, viewport: vec4<f32>) -> vec4<f32> {
    let from_eye = in.world_position - frame.camera.xyz;
    let ray = normalize(from_eye);
    let up = normalize(normal + flat * max(0.02 - dot(normal, -ray), 0.0));
    // The mirrored water, and what of the scene is in it.
    var mirror = reflect(ray, up);
    mirror = normalize(mirror + flat * max(0.02 - dot(mirror, flat), 0.0));
    var deep = through_eye_water(from_eye, mirror, WATER_WITHIN_FAR);
    var color = deep.added;
#ifdef SCENE_COLOR
    if frame.water.y > 0.0 {
        let met = scene_reflection_of(in.world_position, mirror, viewport, in.clip.xy);
        if met.a > 0.0 {
            let before = through_eye_water(from_eye, mirror, reflection_way);
            color = mix(color, met.rgb * before.kept + before.added, met.a);
        }
    }
#endif
    var mirrors = 1.0;
    let bent = refract(ray, up, WATER_INDEX);
    if dot(bent, bent) > 0.0 {
        mirrors = 0.02 + 0.98 * pow(1.0 - abs(dot(bent, up)), 5.0);
    }
    var covers = mirrors;
#ifdef WATER_SCENE
    if mirrors < 1.0 {
        var seen = in.clip.xy;
        let straight = scene_point(seen, viewport);
        let way = clamp(distance(straight, in.world_position), 0.0, WATER_BENDS_WITHIN);
        let at = target_pixel(in.world_position + bent * way, viewport);
        if at.w > 0.0 {
            let shifted = clamp(at.xy, viewport.xy + 0.5, viewport.xy + viewport.zw - 0.5);
            if depth_behind(textureLoad(scene_depth, vec2<i32>(shifted), 0), in.clip.z) {
                seen = shifted;
            }
        }
        let past = textureSampleLevel(scene_color, scene_sampler, seen / vec2<f32>(textureDimensions(scene_color)), 0.0);
        covers = mirrors + (1.0 - mirrors) * past.a;
        color = (color * mirrors + past.rgb * (1.0 - mirrors)) / max(covers, 1e-4);
    }
#endif
    return vec4<f32>(color, covers);
}

#ifdef WATER_SCENE
// The shaded water over what shows through it: where the copy covers, the
// water draws the scene behind (absorbed, refracted) itself and covers the
// pixel; where it does not (the background), it blends as plain water.
fn water_over_scene(color: vec4<f32>) -> vec4<f32> {
    let covered = water_behind.a;
    let alpha = color.a + (1.0 - color.a) * covered;
    let rgb = (color.rgb * color.a + (1.0 - color.a) * water_behind.rgb) / max(alpha, 1e-4);
    return vec4<f32>(rgb, alpha);
}
#endif
#endif

#ifdef BILLBOARD
// A billboard fragment moved to its row's lean in whole texels. `turn_y`
// carries the lean's share of the width, since a billboard's up is the world's.
fn billboard_row(drawn: VsOut) -> VsOut {
    var in = drawn;
#ifdef WIND
    in.uv = billboard_row_uv(in.uv, in.turn_y.x);
#endif
    return in;
}

// A billboard's normal, by its lighting (`material.parameters[0].x`): flat, or
// as a sprite's over its frame (`effects.wgsl` `shaded_sprite`), z toward the
// camera, x right and y down the frame.
fn billboard_normal(in: VsOut, facing: vec3<f32>) -> vec3<f32> {
    let frame_uv = material.parameters[1];
    let cell = (in.uv - frame_uv.xy) / (frame_uv.zw - frame_uv.xy);
    let strength = material.parameters[0].y;
    let right = in.turn_x;
    let toward = in.turn_z;
    let down = vec3<f32>(0.0, -1.0, 0.0);
    // Derivatives and samples first: they need uniform control flow.
    let q0 = dpdx(in.world_position);
    let q1 = -dpdy(in.world_position);
    let st0 = dpdx(in.uv);
    let st1 = -dpdy(in.uv);
    let mapped = textureSample(normal_map, normal_sampler, in.uv);
    let mapped_x = textureSample(normal_map, normal_sampler, in.uv + st0).x;
    let mapped_y = textureSample(normal_map, normal_sampler, in.uv + st1).x;
    let colored = textureSample(albedo, albedo_sampler, in.uv).x;
    let colored_x = textureSample(albedo, albedo_sampler, in.uv + st0).x;
    let colored_y = textureSample(albedo, albedo_sampler, in.uv + st1).x;
    let mode = u32(material.parameters[0].x + 0.5);
    if mode == 0u {
        return facing;
    }
    if mode == 1u {
        let xy = (cell * 2.0 - 1.0) * strength / material.parameters[0].z;
        let z = sqrt(max(0.001, 1.0 - min(dot(xy, xy), 0.999)));
        return normalize(right * xy.x + down * xy.y + toward * z);
    }
    if mode == 2u {
        let local = mapped.xyz * 2.0 - 1.0;
        return normalize(right * (local.x * strength) + down * (local.y * strength) + toward * local.z);
    }
    // A height, as a sprite's (perturbNormalArb).
    let samples = select(vec3<f32>(colored, colored_x, colored_y), vec3<f32>(mapped.x, mapped_x, mapped_y), mode == 3u);
    let height = strength * samples.x;
    let gradient = vec2<f32>(strength * samples.y - height, strength * samples.z - height);
    let q1_perp = cross(q1, facing);
    let q0_perp = cross(facing, q0);
    let determinant = dot(q0, q1_perp);
    let direction = sign(determinant) * (gradient.x * q1_perp + gradient.y * q0_perp);
    return normalize(abs(determinant) * facing - direction);
}
#endif

#ifdef CUT_OUT
// What `cut_out_samples` found for the surface drawn, unless a product's
// shader settles its alpha.
var<private> cut_out: u32;

// The samples a cut-out surface in an opaque pass covers, by its alpha.
// Call before any discard: it takes derivatives.
fn cut_out_samples(in: VsOut, alpha: f32) -> u32 {
#ifdef SCATTER_SELECTED
    // A copy crossfading between levels covers its share of the samples.
    let selected = fade_mask(in.fade, in.clip.xy);
#else
    let selected = 0xffffffffu;
#endif
#ifdef IMPOSTOR
    // It covers the share of its samples the mesh would, the same ones all
    // over a copy.
    return coverage_samples(alpha, in.clip.xy, normalize(in.turn_x) * 50.0) & selected;
#else
#ifdef FOLIAGE
    let across = fwidth(in.uv) * vec2<f32>(textureDimensions(albedo));
    return foliage_coverage(alpha, material.alpha_cutoff, max(across.x, across.y), in.clip.xy, in.world_position)
        & selected;
#else
    return mask_coverage(alpha, material.alpha_cutoff) & selected;
#endif
#endif
}
#endif

#ifdef SCREEN_REFLECTION
// A reflecting surface that blends, such as a pane: its alpha thins its own
// colour, and not what it reflects, which covers what is behind it by its
// Fresnel share. `faded` is how much of the part shows, 1 for all of it.
fn glass(shaded: vec4<f32>, faded: f32) -> vec4<f32> {
    let share = mirrored.a * faded;
    let alpha = 1.0 - (1.0 - shaded.a) * (1.0 - share);
    let color = (shaded.rgb - mirrored.rgb) * shaded.a + mirrored.rgb * faded;
    return vec4<f32>(color / max(alpha, 1e-4), alpha);
}
#endif

// `opaque`: the part draws in an opaque pass, so decals lay over it.
fn world_color(drawn: VsOut, front: bool, masked: bool, opaque: bool) -> vec4<f32> {
#ifdef BILLBOARD
    let in = billboard_row(drawn);
#else
#ifdef SOFT_GROUND
    // What a pixel meets of marks in steps lies under another place of the
    // surface, which is what it has the textures and the light of.
    let across_world = dpdx(drawn.world_position);
    let down_world = dpdy(drawn.world_position);
    let across_uv = dpdx(drawn.uv);
    let down_uv = dpdy(drawn.uv);
#ifdef TRIPLANAR
    let across_texture = dpdx(drawn.texture_position);
    let down_texture = dpdy(drawn.texture_position);
#endif
    step_marks(drawn.world_position, normalize(drawn.normal), Soft(drawn.soft_look, drawn.soft_depth),
        across_world.xz, down_world.xz);
    var in = drawn;
    if any(stepped.slide != vec2<f32>(0.0)) {
        in.world_position += mat2x3<f32>(across_world, down_world) * stepped.slide;
        in.uv += mat2x2<f32>(across_uv, down_uv) * stepped.slide;
#ifdef TRIPLANAR
        in.texture_position += mat2x3<f32>(across_texture, down_texture) * stepped.slide;
#endif
    }
#ifdef GROUND_STEPS
    steps_depth = depth_written(projected(stepped.met));
#endif
#else
    let in = drawn;
#endif
#endif
#ifdef RAY_SHADOWS
    // Where the sun's traced shadow is read from (`rusty::ray`).
    ray_pixel = vec2<u32>(in.clip.xy);
#else ifdef RAY_DIRECT
    ray_pixel = vec2<u32>(in.clip.xy);
#endif
#ifdef SCREEN_REFLECTION
    // Where the reflection's march starts on screen, found before anything
    // can discard (screen derivatives), and how rough a surface reflects.
    let reflection_clip = projected(in.world_position);
    reflection_viewport = viewport_of(reflection_clip.xy / reflection_clip.w, in.clip.xy);
    reflection_pixel = vec3<f32>(in.clip.xy, material.weather.z);
#else ifdef GLASS_REFRACTION
    let glass_clip = projected(in.world_position);
    let glass_viewport = viewport_of(glass_clip.xy / glass_clip.w, in.clip.xy);
#endif
    var surface = standard_surface(in, front);
#ifdef SOFT_GROUND
    // How far apart the pixels about this one are over the ground: between
    // the two ways across the screen, which a low view sets far apart.
    let ground_wide = sqrt(length(across_world.xz) * length(down_world.xz));
#endif
#ifdef SCREEN_REFLECTION
    let turned = cross(dpdx(in.world_position), dpdy(in.world_position));
    reflection_face = normalize(turned * sign(dot(turned, frame.camera.xyz - in.world_position)));
#else ifdef GLASS_REFRACTION
    let turned = cross(dpdx(in.world_position), dpdy(in.world_position));
    let raw_face = select(surface.normal, turned, dot(turned, turned) > 1e-12);
    let glass_face = normalize(select(raw_face, -raw_face, dot(raw_face, frame.camera.xyz - in.world_position) < 0.0));
#endif
#ifdef IMPOSTOR_DEPTH
    // Never before the depth the card is drawn at (`card_front`).
    card_depth = depth_farther(depth_written(projected(surface.world_position)), in.clip.z);
#endif
#ifdef BILLBOARD
#ifdef WIND
    if billboard_off_frame(in.uv, in.turn_y.x) {
        discard;
    }
#endif
#endif
#ifdef WATER_BED
    let bed_deepens = fwidth(in.water_bed);
#endif
#ifdef WATER
    surface = water_surface(in, surface, front);
#endif
#ifdef WATER_BED
    // The bank: the ground rises through the water here. The depth test cuts
    // the pixel the edge goes through by its samples.
    if in.water_bed <= -0.5 * bed_deepens {
        discard;
    }
#endif
#ifdef MASK
    if masked && surface.base.a < material.alpha_cutoff {
        discard;
    }
#endif
#ifdef CUT_OUT
#ifndef PRODUCT_SHADER
    // A leaf card is mostly empty: what covers nothing is not lit.
    if opaque {
#ifdef IMPOSTOR
        cut_out = card_samples;
#else
        cut_out = cut_out_samples(drawn, surface.base.a);
#endif
        if cut_out == 0u {
            discard;
        }
    }
#endif
#endif
#ifndef UNLIT
#ifndef WATER
#ifndef BLENDED_CELLS
#ifndef GLASS_SCENE
    // Screen-space occlusion scales the ambient and hemisphere light with
    // the occlusion map, through the same term.
    let screen_occlusion = textureSample(ambient_occlusion_map, ambient_occlusion_sampler,
        in.clip.xy * ambient_occlusion.params.yz).r;
    surface.occlusion *= mix(1.0, screen_occlusion, ambient_occlusion.params.x);
#endif
#endif
    // Rain wets what stands under the open sky (`Frame.weather`), unless
    // the material keeps dry, and snow lies on what faces up there.
#ifdef SCATTER
    let pales = material.weather.y > 0.5;
    let copy_open = in.snow_open;
#else
    let pales = false;
    let copy_open = 0.0;
#endif
    surface = weathered(surface, material.weather.x < 0.5, pales, copy_open);
#ifdef SOFT_GROUND
    // What was pressed into the ground, and into the snow that lies on it.
    surface = marked(surface, Soft(in.soft_look, in.soft_depth), ground_wide);
#endif
#ifndef BLENDED_GROUND
#ifndef BLENDED_CELLS
#ifndef GLASS_SCENE
    // Decals over the opaque world, after the weather, so tracks show in
    // the snow. A scatter run's copies are vegetation; an animated mesh's
    // part has no fade and its fade's x below 0 (render-wgpu
    // `tables::ANIMATED_PART_FADE`).
    if opaque {
#ifdef SCATTER
        surface = decaled(surface, true, false);
#else
        surface = decaled(surface, false, parts[in.part].fade.x < 0.0);
#endif
    }
#endif
#endif
#endif
#endif
#endif
#ifdef SURFACE_KEPT
    guided = surface;
#endif
#ifdef WATER
    if seen_from_within {
        return water_within;
    }
#endif
#ifdef PRODUCT_SHADER
    var shaded = shade(surface);
#else
    var shaded = standard_shade(surface);
#endif
#ifdef SCREEN_REFLECTION
    if !opaque {
        let own = material.weather.w;
        shaded = glass(shaded, select(clamp(parts[in.part].color.a / max(own, 1e-4), 0.0, 1.0), 1.0, own <= 0.0));
    }
#endif
#ifdef GLASS_REFRACTION
    if !opaque {
#ifdef SCREEN_REFLECTION
        let glass_behind_viewport = reflection_viewport;
        let glass_behind_face = reflection_face;
#else
        let glass_behind_viewport = glass_viewport;
        let glass_behind_face = glass_face;
#endif
        let behind = glass_behind(
            surface.world_position,
            glass_behind_face,
            surface.normal,
            material.water_refraction.x,
            glass_behind_viewport,
            in.clip.xy,
            in.clip.z,
        );
#ifdef BLENDED_CELLS
        face_glass_behind = behind;
#else
        shaded = glass_over_scene(shaded, behind);
#endif
    }
#endif
#ifdef REFERENCE
#ifdef WATER_SCENE
    return shaded;
#endif
#endif
#ifdef WATER_SCENE
    return water_over_scene(shaded);
#else
#ifdef BILLBOARD
#ifdef UNLIT
    // An unlit sprite still gives off its light, masked by its map.
    let map = textureSample(emissive_map, emissive_sampler, in.uv);
    return vec4<f32>(shaded.rgb + parts[in.part].emission.rgb * map.rgb * map.a, shaded.a);
#else
    return shaded;
#endif
#else
    return shaded;
#endif
#endif
}

struct BlendedOut {
    @location(0) color: vec4<f32>,
#ifdef MOTION
    // Blended over the opaque motion by the colour's alpha.
    @location(1) motion: vec4<f32>,
#endif
#ifdef SUBMERGED
    @location(1) surface: vec4<f32>,
#endif
#ifdef FOG_APART
    // For the finish (`rusty::distance_fog` `Apart`).
    @location(2) fog_light: vec4<f32>,
    @location(3) fog_hidden: vec4<f32>,
    @location(4) fog_covers: vec4<f32>,
#endif
#ifdef VOLUME
#ifndef ONE_SAMPLE
    @builtin(sample_mask) covers: u32,
#endif
#endif
};

#ifndef VOLUME
// Blended passes: the colour and its alpha, blended over the world.
@fragment
fn fs_world(in: VsOut, @builtin(front_facing) front: bool) -> BlendedOut {
    var out: BlendedOut;
    out.color = world_color(in, front, true, false);
#ifdef MOTION
#ifdef WATER
    // The surface's own motion over the bed's, however clear it is: its
    // ripples, foam and reflections show at any opacity and move without
    // it, so it marks the reactive mask.
    out.motion = reactive_motion_output(in.clip, in.previous, 1.0, REACTIVE_WATER);
#else
    out.motion = motion_output(in.clip, in.previous, out.color.a);
#endif
#endif
#ifdef SUBMERGED
    out.color = vec4<f32>(out.color.rgb * submerged_light(in.world_position - frame.camera.xyz), out.color.a);
    out.surface = submerged_surface(in.clip.z, out.color.a);
#else
    out.color = fogged(out.color, in.clip.xyz);
#endif
#ifdef FOG_APART
    let fogged_apart = apart_straight(out.color, hidden_at(in.clip.xyz));
    out.fog_light = fogged_apart.light;
    out.fog_hidden = fogged_apart.hidden;
    out.fog_covers = fogged_apart.covers;
#endif
    return out;
}
#endif

struct OpaqueOut {
    @location(0) color: vec4<f32>,
#ifdef MOTION
    @location(1) motion: vec4<f32>,
#endif
#ifdef GUIDES
    // The surface's diffuse albedo, its specular albedo (the split-sum
    // reflectance at this view), and its normal with the roughness in
    // alpha. An unlit surface reflects nothing: all zero but its normal.
    @location(2) diffuse_albedo: vec4<f32>,
    @location(3) specular_albedo: vec4<f32>,
    @location(4) normal_roughness: vec4<f32>,
#endif
    @builtin(sample_mask) mask: u32,
#ifdef IMPOSTOR_DEPTH
    // A card's fragment at the depth of the mesh it shows, so it meets the
    // ground and what stands around it as the mesh does.
    @builtin(frag_depth) depth: f32,
#endif
#ifdef GROUND_STEPS
    // Of the step it meets, which hides what stands in the mark.
    @builtin(frag_depth) depth: f32,
#endif
};

#ifdef IMPOSTOR_DEPTH
var<private> card_depth: f32;
#endif
#ifdef GROUND_STEPS
var<private> steps_depth: f32;
#endif

#ifdef GUIDES
fn write_guides(out: ptr<function, OpaqueOut>) {
    let surface = guided;
#ifdef UNLIT
    (*out).diffuse_albedo = vec4<f32>(0.0);
    (*out).specular_albedo = vec4<f32>(0.0);
#else
    let f0 = mix(vec3<f32>(0.04), surface.base.rgb, surface.metalness);
    let n_dot_v = max(dot(surface.normal, normalize(frame.camera.xyz - surface.world_position)), 1e-4);
    (*out).diffuse_albedo = vec4<f32>(surface.base.rgb * (1.0 - surface.metalness), 1.0);
    (*out).specular_albedo = vec4<f32>(environment_brdf(f0, surface.roughness, n_dot_v), 1.0);
#endif
    (*out).normal_roughness = vec4<f32>(surface.normal, surface.roughness);
}
#endif

#ifndef VOLUME
// Opaque passes cover their pixel whatever the colour's alpha: the finish
// pass composites the world over the background by its coverage. A masked
// material covers its samples by its alpha instead (`mask_coverage`), so its
// cut edges resolve anti-aliased under multisampling.
@fragment
#ifdef EARLY_DEPTH
@early_depth_test(less_equal)
#endif
fn fs_world_opaque(in: VsOut, @builtin(front_facing) front: bool) -> OpaqueOut {
    var out: OpaqueOut;
#ifdef CUT_OUT
    let color = world_color(in, front, false, true);
    out.color = vec4<f32>(color.rgb, 1.0);
#ifdef PRODUCT_SHADER
    out.mask = cut_out_samples(in, color.a);
#else
    out.mask = cut_out;
#endif
#ifdef IMPOSTOR_DEPTH
    out.depth = card_depth;
#endif
#else
    out.color = vec4<f32>(world_color(in, front, true, true).rgb, 1.0);
#ifdef SCATTER_SELECTED
    out.mask = fade_mask(in.fade, in.clip.xy);
#else
    out.mask = 0xffffffffu;
#endif
#endif
#ifdef GROUND_STEPS
    out.depth = steps_depth;
#endif
#ifdef MOTION
    out.motion = surface_motion_output(in.clip, in.previous);
#endif
#ifdef GUIDES
    write_guides(&out);
#endif
    return out;
}

#ifdef CUT_OUT
struct CutOut {
    @builtin(sample_mask) mask: u32,
};

// The samples `fs_world_opaque` covers: its depth, drawn before its light
// (render-wgpu `pipelines::depth_first`).
@fragment
fn fs_world_cut_out(in: VsOut, @builtin(front_facing) front: bool) -> CutOut {
#ifdef IMPOSTOR
    let met = card_meets(in);
    return CutOut(card_samples);
#else
    return CutOut(cut_out_samples(in, standard_surface(in, front).base.a));
#endif
}
#endif

#ifdef REFERENCE
// The surface the offline reference lights where this fragment shows
// (render-wgpu `ray_reference.rs`), in place of a shaded colour.
struct ReferenceOut {
    // rgb: the base colour; a: `REFERENCE_SURFACE`. Of water its pixel sees
    // through, the share of the light behind it keeps and
    // `REFERENCE_THROUGH`.
    @location(0) base: vec4<f32>,
    // rgb: what it gives off, an unlit surface's colour; a: its metalness.
    // Of water seen through, how far away the pixel behind it is, in pixels.
    @location(1) emission: vec4<f32>,
    // xyz: its shading normal; w: its roughness, or `REFERENCE_UNLIT`.
    @location(2) normal: vec4<f32>,
    @builtin(sample_mask) mask: u32,
#ifdef IMPOSTOR
    // A card's fragment at the depth of the mesh it shows: its paths start
    // there.
    @builtin(frag_depth) depth: f32,
#endif
};

fn reference_surface(color: vec4<f32>) -> ReferenceOut {
    var out: ReferenceOut;
#ifdef UNLIT
    out.base = vec4<f32>(0.0, 0.0, 0.0, REFERENCE_SURFACE);
    out.emission = vec4<f32>(color.rgb, 0.0);
    out.normal = vec4<f32>(guided.normal, REFERENCE_UNLIT);
#else
    out.base = vec4<f32>(guided.base.rgb, REFERENCE_SURFACE);
    out.emission = vec4<f32>(guided.emission, guided.metalness);
    out.normal = vec4<f32>(guided.normal, guided.roughness);
#endif
    out.mask = 0xffffffffu;
#ifdef IMPOSTOR
    out.depth = depth_written(projected(guided.world_position));
#endif
    return out;
}

// A chance of a fragment's own in each sample. Two faces of one part at a
// pixel differ in depth.
fn reference_chance(in: VsOut) -> f32 {
    let counters = vec4<u32>(u32(in.clip.x) | (u32(in.clip.y) << 16u), in.part, bitcast<u32>(in.clip.z), frame.counts.w);
    return random_unit(counters).x;
}

// A pixel's chance in each sample that both levels of a crossfade share, so
// one of them covers it. No part has this number.
fn reference_fade_chance(pixel: vec2<f32>) -> f32 {
    let counters = vec4<u32>(u32(pixel.x) | (u32(pixel.y) << 16u), 0xffffffffu, 0u, frame.counts.w);
    return random_unit(counters).x;
}

@fragment
fn fs_reference(in: VsOut, @builtin(front_facing) front: bool) -> ReferenceOut {
#ifdef SCATTER_SELECTED
    let selected = fade_samples(in.fade, reference_fade_chance(in.clip.xy));
#else
    let selected = 0xffffffffu;
#endif
#ifdef IMPOSTOR
    let card = world_color(in, front, false, true);
    var out = reference_surface(card);
    out.mask = select(0u, selected, reference_chance(in) < card.a);
#else
#ifdef MASK
#ifdef FOLIAGE
    let across = fwidth(in.uv) * vec2<f32>(textureDimensions(albedo));
#endif
    let color = world_color(in, front, false, true);
    var out = reference_surface(color);
#ifdef FOLIAGE
    // By a chance of its own in every sample, where the world pass turns one
    // pattern about each pixel.
    let share = foliage_share(color.a, material.alpha_cutoff, max(across.x, across.y));
    out.mask = select(0u, selected, reference_chance(in) < share);
#else
    out.mask = mask_coverage(color.a, material.alpha_cutoff) & selected;
#endif
#else
    var out = reference_surface(world_color(in, front, true, true));
    out.mask = selected;
#endif
#endif
    return out;
}

// A blended fragment covers its pixel in the share of the samples its alpha
// is, each chosen apart from every other fragment's, and the nearest chosen
// one shows: over many samples, the blend of them all in depth order. What
// reflects the scene (`glass`) keeps its reflection from its alpha.
@fragment
fn fs_reference_blended(in: VsOut, @builtin(front_facing) front: bool) -> ReferenceOut {
    let color = world_color(in, front, true, false);
    var out = reference_surface(color);
    let chance = reference_chance(in);
    if chance >= color.a {
#ifndef WATER
#ifndef UNLIT
        // Of the samples that pass a pane, its Fresnel share are reflected.
        if material.weather.z > 0.0 {
            let cosine = clamp(dot(guided.normal, normalize(frame.camera.xyz - in.world_position)), 0.0, 1.0);
            let head_on = mix(vec3<f32>(0.04), guided.base.rgb, guided.metalness);
            let share = head_on + (1.0 - head_on) * pow(1.0 - cosine, 5.0);
            let most = max(max(share.r, share.g), share.b);
            let faded = select(clamp(parts[in.part].color.a / material.weather.w, 0.0, 1.0), 1.0, material.weather.w <= 0.0);
            if chance - color.a < (1.0 - color.a) * most * faded {
                out.base = vec4<f32>(share / most, REFERENCE_SURFACE);
                out.emission = vec4<f32>(0.0, 0.0, 0.0, 1.0);
                return out;
            }
        }
#endif
#endif
#ifdef WATER_SCENE
        // Water draws what shows through it itself, over the scene's own.
        if water_behind.a > 0.0 {
            out.base = vec4<f32>(water_kept, REFERENCE_THROUGH);
            out.emission = vec4<f32>(floor(water_seen) - floor(in.clip.xy), 0.0, 0.0);
            return out;
        }
#endif
        discard;
    }
    return out;
}
#endif
#endif
