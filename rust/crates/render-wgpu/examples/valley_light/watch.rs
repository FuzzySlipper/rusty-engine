//! Fixed patches of the world and how bright a picture shows them: the pixels
//! whose own ray meets the patch first, found against the scene's boxes and
//! ground rather than read from the renderer.

use glam::{DVec3, Vec3};
use render_host_contracts::{RendererCameraProjection, RendererCompositionCamera};

use crate::scene::{self, Block};

/// A rectangle of an axis' plane: `at` along `axis`, and its extent on the
/// two axes after it.
#[derive(Clone, Copy, Debug)]
pub struct Patch {
    pub name: &'static str,
    pub axis: usize,
    pub at: f32,
    pub from: [f32; 2],
    pub to: [f32; 2],
}

const fn floor(name: &'static str, y: f32, x: [f32; 2], z: [f32; 2]) -> Patch {
    // The axes after y are z and x.
    Patch {
        name,
        axis: 1,
        at: y,
        from: [z[0], x[0]],
        to: [z[1], x[1]],
    }
}

const fn back(name: &'static str, z: f32, x: [f32; 2], y: [f32; 2]) -> Patch {
    Patch {
        name,
        axis: 2,
        at: z,
        from: [x[0], y[0]],
        to: [x[1], y[1]],
    }
}

/// Where the open hatch throws the sun: 6.95 m below it.
pub const PATCHES: [Patch; 11] = [
    // The left bay: the sun's pool under the hatch, the floor beside it and
    // the wall that faces the street.
    floor("hatch pool", 0.05, [-3.7, -2.1], [-5.2, -3.6]),
    floor("left floor", 0.05, [-7.6, -4.6], [-3.6, -0.8]),
    back("left wall", -12.0 + scene::WALL, [-8.5, -2.0], [2.6, 6.0]),
    // The right bay, which no edit touches.
    floor("skylight pool", 0.05, [6.35, 6.85], [-5.2, -4.7]),
    floor("right floor", 0.05, [3.8, 5.6], [-3.6, -0.8]),
    back("right wall", -12.0 + scene::WALL, [1.0, 7.0], [2.6, 6.0]),
    // Outside: the farm's front in the ridge's shade, a house's shade on the
    // street, and street that nothing shades.
    Patch {
        name: "farm front",
        axis: 0,
        at: scene::FARM[0] + 5.0,
        from: [2.5, scene::FARM[2] - 4.3],
        to: [3.9, scene::FARM[2] + 4.3],
    },
    floor("shaded street", 0.0, [-7.6, -6.0], [66.5, 69.5]),
    floor("sunlit street", 0.0, [2.0, 6.0], [52.0, 60.0]),
    // Lamps: a house's floor behind its door, and the ground outside it that
    // its walls keep in the dark.
    floor("lamp floor", 0.05, [-9.6, -8.4], [43.2, 44.6]),
    floor("behind lamp wall", 0.0, [-9.5, -7.6], [49.0, 50.6]),
];

/// What stops a sight line.
pub struct Solids {
    boxes: Vec<(Vec3, Vec3)>,
}

impl Solids {
    pub fn new(hatch_open: bool) -> Self {
        let mut boxes = Vec::new();
        let mut add = |blocks: &[Block], origin: [f32; 3]| {
            let origin = Vec3::from(origin);
            boxes.extend(
                blocks
                    .iter()
                    .map(|b| (origin + Vec3::from(b.min), origin + Vec3::from(b.max))),
            );
        };
        add(&scene::hall(), [0.0; 3]);
        if !hatch_open {
            add(&scene::hatch(), [0.0; 3]);
        }
        for (origin, toward) in scene::houses() {
            add(&scene::house(toward), origin);
        }
        Self { boxes }
    }

    /// Whether anything stands between `eye` and `at`, short of it.
    fn hides(&self, eye: Vec3, at: Vec3) -> bool {
        let along = at - eye;
        let inverse = along.recip();
        let end = 1.0 - 0.01 / along.length().max(0.02);
        let boxed = self.boxes.iter().any(|(min, max)| {
            let (a, b) = ((*min - eye) * inverse, (*max - eye) * inverse);
            let near = a.min(b).max_element().max(0.0);
            let far = a.max(b).min_element().min(end);
            near < far
        });
        let steps = (along.length() / 6.0).ceil().max(1.0) as usize;
        boxed
            || (1..steps).any(|step| {
                let p = eye + along * (step as f32 / steps as f32);
                scene::ground(p.x, p.z) > p.y + 0.3
            })
    }
}

/// A patch as one picture shows it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Seen {
    /// Pixels looked at, 0 where the picture does not show it.
    pub pixels: u32,
    /// Their mean, linear.
    pub color: [f32; 3],
}

impl Seen {
    pub fn luminance(&self) -> f32 {
        self.color[0] * 0.2126 + self.color[1] * 0.7152 + self.color[2] * 0.0722
    }
}

/// The most pixels of a patch looked at, spread over it.
const MOST: usize = 900;

/// A camera's rays through a picture of `size` pixels.
pub struct Eye {
    eye: DVec3,
    right: DVec3,
    up: DVec3,
    forward: DVec3,
    /// Half the picture's width and height at a distance of 1.
    half: [f64; 2],
    size: [u32; 2],
}

