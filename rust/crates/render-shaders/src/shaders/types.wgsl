#define_import_path rusty::types

// Row layouts the renderer writes: the frame uniform (`frame.rs`), part rows
// (`tables.rs`), light rows and the material uniform (`apply.rs`).

// How many moons a sky holds (`render_model::MOON_SLOTS`).
const MOON_SLOTS: u32 = 4u;

// One moon of the sky (`sky.wgsl` `moon_seen`).
struct Moon {
    // xyz toward it, w its angular radius in radians (0: no moon).
    toward: vec4<f32>,
    // rgb: its linear colour; w: its radiance.
    color: vec4<f32>,
    // x: its lit fraction (0 new, 1 full); y: the earthshine on its dark
    // part, a share of its radiance; z: its halo's strength.
    shape: vec4<f32>,
    // Its texture's region: xy the top left, zw the bottom right, image
    // space; zero without a texture.
    art: vec4<f32>,
};

// The water of a voxel place or a field the view's eye is in or at (`rusty::eye_water`).
// Places are metres from the eye.
struct EyeWater {
    // rgb: what a metre of it takes of the light behind, by channel, beside
    // what its own colour hides: w of it a metre (0: the eye is at none).
    takes: vec4<f32>,
    // Its colour where it is shallow and where it is deep.
    shallow: vec4<f32>,
    deep: vec4<f32>,
    // The near plane: the top left of the view on it, and the way across the
    // view and down.
    near: vec4<f32>,
    near_right: vec4<f32>,
    near_down: vec4<f32>,
    // The box the water is in.
    low: vec4<f32>,
    high: vec4<f32>,
    // xy: the low corner (x, z) of the heights; z: how far apart they are.
    corner: vec4<f32>,
    // How high the surface is drawn, by x then z, five ways each.
    heights: array<vec4<f32>, 7>,
    // xyz: the corner its light is given from, at low x and z and the top;
    // w: how far apart.
    light_corner: vec4<f32>,
    // rgb: the light at places by x, then down, then z; w: how much one says.
    light: array<vec4<f32>, 320>,
};

