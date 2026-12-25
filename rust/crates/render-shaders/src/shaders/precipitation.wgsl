// Precipitation around the camera (render-wgpu `precipitation.rs`): each
// drop is one instanced quad placed by its index, with no simulation. A
// drop's seed sets where it starts in a box around the camera; it falls at
// the volume's velocity and wraps within the box, which is tiled across the
// world, so drops stay put in the world as the camera moves and the density
// stays even. Streaks stretch along their velocity; flakes face the camera.
// Drops fade out toward the box's sides so the wrap never pops, are hidden
// behind the world and fade softly into it (the world's depth in group 2),
// and are not drawn where an ambient light's sky layer says the sky is
// closed overhead, nor under the sea. They draw over the finished picture, so
// each is finished here: toned, and behind the distance fog before it.
// With a block size (`Precipitation.grid`) a drop is hard
// blocks on a screen grid instead (`block_drop`).

#import rusty::view::{frame, projected, world_fade}
#import rusty::depth::depth_empty
#import rusty::lighting::open_sky_filtered
#import rusty::fog_reach::{fogged, fogged_added, distance_at}
#import rusty::eye_water::{in_eye_water, eye_water_reach}
#import rusty::distance_fog::{fog_color, hidden_at}
#import rusty::finish::toned
#import rusty::bloom::past_threshold
#ifdef MOTION
#import rusty::types::REACTIVE_DROP
#import rusty::motion::{previous_pixel, previous_time, marked_motion_output, target_pixel_of}
#endif

struct Precipitation {
    // xyz: the box's size (twice the radius across, twice the height up);
    // w: 0 streaks, 1 flakes.
    box_shape: vec4<f32>,
    // xyz: the velocity, metres per second; w: a streak's seconds of travel.
    velocity: vec4<f32>,
    // xyz: how far the drops have travelled, as a share of the box, for the
    // presentation time (taken in double precision on the CPU); w: a drop's
    // size in metres.
    phase: vec4<f32>,
    // rgb: linear radiance, a: alpha.
    color: vec4<f32>,
    // x: 1 when the colour adds to the frame; y: the largest value the target
    // holds; zw: this frame's jitter, view pixels.
    params: vec4<f32>,
    // x: the side of a block, view pixels (0: smooth drops); yz: the
    // viewport's size, view pixels; w: the height under which none falls.
    grid: vec4<f32>,
    // From a pixel of the picture to the view's, whose depth is read: xy: the
    // picture's corner; z: view pixels to one of the picture.
    place: vec4<f32>,
    // Where they draw their glow: x: the light that blooms, y: from how far
    // below it. z: how wide a pixel's samples stand, in pixels: 1, and 2 for
    // the glow, which bloom takes of the world from as many.
    glow: vec4<f32>,
};

@group(1) @binding(0) var<uniform> precipitation: Precipitation;
@group(2) @binding(30) var scene_depth: texture_depth_2d;
@group(2) @binding(31) var scene_depth_multisampled: texture_depth_multisampled_2d;

// A drop fades over this share of the box's half width and half height at
// its sides, and over this many metres as it nears the world behind it.
const EDGE_FADE: f32 = 0.2;
const HEIGHT_FADE: f32 = 0.5;
const SOFTNESS_METRES: f32 = 0.3;
// Drops fade in from this close to the eye to this far: a drop right at
// the eye would fill the view.
const NEAREST_METRES: f32 = 0.5;
const NEAR_FULL_METRES: f32 = 3.0;
// The most blocks across a flake and along a streak: however near the eye,
// a drop stays a few blocks.
const FLAKE_BLOCKS: f32 = 3.0;
const STREAK_BLOCKS: f32 = 10.0;
// Bright ground, as light that the exposure is applied to (`over`).
const BRIGHT_GROUND: f32 = 0.7;
// How far in front of the eye a block drop's ends must stand to be placed.
const BLOCK_NEAREST_W: f32 = 0.05;

