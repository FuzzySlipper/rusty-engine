#define_import_path rusty::volume_view

// What the world pass's draws of a voxel volume share (VOLUME, render-wgpu
// `volumes.rs`): the box around its solid cells and the rays of its fragments,
// and which faces a pixel shows, of those the view kept
// (`rusty::volume` `kept_face`).
//
// Of a volume's faces some draw apart from the rest, each by a draw of its
// own that leaves out the others' (`rusty::volume_material` `face_drawer`):
// those that reflect the scene, over a copy of what is drawn by then, and those
// of a material with a shader of its own (MATERIAL_CELLS).

#import rusty::view::{frame, parts, instances}
#ifdef MOTION
#import rusty::motion::{motion as drawn_motion, previous_model}
#endif
#import rusty::depth::{DEPTH_FAR, depth_behind, near_plane}
#import rusty::volume::{NEVER, volume_grid, cells_from, volume_corner, volume_direction, volume_trace, near_crossing, PixelRays, VolumeGrid, VolumeHit}
#ifdef SEEN_THROUGH
#import rusty::volume_material::{volume_see, SEES_SHOWN}
#ifdef CELLS_LEAVES
#import rusty::view::turned_dither
#import rusty::volume_material::{foliage_ray, is_leaf}
#endif
#endif
#ifdef VOLUME_FACES
#import rusty::volume::{point_across, rays_across, sample_place, kept_face, kept_hit, kept_time, kept_plane, kept_part, is_kept_of, is_one_surface, is_met_beside, time_hair, Across, CELLS_BEFORE, NO_PART}
#ifdef BLENDED_CELLS
#import rusty::volume::{DEPTH_HAIR, DEPTH_HAIR_SHARE, kept_through, kept_clear}
#endif
#ifdef FACES_APART
#import rusty::volume::{kept_apart, volume_normal}
#import rusty::volume_material::face_drawer
#endif

// The view's kept faces, by target pixel.
@group(2) @binding(6) var volume_faces: texture_2d<u32>;
#endif

// What a fragment of the box knows.
struct VolumeFragment {
    @builtin(position) clip: vec4<f32>,
    // In cells of the volume (`VolumeCorner`).
    @location(0) point: vec3<f32>,
    @location(1) @interpolate(flat) part: u32,
    @location(2) @interpolate(flat) eye: vec4<f32>,
    // The rows of cells to clip space that give a hit's depth.
    @location(3) @interpolate(flat) clip_z: vec4<f32>,
    @location(4) @interpolate(flat) clip_w: vec4<f32>,
#ifdef MOTION
    // Cells to where they stood in the previous frame, as homogeneous target
    // pixels (`rusty::motion::target_pixel_of`): its rows.
    @location(5) @interpolate(flat) previous_x: vec4<f32>,
    @location(6) @interpolate(flat) previous_y: vec4<f32>,
    @location(7) @interpolate(flat) previous_z: vec4<f32>,
    @location(8) @interpolate(flat) previous_w: vec4<f32>,
#endif
};

// A vertex of the unit cube as one of the volume's box.
fn volume_vertex(corner: vec3<f32>, normal: vec3<f32>, instance: u32) -> VolumeFragment {
    let part = instances[instance];
    let row = parts[part];
    let size = 1.0 / row.emission.w;
    let to_clip = frame.relative_view_proj * cells_from(row.model, size, frame.camera.xyz);
    let placed = volume_corner(volume_grid(row.palette), corner, normal, to_clip);
    let rows = transpose(to_clip);
    var out: VolumeFragment;
    out.clip = placed.clip;
    out.point = placed.point;
    out.part = part;
    out.eye = placed.eye;
    out.clip_z = rows[2];
    out.clip_w = rows[3];
#ifdef MOTION
    let previous = transpose(drawn_motion.to_pixels * drawn_motion.previous_view_proj
        * cells_from(previous_model(part), size, drawn_motion.previous_camera.xyz));
    out.previous_x = previous[0];
    out.previous_y = previous[1];
    out.previous_z = previous[2];
    out.previous_w = previous[3];
#endif
    return out;
}

