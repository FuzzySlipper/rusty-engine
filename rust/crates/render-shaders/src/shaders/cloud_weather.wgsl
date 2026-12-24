// What the volumetric clouds are read from, made ahead of the views that
// draw them (render-wgpu `clouds/`): the weather map each frame, the light
// inside the clouds and their shade on the ground a share a frame.

#import rusty::cloudscape::{
    scape, shape_noise, repeating, weather_cloud, weather_more, weather_storms, BLOCK, STORMS, STORM_TALL, STORM_WIDE, DEPTH_KEPT,
    coarse_cloud, light_height, map_place, more_here,
}

#import rusty::weather_map::{
    weather_place, weather_word, weather_between, weather_finer, WEATHER_SIDE, WEATHER_COVER, WEATHER_KIND, WEATHER_BASE,
    WEATHER_TOP, WEATHER_DARKNESS, WEATHER_HIGH, WEATHER_RAIN,
}

struct Share {
    // The levels of the volume being made: xy the low corner, z how far it
    // reaches, w its texels a side.
    maps: array<vec4<f32>, 3>,
    // Toward the lights that shade the ground; w: whether it shines.
    toward: array<vec4<f32>, 2>,
    // x: the first slice or row, y: the texels a side, z: where the shade
    // starts, w: unused.
    first: vec4<u32>,
};

@group(3) @binding(2) var<uniform> share: Share;
@group(3) @binding(3) var cloud_out: texture_storage_2d_array<rgba16float, write>;
@group(3) @binding(4) var more_out: texture_storage_2d_array<rgba16float, write>;
@group(3) @binding(5) var storms_out: texture_storage_2d_array<rgba8uint, write>;
@group(3) @binding(6) var light_out: texture_storage_3d<rgba8unorm, write>;
@group(3) @binding(7) var<storage, read_write> shade_out: array<u32>;

@group(3) @binding(8) var blocks_out: texture_storage_2d_array<rgba16float, write>;

// The weather over the land (`CloudGround`), in words.
@group(2) @binding(10) var<storage, read> land_words: array<u32>;
// Its words are counted from the end of what stands before them.
const LAND_FIRST: u32 = 276u;

fn land_in(level: vec4<f32>, at: vec2<f32>, field: u32) -> f32 {
    let place = weather_place(level, at);
    let word = LAND_FIRST + weather_word(place, field);
    let words = vec4<u32>(
        land_words[word], land_words[word + 1u], land_words[word + WEATHER_SIDE], land_words[word + WEATHER_SIDE + 1u]);
    return weather_between(place, field, words, scape.land.x);
}

fn land_at(at: vec2<f32>, field: u32) -> f32 {
    let finer = weather_finer(scape.land_levels[0], at);
    var value = 0.0;
    if finer > 0.0 {
        value = finer * land_in(scape.land_levels[0], at, field);
    }
    if finer < 1.0 {
        value += (1.0 - finer) * land_in(scape.land_levels[1], at, field);
    }
    return value;
}

// Billows a cloud apart, evened (0 to 1), as fine as a texel resolves.
fn heaps_at(at: vec2<f32>, tile: f32, texel: f32) -> f32 {
    return textureSampleLevel(shape_noise, repeating, vec3<f32>(at / tile, 0.55), clamp(log2(texel * 128.0 / tile) + 0.5, 0.0, 5.0)).x;
}

fn wide_noise(at: vec2<f32>, tile: f32, slice: f32) -> f32 {
    return textureSampleLevel(shape_noise, repeating, vec3<f32>(at / tile, slice), 1.0).z;
}