struct DropOut {
    @builtin(position) clip: vec4<f32>,
    // x across the drop (-1 to 1), y along it (0 tail to 1 head). Block drops:
    // the place in their blocks, 0 to 1 each way.
    @location(0) local: vec2<f32>,
    @location(1) world_position: vec3<f32>,
    @location(2) fade: f32,
#ifdef MOTION
    // Where the drop's corner stood in the previous frame: back along its
    // fall (`rusty::motion`).
    @location(3) previous: vec4<f32>,
#endif
    // Block drops: the fragment's place on the grid, in blocks.
    @location(4) cell: vec2<f32>,
    // A block streak's tail (xy) and head (zw) blocks.
    @location(5) @interpolate(flat) line: vec4<f32>,
};

// Three uniform values in [0, 1) for a drop's index (pcg3d).
fn drop_seed(index: u32) -> vec3<f32> {
    var v = vec3<u32>(index, index * 1664525u + 1013904223u, index ^ 0x9e3779b9u) * 1664525u + 1013904223u;
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    v ^= v >> vec3<u32>(16u);
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    return vec3<f32>(v >> vec3<u32>(8u)) / 16777216.0;
}

// Whether drops draw as hard blocks.
fn blocks() -> bool {
    return precipitation.grid.x > 0.0;
}

// A clip position on the block grid, in blocks, without this frame's jitter,
// so a still drop holds its block.
fn grid_place(clip: vec4<f32>) -> vec2<f32> {
    let ndc = clip.xy / clip.w;
    let pixel = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5) * precipitation.grid.yz;
    return (pixel - precipitation.params.zw) / precipitation.grid.x;
}

// The lowest and highest corners of a drop's blocks, and for a streak its
// tail and head, in whole blocks. A flake is a square of blocks by its size
// on the screen. A streak runs from the block of the drop back along its
// projected travel, shortened to stand in front of the eye.
struct DropBlocks {
    low: vec2<f32>,
    high: vec2<f32>,
    line: vec4<f32>,
};

fn flake_blocks(head: vec2<f32>, position: vec3<f32>, toward: vec3<f32>) -> DropBlocks {
    var right = cross(toward, vec3<f32>(0.0, 1.0, 0.0));
    if length(right) < 1e-4 {
        right = vec3<f32>(1.0, 0.0, 0.0);
    }
    let edge = grid_place(projected(position + normalize(right) * precipitation.phase.w));
    let across = clamp(round(distance(edge, head)), 1.0, FLAKE_BLOCKS);
    let low = floor(head) - floor((across - 1.0) * 0.5);
    return DropBlocks(low, low + across, vec4<f32>(0.0));
}

fn streak_blocks(head: vec2<f32>, head_clip: vec4<f32>, position: vec3<f32>) -> DropBlocks {
    let velocity = precipitation.velocity.xyz;
    var tail_clip = projected(position - velocity * precipitation.velocity.w);
    if tail_clip.w < BLOCK_NEAREST_W {
        tail_clip = mix(head_clip, tail_clip, (head_clip.w - BLOCK_NEAREST_W) / (head_clip.w - tail_clip.w));
    }
    let run = grid_place(tail_clip) - head;
    let longest = max(abs(run.x), abs(run.y));
    let steps = round(run * min((STREAK_BLOCKS - 1.0) / max(longest, 1e-4), 1.0));
    let front = floor(head);
    let back = front + steps;
    return DropBlocks(min(front, back), max(front, back) + 1.0, vec4<f32>(back, front));
}