struct Frame {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    camera: vec4<f32>,
    // view_proj taking a point's offset from the camera (`rusty::view::projected`).
    relative_view_proj: mat4x4<f32>,
    // x: light count, y: first light row (world lights, then viewmodel
    // lights); z: the view's samples per pixel; w: which of the pictures
    // averaged into one this is: the jitter's phase under a temporal stage,
    // a word of the offline reference's sample, else 0
    // (`rusty::view::turned_dither`).
    counts: vec4<u32>,
    // x: exposure; fog y: start, z: end (linear), w: density (exponential)
    finish: vec4<f32>,
    // rgb: linear fog colour
    fog_color: vec4<f32>,
    // x: tone mapping operator (0 none, 1 neutral, 2 ACES filmic);
    // y: fog (0 off, 1 linear, 2 exponential, 3 exponential squared);
    // z: colour grading (0 off, 1 on); w: specular antialiasing
    // (`rusty::lighting::filtered_roughness`; 0 off, 1 on)
    modes: vec4<u32>,
    // x: the Engine's presentation time in seconds: it advances with the
    // simulation, holds while it is paused, and is the same in every view;
    // y: the angle one pixel of this view spans at its centre, radians.
    time: vec4<f32>,
    // Colour grading: xyz scale the white point in LMS (temperature and
    // tint).
    balance: vec4<f32>,
    // Colour grading: x the contrast exponent about middle grey, y the
    // saturation factor.
    grading: vec4<f32>,
    // The sky's sun (the atmosphere's, or the brightest directional world
    // light): xyz toward it, w 1 when there is one.
    sun: vec4<f32>,
    // rgb: the sun's colour; w: its intensity.
    sun_color: vec4<f32>,
    // Atmosphere: x the fog's base height, y its falloff height (0: one
    // density everywhere), z the haze exponent (0: no haze), w the sun
    // disc's angular radius in radians (0: none).
    atmosphere: vec4<f32>,
    // rgb: the linear haze colour; w: the sun halo's strength.
    haze: vec4<f32>,
    // The moons by slot, a higher slot in front of a lower.
    moons: array<Moon, MOON_SLOTS>,
    // The moons' light on the clouds as one light (`cloud_moonlight`): xyz
    // toward it.
    moon_light: vec4<f32>,
    // rgb: what they give together, already faded by the horizon.
    moon_light_color: vec4<f32>,
    // The sky's light: x its intensity (0: off), y the specular cube's last
    // mip level (its roughest); z the sun disc's and halo's radiance (0: they
    // follow the light's intensity and do not bloom); w the least light bloom
    // spreads, its threshold less its knee.
    sky_light: vec4<f32>,
    // The indirect light volume (render-wgpu `probes`): x the place of its
    // window's first brick in the table of slots (`lighting.wgsl`
    // probe_slot), y the spacing between probes; z 0 off, 1 the
    // ambient light is the sky the probes see, 2 a floor the probes add to;
    // 3 and 4 the same with the one-slab encoding (`lighting.wgsl` probe_sh).
    probes: vec4<f32>,
    // xyz where the first probe of that brick is.
    probe_grid: vec4<f32>,
    // The scene's wind (`wind.wgsl`): xy its direction over the ground
    // (world x, z; unit length), z its strength (0: still), w its gust
    // share.
    wind: vec4<f32>,
    // The cloud layer (`clouds.wgsl`): x its coverage (0: none but its
    // regions), y its altitude and z the size of one cloud, in metres; w the
    // volumetric slab's thickness, metres. All zero without clouds.
    clouds: vec4<f32>,
    // xy: the cloud layer's drift over the ground (world x, z), in metres
    // per second; z: the cloud regions at `rusty::view` binding 13; w: the
    // volumetric raymarch's steps (0: the flat layer).
    cloud_drift: vec4<f32>,
    // The layer's own shape: x its volumetric thickness, metres; y its
    // kind (0 stratus, 1 cumulus, 2 cumulonimbus); z how far below the
    // horizon the sun still lights it, radians (0: only while it is up); w
    // the lights within the clouds (`CloudGround.lamps`). `clouds.w` is the
    // tallest of it and the regions', which the raymarch spans.
    cloud_shape: vec4<f32>,
    // xy: how far over the ground (world x, z) the layer's clouds have
    // drifted, metres; z: the height of the world's zero in the scene.
    cloud_drifted: vec4<f32>,
    // The surfaces' wetness (`lighting.wgsl` `wetted`): x how wet (0 dry to
    // 1 soaked), the most anywhere where the weather map says; y how much
    // standing water gathers in puddles (0 to 1). The snow lying on them (`snowed`): z how much (0 none to 1 covered), w the
    // texels per metre its edge steps at (0: a smooth edge).
    weather: vec4<f32>,
    // rgb: the snow's linear colour.
    snow_color: vec4<f32>,
    // x: how frozen the puddles are (`lighting.wgsl` `wet_under`; 0 water to
    // 1 ice). The view's screen-space reflection (`rusty::scene_reflection`,
    // water and SCREEN_REFLECTION materials): y its march's steps (0: off),
    // z how far it reaches, metres; w: 1 where the view's surfaces take the
    // sun by its cascades, which are then drawn (`lighting.wgsl` `sun_at_hit`).
    water: vec4<f32>,
    // A backdrop pass (render-wgpu `frame.rs` `encode_backdrop`) draws in
    // backdrop units: a backdrop point p stands at xyz + p * w in the world
    // (`rusty::view::world_equivalent`). w is 0 in every other pass.
    backdrop: vec4<f32>,
    // A viewmodel pass's points are seen from the camera, which stands
    // turned by this quaternion in the world (`rusty::view::seen_in_world`);
    // `probe_grid` is then measured from it. All 0 in every other pass.
    held_turn: vec4<f32>,
    // rgb: what a metre of the sea the eye is in takes of the light
    // (`rusty::submerged`); 0 for an eye in the air.
    sea: vec4<f32>,
    // The view's volumetric fog (`rusty::fog_reach`): x the grid's reach,
    // metres (0: the pass draws none), y its depth in cells; z what auto
    // exposure has adapted to (1 without it).
    volumetric_fog: vec4<f32>,
    // Its medium, which fills the air (`rusty::lighting::through_fog`): x the
    // density at its base height (0: only volumes and regions hold fog), y
    // the base height, z the falloff height (0: one density everywhere), w
    // its phase's anisotropy.
    mist: vec4<f32>,
    // rgb: its albedo; w: the share of ambient, sky and indirect light it
    // scatters.
    mist_albedo: vec4<f32>,
    // The view's viewport in target pixels: x, y, width, height.
    viewport: vec4<f32>,
    // The weather over the land (`rusty::weather_map`): x how far the first
    // weather of its cells has gone over into the second; y the height no
    // ground fog reaches over (far below everything: there is none); z the
    // height of the world's zero in the scene; w unused.
    weather_map: vec4<f32>,
    // Its levels: xy the low corner (world x, z), z metres a cell, w the
    // level's first word in `cloud_ground.shade` (0: no map).
    weather_levels: array<vec4<f32>, 2>,
    // Clustered lighting (`light_clusters.wgsl`): xyz: tiles across, tiles
    // down, depth slices; w: 1 when this pass's lights are read from the
    // clusters, 0 when they are looped over.
    cluster_grid: vec4<u32>,
    // x: near plane, y: far plane, z: ln(far / near), w: 1 orthographic.
    cluster_depth: vec4<f32>,
    // The marks in soft ground (`rusty::ground_marks`): x their first texel
    // in the terrain pages; y the places in their table, a power of two (0:
    // no ground is soft); zw the tile, over x and z, whose corner
    // `ground_grid` is at.
    ground_marks: vec4<u32>,
    // xy: that corner (world x, z); z: cells per metre; w: levels per metre
    // (0: one level).
    ground_grid: vec4<f32>,
    // x: the lowest level's height; y: how near the eye marked ground is
    // drawn as finer patches, metres; z: the texels per metre its marks are
    // drawn in steps of (0: smooth).
    ground_level: vec4<f32>,
    eye_water: EyeWater,
};

