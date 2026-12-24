#define_import_path rusty::cloudscape

// The volumetric clouds' one description of the weather, and the cloud it
// puts at a place. Everything that asks reads it here: the march the view
// sees, the light inside the clouds, the shade on the ground.
//
// The weather map (`cloud_weather.wgsl` `cs_weather`) says for each place
// how much cloud stands over it, of what kind and between which heights: two
// levels about the camera, made each frame from the layer and its regions, or
// from the weather over the land where the scene has it.
// The layer's clouds are noise kept where the map wants cloud, drifting as a
// whole. A storm (a cumulonimbus region) is a volume of its own
// (`cloud_noise.wgsl` `cs_storm`) in its own frame, which goes where it goes,
// so it keeps its shape from the horizon to overhead.

#import rusty::types::PI

const STORMS: u32 = 32u;
// A storm's cells in the atlas of them (render-wgpu `clouds/storms.rs`), and
// the storms side by side.
const STORM_CELLS: vec3<f32> = vec3<f32>(96.0, 48.0, 96.0);
const STORM_ROW: u32 = 8u;
const STORM_ATLAS: vec3<f32> = vec3<f32>(768.0, 48.0, 384.0);
// How far past its radius and its height a storm's volume reaches.
const STORM_WIDE: f32 = 1.3;
const STORM_TALL: f32 = 1.06;

struct Storm {
    // xy: its centre now (world x, z); z: its radius; w: its base's height.
    place: vec4<f32>,
    // x: its height above the base; y: its darkness; z: how much of it there
    // is (0 to 1); w: how hard it rains under it (0 to 1).
    body: vec4<f32>,
    // xy: the cosine and sine of its turn; z: its place in the atlas; w: its
    // inner light's strength.
    frame: vec4<f32>,
    // rgb: its inner light's colour.
    glow: vec4<f32>,
};

// A region of the layer (any other kind than a storm).
struct Patch {
    // xy: its centre now; z: its radius; w: its coverage.
    place: vec4<f32>,
    // x: its thickness; y: its kind; z: its darkness; w: its rain.
    body: vec4<f32>,
};

struct Scape {
    // The weather map's levels: xy the low corner (world x, z), z how far it
    // reaches, w its texels a side.
    weather: array<vec4<f32>, 2>,
    // The light volume's levels, alike, for the one made last and the one
    // before it.
    light: array<vec4<f32>, 3>,
    light_before: array<vec4<f32>, 3>,
    // x: the lowest base, y: the highest top, z: the light volume's slices a
    // level, w: the planet's radius.
    slab: vec4<f32>,
    // xy: how far the layer's clouds have drifted; z: their tile, metres; w:
    // the detail's tile.
    drift: vec4<f32>,
    // The layer: x its coverage, y its base, z its thickness, w its kind.
    layer: vec4<f32>,
    // x: extinction per metre of full cloud; y: how sharply it rises from a
    // rim; z: how much the detail erodes it; w: the high wisps' cover.
    look: vec4<f32>,
    // xy: the wind's direction; z: how far a cloud's top leans down it, a
    // metre a metre; w: the wisps' height.
    wind: vec4<f32>,
    // x: storms, y: patches; z: the march's steps; w: its shortest step.
    counts: vec4<f32>,
    // x: the march's reach; y: the haze's length; z: the time; w: how far the
    // light has gone over from the volume before to the last one.
    march: vec4<f32>,
    // x: the step's growth with distance; y: the taps toward the light a
    // sample takes itself; z: whether it rains anywhere; w: the height
    // of the world's zero in the scene.
    more: vec4<f32>,
    // Toward the main light, and toward the second; w: whether it shines.
    sun: vec4<f32>,
    moon: vec4<f32>,
    // The weather over the land, as in `Frame`; without it `land_levels[0].w`
    // is 0 and the layer and its patches say the weather.
    land: vec4<f32>,
    land_levels: array<vec4<f32>, 2>,
    storms: array<Storm, STORMS>,
    patches: array<Patch, STORMS>,
};

@group(2) @binding(0) var<uniform> scape: Scape;
@group(2) @binding(1) var repeating: sampler;
@group(2) @binding(2) var clamping: sampler;
@group(2) @binding(3) var shape_noise: texture_3d<f32>;
@group(2) @binding(4) var detail_noise: texture_3d<f32>;
// x: how much cloud (0 to 1), y: its kind, z: its base, w: its top.
@group(2) @binding(5) var weather_cloud: texture_2d_array<f32>;
// x: how dark its underside is, y: the wisps above, z: rain, w: whether a
// storm's volume reaches here.
@group(2) @binding(6) var weather_more: texture_2d_array<f32>;
// The storms that reach a texel, up to four (255: none).
@group(2) @binding(7) var weather_storms: texture_2d_array<u32>;
// x: how far inside the storm (0.5 at its face), y: how billowy (0 a wisp),
// z: the rain's core.
@group(2) @binding(8) var storm_volumes: texture_3d<f32>;