// How deep a place, in cells, is.
fn depth_of(in: VolumeFragment, place: vec4<f32>) -> f32 {
    return dot(in.clip_z, place) / dot(in.clip_w, place);
}

#ifdef MOTION
fn previous_of(in: VolumeFragment, place: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(dot(in.previous_x, place), dot(in.previous_y, place), dot(in.previous_z, place),
        dot(in.previous_w, place));
}
#endif

// The texture-space cell of the volume's first.
fn cells_origin(part: u32) -> vec3<f32> {
    let row = parts[part];
    return vec3<f32>(row.normal_x.w, row.normal_y.w, row.normal_z.w);
}

// The rays that follow are sample `index` of a pixel's `samples`, or its own:
// which of them its leaves stop.
fn follow_ray(in: VolumeFragment, index: u32, samples: u32) {
#ifdef SEEN_THROUGH
#ifdef CELLS_LEAVES
    foliage_ray = vec3<f32>(turned_dither(in.clip.xy), f32(index), f32(samples));
#endif
#endif
}

// The first opaque face that `rays`, a pixel's or a sample's, meet from the
// time `start` on.
fn first_face(in: VolumeFragment, grid: VolumeGrid, rays: PixelRays, start: f32) -> VolumeHit {
    let direction = volume_direction(rays.point, rays.eye);
    let near = max(near_crossing(rays.point, direction, near_plane(in.clip_z, in.clip_w)), start);
#ifdef SEEN_THROUGH
    return volume_see(grid, rays, cells_origin(in.part), near, true, SEES_SHOWN);
#else
    return volume_trace(grid, rays.point, direction, near, true);
#endif
}

#ifdef VOLUME_FACES
fn kept_at(pixel: vec2<i32>) -> vec2<u32> {
    return textureLoad(volume_faces, pixel, 0).xy;
}

// The part that kept what the volume's rays met: the one of its opaque faces.
fn keeper(part: u32) -> u32 {
#ifdef BLENDED_CELLS
    return u32(parts[part].instance.x);
#else
#ifdef MATERIAL_CELLS
    return u32(parts[part].instance.x);
#else
    return part;
#endif
#endif
}

// The volume's own draw, that of the faces that reflect the scene, and none of
// this volume's.
const DRAWER_OWN: u32 = 0u;
const DRAWER_REFLECTS: u32 = 1u;
const DRAWER_NONE: u32 = 0xffffffffu;

// Which draw the face that was hit is one of.
fn hit_drawer(grid: VolumeGrid, hit: VolumeHit) -> u32 {
#ifdef FACES_APART
    return face_drawer(grid, hit.entry, volume_normal(hit));
#else
    return DRAWER_OWN;
#endif
}

// And that of a face that is kept.
fn drawer_of(in: VolumeFragment, grid: VolumeGrid, face: vec2<u32>) -> u32 {
    if !is_kept_of(face, keeper(in.part)) {
        return DRAWER_NONE;
    }
#ifdef FACES_APART
    if kept_apart(face) {
#ifdef CELLS_APART
        return hit_drawer(grid, kept_hit(grid, face, in.point, volume_direction(in.point, in.eye)));
#else
        return DRAWER_REFLECTS;
#endif
    }
#endif
    return DRAWER_OWN;
}

// How many samples a pixel of the view has. Where a pipeline is made for one
// (ONE_SAMPLE), what several need is left out of it: with it the shader holds
// twice the registers, and half as many of its fragments run at a time.
fn pixel_samples() -> u32 {
#ifdef ONE_SAMPLE
    return 1u;
#else
    return frame.counts.z;
#endif
}

#ifndef BLENDED_CELLS
// The faces a pixel's samples see of one draw's.
struct SeenFaces {
    // What the pixel's own ray met, and whether it is one of them.
    own: vec2<u32>,
    is_own: bool,
    // Each sample's, and which samples see one of the draw's.
    words: vec4<u32>,
    cells: vec4<u32>,
    covers: u32,
};