impl Eye {
    pub fn new(camera: &RendererCompositionCamera, size: [u32; 2]) -> Self {
        let RendererCameraProjection::Perspective { fov_y_degrees, .. } = camera.projection else {
            panic!("a perspective camera");
        };
        let (yaw, pitch) = (
            camera.pose.yaw_degrees.to_radians(),
            camera.pose.pitch_degrees.to_radians(),
        );
        // Yaw 0 looks along -z and turns toward +x.
        let forward = DVec3::new(
            yaw.sin() * pitch.cos(),
            pitch.sin(),
            -yaw.cos() * pitch.cos(),
        );
        let right = DVec3::new(yaw.cos(), 0.0, yaw.sin());
        let up = right.cross(forward);
        let tall = (fov_y_degrees.to_radians() * 0.5).tan();
        Self {
            eye: camera.pose.position.into(),
            right,
            up,
            forward,
            half: [tall * f64::from(size[0]) / f64::from(size[1]), tall],
            size,
        }
    }

    /// The pixel coordinates a world point falls at, if before the camera.
    fn pixel(&self, at: DVec3) -> Option<[f64; 2]> {
        let along = at - self.eye;
        let depth = along.dot(self.forward);
        (depth > 0.05).then(|| {
            let x = along.dot(self.right) / depth / self.half[0];
            let y = along.dot(self.up) / depth / self.half[1];
            [
                (x * 0.5 + 0.5) * f64::from(self.size[0]),
                (0.5 - y * 0.5) * f64::from(self.size[1]),
            ]
        })
    }

    fn ray(&self, pixel: [f64; 2]) -> DVec3 {
        let x = (pixel[0] / f64::from(self.size[0]) * 2.0 - 1.0) * self.half[0];
        let y = (1.0 - pixel[1] / f64::from(self.size[1]) * 2.0) * self.half[1];
        self.forward + self.right * x + self.up * y
    }

    /// The pixels that show `patch` and nothing before it, at most `MOST`:
    /// the whole pixel lies on it where it is large enough, else the centre.
    pub fn pixels(&self, patch: &Patch, solids: &Solids) -> Vec<[u32; 2]> {
        let (u, v) = ((patch.axis + 1) % 3, (patch.axis + 2) % 3);
        let point = |a: f32, b: f32| {
            let mut p = DVec3::ZERO;
            p[patch.axis] = f64::from(patch.at);
            p[u] = f64::from(a);
            p[v] = f64::from(b);
            p
        };
        let ([a0, b0], [a1, b1]) = (patch.from, patch.to);
        // The outline, cut fine enough that part of it before the camera
        // still bounds what shows.
        let outline = (0..=16).flat_map(|i| {
            let t = i as f32 / 16.0;
            (0..=16).map(move |j| (a0 + (a1 - a0) * t, b0 + (b1 - b0) * j as f32 / 16.0))
        });
        let shown: Vec<[f64; 2]> = outline
            .filter_map(|(a, b)| self.pixel(point(a, b)))
            .collect();
        if shown.is_empty() {
            return Vec::new();
        }
        let bound = |axis: usize| {
            let along = shown.iter().map(|p| p[axis]);
            let last = f64::from(self.size[axis]);
            let low = along.clone().fold(f64::MAX, f64::min).clamp(0.0, last);
            let high = along.fold(f64::MIN, f64::max).clamp(0.0, last);
            (low.floor() as u32, high.ceil() as u32)
        };
        let ((x0, x1), (y0, y1)) = (bound(0), bound(1));
        let stride =
            ((f64::from(x1 - x0) * f64::from(y1 - y0) / (MOST as f64 * 4.0)).sqrt() as u32).max(1);
        let meets = |pixel: [f64; 2]| {
            let ray = self.ray(pixel);
            let along = (f64::from(patch.at) - self.eye[patch.axis]) / ray[patch.axis];
            let p = self.eye + ray * along;
            let within =
                |value: f64, from: f32, to: f32| (f64::from(from)..=f64::from(to)).contains(&value);
            (along > 0.0 && within(p[u], a0, a1) && within(p[v], b0, b1)).then_some(p)
        };
        let gather = |whole: bool| {
            let mut found = Vec::new();
            for y in (y0..y1).step_by(stride as usize) {
                for x in (x0..x1).step_by(stride as usize) {
                    let (px, py) = (f64::from(x), f64::from(y));
                    let corners = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]];
                    if whole
                        && !corners
                            .iter()
                            .all(|c| meets([px + c[0], py + c[1]]).is_some())
                    {
                        continue;
                    }
                    if let Some(p) = meets([px + 0.5, py + 0.5]) {
                        if !solids.hides(self.eye.as_vec3(), p.as_vec3()) {
                            found.push([x, y]);
                        }
                    }
                }
            }
            found
        };
        let whole = gather(true);
        if whole.len() >= 4 {
            whole
        } else {
            gather(false)
        }
    }
}

/// The mean of `pixels` of an sRGB-encoded RGBA picture `width` wide.
pub fn mean(pixels: &[[u32; 2]], width: u32, rgba: &[u8]) -> Seen {
    let mut sum = [0.0f64; 3];
    for [x, y] in pixels {
        let at = ((y * width + x) * 4) as usize;
        for channel in 0..3 {
            sum[channel] += f64::from(linear(rgba[at + channel]));
        }
    }
    let count = pixels.len().max(1) as f64;
    Seen {
        pixels: pixels.len() as u32,
        color: sum.map(|part| (part / count) as f32),
    }
}

fn linear(encoded: u8) -> f32 {
    let value = f32::from(encoded) / 255.0;
    if value <= 0.040_45 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}