struct Part {
    model: mat4x4<f32>,
    // The normal matrix's columns; w: the texture-space origin (x, y, z).
    normal_x: vec4<f32>,
    normal_y: vec4<f32>,
    normal_z: vec4<f32>,
    color: vec4<f32>,
    // w: texture-space cells per model unit.
    emission: vec4<f32>,
    // The distance fade (scattered copies): the part shrinks into its origin
    // between x and y metres from the camera; y 0 keeps it whole. A MORPH
    // part's morph range and focus instead (`rusty::terrain::morph_share`).
    fade: vec4<f32>,
    // An animated instance's product shader value
    // (`Surface.instance_parameter`). A MORPH part's corner floors instead (x
    // and y, words of `rusty::terrain::row_word`), then its width, or a
    // TERRAIN_PAGE part's page and its material's place in it (z and w,
    // words too). A scatter part's: what its copies' rows are measured by
    // (`unpack_copy`). A voxel volume's further part's: the volume's own part
    // (x), and for one of a single material's cells (MATERIAL_CELLS) the
    // material's place in the volume's (y). A mesh of cubes': how much of it
    // is there (x, `rusty::cubes::cube_vertex`).
    instance: vec4<f32>,
    // A layered mesh's palette (LAYER_WEIGHTS): the terrain layer each of its
    // sixteen weights stands for, a byte each, four to a word.
    palette: vec4<u32>,
};

// A scatter run's copy, unpacked: where it stands under its
// part's model (xyz) and its uniform scale (w), its turn (a unit quaternion
// x, y, z, w), its linear tint (xyz) with its part's id (w, bits), and its
// rank among its patch's copies (`detail.x`) and its mesh's top (`detail.y`,
// model y before the copy's scale).
struct ScatterCopy {
    place: vec4<f32>,
    turn: vec4<f32>,
    tint: vec4<f32>,
    detail: vec2<f32>,
};

// The value of a finite half in `bits`' low 16 (one too small to be normal
// reads as about the least that is); `unpack2x16float` needs a capability not
// every device has.
fn half_value(bits: u32) -> f32 {
    return bitcast<f32>((((bits & 0x7fffu) << 13u) + 0x38000000u) | ((bits & 0x8000u) << 16u));
}