// When the ray `at` so many pixels from the pixel's middle meets the face kept
// there, if that is of this volume.
fn kept_start(in: VolumeFragment, box: Across, face: vec2<u32>, at: vec2<f32>) -> f32 {
    let point = point_across(box, at);
    return select(NEVER, kept_time(face, point, volume_direction(point, in.eye)), is_kept_of(face, keeper(in.part)));
}

// Which of a pixel's samples, whose rays meet this volume no sooner than at
// `times`, meet `part`, another, before: in the plane of its face `beside` that
// is kept in the pixel or next to it. Its draw is given them, since a pixel has
// one depth, which cannot say that of two surfaces one is in front in some of
// the samples and the other in the rest.
fn samples_behind(in: VolumeFragment, box: Across, beside: vec2<u32>, part: u32, times: vec4<f32>, samples: u32) -> u32 {
    let own = parts[in.part];
    let other = parts[part];
    // This volume's cells to the other's; a ray's times are the same in both.
    let from_world = transpose(mat3x3<f32>(other.normal_x.xyz, other.normal_y.xyz, other.normal_z.xyz)) * other.emission.w;
    let turn = from_world * (mat3x3<f32>(own.model[0].xyz, own.model[1].xyz, own.model[2].xyz) * (1.0 / own.emission.w));
    let shift = from_world * (own.model[3].xyz - other.model[3].xyz);
    let axis = beside.y >> 30u;
    let across = vec4<f32>(turn[0][axis], turn[1][axis], turn[2][axis], shift[axis]);
    let near = near_plane(in.clip_z, in.clip_w);
    var met = vec4<f32>(0.0);
    var hairs = vec4<f32>(0.0);
    var before = 0u;
    for (var index = 0u; index < samples; index++) {
        let point = point_across(box, sample_place(index, samples));
        let direction = volume_direction(point, in.eye);
        let along = dot(across.xyz, direction);
        met[index] = (kept_plane(beside, along >= 0.0) - dot(across, vec4<f32>(point, 1.0))) / along;
        // Where either may be before the other, both draw.
        hairs[index] = time_hair((length(direction) + length(point)) * length(turn[0]) + 2.0 * length(shift), along);
        before |= u32(met[index] + hairs[index] < times[index]
            && met[index] - hairs[index] > near_crossing(point, direction, near)) << index;
    }
    if before == 0u {
        return 0u;
    }
    let grid = volume_grid(other.palette);
    for (var index = 0u; index < samples; index++) {
        if (before & (1u << index)) != 0u {
            let point = point_across(box, sample_place(index, samples));
            let direction = turn * volume_direction(point, in.eye);
            let place = turn * point + shift + direction * met[index];
            before &= ~(u32(!is_met_beside(grid, beside, place, hairs[index] * length(direction))) << index);
        }
    }
    return before;
}