// A drop as hard blocks: a quad over them on the screen grid at `position`'s
// depth, the same on every corner but where it lies. The block grid is the
// view's, so a drop moves a whole block at a time. Its motion is the drop's
// own, whole over the quad.
fn block_drop(uv: vec2<f32>, position: vec3<f32>, toward: vec3<f32>, fade: f32) -> DropOut {
    var out: DropOut;
    let head_clip = projected(position);
    out.world_position = position;
    if head_clip.w < BLOCK_NEAREST_W {
        // Behind the eye: outside the view on every corner.
        out.clip = vec4<f32>(2.0, 2.0, 0.0, 1.0);
        return out;
    }
    let head = grid_place(head_clip);
    var drop: DropBlocks;
    if precipitation.box_shape.w < 0.5 {
        drop = streak_blocks(head, head_clip, position);
    } else {
        drop = flake_blocks(head, position, toward);
    }
    // A glow spreads past the blocks, for all that its samples meet.
    let rim = select(0.0, 0.5 * precipitation.glow.z * precipitation.place.z / precipitation.grid.x, precipitation.glow.z > 1.0);
    out.cell = mix(drop.low - rim, drop.high + rim, uv);
    out.local = (out.cell - drop.low) / (drop.high - drop.low);
    out.line = drop.line;
    let pixel = out.cell * precipitation.grid.x / precipitation.grid.yz;
    out.clip = vec4<f32>(pixel.x * 2.0 - 1.0, 1.0 - pixel.y * 2.0, head_clip.z / head_clip.w, 1.0);
    out.fade = fade;
#ifdef MOTION
    let was = previous_pixel(position - precipitation.velocity.xyz * (frame.time.x - previous_time()));
    out.previous = was;
    if was.w > 1e-6 {
        let now = target_pixel_of(head_clip);
        let corner = target_pixel_of(out.clip);
        out.previous = vec4<f32>(was.xy / was.w + corner.xy / corner.w - now.xy / now.w, 0.0, 1.0);
    }
#endif
    return out;
}

// The row of the projection that gives a place its depth from the eye.
fn frame_row_w() -> vec4<f32> {
    return vec4<f32>(frame.view_proj[0].w, frame.view_proj[1].w, frame.view_proj[2].w, frame.view_proj[3].w);
}

// The side of a pixel of the picture `w` before the eye.
fn metres_per_pixel(w: f32) -> f32 {
    let up = length(vec3<f32>(frame.view_proj[0].y, frame.view_proj[1].y, frame.view_proj[2].y));
    return 2.0 * max(w, 0.0) * precipitation.place.z / (up * precipitation.grid.z);
}

@vertex
fn vs_drop(@builtin(vertex_index) corner: u32, @builtin(instance_index) index: u32) -> DropOut {
    let box = precipitation.box_shape.xyz;
    let camera = frame.camera.xyz;
    let low = camera - box * 0.5;
    // Where the drop is now in the world's tiling of boxes, then the copy of
    // it inside the box around the camera.
    let cell = fract(drop_seed(index) + precipitation.phase.xyz - fract(low / box));
    let position = low + cell * box;
    let from_camera = position - camera;
    let side_fade = 1.0 - smoothstep(1.0 - EDGE_FADE, 1.0, length(from_camera.xz) / (box.x * 0.5));
    let height_fade = 1.0 - smoothstep(1.0 - HEIGHT_FADE, 1.0, abs(from_camera.y) / (box.y * 0.5));
    let toward = normalize(select(from_camera, vec3<f32>(0.0, 0.0, 1.0), length(from_camera) < 1e-4));
    let size = precipitation.phase.w;
    let uv = vec2<f32>(f32(corner & 1u), f32((corner >> 1u) & 1u));
    let drop_fade = side_fade * height_fade * smoothstep(NEAREST_METRES, NEAR_FULL_METRES, length(from_camera));
    if blocks() {
        return block_drop(uv, position, toward, drop_fade);
    }
    var world = position;
    // Wider by half a pixel on each side, for all that `shape_at` may meet.
    let rim = 0.5 * precipitation.glow.z * metres_per_pixel(dot(frame_row_w(), vec4<f32>(position, 1.0)));
    let across_local = (uv.x * 2.0 - 1.0) * (1.0 + 2.0 * rim / size);
    var along_local = uv.y;
    if precipitation.box_shape.w < 0.5 {
        // A streak: from where the drop was `velocity.w` seconds ago to
        // where it is, as wide as its size, turned to face the eye.
        let velocity = precipitation.velocity.xyz;
        let speed = length(velocity);
        let along = select(vec3<f32>(0.0, -1.0, 0.0), velocity / max(speed, 1e-4), speed > 1e-4);
        var across = cross(along, toward);
        if length(across) < 1e-4 {
            across = vec3<f32>(1.0, 0.0, 0.0);
        }
        across = normalize(across);
        let length_metres = max(speed * precipitation.velocity.w, size);
        along_local = uv.y + (uv.y * 2.0 - 1.0) * rim / length_metres;
        world = position + across * across_local * 0.5 * size - along * (1.0 - along_local) * length_metres;
    } else {
        // A flake: a square of its size facing the eye.
        var right = cross(toward, vec3<f32>(0.0, 1.0, 0.0));
        if length(right) < 1e-4 {
            right = vec3<f32>(1.0, 0.0, 0.0);
        }
        right = normalize(right);
        let up = cross(right, toward);
        along_local = uv.y + (uv.y * 2.0 - 1.0) * rim / size;
        world = position + (right * across_local * 0.5 + up * (along_local - 0.5)) * size;
    }
    var out: DropOut;
    out.clip = frame.view_proj * vec4<f32>(world, 1.0);
#ifdef MOTION
    out.previous = previous_pixel(world - precipitation.velocity.xyz * (frame.time.x - previous_time()));
#endif
    out.local = vec2<f32>(across_local, along_local);
    out.world_position = position;
    out.fade = drop_fade;
    return out;
}

