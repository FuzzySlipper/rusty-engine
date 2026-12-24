#define_import_path rusty::land_weather

// The weather over the land where a view asks (`rusty::weather_map`), and the
// fog lying on it.

#import rusty::view::{frame, cloud_ground, world_equivalent}
#import rusty::weather_map::{
    weather_place, weather_word, weather_between, weather_finer, WEATHER_SIDE, WEATHER_WET, WEATHER_FOG, WEATHER_FOG_TOP,
}

fn has_weather_map() -> bool {
    return frame.weather_levels[0].w > 0.0;
}

fn weather_in(level: vec4<f32>, at: vec2<f32>, field: u32) -> f32 {
    let place = weather_place(level, at);
    let word = weather_word(place, field);
    let words = vec4<u32>(
        cloud_ground.shade[word], cloud_ground.shade[word + 1u],
        cloud_ground.shade[word + WEATHER_SIDE], cloud_ground.shade[word + WEATHER_SIDE + 1u]);
    return weather_between(place, field, words, frame.weather_map.x);
}

// A field at the world's `at` (x, z).
fn weather_at(at: vec2<f32>, field: u32) -> f32 {
    let finer = weather_finer(frame.weather_levels[0], at);
    var value = 0.0;
    if finer > 0.0 {
        value = finer * weather_in(frame.weather_levels[0], at, field);
    }
    if finer < 1.0 {
        value += (1.0 - finer) * weather_in(frame.weather_levels[1], at, field);
    }
    return value;
}

// How wet the ground is at a surface's `position`: the scene's one wetness
// without a map.
fn ground_wetness(position: vec3<f32>) -> f32 {
    if !has_weather_map() {
        return frame.weather.x;
    }
    return weather_at(world_equivalent(position).xz, WEATHER_WET);
}

// The ground fog thins out over so many metres under its top.
const FOG_SOFT: f32 = 30.0;
// Its thickness is read once a step: the first so many metres long and each
// after it so much longer, to 50 kilometres off.
const FOG_STEP: f32 = 200.0;
const FOG_LONGER: f32 = 1.5;
const FOG_STEPS: i32 = 12;
// Nothing is seen through so much of it.
const FOG_ENOUGH: f32 = 6.0;

// What a height so many `FOG_SOFT`s under the fog's top has of fog over it.
fn fog_over(under: f32) -> f32 {
    let into = clamp(under, 0.0, 1.0);
    return 0.5 * into * into + max(under - 1.0, 0.0);
}

// How much of what is seen along `ray` from the camera, in the world, the
// ground fog leaves.
fn ground_fog_left(ray: vec3<f32>) -> f32 {
    let ceiling = frame.weather_map.y;
    let eye = world_equivalent(frame.camera.xyz);
    let reach = length(ray);
    let way = ray / max(reach, 1e-6);
    // The part of the ray under the highest fog.
    var near = 0.0;
    var far = reach;
    if eye.y > ceiling {
        if way.y >= 0.0 {
            return 1.0;
        }
        near = (ceiling - eye.y) / way.y;
    } else if way.y > 0.0 {
        far = min(far, (ceiling - eye.y) / way.y);
    }
    var depth = 0.0;
    var long = FOG_STEP;
    for (var step = 0; step < FOG_STEPS && near < far && depth < FOG_ENOUGH; step++) {
        let end = min(near + long, far);
        let middle = eye + way * (0.5 * (near + end));
        let thick = weather_at(middle.xz, WEATHER_FOG);
        if thick > 0.0 {
            // The mean along the step of how deep in the fog it is.
            let top = weather_at(middle.xz, WEATHER_FOG_TOP) + frame.weather_map.z;
            let first = (top - eye.y - way.y * near) / FOG_SOFT;
            let last = (top - eye.y - way.y * end) / FOG_SOFT;
            var within = clamp(0.5 * (first + last), 0.0, 1.0);
            if abs(first - last) > 0.01 {
                within = (fog_over(first) - fog_over(last)) / (first - last);
            }
            depth += thick * within * (end - near);
        }
        near = end;
        long *= FOG_LONGER;
    }
    return exp(-depth);
}