// The copy a row packs (render-wgpu `scatter.rs` `copy_row`), drawn by
// `part`, whose `instance` is `measure`: the corner its places are measured
// from (xyz), and their step and the mesh's top as two halves (w). x: place x
// and y in steps, 16 bits each; y: place z, then the scale as a half; z: the
// turn's three smaller parts, 10 bits each, and which the largest is; w: the
// tint, its square root in 127ths in 8 bits a channel, then the rank.
fn unpack_copy(packed: vec4<u32>, measure: vec4<f32>, part: u32) -> ScatterCopy {
    let halves = bitcast<u32>(measure.w);
    let steps = vec3<f32>(vec3<u32>(packed.x & 0xffffu, packed.x >> 16u, packed.y & 0xffffu));
    let parts = vec3<f32>(vec3<u32>(packed.z, packed.z >> 10u, packed.z >> 20u) & vec3<u32>(1023u));
    let small = (parts - 511.0) / 511.0 * 0.70710678;
    let large = sqrt(max(1.0 - dot(small, small), 0.0));
    var turn = vec4<f32>(large, small);
    switch packed.z >> 30u {
        case 0u: {}
        case 1u: { turn = vec4<f32>(small.x, large, small.yz); }
        case 2u: { turn = vec4<f32>(small.xy, large, small.z); }
        default: { turn = vec4<f32>(small, large); }
    }
    let tint = unpack4x8unorm(packed.w).xyz * (255.0 / 127.0);
    return ScatterCopy(
        vec4<f32>(measure.xyz + steps * half_value(halves >> 16u), half_value(packed.y >> 16u)),
        turn,
        vec4<f32>(tint * tint, bitcast<f32>(part)),
        vec2<f32>((f32(packed.w >> 24u) + 0.5) / 256.0, half_value(halves)),
    );
}

// A copy's turn, the rotation of its unit quaternion.
fn copy_turn(scattered: ScatterCopy) -> mat3x3<f32> {
    let q = scattered.turn;
    return mat3x3<f32>(
        vec3<f32>(1.0 - 2.0 * (q.y * q.y + q.z * q.z), 2.0 * (q.x * q.y + q.w * q.z), 2.0 * (q.x * q.z - q.w * q.y)),
        vec3<f32>(2.0 * (q.x * q.y - q.w * q.z), 1.0 - 2.0 * (q.x * q.x + q.z * q.z), 2.0 * (q.y * q.z + q.w * q.x)),
        vec3<f32>(2.0 * (q.x * q.z + q.w * q.y), 2.0 * (q.y * q.z - q.w * q.x), 1.0 - 2.0 * (q.x * q.x + q.y * q.y)),
    );
}

// A copy placed, turned and scaled in its part's model space.
fn copy_place(scattered: ScatterCopy) -> mat4x4<f32> {
    let turn = copy_turn(scattered);
    let scale = scattered.place.w;
    return mat4x4<f32>(
        vec4<f32>(turn[0] * scale, 0.0),
        vec4<f32>(turn[1] * scale, 0.0),
        vec4<f32>(turn[2] * scale, 0.0),
        vec4<f32>(scattered.place.xyz, 1.0),
    );
}

// The share of a patch's copies kept `distance` from the camera, by its
// thinning's first `points` distances and the share kept at each.
fn kept_share(distances: vec4<f32>, shares: vec4<f32>, points: u32, distance: f32) -> f32 {
    var share = shares[0];
    if distance <= distances[0] {
        return share;
    }
    for (var index = 1u; index < points; index++) {
        let near = distances[index - 1u];
        let far = distances[index];
        if distance <= far {
            let t = (distance - near) / max(far - near, 1e-6);
            return mix(shares[index - 1u], shares[index], t);
        }
        share = shares[index];
    }
    return share;
}

// How far a copy `distance` from the camera has come to a farther level of
// detail: 0 before the level's crossfade, 1 once it is there. `start` is the
// level's distance or, below 0, the share of the view's height (negated)
// that the copy's reach, `shown` now, has fallen to there. The crossfade
// takes the last `band` metres, or the last `size_band` of the size.
fn level_arrival(start: f32, band: f32, size_band: f32, distance: f32, shown: f32) -> f32 {
    if start < 0.0 {
        if shown <= -start {
            return 1.0;
        }
        let over = -start * size_band;
        return clamp((over - shown - start) / max(over, 1e-6), 0.0, 1.0);
    }
    if distance >= start {
        return 1.0;
    }
    return clamp((distance - (start - band)) / max(band, 1e-6), 0.0, 1.0);
}

// The share of the view's height that `reach` metres fill `distance` from
// the camera. `measure`: half the projection's y scale; 1 for a perspective,
// 0 for a parallel one, whose size distance does not change.
fn shown_share(reach: f32, measure: vec2<f32>, distance: f32) -> f32 {
    return reach * measure.x / max(mix(1.0, distance, measure.y), 1e-4);
}