fn off_line(in: DropOut) -> bool {
    return blocks() && line_misses(in.line, in.cell);
}

// Whether a block streak's stepped line misses the block at `place`: the
// line takes one block per step along its longer axis.
fn line_misses(line: vec4<f32>, place: vec2<f32>) -> bool {
    if precipitation.box_shape.w >= 0.5 {
        return false;
    }
    let cell = floor(place);
    let tail = line.xy;
    let run = line.zw - tail;
    if abs(run.x) >= abs(run.y) {
        return run.x != 0.0 && cell.y != round(tail.y + run.y * (cell.x - tail.x) / run.x);
    }
    return cell.x != round(tail.x + run.x * (cell.y - tail.y) / run.y);
}

// The pixel of the view that a fragment is in, whose depth it reads.
fn view_pixel(in: DropOut) -> vec2<f32> {
    return (in.clip.xy - precipitation.place.xy) * precipitation.place.z + frame.viewport.xy;
}

// The pixel a block takes its fade into the world at, its centre, so it
// fades whole. Within `size`, the depth target's.
fn fade_pixel(in: DropOut, size: vec2<u32>) -> vec2<i32> {
    let centre = view_pixel(in) + (floor(in.cell) + 0.5 - in.cell) * precipitation.grid.x;
    return clamp(vec2<i32>(centre), vec2<i32>(0), vec2<i32>(size) - 1);
}

// Where in a pixel its samples stand, from its middle: those of a
// multisampled depth, in their order.
const SAMPLES: array<vec2<f32>, 4> = array<vec2<f32>, 4>(
    vec2<f32>(-0.125, -0.375), vec2<f32>(0.375, -0.125), vec2<f32>(-0.375, 0.125), vec2<f32>(0.125, 0.375),
);

// How much of its colour a smooth drop has at a place on it: a streak thin
// and soft across and brightest at its head, a flake a soft disc.
fn shape_at(local: vec2<f32>) -> f32 {
    if precipitation.box_shape.w < 0.5 {
        if local.y < 0.0 || local.y > 1.0 {
            return 0.0;
        }
        return max(1.0 - local.x * local.x, 0.0) * (0.35 + 0.65 * local.y);
    }
    let at = vec2<f32>(local.x, local.y * 2.0 - 1.0);
    return saturate(1.0 - dot(at, at));
}

// A drop before it lies over anything: its light through what is in the air
// before it (as much of it as reaches the picture at all), that toned, and
// the distance fog before it.
struct Look {
    light: vec3<f32>,
    whole: vec3<f32>,
    fog: vec3<f32>,
    hidden: f32,
};