// One texel of the weather: the layer, thicker here and thinner there over
// some kilometres, then its regions, or the weather over the land in place of
// both, then the storms that reach it.
@compute @workgroup_size(8, 8, 1)
fn cs_weather(@builtin(global_invocation_id) id: vec3<u32>) {
    let map = scape.weather[id.z];
    if any(id.xy >= vec2<u32>(u32(map.w))) {
        return;
    }
    let at = map.xy + (vec2<f32>(id.xy) + 0.5) * map.z / map.w;
    let drifted = at - scape.drift.xy;
    // Smooth noise of about 0.5 ± 0.2.
    let broad = (wide_noise(drifted, 61000.0, 0.37) - 0.5) + 0.7 * (wide_noise(drifted.yx, 23000.0, 0.81) - 0.5);
    let fine = wide_noise(at, 9000.0, 0.13) - 0.5;
    let on_land = scape.land_levels[0].w > 0.0;
    var cover = scape.layer.x;
    var kind = scape.layer.w;
    var base = scape.layer.y;
    var tall = scape.layer.z;
    var dark = 0.0;
    var rain = 0.0;
    var wisps = scape.look.w;
    if on_land {
        cover = land_at(at, WEATHER_COVER);
        kind = land_at(at, WEATHER_KIND);
        base = land_at(at, WEATHER_BASE);
        tall = max(land_at(at, WEATHER_TOP) - base, 1.0);
        base += scape.more.w;
        dark = land_at(at, WEATHER_DARKNESS);
        rain = land_at(at, WEATHER_RAIN);
        wisps = land_at(at, WEATHER_HIGH);
    }
    // Fully clear and fully covered skies stay so, and a sheet is evener than
    // heaps are.
    cover = clamp(cover + broad * mix(2.2, 5.0, min(kind, 1.0)) * cover * (1.0 - cover), 0.0, 1.0);
    // The land's weather has what the regions bring in it.
    let patches = select(u32(scape.counts.y), 0u, on_land);
    for (var index = 0u; index < patches; index++) {
        let region = scape.patches[index];
        let away = distance(at, region.place.xy) / max(region.place.z, 1.0);
        let inside = 1.0 - smoothstep(0.6, 1.0, away + (fine * 0.9 + broad * 0.5) * 0.5);
        cover = max(cover, region.place.w * inside);
        tall = mix(tall, region.body.x, inside);
        kind = mix(kind, region.body.y, inside);
        dark = max(dark, region.body.z * inside);
        rain = max(rain, region.body.w * inside);
    }
    // Heaped cloud gathers in heaps, tall where they are broad, with open
    // sky between; a sheet hangs lower here and higher there.
    let texel = map.z / map.w;
    let heaped = min(kind, 1.0);
    if cover > 0.0 {
        // A sheet's thin parts are lost to its soft top: as much again, so
        // the sky is covered as asked.
        cover += 0.42 * (1.0 - cover) * (1.0 - cover) * smoothstep(0.0, 0.15, cover) * (1.0 - heaped);
        let lone = heaps_at(drifted, scape.drift.z * 1.9, texel) - (1.0 - cover);
        let heap = clamp(lone / 0.42, -0.6, 1.0);
        let gathered = clamp(cover * 0.45 + 0.38 + heap * 0.55, 0.0, 1.0) * smoothstep(-0.45, 0.0, heap);
        cover = mix(cover, gathered, heaped * (1.0 - smoothstep(0.8, 1.0, cover)));
        tall *= mix(1.0, clamp(0.55 + heap * 0.55 + broad * 0.8, 0.35, 1.35), heaped);
        let hung = (wide_noise(drifted, scape.drift.z * 2.3, 0.7) - 0.5) * 1.1 + (wide_noise(drifted, scape.drift.z * 0.9, 0.2) - 0.5) * 0.5;
        base += hung * tall * 0.8 * (1.0 - heaped);
        base = max(base, scape.slab.x);
    }
    var who = vec4<u32>(255u);
    var found = 0u;
    for (var index = 0u; index < u32(scape.counts.x); index++) {
        let storm = scape.storms[index];
        let away = distance(at, storm.place.xy);
        if found < 4u && away < storm.place.z * STORM_WIDE * 1.42 + texel {
            who[found] = index;
            found++;
        }
        // Lower cloud gathers about its foot, and joins it to the layer.
        let foot = 1.0 - smoothstep(0.75, 1.25, away / max(storm.place.z, 1.0) + fine * 0.8);
        cover = max(cover, 0.55 * foot * storm.body.z);
        dark = max(dark, storm.body.y * foot);
        let under = 1.0 - smoothstep(0.45, 0.85, away / max(storm.place.z, 1.0) + fine * 0.7);
        if !on_land {
            rain = max(rain, storm.body.w * under);
        }
    }
    textureStore(cloud_out, id.xy, id.z, vec4<f32>(cover, kind, base, base + tall));
    textureStore(more_out, id.xy, id.z, vec4<f32>(dark, wisps, rain, f32(found)));
    textureStore(storms_out, id.xy, id.z, who);
}

