#define_import_path rusty::weather_map

// How the weather over the land lies in its words (render-model
// `WeatherCells`): two levels, the finer first, each a square of cells for one
// field after another. A word holds a field at the two weathers the map goes
// over between. Whoever reads it has the words bound at a place of its own:
// `rusty::land_weather` in the views, `cloud_weather.wgsl` for the volumetric
// clouds.

const WEATHER_SIDE: u32 = 160u;
// Cells over which the finer level goes over into the wider, at its edge.
const WEATHER_EDGE: f32 = 6.0;

const WEATHER_COVER: u32 = 0u;
const WEATHER_KIND: u32 = 1u;
const WEATHER_BASE: u32 = 2u;
const WEATHER_TOP: u32 = 3u;
const WEATHER_DARKNESS: u32 = 4u;
const WEATHER_HIGH: u32 = 5u;
const WEATHER_RAIN: u32 = 6u;
const WEATHER_WET: u32 = 7u;
const WEATHER_FOG: u32 = 8u;
const WEATHER_FOG_TOP: u32 = 9u;

// The four cells about a place in a level: the first one's word for the first
// field, and how far the place is on toward the others.
struct WeatherPlace {
    first: u32,
    part: vec2<f32>,
};

fn weather_place(level: vec4<f32>, at: vec2<f32>) -> WeatherPlace {
    let last = f32(WEATHER_SIDE) - 1.0;
    let cell = clamp((at - level.xy) / level.z - 0.5, vec2<f32>(0.0), vec2<f32>(last));
    let low = min(floor(cell), vec2<f32>(last - 1.0));
    return WeatherPlace(u32(level.w) + u32(low.y) * WEATHER_SIDE + u32(low.x), cell - low);
}

fn weather_word(place: WeatherPlace, field: u32) -> u32 {
    return place.first + field * WEATHER_SIDE * WEATHER_SIDE;
}

// A field from its 65,535ths (render-model `WeatherField::RANGES`).
fn weather_unpacked(field: u32, part: f32) -> f32 {
    switch field {
        case WEATHER_KIND: {
            return part * 2.0;
        }
        case WEATHER_BASE, WEATHER_TOP, WEATHER_FOG_TOP: {
            return part * 16384.0 - 2000.0;
        }
        case WEATHER_FOG: {
            return part * 0.25;
        }
        default: {
            return part;
        }
    }
}

// A field, of the words of the four cells, along x and then along z.
fn weather_between(place: WeatherPlace, field: u32, words: vec4<u32>, over: f32) -> f32 {
    let low = mix(unpack2x16unorm(words.x), unpack2x16unorm(words.y), place.part.x);
    let high = mix(unpack2x16unorm(words.z), unpack2x16unorm(words.w), place.part.x);
    let there = mix(low, high, place.part.y);
    return weather_unpacked(field, mix(there.x, there.y, over));
}

// How much of what is read at a place is the finer level's.
fn weather_finer(level: vec4<f32>, at: vec2<f32>) -> f32 {
    let middle = f32(WEATHER_SIDE) * 0.5;
    let off = abs((at - level.xy) / level.z - middle);
    return clamp((middle - 1.0 - max(off.x, off.y)) / WEATHER_EDGE, 0.0, 1.0);
}