// Where a triplanar material projects a model-space position from: the
// part's mesh texture space, or the model space itself.
fn texture_space_position(row: Part, position: vec3<f32>) -> vec3<f32> {
    return position * row.emission.w + vec3<f32>(row.normal_x.w, row.normal_y.w, row.normal_z.w);
}

// kind in color_kind.w: 0 ambient, 1 hemisphere, 2 directional, 3 point, 4 spot.
struct Light {
    // rgb: colour * intensity (hemisphere: sky)
    color_kind: vec4<f32>,
    // xyz: world position; w: range (0 = unbounded). A shadowed directional
    // light: each cascade's far view depth.
    position_range: vec4<f32>,
    // xyz: world travel direction; w: decay exponent
    direction_decay: vec4<f32>,
    // hemisphere: ground colour * intensity; spot: (cos outer, cos inner);
    // a shadowed directional light: xyz the view axis its cascades were
    // fitted to; w: first shadow layer + 1, or 0 without a shadow
    extra: vec4<f32>,
};

// A cloud region (`rusty::clouds` `cloud_coverage`): x, z its centre and
// z its radius in metres, w its coverage; then its drift (metres per
// second) and its darkness.
struct CloudRegion {
    center_radius: vec4<f32>,
    // x: how tall its volumetric clouds stand, metres; y: their kind
    // (0 stratus, 1 cumulus, 2 cumulonimbus); z: how dark their undersides
    // are.
    shape: vec4<f32>,
};

// A light within the clouds (`rusty::clouds` `cloud_lamps`).
struct CloudLamp {
    // xyz: its place; w: one over how far it reaches over the ground.
    place: vec4<f32>,
    // rgb: its light; w: one over how far it reaches up and down.
    color: vec4<f32>,
};

// The cloud regions, then the shade the volumetric clouds cast
// (`rusty::clouds::cloud_shade_at`), in two levels about the camera, and the
// lights within the clouds, of which `Frame.cloud_shape.w` count.
struct CloudGround {
    regions: array<CloudRegion, 32>,
    // Each level: xy its low corner (world x, z), z how far it reaches.
    maps: array<vec4<f32>, 2>,
    // Toward each light it holds the shade of.
    toward: array<vec4<f32>, 2>,
    // x: the first texel of the map drawn from, y: its texels a side.
    start: vec4<u32>,
    lamps: array<CloudLamp, 40>,
    // Two shade maps, then the weather map's words (`rusty::weather_map`).
    shade: array<u32>,
};

// A shadow layer (render-wgpu `shadows.rs`): its view, and where its map
// lies in the atlas. Or the camera of a view's depth pre-pass, which has no
// map.
struct ShadowView {
    // Takes a place's offset from `origin` (`rusty::view::caster_clip`).
    view_proj: mat4x4<f32>,
    // xy: the tile's corner in its page (uv); z: its side (uv); w: the page.
    tile: vec4<f32>,
    // x: 1 for a soft (5×5) filter; y: the tile's side in texels; of the
    // sun's last cascade, z the layer of its first horizon map and w how
    // many it has (`rusty::lighting` `horizon_visibility`). Of a camera's
    // depth pre-pass, where the view keeps the faces of its voxel volumes: to
    // the view's pixels from the pre-pass's, a scale and an offset, and a
    // scale of 0 without them (`volume_shadow.wgsl` `kept_there`).
    params: vec4<f32>,
    // xyz: zero for a shadow layer, whose view takes world positions; the
    // camera for a pre-pass, so its depth is the world pass's
    // (`rusty::view::projected`). w: 1 for a pre-pass.
    origin: vec4<f32>,
};

// A layered material's terrain layers (TERRAIN_LAYERS, `rusty::material`
// layer_params): layer 0 is the material's own maps. Each layer's `tile` and
// `sample_rect` in its slice of the layer arrays, its look beside the
// material's own (rgb its colour as a share of the material's, w how much
// rougher it is), its normal scale (four to a vec4), and of `settings` x the
// weight contrast, y how many layers the arrays hold.
struct TerrainLayerUniform {
    tile: array<vec4<f32>, 32>,
    rect: array<vec4<f32>, 32>,
    look: array<vec4<f32>, 32>,
    normal_scale: array<vec4<f32>, 8>,
    settings: vec4<f32>,
};