// The map in blocks of `BLOCK` texels a side: x the highest top of any cloud
// over the block and the texels about it, y its hardest rain. A ray crosses a
// block it is above in one stride.
@group(2) @binding(9) var weather_blocks: texture_2d_array<f32>;
const BLOCK: f32 = 8.0;

// The weather map's level at `xz`, and where in it.
struct MapPlace {
    uv: vec2<f32>,
    level: i32,
};

fn map_place(xz: vec2<f32>) -> MapPlace {
    for (var level = 0; level < 1; level++) {
        let map = scape.weather[level];
        let uv = (xz - map.xy) / map.z;
        if all(uv > vec2<f32>(0.01)) && all(uv < vec2<f32>(0.99)) {
            return MapPlace(uv, level);
        }
    }
    let map = scape.weather[1];
    return MapPlace((xz - map.xy) / map.z, 1);
}

// The block about `place`, and how far a ray from `p` toward `direction`
// runs to its side, metres.
fn block_here(place: MapPlace) -> vec4<f32> {
    let blocks = scape.weather[place.level].w / BLOCK;
    return textureLoad(weather_blocks, vec2<i32>(clamp(place.uv, vec2<f32>(0.0), vec2<f32>(0.9999)) * blocks), place.level, 0);
}

fn block_run(place: MapPlace, direction: vec2<f32>) -> f32 {
    let map = scape.weather[place.level];
    let within = fract(clamp(place.uv, vec2<f32>(0.0), vec2<f32>(0.9999)) * map.w / BLOCK);
    let left = select(within, 1.0 - within, direction > vec2<f32>(0.0)) / max(abs(direction), vec2<f32>(1e-5));
    return min(left.x, left.y) * map.z * BLOCK / map.w;
}

fn cloud_here(place: MapPlace) -> vec4<f32> {
    return textureSampleLevel(weather_cloud, clamping, place.uv, place.level, 0.0);
}

fn more_here(place: MapPlace) -> vec4<f32> {
    return textureSampleLevel(weather_more, clamping, place.uv, place.level, 0.0);
}

// The height of a point `along` metres from `eye` toward `direction`, over a
// ground that curves away.
fn height_along(eye: f32, rise: f32, along: f32) -> f32 {
    return eye + rise * along + along * along * (1.0 - rise * rise) / (2.0 * scape.slab.w);
}

// How the layer's cloud of `kind` fills its height: how much cover it loses
// at `h` (0 at its base, 1 at its top). A sheet stays whole; a heap narrows
// to a dome; a flat bottom closes at once.
fn layer_taper(h: f32, kind: f32) -> f32 {
    let sheet = 0.5 * (1.0 - smoothstep(0.0, 0.3, h)) + 0.8 * smoothstep(0.45, 1.0, h);
    let heap = 0.9 * (1.0 - smoothstep(0.0, 0.05, h)) + 0.72 * pow(h, 1.35) + 0.4 * smoothstep(0.75, 1.0, h);
    let tower = 0.9 * (1.0 - smoothstep(0.0, 0.05, h)) + 0.5 * h + 0.3 * smoothstep(0.75, 1.0, h);
    if kind < 1.0 {
        return mix(sheet, heap, kind);
    }
    return mix(heap, tower, kind - 1.0);
}

// A cloud's rim at a place: x how far within it (below 0: outside), y how
// fast it fills from there.
const NO_CLOUD: vec2<f32> = vec2<f32>(-1.0, 1.0);

fn filled(rim: vec2<f32>) -> f32 {
    return clamp(rim.x * rim.y, 0.0, 1.0);
}