// `light` toned, past the largest value the target holds where it is.
fn shown(light: vec3<f32>) -> vec3<f32> {
    return toned(light * frame.volumetric_fog.z);
}

fn held(color: vec3<f32>) -> vec3<f32> {
    return min(color, vec3<f32>(precipitation.params.y));
}

fn look_of(in: DropOut) -> Look {
    let position = vec3<f32>(view_pixel(in), in.clip.z);
    var look: Look;
    if adds() {
        look.light = fogged_added(precipitation.color, position).rgb;
    } else {
        look.light = fogged(precipitation.color, position).rgb;
    }
    look.whole = shown(look.light);
    look.fog = fog_color(in.world_position - frame.camera.xyz);
    look.hidden = hidden_at(position);
    return look;
}

// The light that the exposure brings to `BRIGHT_GROUND`.
fn bright_ground() -> vec3<f32> {
    return vec3<f32>(BRIGHT_GROUND / max(frame.finish.x, 1e-6));
}

fn sum_of(color: vec3<f32>) -> f32 {
    return color.r + color.g + color.b;
}

fn adds() -> bool {
    return precipitation.params.x > 0.5;
}

// What a drop of opacity `alpha` adds to the finished picture where the view's
// depth is `depth`, and how much it takes of what is there (a).
//
// The tone mapping would have seen the drop's light and what is left of the
// light behind it as one, but what is behind is toned already. So a drop takes
// as much of that as gives the same over black and over bright ground: with no
// operator that is its opacity. Of the background, which is not toned, and of
// the fog behind it, it takes its opacity.
fn over(in: DropOut, look: Look, alpha: f32, depth: f32) -> vec4<f32> {
    if alpha <= 0.0 {
        return vec4<f32>(0.0);
    }
    let own = shown(look.light * alpha);
    if adds() {
        return vec4<f32>(held(own) * (1.0 - look.hidden), alpha);
    }
    if depth_empty(depth) {
        return vec4<f32>(mix(held(look.whole), look.fog, look.hidden), 1.0) * alpha;
    }
    let ground = bright_ground();
    let before_ground = toned(look.light * alpha * frame.volumetric_fog.z + ground * (1.0 - alpha));
    let share = saturate(1.0 - sum_of(before_ground - own) / max(sum_of(toned(ground)), 1e-6));
    let takes = mix(share, alpha, hidden_at(vec3<f32>(view_pixel(in), depth)));
    return vec4<f32>(held(own) * (1.0 - look.hidden) + look.fog * look.hidden * takes, takes);
}

// Under cover (an ambient light's sky layer closed overhead) no drop falls,
// nor in the water the eye is in, nor under the sea.
fn sheltered(in: DropOut) -> bool {
    if in.world_position.y < precipitation.grid.w {
        return true;
    }
    let pixel = view_pixel(in);
    let uv = (pixel - frame.viewport.xy) / frame.viewport.zw;
    if in_eye_water(uv) && distance_at(pixel, in.clip.z) < eye_water_reach(uv) {
        return true;
    }
    return open_sky_filtered(in.world_position, vec3<f32>(0.0, 1.0, 0.0), 0) < 0.5;
}

struct DropColor {
    @location(0) color: vec4<f32>,
#ifdef MOTION
    // Blended over what lies behind by the drop's alpha.
    @location(1) motion: vec4<f32>,
#endif
};

// `opacity`: of the drop over the pixel, for its motion.
// A drop's opacity over a pixel of its glow, in the mean of its samples.
fn mean_opacity(in: DropOut) -> f32 {
    if in.fade <= 0.0 || sheltered(in) {
        return 0.0;
    }
    let across = dpdx(in.local) * precipitation.glow.z;
    let down = dpdy(in.local) * precipitation.glow.z;
    let cells = precipitation.glow.z * precipitation.place.z / max(precipitation.grid.x, 1.0);
    var covers = 0.0;
    for (var sample = 0; sample < 4; sample++) {
        let at = SAMPLES[sample];
        let local = in.local + across * at.x + down * at.y;
        if !blocks() {
            covers += 0.25 * shape_at(local);
        } else if all(local >= vec2<f32>(0.0)) && all(local < vec2<f32>(1.0)) && !line_misses(in.line, in.cell + at * cells) {
            covers += 0.25;
        }
    }
    return precipitation.color.a * in.fade * covers;
}