struct MaterialUniform {
    roughness: f32,
    alpha_cutoff: f32,
    metalness: f32,
    normal_scale: f32,
    // Voxel surface: xy tile scale, zw tile origin (cells).
    tile: vec4<f32>,
    // Voxel surface: xy sample min, zw sample max (texture uv).
    sample_rect: vec4<f32>,
    // Each texture slot's uv transform, two rows (xyz) applied to (u, v, 1):
    // a GLB material's KHR_texture_transform, or an Engine material's texture
    // transform on its base and normal slots.
    base_uv_u: vec4<f32>,
    base_uv_v: vec4<f32>,
    emissive_uv_u: vec4<f32>,
    emissive_uv_v: vec4<f32>,
    normal_uv_u: vec4<f32>,
    normal_uv_v: vec4<f32>,
    occlusion_uv_u: vec4<f32>,
    occlusion_uv_v: vec4<f32>,
    // x: occlusion strength; y: triplanar sharpness; z: stochastic tiling
    // contrast; w: the water feature's map flags.
    factors: vec4<f32>,
    // The uv set (0 or 1) each slot reads: base, emissive, normal, occlusion.
    tex_coords: vec4<u32>,
    // A product shader's own values (`MaterialShaderDescriptor::parameters`).
    parameters: array<vec4<f32>, 8>,
    // The wind feature (WIND): x how far the part leans per metre above its
    // origin at unit wind, y how far a vertex flutters at unit wind, by its
    // colour's alpha, z the height below which the part is stiff (its bow, of
    // its mesh's metres; 0: it leans straight).
    wind: vec4<f32>,
    // The water feature (WATER, `world.wgsl` water_surface): the shallow
    // colour and w the depth over which it turns deep; the deep colour and
    // w the shoreline width the foam fades over; xy the foam texture's
    // scroll per second and zw the normal map's; xy the second normal
    // map's scroll, z the foam threshold, w the wave scale in metres per
    // repeat. `factors.w` flags the maps set: 1 foam (product_map_a), 2 a
    // second normal map (product_map_b), 4 the normal map.
    water_shallow: vec4<f32>,
    water_deep: vec4<f32>,
    water_scroll: vec4<f32>,
    water_params: vec4<f32>,
    // WATER_SCENE: rgb the share of the scene's light kept every w metres
    // of water (w 0: none absorbed); x the refraction, metres of shift per
    // metre of water at a tilt of one.
    water_absorption: vec4<f32>,
    water_refraction: vec4<f32>,
    // x: 1 when the material keeps dry under the scene's wetness
    // (`rusty::lighting::wetted` passes it by); y: 1 when its scatter
    // copies sink and pale under snow (`world.wgsl` `snow_sunk`); z: the
    // roughness up to which it reflects the scene (SCREEN_REFLECTION,
    // `rusty::scene_reflection`); w: its own alpha, 1 for one that does not
    // blend, for a part of it that fades (`world.wgsl` `glass`).
    weather: vec4<f32>,
    // rgb: the share of the light on a leaf's far side that comes through it
    // (FOLIAGE), times its base colour.
    foliage: vec4<f32>,
    // SOFT_GROUND: the soft ground each terrain layer has, four bits each
    // (0: none); layer 0's is the material's own
    // (`rusty::ground_marks::layer_ground`).
    soft: vec4<u32>,
};

// What the standard surface stages make of a world fragment, which the shade
// stage lights and finishes: `rusty::shade::standard_shade`, or a product
// shader's `shade`.
struct Surface {
    // Base colour and alpha: `tint` times the base texture.
    base: vec4<f32>,
    // The material colour and texture tint, times the node and vertex
    // colour: for a product sampling a texture of its own.
    tint: vec4<f32>,
    // The shading normal, normal map applied, facing the camera.
    normal: vec3<f32>,
    world_position: vec3<f32>,
    // The mesh uv; a voxel surface's tile coordinates in cells.
    uv: vec2<f32>,
    // How many of those cells its cube is wide: 1, for a cube drawn in place
    // of smaller ones far away (`smallestCube`) 2 to 32, and with relief 0.5.
    cube_width: f32,
    roughness: f32,
    metalness: f32,
    // Scales ambient light (the occlusion map).
    occlusion: f32,
    // Emitted light: the part's emission times the emissive map.
    emission: vec3<f32>,
    // The share of the light on the far side that comes through (a leaf's;
    // zero for anything else), times the base colour.
    transmission: vec3<f32>,
    // The mesh's product data, interpolated: values the Engine never reads,
    // for a product shader. Zero for a mesh without.
    product_data: vec4<f32>,
    // The animated instance's own value for a product shader
    // (`SetInstanceParameter`), the same over all its parts; zero for
    // anything else.
    instance_parameter: vec4<f32>,
};