// The layer's cloud at `p` (y its height above the world's zero) under the
// weather `here`, before its rims are eroded. `lod` is the noise's level that
// the reader's step resolves.
fn layer_cloud(p: vec3<f32>, here: vec4<f32>, lod: f32) -> vec2<f32> {
    let h = (p.y - here.z) / max(here.w - here.z, 1.0);
    if here.x <= 0.001 || h <= 0.0 || h >= 1.0 {
        return NO_CLOUD;
    }
    let kind = here.y;
    let up = p.y - here.z;
    // Wind shear: tops lean ahead of their bases.
    let leaned = p.xz - scape.drift.xy - scape.wind.xy * up * scape.wind.z;
    // A sheet's billows are flat; a heap stands in columns.
    let heaped = min(kind, 1.0);
    let stretch = mix(2.4, 0.6, heaped) + 0.4 * max(kind - 1.0, 0.0);
    let q = vec3<f32>(leaned.x, up * stretch, leaned.y) / scape.drift.z;
    let shape = textureSampleLevel(shape_noise, repeating, q, lod);
    // The noise is spread evenly over 0 to 1, so the share of it above
    // 1 - cover is the cover.
    // Smooth below, and heaped with smaller billows toward the top.
    let body = shape.x + (shape.y - 0.5) * mix(0.08, 0.46, h) * heaped;
    let rim = body - (1.0 - here.x) - layer_taper(h, kind) * mix(0.75, 0.55, here.x) * min(here.x * 2.5, 1.0);
    // A sky all but covered closes over what the finest billows would open.
    let closed = ERODED * 1.6 * scape.look.z * smoothstep(0.7, 0.95, here.x);
    // However thick, it ends in billows below its ceiling, not cut flat by it.
    let billows = mix(0.3, 0.8, heaped);
    let ceiling = (1.0 - h) * 3.0 + (shape.y - 1.0) * billows;
    // Nor is its flat bottom quite flat.
    let floor = up / 140.0 + (shape.y - 1.0) * 0.7 * heaped;
    return vec2<f32>(min(rim + closed, min(ceiling, floor)), scape.look.y * mix(0.3, 1.0, heaped));
}

// The storms' cloud at `p`, before erosion: xy its rim, z how billowy it is,
// w the storm (its number) it is of. Well away from any of it x is `CLEAR_OF`
// or less, and y how far the nearest is at least, metres.
const CLEAR_OF: f32 = -2.0;

fn storm_cloud(p: vec3<f32>, place: MapPlace, lod: f32) -> vec4<f32> {
    var most = vec4<f32>(NO_CLOUD, 1.0, 255.0);
    var gap = 1e6;
    let size = scape.weather[place.level].w;
    let texel = vec2<i32>(clamp(place.uv * size, vec2<f32>(0.0), vec2<f32>(size - 1.0)));
    let who = textureLoad(weather_storms, texel, place.level, 0);
    for (var at = 0; at < 4; at++) {
        let index = who[at];
        if index >= STORMS {
            break;
        }
        let storm = scape.storms[index];
        let offset = p.xz - storm.place.xy;
        let turned = vec2<f32>(
            offset.x * storm.frame.x + offset.y * storm.frame.y,
            offset.y * storm.frame.x - offset.x * storm.frame.y,
        );
        let unit = vec3<f32>(
            turned.x / (storm.place.z * STORM_WIDE) * 0.5 + 0.5,
            (p.y - storm.place.w) / (storm.body.x * STORM_TALL),
            turned.y / (storm.place.z * STORM_WIDE) * 0.5 + 0.5,
        );
        if any(unit <= vec3<f32>(0.0)) || any(unit >= vec3<f32>(1.0)) {
            continue;
        }
        let slot = u32(storm.frame.z);
        let cell = vec3<f32>(f32(slot % STORM_ROW), 0.0, f32(slot / STORM_ROW));
        let inside = clamp(unit * STORM_CELLS, vec3<f32>(0.5), STORM_CELLS - 0.5);
        let volume = textureSampleLevel(storm_volumes, clamping, (cell * STORM_CELLS + inside) / STORM_ATLAS, 0.0);
        if volume.x <= 0.02 {
            // The volume fills over a tenth of a storm's height about it, of
            // which the billows reach out into half.
            gap = min(gap, storm.body.x * 0.045);
            continue;
        }
        gap = 0.0;
        // Its own billows, in its own frame: the volume says where its towers
        // stand, the noise what they are heaped of.
        let scale = clamp(storm.body.x * 0.95, 1500.0, 9500.0);
        let q = vec3<f32>(turned.x, p.y - storm.place.w, turned.y) / scale + vec3<f32>(f32(slot) * 0.37);
        let heap = textureSampleLevel(shape_noise, repeating, q, max(lod + log2(scape.drift.z / scale), 1.0));
        let lumps = heap.x * 0.8 + heap.y * 0.2 - 0.5;
        let grown = volume.x - 0.5 - 0.35 * (1.0 - storm.body.z);
        let rim = grown + lumps * mix(0.10, 0.46, volume.y);
        if rim > most.x {
            most = vec4<f32>(rim, mix(2.5, 9.0, volume.y), volume.y, f32(index));
        }
    }
    if gap > 0.0 {
        return vec4<f32>(CLEAR_OF, gap, 1.0, 255.0);
    }
    return most;
}