// Those of the draw `drawer` in the fragment's pixel. Where its neighbours see
// the surface it does, so do its samples; where they do not, each has a ray.
fn seen_faces(in: VolumeFragment, grid: VolumeGrid, box: Across, drawer: u32) -> SeenFaces {
    let pixel = vec2<i32>(in.clip.xy);
    var out: SeenFaces;
    out.own = kept_at(pixel);
    out.words = vec4<u32>(out.own.x);
    out.cells = vec4<u32>(out.own.y);
    let own = drawer_of(in, grid, out.own);
    out.is_own = own == drawer;
    let samples = pixel_samples();
    if samples == 1u {
        // What a pixel of one sample sees is known.
        out.covers = u32(out.is_own);
        return out;
    }
    let right = kept_at(pixel + vec2<i32>(1, 0));
    let left = kept_at(pixel - vec2<i32>(1, 0));
    let below = kept_at(pixel + vec2<i32>(0, 1));
    let above = kept_at(pixel - vec2<i32>(0, 1));
    let beside = vec4<u32>(drawer_of(in, grid, right), drawer_of(in, grid, left), drawer_of(in, grid, below),
        drawer_of(in, grid, above));
    var whole = is_one_surface(out.own, right) && is_one_surface(out.own, left) && is_one_surface(out.own, below)
        && is_one_surface(out.own, above);
    var some = out.is_own || any(beside == vec4<u32>(drawer));
#ifdef FACES_APART
    // What no draw finds here but a sample is the volume's own to draw.
    some = some || (drawer == DRAWER_OWN && !whole && (own != DRAWER_NONE || any(beside != vec4<u32>(DRAWER_NONE))));
#endif
    if !some {
        return out;
    }
#ifdef SEEN_THROUGH
#ifdef CELLS_LEAVES
    // A leaf may stop some of the samples alone.
    whole = whole && !(own != DRAWER_NONE
        && is_leaf(grid, kept_hit(grid, out.own, in.point, volume_direction(in.point, in.eye))));
#endif
#endif
    if whole {
        out.covers = (1u << samples) - 1u;
        return out;
    }
    // What a sample sees is hardly in front of all that is seen beside it: its
    // ray starts there.
    var start = min(kept_start(in, box, out.own, vec2<f32>(0.0)), kept_start(in, box, right, vec2<f32>(1.0, 0.0)));
    start = min(start, kept_start(in, box, left, vec2<f32>(-1.0, 0.0)));
    start = min(start, kept_start(in, box, below, vec2<f32>(0.0, 1.0)));
    start = min(start, kept_start(in, box, above, vec2<f32>(0.0, -1.0)));
    start -= CELLS_BEFORE / length(volume_direction(in.point, in.eye));
    var times = vec4<f32>(0.0);
    for (var index = 0u; index < samples; index++) {
        follow_ray(in, index, samples);
        let rays = rays_across(box, sample_place(index, samples), in.eye);
        let hit = first_face(in, grid, rays, start);
        if hit.found && depth_of(in, vec4<f32>(hit.point, 1.0)) >= DEPTH_FAR {
            let by = hit_drawer(grid, hit);
            let face = kept_face(keeper(in.part), hit, by != DRAWER_OWN);
            out.words[index] = face.x;
            out.cells[index] = face.y;
            let direction = volume_direction(rays.point, rays.eye);
            times[index] = hit.time - time_hair(length(direction) + length(rays.point), direction[hit.axis]);
            var is_seen = by == drawer;
#ifdef FACES_APART
            is_seen = is_seen || (drawer == DRAWER_OWN && by != own && all(beside != vec4<u32>(by)));
#endif
            out.covers |= u32(is_seen) << index;
        }
    }
    if out.covers == 0u {
        return out;
    }
    // Where another volume is seen beside it, the nearer has each sample.
    var faces = array<vec2<u32>, 5>(out.own, right, left, below, above);
    var tried = vec2<u32>(0u);
    for (var index = 0u; index < 5u; index++) {
        let face = faces[index];
        let part = kept_part(face);
        if part != NO_PART && part != keeper(in.part) && !is_one_surface(face, tried) {
            tried = face;
            out.covers &= ~samples_behind(in, box, face, part, times, samples);
        }
    }
    return out;
}

fn sample_face(seen: SeenFaces, index: u32) -> vec2<u32> {
    return vec2<u32>(seen.words[index], seen.cells[index]);
}

// Which of the samples `of_these` see the surface of `face`.
fn samples_seeing(seen: SeenFaces, face: vec2<u32>, of_these: u32) -> u32 {
    let same = vec4<bool>(is_one_surface(face, sample_face(seen, 0u)), is_one_surface(face, sample_face(seen, 1u)),
        is_one_surface(face, sample_face(seen, 2u)), is_one_surface(face, sample_face(seen, 3u)));
    return dot(vec4<u32>(same), vec4<u32>(1u, 2u, 4u, 8u)) & of_these;
}