// What bloom spreads of a drop, into its first mip: the picture that the rest
// of the bloom is taken from has no drops.
fn glow_of(in: DropOut, depth: f32) -> vec4<f32> {
    let alpha = mean_opacity(in) * world_fade(in.clip.z, depth, SOFTNESS_METRES);
    if alpha <= 0.001 {
        discard;
    }
    return vec4<f32>(past_threshold(look_of(in).light * alpha, precipitation.glow.x, precipitation.glow.y), 0.0);
}

@fragment
fn fs_glow(in: DropOut) -> @location(0) vec4<f32> {
    return glow_of(in, textureLoad(scene_depth, vec2<i32>(view_pixel(in)), 0));
}

@fragment
fn fs_glow_multisampled(in: DropOut) -> @location(0) vec4<f32> {
    return glow_of(in, textureLoad(scene_depth_multisampled, vec2<i32>(view_pixel(in)), 0));
}

fn drop_out(in: DropOut, color: vec4<f32>, opacity: f32) -> DropColor {
    var out: DropColor;
    out.color = color;
#ifdef MOTION
    out.motion = marked_motion_output(in.clip, in.previous, opacity, REACTIVE_DROP);
#endif
    return out;
}

@fragment
fn fs_drop(in: DropOut) -> DropColor {
    let depth = textureLoad(scene_depth, vec2<i32>(view_pixel(in)), 0);
    var fade = world_fade(in.clip.z, depth, SOFTNESS_METRES);
    if blocks() {
        // The world in front still cuts a block; only its fade is whole.
        if fade > 0.0 {
            let middle = fade_pixel(in, textureDimensions(scene_depth));
            fade = world_fade(in.clip.z, textureLoad(scene_depth, middle, 0), SOFTNESS_METRES);
        }
    } else {
        fade *= shape_at(in.local);
    }
    let alpha = precipitation.color.a * in.fade * fade;
    if alpha <= 0.001 || off_line(in) || sheltered(in) {
        discard;
    }
    return drop_out(in, over(in, look_of(in), alpha, depth), alpha);
}

@fragment
fn fs_drop_multisampled(in: DropOut) -> DropColor {
    let across = dpdx(in.local);
    let down = dpdy(in.local);
    let pixel = vec2<i32>(view_pixel(in));
    let samples = i32(textureNumSamples(scene_depth_multisampled));
    if in.fade <= 0.0 || off_line(in) || sheltered(in) {
        discard;
    }
    var whole = precipitation.color.a * in.fade;
    if blocks() {
        let middle = fade_pixel(in, textureDimensions(scene_depth_multisampled));
        whole *= world_fade(in.clip.z, textureLoad(scene_depth_multisampled, middle, 0), SOFTNESS_METRES);
    }
    // Each of the pixel's samples as the finish pass would have it, then
    // their mean.
    let look = look_of(in);
    var sum = vec4<f32>(0.0);
    var opacity = 0.0;
    for (var sample = 0; sample < samples; sample++) {
        let depth = textureLoad(scene_depth_multisampled, pixel, sample);
        var fade = world_fade(in.clip.z, depth, SOFTNESS_METRES);
        if blocks() {
            fade = step(1e-6, fade);
        } else {
            let at = SAMPLES[sample % 4];
            fade *= shape_at(in.local + across * at.x + down * at.y);
        }
        sum += over(in, look, whole * fade, depth);
        opacity += whole * fade;
    }
    if opacity <= 0.001 {
        discard;
    }
    return drop_out(in, sum / f32(samples), opacity / f32(samples));
}