// What the shadow pass gives a product shader's caster stage
// (`fn cast_shadow(caster: Caster)`), which may discard.
// A vertex as the world and shadow passes' vertex stages have placed it,
// which a product shader's `displace` returns a world position for.
struct Vertex {
    // In the world: the part's transform applied, and the wind's sway.
    world_position: vec3<f32>,
    world_normal: vec3<f32>,
    // The mesh's own position and normal (model space).
    position: vec3<f32>,
    normal: vec3<f32>,
    uv: vec2<f32>,
    color: vec4<f32>,
    // Where the part's origin stands in the world.
    origin: vec3<f32>,
    part: u32,
};

struct Caster {
    // The mesh uv; a voxel surface's tile coordinates in cells.
    uv: vec2<f32>,
    world_position: vec3<f32>,
    // The part and vertex alpha times the base texture's.
    alpha: f32,
};

const PI: f32 = 3.141592653589793;

// A directional light's shadow lane (`Light.extra.w`) when its shadows are
// traced as rays (render-wgpu `ray_scene.rs`, `rusty::ray`) rather than
// drawn into cascades.
const RAY_SUN: u32 = 1048576u;

// What the motion target holds where nothing drew motion of its own
// (render-wgpu `motion.rs`): the world pass's clear, before the sky's
// motion covers what the world leaves open. A temporal stage takes such a pixel as still
// and leans on its current frame. Blended over by a translucent pass, or
// resolved with a moving sample at a multisampled edge, the value stays
// above `NO_MOTION_AT_LEAST` (no motion in render pixels comes near it) or
// reads as motion off the screen.
const NO_MOTION: f32 = 32768.0;
const NO_MOTION_AT_LEAST: f32 = 4096.0;

// The reactive mask a surface writes beside its motion (`rusty::motion`):
// the least share of the current frame a temporal stage takes there.
// Water's ripples, foam and reflections move on their own: half. Labels
// and overlay lines drawn into the picture keep none of their history.
// What draws with the jitter marks at most `REACTIVE_JITTERED`; above it
// the mask also says how much of the pixel was drawn without the jitter,
// as labels and overlay lines are (render-wgpu `labels.wgsl`,
// `overlays.wgsl` write `REACTIVE_OVERLAY` themselves). Clouds a flash of
// light came to or left start anew.
const REACTIVE_WATER: f32 = 0.5;
const REACTIVE_JITTERED: f32 = 0.5;
const REACTIVE_DROP: f32 = 0.5;
const REACTIVE_OVERLAY: f32 = 1.0;
const REACTIVE_ANEW: f32 = 1.0;

// What the offline reference's surface targets say of a pixel, in the base
// colour's alpha (`world.wgsl` `ReferenceOut`, `ray_reference.wgsl`): a
// surface shows there, or water that shows what is behind it.
const REFERENCE_SURFACE: f32 = 1.0;
const REFERENCE_THROUGH: f32 = 2.0;
// In place of the roughness of a surface no light changes.
const REFERENCE_UNLIT: f32 = -1.0;

// How far gusts shift the wind's lean per second.
const GUST_RATE: f32 = 0.9;
const GUST_RATE_2: f32 = 2.3;

// How the wind (`Frame.wind`) leans what stands at `origin` at presentation
// time `time`, per unit of bend and metre of height: a steady share and a
// gusting share that rises and falls with two slow waves, phased by its place.
fn wind_lean_at(wind: vec4<f32>, origin: vec3<f32>, time: f32) -> f32 {
    let place = dot(origin.xz, vec2<f32>(0.37, 0.61));
    let gust = 0.5 + 0.5 * sin(time * GUST_RATE + place) * sin(time * GUST_RATE_2 + place * 1.7);
    return wind.z * mix(1.0, gust, wind.w);
}