// The finest billows eat into a cloud's rim: heaped ones round, rags torn.
// `billowy` is 1 for a rising heap, 0 for ice and rags; a storm's billows
// are `size` times the layer's; `stride` is the reader's step.
fn eroded(rim: vec2<f32>, p: vec3<f32>, billowy: f32, size: f32, stride: f32) -> vec2<f32> {
    let tile = scape.drift.w * size;
    let fine = log2(stride * 64.0 / tile) - 1.0;
    let strength = scape.look.z * (1.0 - smoothstep(2.5, 5.0, fine));
    // A storm's rims run over a shorter stretch of it.
    let depth = strength * mix(0.32, 0.42, billowy) * select(1.0, 0.45, size > 1.0);
    // Deep within nothing of it is left to see.
    if strength <= 0.0 || rim.x * rim.y > 1.0 + depth * rim.y {
        return rim;
    }
    let q = vec3<f32>(p.x - scape.drift.x, p.y - scape.layer.y - scape.march.z * 1.2, p.z - scape.drift.y) / tile;
    let detail = textureSampleLevel(detail_noise, repeating, q, clamp(fine, 0.0, 4.0));
    return vec2<f32>(rim.x - mix(detail.y, 1.0 - detail.x, billowy) * depth, rim.y);
}

// What the finest billows take of a rim, all told.
const ERODED: f32 = 0.2;
const STORM_BILLOWS: f32 = 3.2;

// The optical depth a metre of the cloud at `p` holds, for light and shade.
fn coarse_cloud(p: vec3<f32>, lod: f32) -> f32 {
    let place = map_place(p.xz);
    let more = more_here(place);
    var rim = layer_cloud(p, cloud_here(place), lod);
    if more.w > 0.0 {
        let storm = storm_cloud(p, place, lod);
        if storm.x > rim.x {
            rim = storm.xy;
        }
    }
    return extinction(filled(vec2<f32>(rim.x - ERODED * scape.look.z, rim.y)));
}

fn extinction(dense: f32) -> f32 {
    return dense * dense * (1.5 - 0.5 * dense) * scape.look.x;
}

// The light volume (`cloud_weather.wgsl` `cs_light`): three levels, one
// above the other, each `scape.slab.z` slices closer together low down, where
// the common clouds are. What it holds is the share of the light left after
// a third of the depth (less of the depth to the open sky, which tells a
// thick cloud's underside from a thicker one's), which eight bits hold and
// filtering keeps.
@group(3) @binding(0) var light_after: texture_3d<f32>;
@group(3) @binding(1) var light_before: texture_3d<f32>;
const DEPTH_KEPT: vec3<f32> = vec3<f32>(0.3333, 0.09, 0.3333);

fn light_slice(height: f32) -> f32 {
    return sqrt(clamp((height - scape.slab.x) / (scape.slab.y - scape.slab.x), 0.0, 1.0));
}

fn light_height(slice: f32) -> f32 {
    return scape.slab.x + (scape.slab.y - scape.slab.x) * slice * slice;
}

// The share of the light left at `p`, crossing from each level to the wider
// one over the last of its reach.
fn light_kept(volume: texture_3d<f32>, p: vec3<f32>, maps: array<vec4<f32>, 3>) -> vec3<f32> {
    var levels = maps;
    let slices = scape.slab.z;
    let w = light_slice(p.y) * (slices - 1.0) + 0.5;
    var kept = vec3<f32>(0.0);
    var left = 1.0;
    for (var level = 0; level < 3; level++) {
        let map = levels[level];
        let uv = (p.xz - map.xy) / map.z;
        let edge = max(abs(uv.x - 0.5), abs(uv.y - 0.5));
        let share = select(left * (1.0 - smoothstep(0.38, 0.48, edge)), left, level == 2);
        if share > 0.0 {
            let place = vec3<f32>(uv, (w + f32(level) * slices) / (3.0 * slices));
            kept += textureSampleLevel(volume, clamping, place, 0.0).xyz * share;
            left -= share;
        }
        if left <= 0.0 {
            break;
        }
    }
    return kept;
}

// The optical depth from `p` to the main light, the open sky above, and the
// second light.
fn light_depths(p: vec3<f32>) -> vec3<f32> {
    var kept = light_kept(light_after, p, scape.light);
    if scape.march.w < 1.0 {
        kept = mix(light_kept(light_before, p, scape.light_before), kept, scape.march.w);
    }
    return -log(max(kept, vec3<f32>(0.002))) / DEPTH_KEPT;
}