// One block of the weather: the highest cloud over it, and its rain.
@compute @workgroup_size(8, 8, 1)
fn cs_blocks(@builtin(global_invocation_id) id: vec3<u32>) {
    let texels = i32(BLOCK);
    let last = i32(scape.weather[id.z].w) - 1;
    let first = vec2<i32>(id.xy) * texels;
    let level = i32(id.z);
    var top = -1e4;
    var rain = 0.0;
    for (var y = -1; y <= texels; y++) {
        for (var x = -1; x <= texels; x++) {
            let at = clamp(first + vec2<i32>(x, y), vec2<i32>(0), vec2<i32>(last));
            let cloud = textureLoad(weather_cloud, at, level, 0);
            let more = textureLoad(weather_more, at, level, 0);
            // A clear texel's top still leans the tops beside it upward.
            top = max(top, select(cloud.z, cloud.w, cloud.x > 0.0));
            rain = max(rain, more.z);
            if more.w > 0.0 {
                let who = textureLoad(weather_storms, at, level, 0);
                for (var each = 0; each < 4 && who[each] < STORMS; each++) {
                    let storm = scape.storms[who[each]];
                    top = max(top, storm.place.w + storm.body.x * STORM_TALL);
                }
            }
        }
    }
    textureStore(blocks_out, id.xy, id.z, vec4<f32>(top, rain, 0.0, 0.0));
}

// The optical depth from `p` toward `toward`, read in ever longer strides
// from `first` metres on, until it is `most`.
fn depth_toward(p: vec3<f32>, toward: vec3<f32>, first: f32, most: f32) -> f32 {
    var along = first * 0.5;
    var stride = first;
    var depth = 0.0;
    let texel = scape.drift.z / 128.0;
    for (var step = 0; step < 8; step++) {
        let at = p + toward * (along + stride * 0.5);
        if at.y >= scape.slab.y || (at.y < scape.slab.x && toward.y <= 0.0) {
            break;
        }
        if at.y > scape.slab.x {
            depth += coarse_cloud(at, clamp(log2(stride / texel) - 1.0, 0.0, 5.0)) * stride;
        }
        if depth > most {
            break;
        }
        along += stride;
        stride *= 1.7;
    }
    return depth;
}

@compute @workgroup_size(4, 4, 1)
fn cs_light(@builtin(global_invocation_id) id: vec3<u32>) {
    let slices = u32(scape.slab.z);
    let cell = vec3<u32>(id.xy, id.z + share.first.x);
    let level = cell.z / slices;
    let map = share.maps[level];
    let xz = map.xy + (vec2<f32>(cell.xy) + 0.5) * map.z / map.w;
    let p = vec3<f32>(xz.x, light_height(f32(cell.z % slices) / f32(slices - 1u)), xz.y);
    let first = 150.0 * exp2(f32(level));
    var depths = vec3<f32>(0.0);
    if scape.sun.w > 0.0 {
        depths.x = depth_toward(p, scape.sun.xyz, first, 18.0);
    }
    depths.y = depth_toward(p, vec3<f32>(0.0, 1.0, 0.0), first * 2.0, 60.0);
    if scape.moon.w > 0.0 {
        depths.z = depth_toward(p, scape.moon.xyz, first, 18.0);
    }
    textureStore(light_out, cell, vec4<f32>(exp(-depths * DEPTH_KEPT), 1.0));
}

// The shade on the ground: for each place at the world's zero, how much of
// each light comes through the clouds along the way to it, and how hard it
// rains there. A place higher up is met by the same rays (`rusty::clouds`
// `cloud_light`).
const SHADE_STEPS: i32 = 14;

@compute @workgroup_size(8, 8, 1)
fn cs_shade(@builtin(global_invocation_id) id: vec3<u32>) {
    let side = share.first.y;
    let row = id.y + share.first.x;
    let level = row / side;
    if id.x >= side || level >= 2u {
        return;
    }
    let map = share.maps[level];
    let at = map.xy + (vec2<f32>(f32(id.x), f32(row % side)) + 0.5) * map.z / map.w;
    var through = vec2<f32>(1.0);
    for (var light = 0; light < 2; light++) {
        let toward = share.toward[light];
        if toward.w <= 0.0 {
            continue;
        }
        let rise = max(toward.y, 0.05);
        let start = (scape.slab.x - scape.more.w) / rise;
        let stride = (scape.slab.y - scape.slab.x) / rise / f32(SHADE_STEPS);
        var depth = 0.0;
        for (var step = 0; step < SHADE_STEPS; step++) {
            // Closer together low down, as the light's slices.
            let from_low = pow((f32(step) + 0.5) / f32(SHADE_STEPS), 1.7);
            let width = 1.7 * pow((f32(step) + 0.5) / f32(SHADE_STEPS), 0.7);
            let along = start + from_low * stride * f32(SHADE_STEPS);
            let p = vec3<f32>(at.x + toward.x * along, scape.slab.x + from_low * (scape.slab.y - scape.slab.x), at.y + toward.z * along);
            depth += coarse_cloud(p, 1.0) * stride * width;
        }
        through[light] = exp(-depth * 0.3);
    }
    let more = more_here(map_place(at));
    let packed = pack4x8unorm(vec4<f32>(through, more.z, more.x));
    shade_out[share.first.z + row * side + id.x] = packed;
}