// Where a pixel's depth is, in cells: where its own ray ends, or if that misses
// in the midst of the samples that see the nearest surface. What goes on behind
// the foot of another volume is behind it there, though its nearest sample is
// not.
fn seen_place(in: VolumeFragment, grid: VolumeGrid, box: Across, seen: SeenFaces) -> vec4<f32> {
    if seen.is_own {
        return vec4<f32>(kept_hit(grid, seen.own, in.point, volume_direction(in.point, in.eye)).point, 1.0);
    }
    var nearest = vec4<f32>(0.0);
    var depth = DEPTH_FAR;
    let samples = pixel_samples();
    var remain = seen.covers;
    loop {
        if remain == 0u {
            break;
        }
        let face = sample_face(seen, countTrailingZeros(remain));
        let these = samples_seeing(seen, face, remain);
        remain &= ~these;
        // A plane's depth is even across the screen, so that in their midst is
        // the mean of theirs: `depth_of` a sum of places, each over its `w`.
        var midst = vec4<f32>(0.0);
        for (var index = 0u; index < samples; index++) {
            if (these & (1u << index)) != 0u {
                let point = point_across(box, sample_place(index, samples));
                let hit = kept_hit(grid, sample_face(seen, index), point, volume_direction(point, in.eye));
                let place = vec4<f32>(hit.point, 1.0);
                midst += place / dot(in.clip_w, place);
            }
        }
        if nearest.w == 0.0 || depth_behind(depth, depth_of(in, midst)) {
            nearest = midst;
            depth = depth_of(in, midst);
        }
    }
    return nearest;
}
#else
// How a pixel looks for blended faces: by this many of its samples' rays, one
// through its middle for one, and none for none, each as far as `behind`.
struct BlendedRays {
    samples: u32,
    behind: f32,
};

// `scene` is the depth of the opaque world there.
fn blended_rays(in: VolumeFragment, grid: VolumeGrid, scene: f32) -> BlendedRays {
    let pixel = vec2<i32>(in.clip.xy);
    let own = kept_at(pixel);
    let kept_by = keeper(in.part);
    // The edge of what is blended: every sample has a ray.
    var samples = 1u;
    if pixel_samples() > 1u {
        let right = kept_at(pixel + vec2<i32>(1, 0));
        let left = kept_at(pixel - vec2<i32>(1, 0));
        let below = kept_at(pixel + vec2<i32>(0, 1));
        let above = kept_at(pixel - vec2<i32>(0, 1));
        let starts = kept_through(right, kept_by) || kept_through(left, kept_by)
            || kept_through(below, kept_by) || kept_through(above, kept_by);
        let ends = kept_clear(right, kept_by) || kept_clear(left, kept_by)
            || kept_clear(below, kept_by) || kept_clear(above, kept_by);
        if (starts && kept_clear(own, kept_by)) || (ends && kept_through(own, kept_by)) {
            samples = pixel_samples();
        }
    }
    if samples == 1u && kept_clear(own, kept_by) {
        return BlendedRays(0u, scene);
    }
    var behind = scene;
    if samples > 1u && is_kept_of(own, kept_by) {
        // The volume's own cells end each sample's ray where they do; the
        // pixel's one depth may be of a cell the others see past.
        let hit = kept_hit(grid, own, in.point, volume_direction(in.point, in.eye));
        let ends = depth_of(in, vec4<f32>(hit.point, 1.0));
        let hair = select(DEPTH_HAIR, ends * DEPTH_HAIR_SHARE, in.eye.w > 0.0);
        behind = select(behind, DEPTH_FAR, !depth_behind(ends + hair, behind));
    }
    return BlendedRays(samples, behind);
}

// Where in its pixel ray `index` of so many is.
fn blended_place(index: u32, samples: u32) -> vec2<f32> {
    return select(sample_place(index, samples), vec2<f32>(0.0), samples == 1u);
}
#endif
#endif
