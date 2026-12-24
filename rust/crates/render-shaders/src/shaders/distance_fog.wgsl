#define_import_path rusty::distance_fog

// The distance fog (`SetFog`, thinned with height and turned toward the haze
// colour near the sun by the atmosphere), and in its colour the fog that lies
// on the land (`rusty::land_weather`, `SetWeatherMap`). The finish pass lays it over the
// finished picture (`finish_pass.wgsl`), so a fog colour equal to the
// background's fades geometry into it exactly.
//
// The finish finds how far off a pixel is by the depth of the solid scene,
// which says nothing of what blends over it. In a view with this fog, what
// blends therefore leaves beside its colour, in targets of its own
// (FOG_APART, render-wgpu `ColorTarget::fog_apart`), what the finish needs to fog the two
// apart: `Apart`.

#import rusty::view::{frame, world_equivalent}
#import rusty::land_weather::ground_fog_left
#import rusty::eye_water::in_eye_water

const FOG_LINEAR: u32 = 1u;
const FOG_EXPONENTIAL: u32 = 2u;
const FOG_EXPONENTIAL_SQUARED: u32 = 3u;
// No more than the land's.
const FOG_GROUND: u32 = 4u;

// The fog's mean density along `ray` from the camera, relative to its
// density at the base height.
fn height_density(ray: vec3<f32>) -> f32 {
    return mean_density(world_equivalent(frame.camera.xyz).y, ray.y, frame.atmosphere.x, frame.atmosphere.y);
}

// The mean density over a way that starts at height `low` and climbs by
// `rise`, relative to that at the height `base`: density falls by `e` every
// `falloff` up (0: it does not), so the way's mean is (e0 - e1) /
// (Δy / falloff) of its ends' densities.
fn mean_density(low: f32, rise: f32, base: f32, falloff: f32) -> f32 {
    if falloff <= 0.0 {
        return 1.0;
    }
    let start = min((base - low) / falloff, 80.0);
    let climb = rise / falloff;
    if abs(climb) < 1e-4 {
        return exp(start - climb * 0.5);
    }
    return (exp(start) - exp(min(start - climb, 80.0))) / climb;
}

// The fog's colour along `ray`: toward the haze colour by how near the ray
// looks to the sun.
fn fog_color(ray: vec3<f32>) -> vec3<f32> {
    let exponent = frame.atmosphere.z;
    if exponent <= 0.0 || frame.sun.w <= 0.0 {
        return frame.fog_color.rgb;
    }
    let toward_sun = max(dot(normalize(ray), frame.sun.xyz), 0.0);
    return mix(frame.fog_color.rgb, frame.haze.rgb, pow(toward_sun, exponent));
}

// How much of what is seen along `ray` from the camera the distance fog
// leaves.
fn visibility(ray: vec3<f32>) -> f32 {
    // Thinner air above the base height reads as a shorter distance.
    return visibility_past(length(ray) * height_density(ray));
}

// How much `distance` metres of the fog as it is at its base height leave.
fn visibility_past(distance: f32) -> f32 {
    let fog = frame.modes.y;
    if fog == FOG_LINEAR {
        return clamp((frame.finish.z - distance) / (frame.finish.z - frame.finish.y), 0.0, 1.0);
    } else if fog == FOG_EXPONENTIAL {
        return exp(-frame.finish.w * distance);
    } else if fog == FOG_EXPONENTIAL_SQUARED {
        let optical = frame.finish.w * distance;
        return exp(-optical * optical);
    }
    return 1.0;
}

// How much the fog hides of what stands at `position` in the target and its
// depth. The distance fog begins where the volumetric fog ends, as the
// finish's does, and none lies in the water of a place.
fn hidden_at(position: vec3<f32>) -> f32 {
    let uv = (position.xy - frame.viewport.xy) / frame.viewport.zw;
    if in_eye_water(uv) {
        return 0.0;
    }
    let world = frame.inv_view_proj * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, position.z, 1.0);
    return hidden_along(world.xyz / world.w - frame.camera.xyz);
}

fn hidden_along(ray: vec3<f32>) -> f32 {
    let reach = length(ray);
    if reach <= 0.0 {
        return 0.0;
    }
    var left = ground_fog_left(ray);
    let past = reach - frame.volumetric_fog.x;
    if past > 0.0 {
        left *= visibility(ray * (past / reach));
    }
    return 1.0 - left;
}

#ifdef FOG_APART
// What a blended draw leaves for the finish, each blended over what the draws
// behind it left as its colour is over theirs: premultiplied, by its cover.
struct Apart {
    // rgb: the light it drew; a: how much it covers.
    light: vec4<f32>,
    // What the fog in front of it hides of those four, two in each: a: how
    // much it covers, by which each is blended. (More in one target would
    // leave none of WebGPU's 32 bytes a sample for the cover.)
    hidden_rg: vec4<f32>,
    hidden_ba: vec4<f32>,
};

fn apart_of(light: vec4<f32>, hidden: vec4<f32>) -> Apart {
    return Apart(light, vec4<f32>(hidden.rg, 0.0, light.a), vec4<f32>(hidden.ba, 0.0, light.a));
}

// Of a premultiplied colour, `hidden` of it behind the fog.
fn apart(color: vec4<f32>, hidden: f32) -> Apart {
    return apart_of(color, color * hidden);
}

// Of one blended by its alpha.
fn apart_straight(color: vec4<f32>, hidden: f32) -> Apart {
    return apart(vec4<f32>(color.rgb * color.a, color.a), hidden);
}

// Of one added to what is behind it, which covers nothing.
fn apart_added(color: vec4<f32>, hidden: f32) -> Apart {
    return apart(vec4<f32>(color.rgb, 0.0), hidden);
}
#endif
